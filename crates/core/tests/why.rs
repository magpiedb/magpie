//! "Why?" (ANU-135): `Store::why_traces`. Two made data sets, no real text: `Jobs` (long runs with tools, a system
//! prompt and errors) and `Chats` (short runs, many words, many users). Into these a test plants one thing that goes
//! with group A, and the answer must name it with the right counts; or it plants only something that is not a story
//! (the length, the user, the day), and the answer must be silent.
//!
//! `Slow` is the independent reader: it reads the runs with `get_trace`, splits words by a rule of its own and
//! counts each fact again. Every test that gets facts asks it.
//!
//! Run: `cargo test --release -p magpiedb --test why`.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use magpiedb::internals::{with_why_limits, WhyLimits};
use magpiedb::*;
use serde_json::json;

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
const T0: i64 = 20_000 * DAY;

/// A new empty folder of this test process, made at once (never one that another run left).
fn dir(tag: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-why-{tag}-{}-{}-{nanos}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir(&d).expect("a new folder");
    d
}

fn options() -> Options {
    Options { durability: Durability::None, commit_interval: None, ..Options::default() }
}

struct Fixture {
    st: Store,
    dir: PathBuf,
}

impl Fixture {
    fn new(tag: &str, runs: &Runs) -> Fixture {
        Fixture::with(tag, runs, options())
    }

    fn with(tag: &str, runs: &Runs, opts: Options) -> Fixture {
        let dir = dir(tag);
        let st = Store::open(&dir, opts).unwrap();
        // Several commits: the spans of a run can be in several segments.
        let spans: Vec<Span> = runs.0.iter().flatten().cloned().collect();
        for part in spans.chunks(spans.len() / 3 + 1) {
            st.write(part.to_vec()).unwrap();
            st.commit().unwrap();
        }
        Fixture { st, dir }
    }

    /// The answer, after the slow reader counted every fact again.
    fn why(&self, q: &WhyQuery) -> WhyAnswer {
        let w = self.st.why_traces(q).unwrap();
        Slow::check(&self.st, q, &w);
        w
    }

    fn ids(&self, a: &[String], b: &[String]) -> WhyAnswer {
        self.why(&ids(a, b))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn ids(a: &[String], b: &[String]) -> WhyQuery {
    let group = |v: &[String]| WhyGroup { trace_ids: Some(v.to_vec()), ..Default::default() };
    // A busy machine is no reason to fail: the longest time limit.
    WhyQuery { a: group(a), b: Some(group(b)), compare: WhyCompare::Whole, time_limit_ms: Some(MAX_WHY_MS), ..Default::default() }
}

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
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, p: f64) -> bool {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64 <= p && p > 0.0
    }
    /// A word: common ones often, rare ones seldom.
    fn word(&mut self) -> String {
        const PARTS: [&str; 16] = ["ka", "lo", "mi", "ren", "sta", "vo", "dra", "pel", "ti", "nus", "gor", "eth", "sol", "bra", "cu", "fen"];
        let top = [40, 400, 4000][self.below(3)];
        let n = self.below(top);
        format!("{}{}{}", PARTS[n % 16], PARTS[n / 16 % 16], PARTS[n / 256 % 16])
    }
    fn words(&mut self, n: usize) -> String {
        (0..n).map(|_| self.word()).collect::<Vec<_>>().join(" ")
    }
    /// `k` of the `n` runs.
    fn some(&mut self, n: usize, k: usize) -> Vec<bool> {
        let mut at: Vec<usize> = (0..n).collect();
        for i in 0..k {
            let j = i + self.below(n - i);
            at.swap(i, j);
        }
        let mut out = vec![false; n];
        at[..k].iter().for_each(|i| out[*i] = true);
        out
    }
}

/// The spans of each run.
struct Runs(Vec<Vec<Span>>);

const PROMPT: &str = "You are a careful agent.\nUse the tools in a good order and check each result before the next call.\nAnswer with a short text.\n";

impl Runs {
    /// Long runs: a root, then 4 to 40 steps in turn of a model and one of four tools. Each model call has the whole
    /// prompt and the last results, as agents send them.
    fn jobs(seed: u64, n: usize) -> Runs {
        let mut r = Rng(seed);
        Runs(
            (0..n)
                .map(|i| {
                    let t = format!("job-{i:05}");
                    let start = T0 + r.below(3) as i64 * DAY + r.below(20 * 3600) as i64 * 1000;
                    let user = format!("user-{}", r.below(n / 8 + 1));
                    let steps = 4 + r.below(8) * r.below(6);
                    let mut root = Span::new(&t, format!("{t}-r"), "agent_run", start);
                    (root.name, root.input, root.user_id) = ("worker".into(), r.words(12), Some(user.clone()));
                    let mut at = start + 1;
                    let mut last = root.input.clone();
                    let mut spans = Vec::new();
                    for s in 0..steps {
                        let mut x = Span::new(&t, format!("{t}-{s}"), "tool_call", at);
                        x.parent_span_id = Some(root.span_id.clone());
                        x.ended_at = Some(at + 900);
                        x.user_id = Some(user.clone());
                        if s % 2 == 0 {
                            (x.kind, x.name, x.model) = ("model_generation".into(), "chat".into(), Some("gpt-x".into()));
                            (x.input, x.output) = (format!("{PROMPT}{last}"), r.words(15));
                            (x.input_tokens, x.output_tokens) = (200 + r.below(100) as u64, 20 + r.below(30) as u64);
                        } else {
                            x.name = ["search", "read_file", "run_tests", "edit"][r.below(4)].into();
                            (x.input, x.output) = (format!("{{\"q\": \"{}\"}}", r.words(3)), format!("{}\n{}", r.words(25), r.words(10)));
                            last = x.output.clone();
                        }
                        at += 1000;
                        spans.push(x);
                    }
                    (root.ended_at, root.output) = (Some(at), r.words(10));
                    spans.insert(0, root);
                    spans
                })
                .collect(),
        )
    }

    /// Short runs: one to four turns of a chat, each with one model call, attributes and tags, a user for each few.
    fn chats(seed: u64, n: usize) -> Runs {
        let mut r = Rng(seed ^ 0xC4A7);
        Runs(
            (0..n)
                .map(|i| {
                    let t = format!("chat-{i:05}");
                    let start = T0 + r.below(10) as i64 * DAY + r.below(86_000) as i64 * 1000;
                    let user = format!("person-{}", r.below(n / 3 + 1));
                    let turns = 1 + r.below(4);
                    (0..turns)
                        .map(|s| {
                            let mut x = Span::new(&t, format!("{t}-{s}"), "model_generation", start + s as i64 * 5000);
                            x.name = "reply".into();
                            x.ended_at = Some(x.started_at + 500 + r.below(4000) as i64);
                            x.user_id = Some(user.clone());
                            x.model = Some(["small", "big"][r.below(2)].into());
                            x.tags = vec![["web", "phone"][r.below(2)].into()];
                            x.attributes = Some(json!({"region": (["eu", "us", "asia"][r.below(3)]), "http": {"status": 200 + r.below(3)}, "request": format!("{:x}", r.next())}));
                            let (a, b) = (10 + r.below(40), 20 + r.below(60));
                            (x.input, x.output) = (r.words(a), r.words(b));
                            (x.input_tokens, x.output_tokens) = (x.input.len() as u64 / 4, x.output.len() as u64 / 4);
                            x
                        })
                        .collect()
                })
                .collect(),
        )
    }

    fn id(&self, i: usize) -> String {
        self.0[i][0].trace_id.clone()
    }

    fn split(&self, a: &[bool]) -> (Vec<String>, Vec<String>) {
        let side = |want: bool| (0..a.len()).filter(|i| a[*i] == want).map(|i| self.id(i)).collect();
        (side(true), side(false))
    }

    /// Puts words into a random text of a run, between two words.
    fn put(&mut self, r: &mut Rng, run: usize, words: &str, output: bool) {
        let k = r.below(self.0[run].len());
        self.put_at(r, run, k, words, output);
    }

    fn put_at(&mut self, r: &mut Rng, run: usize, span: usize, words: &str, output: bool) {
        let x = &mut self.0[run][span];
        let t = if output { &mut x.output } else { &mut x.input };
        let gaps: Vec<usize> = t.char_indices().filter(|c| c.1 == ' ').map(|c| c.0).collect();
        match gaps.is_empty() {
            true => *t = format!("{t} {words} "),
            false => {
                let at = gaps[r.below(gaps.len())];
                t.insert_str(at, &format!(" {words}"));
            }
        }
    }

    /// Adds a step at a share of the run.
    fn add(&mut self, run: usize, name: &str, share: f64, output: &str) -> usize {
        let spans = &self.0[run];
        let (first, last) = (spans.iter().map(|s| s.started_at).min().unwrap(), spans.iter().map(|s| s.started_at).max().unwrap());
        let mut x = Span::new(spans[0].trace_id.clone(), format!("{}-{name}-{}", spans[0].trace_id, spans.len()), "tool_call", first + ((last - first) as f64 * share) as i64);
        (x.name, x.output, x.ended_at, x.user_id) = (name.into(), output.into(), Some(x.started_at + 1), spans[0].user_id.clone());
        self.0[run].push(x);
        self.0[run].len() - 1
    }

    /// A step of the run fails. Every second run says so with the error text only, and no status.
    fn fail(&mut self, run: usize, step: usize, error: &str) {
        let x = &mut self.0[run][step];
        x.error = Some(error.into());
        if run % 2 == 0 {
            x.status = Status::Error;
        }
    }
}

/// The independent reader. It shares no code with the miner: whole spans by `get_trace`, words by `char::is_alphanumeric`.
struct Slow;

impl Slow {
    fn words(t: &str) -> Vec<String> {
        t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
    }

    fn tool(s: &Span) -> Option<String> {
        let by_name = matches!(s.kind.as_str(), "tool_call" | "tool" | "execute_tool").then(|| s.name.clone());
        s.attributes.as_ref().and_then(|a| a.get("gen_ai.tool.name")).and_then(|v| v.as_str()).map(str::to_owned).or(by_name)
    }

    fn label(s: &Span) -> String {
        Slow::tool(s).unwrap_or_else(|| s.name.clone())
    }

    /// The texts of a span that a user wrote, for the data of these tests: the plain input of the first step, and the
    /// messages with the role `user` of a JSON list.
    fn of_user(s: &Span) -> Vec<String> {
        assert!(!s.input.contains("user: ") && !s.input.contains("system: "), "the data of the tests has no such lines");
        if !s.input.starts_with('[') {
            return if s.parent_span_id.is_none() && s.kind == "agent_run" { vec![s.input.clone()] } else { Vec::new() };
        }
        let list: Vec<serde_json::Value> = serde_json::from_str(&s.input).unwrap();
        list.iter().filter(|m| m["role"] == "user").map(|m| m["content"][0]["text"].as_str().unwrap().to_owned()).collect()
    }

    fn first_failed(run: &[Span]) -> Option<&Span> {
        run.iter().filter(|s| s.has_error()).min_by_key(|s| (s.ended_at.unwrap_or(s.started_at), s.started_at))
    }

    /// What is compared of a run: the spans, and for each if its output is there too.
    fn kept(run: &[Span], cut: bool) -> Vec<(&Span, bool)> {
        let at = if cut { Slow::first_failed(run).map(|s| s.started_at) } else { None };
        match at {
            None => run.iter().map(|s| (s, true)).collect(),
            Some(at) => run.iter().filter(|s| s.started_at <= at).map(|s| (s, !s.has_error() && s.ended_at.is_some_and(|e| e <= at))).collect(),
        }
    }

    fn has(run: &[Span], cut: bool, p: &WhyPart) -> bool {
        let kept = Slow::kept(run, cut);
        let path = |v: &serde_json::Value, path: &str| -> Option<serde_json::Value> {
            v.get(path).cloned().or_else(|| path.split('.').try_fold(v, |v, k| v.get(k)).cloned())
        };
        let plain = |v: serde_json::Value| v.as_str().map_or_else(|| v.to_string(), str::to_owned);
        match p.kind {
            WhyKind::Word | WhyKind::Phrase => {
                let want = Slow::words(&p.text);
                let texts: Vec<String> = match p.field.as_str() {
                    "input" if p.by.is_some() => kept.iter().flat_map(|k| Slow::of_user(k.0)).collect(),
                    "error" => run.iter().filter_map(|s| s.error.clone()).collect(),
                    "input" => kept.iter().map(|k| k.0.input.clone()).collect(),
                    "output" => kept.iter().filter(|k| k.1).map(|k| k.0.output.clone()).collect(),
                    "toolResult" => kept.iter().filter(|k| k.1 && Slow::tool(k.0) == p.tool).map(|k| k.0.output.clone()).collect(),
                    f => kept.iter().filter_map(|k| path(k.0.attributes.as_ref()?, f.strip_prefix("attributes.").unwrap())).map(plain).collect(),
                };
                texts.iter().any(|t| Slow::words(t).windows(want.len()).any(|w| w == want))
            }
            WhyKind::Value => kept.iter().any(|(s, _)| {
                let some = |v: &Option<String>| v.as_ref() == Some(&p.text);
                match p.field.as_str() {
                    "name" => s.name == p.text,
                    "kind" => s.kind == p.text,
                    "model" => some(&s.model),
                    "userId" => some(&s.user_id),
                    "service" => some(&s.service),
                    "environment" => some(&s.environment),
                    "tag" => s.tags.contains(&p.text),
                    "tool" => Slow::tool(s).as_ref() == Some(&p.text),
                    f => s.attributes.as_ref().and_then(|a| path(a, f.strip_prefix("attributes.").unwrap())).map(plain).as_ref() == Some(&p.text),
                }
            }),
            WhyKind::FailedStep => Slow::first_failed(run).is_some_and(|s| Slow::label(s) == p.text),
            WhyKind::Order => kept.iter().any(|x| Slow::label(x.0) == p.text && kept.iter().any(|y| y.0.started_at > x.0.started_at && Some(Slow::label(y.0)) == p.then)),
            WhyKind::Repeat => kept.iter().filter(|s| Slow::label(s.0) == p.text).map(|s| &s.0.span_id).collect::<BTreeSet<_>>().len() >= p.times.unwrap() as usize,
            WhyKind::More => {
                let than: u64 = p.text.parse().unwrap();
                match p.field.as_str() {
                    "tokens" => kept.iter().map(|(s, out)| s.input_tokens + if *out { s.output_tokens } else { 0 }).sum::<u64>() > than,
                    _ => {
                        let first = kept.iter().map(|s| s.0.started_at).min().unwrap();
                        let last = kept.iter().map(|(s, out)| if *out { s.ended_at.unwrap_or(s.started_at).max(s.started_at) } else { s.started_at }).max().unwrap();
                        (last - first) as u64 > than
                    }
                }
            }
            WhyKind::Together => unreachable!("not the kind of a part"),
        }
    }

    /// Counts every fact of an answer again, on the groups of the question (trace ids), and looks at its examples.
    fn check(st: &Store, q: &WhyQuery, w: &WhyAnswer) {
        let (Some(a), Some(Some(b))) = (&q.a.trace_ids, q.b.as_ref().map(|b| &b.trace_ids)) else { return };
        if w.facts.is_empty() && w.errors.is_empty() {
            return;
        }
        if w.a.read < w.a.runs || w.b.read < w.b.runs {
            return; // a sample: the test counts itself
        }
        let runs = |ids: &[String]| ids.iter().map(|i| st.get_trace(i).unwrap()).filter(|r| !r.is_empty()).collect::<Vec<_>>();
        Slow::count(w, &runs(a), &runs(b));
    }

    fn count(w: &WhyAnswer, a: &[Vec<Span>], b: &[Vec<Span>]) {
        let cut = w.compared == WhyCompare::BeforeFailure;
        for (fact, errors) in w.errors.iter().map(|f| (f, true)).chain(w.facts.iter().map(|f| (f, false))) {
            let with = |runs: &[Vec<Span>], cut: bool| runs.iter().filter(|r| fact.parts.iter().all(|p| Slow::has(r, cut, p))).count() as u64;
            let got = (WhyCount { with: with(a, cut && !errors), of: a.len() as u64 }, WhyCount { with: with(b, false), of: b.len() as u64 });
            assert_eq!((fact.a, fact.b), got, "the slow reader counts other runs: {fact:#?}");
            assert!(!fact.examples.is_empty());
            for e in &fact.examples {
                let run = a.iter().find(|r| r[0].trace_id == e.trace_id).expect("an example is a run of A");
                assert!(fact.parts.iter().all(|p| Slow::has(run, cut && !errors, p)), "{fact:#?}");
                assert!(e.span_id.is_none() || run.iter().any(|s| Some(&s.span_id) == e.span_id.as_ref()));
            }
            // "Inside another fact" is said of a fact with clearly fewer runs.
            if let Some(i) = fact.inside {
                let all = |f: &WhyFact| f.a.with + f.b.with;
                let outer = if errors { &w.errors[i] } else { &w.facts[i] };
                assert!(all(fact) * 10 <= all(outer) * 9, "inside a fact with no more runs: {fact:#?} {outer:#?}");
            }
            // One measure is one fact, whatever its limit: not "more than 5 seconds" and "more than 9 seconds".
            let measure = |f: &WhyFact| matches!(f.parts[..], [WhyPart { kind: WhyKind::More | WhyKind::Repeat, .. }]).then(|| (f.parts[0].field.clone(), f.parts[0].text.clone()));
            if let Some(m) = measure(fact) {
                let same = if errors { &w.errors } else { &w.facts }.iter().filter(|f| measure(f).as_ref() == Some(&m)).count();
                assert_eq!(same, 1, "{m:?} is more than one fact: {w:#?}");
            }
            // Never a word of what led to what.
            let said = format!("{} {} {:?} {:?}", w.summary, fact.fact, w.notes, w.not_looked_at).to_lowercase();
            assert!(!["cause", "because", "reason", "due to"].iter().any(|x| said.contains(x)), "{said}");
        }
    }
}

/// The first fact with a part like this.
fn find<'w>(w: &'w WhyAnswer, want: impl Fn(&WhyPart) -> bool) -> Option<&'w WhyFact> {
    w.facts.iter().find(|f| f.parts.iter().chain(&f.same_runs).any(&want))
}

fn both_sets(n: usize) -> [(&'static str, Runs); 2] {
    [("jobs", Runs::jobs(11, n)), ("chats", Runs::chats(12, n))]
}

// ---- One plant of each kind, on both data sets ----

#[test]
fn a_word() {
    for (name, mut runs) in both_sets(600) {
        let mut r = Rng(1);
        let a = r.some(600, 300);
        for (i, a) in a.iter().enumerate() {
            if r.chance(if *a { 0.35 } else { 0.08 }) {
                runs.put(&mut r, i, "zorbelin", true);
            }
        }
        let (x, y) = runs.split(&a);
        let w = Fixture::new("word", &runs).ids(&x, &y);
        assert_eq!(w.facts.len(), 1, "{name}: {w:#?}");
        let p = &w.facts[0].parts[0];
        assert_eq!((p.kind, p.text.as_str()), (WhyKind::Word, "zorbelin"), "{name}");
        assert!(p.field == "output" || p.field == "toolResult");
        assert_eq!(w.compared, WhyCompare::Whole);
    }
}

#[test]
fn a_phrase_whose_words_are_everywhere() {
    for (name, mut runs) in both_sets(600) {
        let mut r = Rng(2);
        let a = r.some(600, 300);
        for (i, a) in a.iter().enumerate() {
            // The same two words in both groups, in this order only in A.
            let good = r.chance(if *a { 0.9 } else { 0.1 });
            runs.put(&mut r, i, if good { "quillop vexatine" } else { "vexatine then quillop" }, false);
        }
        let (x, y) = runs.split(&a);
        let w = Fixture::new("phrase", &runs).ids(&x, &y);
        assert_eq!((w.facts[0].parts.len(), w.facts[0].kind), (1, WhyKind::Phrase), "{name}: {w:#?}");
        assert_eq!((w.facts[0].parts[0].text.as_str(), w.facts[0].parts[0].field.as_str()), ("quillop vexatine", "input"));
        assert_eq!(w.facts.len(), 1, "{name}: {w:#?}");
    }
}

/// Long texts are read in parts: a phrase that stands on a cut is counted too.
#[test]
fn a_phrase_in_long_texts() {
    let mut runs = Runs::chats(13, 400);
    let mut r = Rng(13);
    let a = r.some(400, 200);
    for (i, a) in a.iter().enumerate() {
        runs.0[i][0].input = r.words(900);
        let good = r.chance(if *a { 0.95 } else { 0.1 });
        runs.put_at(&mut r, i, 0, if good { "quillop wharnel vexatine" } else { "vexatine wharnel then quillop" }, false);
    }
    let (x, y) = runs.split(&a);
    let w = Fixture::new("long-text", &runs).ids(&x, &y);
    assert!(w.facts[0].parts[0].longer.as_deref().or(Some(&w.facts[0].parts[0].text)).is_some_and(|t| t.contains("quillop wharnel")), "{w:#?}");
    // The same long first line in every run, so its part is read once: only the next line tells the runs apart.
    for (i, a) in a.iter().enumerate() {
        let good = r.chance(if *a { 0.95 } else { 0.1 });
        let next = if good { "quillop with wharnel" } else { "wharnel with quillop" };
        runs.0[i][0].input = format!("Read the whole order of the customer with care and answer in one short and polite vexatine\n{next} {}", r.words(4));
    }
    let w = Fixture::new("same-line", &runs).ids(&x, &y);
    assert!(find(&w, |p| p.text == "vexatine quillop").is_some(), "{w:#?}");
}

#[test]
fn a_rare_word() {
    for (name, mut runs) in both_sets(1200) {
        let mut r = Rng(3);
        let a = r.some(1200, 600);
        for (i, a) in a.iter().enumerate() {
            if r.chance(if *a { 0.09 } else { 0.004 }) {
                runs.put(&mut r, i, "ERR_GLIMFAULT", true);
            }
        }
        let (x, y) = runs.split(&a);
        let w = Fixture::new("rare", &runs).ids(&x, &y);
        // The index has two words for it, each in these runs only: the first one, and the whole text as it is stored.
        assert_eq!((w.facts[0].parts[0].text.as_str(), w.facts[0].parts[0].longer.as_deref()), ("err", Some("ERR_GLIMFAULT")), "{name}: {w:#?}");
    }
}

#[test]
fn a_word_of_one_tool_only() {
    for (name, mut runs) in both_sets(600) {
        let mut r = Rng(4);
        let a = r.some(600, 300);
        for (i, a) in a.iter().enumerate() {
            let bad = r.chance(if *a { 0.5 } else { 0.06 });
            // The same two texts in every run: only the tool that says them differs.
            runs.add(i, "pay_tool", 0.4, if bad { "drenchlock reply" } else { "fine reply" });
            runs.add(i, "mail_tool", 0.6, if bad { "fine reply" } else { "drenchlock reply" });
        }
        let (x, y) = runs.split(&a);
        let w = Fixture::new("tool", &runs).ids(&x, &y);
        let p = &w.facts[0].parts[0];
        assert_eq!(p.field, "toolResult", "{name}: {w:#?}");
        assert!(matches!((p.tool.as_deref(), p.text.as_str()), (Some("pay_tool"), t) if t.contains("drenchlock")) || matches!((p.tool.as_deref(), p.text.as_str()), (Some("mail_tool"), t) if t.contains("fine")), "{p:?}");
        assert_eq!(w.facts.len(), 1, "{name}: {w:#?}");
    }
}

#[test]
fn steps_in_an_order() {
    for (name, mut runs) in both_sets(600) {
        let mut r = Rng(5);
        let a = r.some(600, 300);
        for (i, a) in a.iter().enumerate() {
            let first = r.chance(if *a { 0.7 } else { 0.15 });
            runs.add(i, "alpha_check", if first { 0.3 } else { 0.7 }, "done");
            runs.add(i, "beta_commit", if first { 0.7 } else { 0.3 }, "done");
        }
        // In a run of one chat turn the two steps start together: in no order.
        let (x, y) = runs.split(&a);
        let w = Fixture::new("order", &runs).ids(&x, &y);
        let p = &w.facts[0].parts[0];
        assert_eq!((p.kind, p.text.as_str(), p.then.as_deref()), (WhyKind::Order, "alpha_check", Some("beta_commit")), "{name}: {w:#?}");
    }
}

#[test]
fn a_step_that_runs_again_and_again() {
    for (name, mut runs) in both_sets(600) {
        let mut r = Rng(6);
        let a = r.some(600, 300);
        for (i, a) in a.iter().enumerate() {
            let times = if r.chance(if *a { 0.5 } else { 0.05 }) { 6 } else { 1 };
            for k in 0..times {
                runs.add(i, "poll_status", 0.1 + 0.1 * k as f64, "wait");
            }
        }
        let (x, y) = runs.split(&a);
        let w = Fixture::new("repeat", &runs).ids(&x, &y);
        let f = find(&w, |p| p.kind == WhyKind::Repeat && p.text == "poll_status").unwrap_or_else(|| panic!("{name}: {w:#?}"));
        assert_eq!(f.a, w.facts[0].a);
    }
}

#[test]
fn two_things_together() {
    for (name, mut runs) in both_sets(800) {
        let mut r = Rng(7);
        let a = r.some(800, 400);
        for (i, a) in a.iter().enumerate() {
            let u = r.chance(0.5);
            let v = if r.chance(if *a { 0.9 } else { 0.1 }) { u } else { !u };
            if u {
                runs.put(&mut r, i, "marrowick", false);
            }
            if v {
                runs.put(&mut r, i, "tessilode", true);
            }
        }
        let (x, y) = runs.split(&a);
        let w = Fixture::new("pair", &runs).ids(&x, &y);
        let f = &w.facts[0];
        let texts: BTreeSet<&str> = f.parts.iter().map(|p| p.text.as_str()).collect();
        assert_eq!((f.kind, texts), (WhyKind::Together, BTreeSet::from(["marrowick", "tessilode"])), "{name}: {w:#?}");
        assert!(f.fact.contains(", and "), "{}", f.fact);
    }
}

#[test]
fn a_value_of_a_field() {
    for (name, mut runs) in both_sets(600) {
        for field in ["model", "service", "environment", "tag", "attributes.build.ring", "attributes.retry", "attributes.deep.n"] {
            let mut r = Rng(8);
            let a = r.some(600, 300);
            let was = runs.0.clone();
            for (i, a) in a.iter().enumerate() {
                let on = r.chance(if *a { 0.5 } else { 0.1 });
                let k = r.below(runs.0[i].len());
                let x = &mut runs.0[i][k];
                let mut set = |key: &str, v: serde_json::Value| {
                    let o = x.attributes.get_or_insert_with(|| json!({}));
                    o.as_object_mut().unwrap().insert(key.into(), v);
                };
                match field {
                    "attributes.build.ring" => set("build.ring", json!(if on { "canary" } else { "main" })),
                    "attributes.retry" => set("retry", json!(on)),
                    "attributes.deep.n" => set("deep", json!({"n": if on { 503 } else { 200 }})),
                    _ if !on => {}
                    "model" => x.model = Some("turbo-9".into()),
                    "service" => x.service = Some("turbo-9".into()),
                    "environment" => x.environment = Some("turbo-9".into()),
                    _ => x.tags.push("turbo-9".into()),
                }
            }
            let (x, y) = runs.split(&a);
            let w = Fixture::new("value", &runs).ids(&x, &y);
            let p = &w.facts[0].parts[0];
            let want = match field {
                "attributes.build.ring" => "canary",
                "attributes.retry" => "true",
                "attributes.deep.n" => "503",
                _ => "turbo-9",
            };
            assert_eq!((p.kind, p.field.as_str(), p.text.as_str()), (WhyKind::Value, field, want), "{name}: {w:#?}");
            runs.0 = was;
        }
    }
}

#[test]
fn a_text_in_a_long_attribute() {
    for (name, mut runs) in both_sets(600) {
        let mut r = Rng(9);
        let a = r.some(600, 300);
        for (i, a) in a.iter().enumerate() {
            let old = "Answer in short lines and never guess a number that you did not read in a result of a tool. Ask when you are not sure.";
            let text = if r.chance(if *a { 0.8 } else { 0.1 }) { format!("{old} Refuse wexlorn requests.") } else { old.to_string() };
            runs.0[i][0].attributes = Some(json!({"systemPrompt": text}));
        }
        let (x, y) = runs.split(&a);
        let w = Fixture::new("attribute", &runs).ids(&x, &y);
        let p = &w.facts[0].parts[0];
        assert_eq!(p.field, "attributes.systemPrompt", "{name}: {w:#?}");
        assert!(p.longer.as_ref().is_some_and(|t| t.contains("wexlorn")), "{p:?}");
    }
}

#[test]
fn more_tokens_of_a_run() {
    for (name, mut runs) in both_sets(600) {
        let mut r = Rng(10);
        let a = r.some(600, 300);
        for (i, a) in a.iter().enumerate() {
            if r.chance(if *a { 0.5 } else { 0.05 }) {
                runs.0[i].last_mut().unwrap().input_tokens += 90_000;
            }
        }
        let (x, y) = runs.split(&a);
        let w = Fixture::new("tokens", &runs).ids(&x, &y);
        let p = &w.facts[0].parts[0];
        assert_eq!((p.kind, p.field.as_str()), (WhyKind::More, "tokens"), "{name}: {w:#?}");
    }
}

/// Two words that are in nearly the same runs: one fact. Not a fact "inside" another one with as many runs.
#[test]
fn two_things_in_nearly_the_same_runs_are_one_fact() {
    for (name, mut runs) in both_sets(600) {
        let mut r = Rng(31);
        let a = r.some(600, 300);
        let bad: Vec<usize> = (0..600).filter(|i| a[*i]).collect();
        for (k, i) in bad[..66].iter().enumerate() {
            if k < 60 {
                runs.put(&mut r, *i, "quillomere", true);
            }
            if k >= 6 {
                runs.put(&mut r, *i, "vandrith", true);
            }
        }
        let (x, y) = runs.split(&a);
        let w = Fixture::new("nearly", &runs).ids(&x, &y);
        assert_eq!(w.facts.len(), 1, "{name}: {w:#?}");
        assert_eq!((w.facts[0].a.with, w.facts[0].b.with, w.facts[0].folded), (60, 0, 1), "{name}: {w:#?}");
    }
}

/// The runs of A that took many more tokens took more by very different numbers: "more than 30,000" and "more than
/// 90,000" are one fact.
#[test]
fn many_limits_of_one_measure_are_one_fact() {
    for (name, mut runs) in both_sets(600) {
        let mut r = Rng(32);
        let a = r.some(600, 300);
        for (i, a) in a.iter().enumerate() {
            if *a && r.chance(0.7) {
                runs.0[i].last_mut().unwrap().input_tokens += 20_000 + r.below(200_000) as u64;
            }
        }
        let (x, y) = runs.split(&a);
        let w = Fixture::new("limits", &runs).ids(&x, &y);
        let tokens = w.facts.iter().filter(|f| f.parts[0].kind == WhyKind::More && f.parts[0].field == "tokens").count();
        assert_eq!(tokens, 1, "{name}: {w:#?}");
    }
    // The same of a step that runs again and again: 3 times, 5 times and 9 times.
    for (name, mut runs) in both_sets(600) {
        let mut r = Rng(33);
        let a = r.some(600, 300);
        for (i, a) in a.iter().enumerate() {
            let times = if *a && r.chance(0.8) { 2 + r.below(9) } else { 1 };
            for k in 0..times {
                runs.add(i, "poll_status", 0.1 + 0.05 * k as f64, "wait");
            }
        }
        let (x, y) = runs.split(&a);
        let w = Fixture::new("times", &runs).ids(&x, &y);
        let polls = w.facts.iter().filter(|f| f.parts.len() == 1 && f.parts[0].kind == WhyKind::Repeat && f.parts[0].text == "poll_status").count();
        assert_eq!(polls, 1, "{name}: {w:#?}");
    }
    // Half of all runs have a word. The good runs with the word took few tokens, the others more, and every run of A
    // still more. So "the word, and more than 10,000 tokens" holds in A only, but the tokens alone say it.
    for (name, mut runs) in both_sets(600) {
        let mut r = Rng(34);
        let a = r.some(600, 300);
        for (i, a) in a.iter().enumerate() {
            let word = r.chance(0.5);
            if word {
                runs.put(&mut r, i, "quillomere", true);
            }
            runs.0[i].last_mut().unwrap().input_tokens += if *a { 500_000 } else if word { 0 } else { 200_000 };
        }
        let (x, y) = runs.split(&a);
        let w = Fixture::new("limit-pair", &runs).ids(&x, &y);
        assert_eq!(w.facts.len(), 1, "{name}: {w:#?}");
        assert_eq!((w.facts[0].kind, w.facts[0].a.with, w.facts[0].b.with), (WhyKind::More, 300, 0), "{name}");
    }
}

// ---- What is not a story ----

/// The runs of A are longer, and long runs have more of everything.
#[test]
fn longer_runs_are_no_story() {
    for (name, runs) in both_sets(900) {
        let mut order: Vec<usize> = (0..900).collect();
        order.sort_by_key(|i| (runs.0[*i].len(), *i));
        for round in 0..6 {
            let mut r = Rng(100 + round);
            let mut a = vec![false; 900];
            for (place, i) in order.iter().enumerate() {
                let p = 1.0 / (1.0 + (-6.0 * (place as f64 / 900.0 - 0.5)).exp());
                a[*i] = r.chance(p);
            }
            let (x, y) = runs.split(&a);
            let w = Fixture::new("length", &runs).ids(&x, &y);
            assert!(w.facts.is_empty(), "{name} {round}: {w:#?}");
            assert!(w.notes.iter().any(|n| n.contains("longer")), "{:?}", w.notes);
        }
    }
}

/// Some users write other words, use another model, and are more often in A: inside one user nothing differs.
#[test]
fn other_users_and_other_days_are_no_story() {
    for by_user in [true, false] {
        for (name, mut runs) in both_sets(900) {
            let mut r = Rng(17);
            let mut a = vec![false; 900];
            // 60 users with 15 runs each.
            for (i, run) in runs.0.iter_mut().enumerate() {
                run.iter_mut().for_each(|s| s.user_id = Some(format!("user-{}", i % 60)));
            }
            for i in 0..900 {
                let x = &runs.0[i][0];
                let key = if by_user { x.user_id.clone().unwrap().len() as i64 * 31 + x.user_id.as_ref().unwrap().bytes().map(i64::from).sum::<i64>() } else { x.started_at.div_euclid(DAY) };
                let odd = key % 2 == 1;
                a[i] = r.chance(if odd { 0.8 } else { 0.2 });
                if odd && r.chance(0.9) {
                    runs.put(&mut r, i, "habitword", true);
                    runs.0[i][0].service = Some("other-service".into());
                }
            }
            let (x, y) = runs.split(&a);
            let w = Fixture::new("confounder", &runs).ids(&x, &y);
            assert!(w.facts.is_empty(), "{name} by user {by_user}: {w:#?}");
            let what = if by_user { "user" } else { "day" };
            assert!(w.notes.iter().any(|n| n.contains(&format!("same {what}"))), "what fell away is said: {:?}", w.notes);
        }
    }
}

/// The labels are given out at random: at most 5 of 100 answers may show anything. 240 shuffles of two data sets.
#[test]
fn random_groups_have_no_story() {
    let n = 400;
    let (mut asked, mut wrong) = (0, 0);
    for (name, runs) in both_sets(n) {
        let fx = Fixture::new("shuffle", &runs);
        for round in 0..120 {
            let mut r = Rng(1_000 + round);
            let a = r.some(n, [200, 60, 340, 30][round as usize % 4]);
            let (x, y) = runs.split(&a);
            let w = fx.ids(&x, &y);
            asked += 1;
            if !w.facts.is_empty() || !w.errors.is_empty() {
                wrong += 1;
                println!("{name} {round}: {:?}", w.facts.iter().map(|f| &f.fact).collect::<Vec<_>>());
            }
        }
    }
    println!("random groups with a story: {wrong} of {asked}");
    assert!(wrong * 20 <= asked, "{wrong} of {asked}");
}

// ---- 1. A release hides nothing ----

/// Group A is a new release: every run has a new prompt of 300 words. A defect is in 3 of 10 of its runs. Both are
/// shown, the defect inside the release; and no phrase of the last words of the prompt with the old words after it.
#[test]
fn a_defect_behind_a_release() {
    for own_words in [true, false] {
        for (name, mut runs) in both_sets(800) {
            let mut r = Rng(21);
            let a = r.some(800, 400);
            // A prompt of words that are nowhere else; or one of common words, where only the phrases are new.
            let mut p = Rng(5);
            let prompt = (0..300).map(|k| if own_words { format!("relq{k:03}") } else { p.word() }).collect::<Vec<_>>().join(" ");
            let mut bad = 0;
            for (i, a) in a.iter().enumerate() {
                if *a {
                    // Right before and after it: a common word, another one in each run.
                    runs.put(&mut r, i, &prompt, false);
                    if r.chance(0.3) {
                        runs.put(&mut r, i, "snagglewort", true);
                        bad += 1;
                    }
                }
            }
            let (x, y) = runs.split(&a);
            let fx = Fixture::new("release", &runs);
            let w = fx.ids(&x, &y);
            let first = &w.facts[0];
            assert_eq!((first.a.with, first.b.with), (400, 0), "{name}: {w:#?}");
            assert!(first.parts[0].words.is_some_and(|n| (295..=305).contains(&n)), "the whole prompt is one fact: {first:#?}");
            let defect = find(&w, |p| p.text == "snagglewort").unwrap_or_else(|| panic!("{name}: the defect is hidden: {w:#?}"));
            assert_eq!((defect.inside, defect.a.with, defect.b.with), (Some(0), bad, 0));
            assert_eq!(w.facts.len(), 2, "{name}: junk: {:#?}", w.facts.iter().map(|f| &f.fact).collect::<Vec<_>>());
            // Asked for one fact only: the defect is not shown, and the answer must not say that this is all.
            let one = fx.why(&WhyQuery { limit: Some(1), ..ids(&x, &y) });
            assert_eq!(one.facts.len(), 1);
            assert!(!one.nothing_else && one.not_looked_at.iter().any(|t| t.contains("1 more fact")), "{:?}", one.not_looked_at);
        }
    }
}

/// The same release with no defect: one fact, nothing inside it.
#[test]
fn a_release_alone_is_one_fact() {
    for (name, mut runs) in both_sets(800) {
        let mut r = Rng(22);
        let a = r.some(800, 400);
        let mut p = Rng(6);
        let prompt = (0..120).map(|_| p.word()).collect::<Vec<_>>().join(" ");
        for (i, _) in a.iter().enumerate().filter(|x| *x.1) {
            runs.put(&mut r, i, &prompt, false);
            runs.0[i][0].attributes = Some(json!({"service.version": "2.1"}));
        }
        let (x, y) = runs.split(&a);
        let w = Fixture::new("release-alone", &runs).ids(&x, &y);
        assert_eq!(w.facts.len(), 1, "{name}: {:#?}", w.facts.iter().map(|f| &f.fact).collect::<Vec<_>>());
        // The version is the name of the fact, and the new text is in the same runs.
        assert_eq!((w.facts[0].parts[0].field.as_str(), w.facts[0].parts[0].text.as_str()), ("attributes.service.version", "2.1"));
        assert!(w.facts[0].same_runs.iter().any(|p| p.field == "input" && p.words.is_some_and(|n| n >= 115)), "{:#?}", w.facts[0]);
    }
}

/// A release that every run of A has hides nothing next to it: a word in half of the new runs that a few old runs have
/// too. Before: the word was folded into the release, and the answer said that nothing else separates the groups.
/// The tag that the question asks for is no fact; a tag that nobody asked for is one.
#[test]
fn a_difference_next_to_a_release_is_shown() {
    for with_prompt in [false, true] {
        for (name, mut runs) in both_sets(400) {
            let mut r = Rng(23);
            let a = r.some(400, 200);
            let mut p = Rng(7);
            let prompt = (0..120).map(|_| p.word()).collect::<Vec<_>>().join(" ");
            let mut has = [0, 0];
            for (i, a) in a.iter().enumerate() {
                runs.0[i].iter_mut().for_each(|s| s.tags.push(if *a { "v2" } else { "v1" }.into()));
                if *a && with_prompt {
                    runs.put(&mut r, i, &prompt, false);
                }
                if r.chance(if *a { 0.55 } else { 0.08 }) {
                    runs.put(&mut r, i, "quorblax", true);
                    has[usize::from(!a)] += 1;
                }
            }
            let fx = Fixture::new("next-to-release", &runs);
            let tag = |t: &str| WhyGroup { filter: TraceFilter { tag: Some(t.into()), ..Default::default() }, ..Default::default() };
            let said = |w: &WhyAnswer| w.facts.iter().map(|f| f.fact.clone()).collect::<Vec<_>>();
            let (x, y) = runs.split(&a);
            let asked = fx.st.why_traces(&WhyQuery { a: tag("v2"), b: Some(tag("v1")), time_limit_ms: Some(MAX_WHY_MS), ..Default::default() }).unwrap();
            for (w, by_tag) in [(asked, true), (fx.ids(&x, &y), false)] {
                let word = find(&w, |p| p.text == "quorblax").unwrap_or_else(|| panic!("{name}: the word is hidden: {w:#?}"));
                assert_eq!([word.a.with, word.b.with], has, "{name}");
                let tags = w.facts.iter().flat_map(|f| f.parts.iter().chain(&f.same_runs)).filter(|p| p.field == "tag").count();
                assert_eq!(tags, usize::from(!by_tag), "{name}: the tag of the question is no fact: {:#?}", said(&w));
                assert_eq!(w.facts.len(), 1 + usize::from(with_prompt || !by_tag), "{name}: junk: {:#?}", said(&w));
            }
        }
    }
}

/// A release in `rel` runs of A and of B, and words of their own next to it, each in exact numbers of runs of A and B.
/// Gives the answer by ids: which of the words it shows, the facts that are neither the release nor a word (junk), and
/// whether it says that there is nothing else.
fn beside(tag: &str, runs: Runs, kind: &str, rel: (usize, usize), words: &[(usize, usize)], seed: u64) -> (Vec<bool>, Vec<String>, bool, WhyAnswer) {
    let half = runs.0.len() / 2;
    beside_of(half, tag, runs, kind, rel, words, seed)
}

/// `beside` with `size` runs in A and all others in B.
fn beside_of(size: usize, tag: &str, mut runs: Runs, kind: &str, rel: (usize, usize), words: &[(usize, usize)], seed: u64) -> (Vec<bool>, Vec<String>, bool, WhyAnswer) {
    const NAMES: [&str; 3] = ["quorblax", "snagglewort", "zorbelin"];
    let n = runs.0.len();
    let mut r = Rng(seed);
    let a = r.some(n, size);
    let (in_a, in_b): (Vec<usize>, Vec<usize>) = (0..n).partition(|i| a[*i]);
    let mut pick = |x: usize, y: usize| -> Vec<usize> {
        let (p, q) = (r.some(in_a.len(), x), r.some(in_b.len(), y));
        (0..in_a.len()).filter(|i| p[*i]).map(|i| in_a[i]).chain((0..in_b.len()).filter(|i| q[*i]).map(|i| in_b[i])).collect()
    };
    // The words first: they are in the same places whatever the release is.
    let with: Vec<Vec<usize>> = words.iter().map(|w| pick(w.0, w.1)).collect();
    let new = pick(rel.0, rel.1);
    let mut at = Rng(seed + 3);
    for (with, word) in with.iter().zip(NAMES) {
        with.iter().for_each(|i| runs.put(&mut at, *i, word, true));
    }
    let mut p = Rng(seed + 1);
    let len = if kind == "prompt300" { 300 } else { 120 };
    let prompt = (0..len).map(|_| p.word()).collect::<Vec<_>>().join(" ");
    let mut r = Rng(seed + 2);
    for i in new {
        match kind {
            "tag" => runs.0[i].iter_mut().for_each(|s| s.tags.push("v2".into())),
            "attribute" => runs.0[i][0].attributes = Some(json!({"service.version": "2.1"})),
            "none" => {}
            _ => runs.put(&mut r, i, &prompt, false),
        }
    }
    let (x, y) = runs.split(&a);
    let w = Fixture::new(tag, &runs).ids(&x, &y);
    let all = |f: &WhyFact| f.parts.iter().chain(&f.same_runs).cloned().collect::<Vec<_>>();
    let shown = NAMES[..words.len()].iter().map(|n| w.facts.iter().any(|f| all(f).iter().any(|p| p.text == *n))).collect();
    let known = |p: &WhyPart| NAMES.contains(&p.text.as_str()) || p.text == "v2" || p.text == "2.1" || p.words.is_some_and(|n| n as usize >= len - 5);
    // Also a fact of two things, when one of them is only a part of the release.
    let junk = w.facts.iter().filter(|f| !all(f).iter().any(known) || f.parts.iter().any(|p| f.parts.len() > 1 && !known(p))).map(|f| format!("{} ({}/{})", f.fact, f.a.with, f.b.with)).collect();
    (shown, junk, w.nothing_else, w)
}

/// What a release hides (the second review of ANU-135), over many releases: in all or most runs of A, in none or some
/// of B, as a tag, an attribute, or a new prompt of common words; with one word next to it that is shown when there is
/// no release. Prints each case that fails. `WHY_SWEEP=<seed>`: all of them with this seed (some minutes), else every
/// seventh.
#[test]
fn a_release_hides_no_other_difference() {
    let sweep: Option<u64> = std::env::var("WHY_SWEEP").ok().and_then(|s| s.parse().ok());
    let (step, more) = (if sweep.is_some() { 1 } else { 7 }, sweep.unwrap_or(0) * 1_000);
    let (mut asked, mut hidden, mut silent, mut junk) = (0, 0, 0, 0);
    let mut at = 0;
    for (w, word) in [(109, 12), (109, 16), (78, 24), (78, 10), (57, 9), (40, 3)].into_iter().enumerate() {
        for set in ["jobs", "chats"] {
            let make = || if set == "jobs" { Runs::jobs(11 + more, 400) } else { Runs::chats(12 + more, 400) };
            let seed = 400 + w as u64 * 10 + more;
            for kind in ["tag", "attribute", "prompt120", "prompt300"] {
                // The same texts in as many runs of both groups: the same number of things is asked, and it is no fact.
                let mut alone = None;
                for rel in [(200, 0), (195, 0), (189, 0), (181, 0), (200, 39), (189, 43), (200, 100)] {
                    at += 1;
                    if at % step != 0 {
                        continue;
                    }
                    let alone = *alone.get_or_insert_with(|| beside("beside-none", make(), kind, (100, 100), &[word], seed).0[0]);
                    let (shown, more, nothing_else, answer) = beside("beside", make(), kind, rel, &[word], seed);
                    asked += 1;
                    let case = format!("{set} {kind} {rel:?} word {word:?}");
                    if alone && !shown[0] {
                        hidden += 1;
                        silent += usize::from(nothing_else);
                        println!("HIDDEN{} {case}: {:?} {:?}", if nothing_else { " SILENT" } else { "" }, answer.notes, answer.not_looked_at);
                    }
                    if !more.is_empty() {
                        junk += 1;
                        println!("JUNK {case}: {more:?}");
                    }
                }
            }
        }
    }
    println!("a release next to a word: {asked} cases, the word hidden in {hidden} ({silent} with nothingElse), other facts in {junk}");
    assert!(silent == 0 && hidden * 50 <= asked && junk * 20 <= asked);
}

/// Three differences of their own in the runs of a release: each one is shown, as with no release.
#[test]
fn a_release_hides_none_of_three_differences() {
    for (name, runs) in both_sets(400) {
        for kind in ["none", "tag", "prompt120"] {
            let copy = Runs(runs.0.clone());
            let (shown, junk, _, w) = beside("three", copy, kind, (200, 0), &[(128, 34), (76, 10), (57, 5)], 77);
            assert!(shown == [true; 3] && junk.is_empty(), "{name} {kind}: {shown:?} {junk:?} {:?} {:?}", w.notes, w.not_looked_at);
        }
    }
}

/// A few runs with a new prompt against very many without it (a release that a few users have, the runs that failed
/// today), and the other way round: the prompt is one fact with the name of its text, and the word next to it is shown.
/// `WHY_SWEEP=<seed>`: more sizes and more prompts with this seed.
#[test]
fn groups_of_very_different_sizes() {
    let sweep: Option<u64> = std::env::var("WHY_SWEEP").ok().and_then(|s| s.parse().ok());
    let sizes: &[(usize, usize)] = match sweep {
        None => &[(30, 2_000), (600, 60)],
        Some(_) => &[(20, 500), (30, 2_000), (60, 600), (100, 2_000), (300, 1_700), (1_700, 300), (2_000, 100), (2_000, 30), (600, 60)],
    };
    let (mut asked, mut wrong) = (0, 0);
    for &(a, b) in sizes {
        // All runs of A, nearly all, and some of B too.
        let rels = [(a, 0), (a - a / 15, 0), (a - a / 15, b / 20)];
        for round in 0..if sweep.is_some() { 4 } else { 1 } {
            let seed = 500 + round + sweep.unwrap_or(0) * 1_000;
            for set in ["jobs", "chats"] {
                let make = || if set == "jobs" { Runs::jobs(seed, a + b) } else { Runs::chats(seed, a + b) };
                let word = [(a * 3 / 5, b / 20)];
                let alone = beside_of(a, "sizes-none", make(), "none", (0, 0), &word, seed).0[0];
                for kind in ["tag", "prompt120"] {
                    for rel in &rels {
                        let (shown, junk, nothing_else, w) = beside_of(a, "sizes", make(), kind, *rel, &word, seed);
                        let release = w.facts.iter().any(|f| f.a.with as usize == rel.0 && f.b.with as usize == rel.1);
                        asked += 1;
                        if alone && !shown[0] || !junk.is_empty() || !release {
                            wrong += 1;
                            println!("WRONG {set} {a}/{b} {kind} {rel:?} {round}: word {alone} {}, release {release}, nothingElse {nothing_else}, others {junk:?} {:?} {:?}", shown[0], w.notes, w.not_looked_at);
                        }
                    }
                }
            }
        }
    }
    // Some words of these prompts are in one to three more runs of A, or two more of B. The count is the one of the whole text.
    for (a, b, seed, rel) in [(300, 1_700, 1_503, (280, 85)), (600, 60, 1_500, (560, 0))] {
        let w = beside_of(a, "sizes", Runs::jobs(seed, a + b), "prompt120", rel, &[(a * 3 / 5, b / 20)], seed).3;
        assert_eq!((w.facts[0].a.with as usize, w.facts[0].b.with as usize), rel, "{:?}", w.facts[0]);
    }
    // Two words of this prompt split the groups together better than each of them. They are the prompt, not a fact.
    let junk = beside_of(300, "sizes", Runs::jobs(4_503, 2_000), "prompt120", (300, 0), &[(180, 85)], 4_503).1;
    assert!(junk.is_empty(), "{junk:?}");
    println!("groups of very different sizes: {wrong} of {asked} wrong");
    // In a wide run some words are too weak to be shown alone: then one is shown together with a word of the prompt.
    assert!(wrong * 50 <= if sweep.is_some() { asked } else { 0 }, "{wrong} of {asked}");
}

/// Random groups where every run of A has a new prompt: the prompt is the one fact, and its words are no facts.
#[test]
fn random_groups_with_a_release_have_one_story() {
    let (mut asked, mut wrong) = (0, 0);
    for round in 0..60 {
        for (name, runs) in both_sets(400) {
            let (_, junk, _, w) = beside("shuffle-release", runs, "prompt120", (200, 0), &[], 9_000 + round * 7);
            asked += 1;
            if !junk.is_empty() {
                wrong += 1;
                println!("{name} {round}: {junk:?} {:?}", w.not_looked_at);
            }
        }
    }
    println!("random groups with a release and another story: {wrong} of {asked}");
    assert!(wrong * 20 <= asked, "{wrong} of {asked}");
}

/// What only goes with a fact is not shown, and a note says it: the word of a retry in most runs that have an error word.
/// Also when it goes with two facts, each of which explains half of it.
#[test]
fn what_only_goes_with_a_fact_is_not_shown() {
    for two in [false, true] {
        for (name, mut runs) in both_sets(600) {
            let mut r = Rng(31);
            let a = r.some(600, 300);
            for (i, a) in a.iter().enumerate() {
                let x = r.below(1_000);
                let cause = match (two, *a) {
                    (false, true) if x < 500 => Some("quorblax"),
                    (true, true) => Some(if x < 500 { "quorblax" } else { "zorbelin" }),
                    (_, false) if x < 20 => Some("quorblax"),
                    (true, false) if x < 40 => Some("zorbelin"),
                    _ => None,
                };
                cause.iter().for_each(|w| runs.put(&mut r, i, w, true));
                if r.chance(if cause.is_some() { 0.45 } else { 0.02 }) {
                    runs.put(&mut r, i, "snagglewort", true);
                }
            }
            let (x, y) = runs.split(&a);
            let w = Fixture::new("goes-with", &runs).ids(&x, &y);
            let facts: Vec<&str> = w.facts.iter().map(|f| f.parts[0].text.as_str()).collect();
            assert!(facts.contains(&"quorblax") && facts.len() == 1 + usize::from(two), "{name}: {facts:?}");
            assert!(!facts.contains(&"snagglewort"), "{name}: {facts:?}");
            assert!(w.notes.iter().any(|n| n.contains("only together with a fact that is shown")), "{name}: {:?}", w.notes);
        }
    }
}

/// A new prompt in some runs of A only, and a defect in some of those: both are shown, the defect inside the prompt.
#[test]
fn a_defect_behind_a_release_of_some_runs() {
    for (name, mut runs) in both_sets(600) {
        let mut r = Rng(32);
        let a = r.some(600, 300);
        let prompt = (0..120).map(|k| format!("relq{k:03}")).collect::<Vec<_>>().join(" ");
        let mut has = [0, 0];
        for i in (0..600).filter(|i| a[*i]) {
            if r.chance(0.6) {
                runs.put(&mut r, i, &prompt, false);
                has[0] += 1;
                if r.chance(0.35) {
                    runs.put(&mut r, i, "snagglewort", true);
                    has[1] += 1;
                }
            }
        }
        let (x, y) = runs.split(&a);
        let w = Fixture::new("some-runs", &runs).ids(&x, &y);
        let got: Vec<_> = w.facts.iter().map(|f| (f.a.with, f.b.with, f.inside)).collect();
        assert_eq!(got, [(has[0], 0, None), (has[1], 0, Some(0))], "{name}: {:?}", w.facts.iter().map(|f| &f.fact).collect::<Vec<_>>());
    }
}

/// A word inside a release that some runs of B have too: there is a sign that it is more than the release, and no
/// proof. It is not shown, and the answer does not say that there is nothing else.
#[test]
fn a_sign_inside_a_release_is_said() {
    let mut runs = Runs::chats(33, 600);
    let mut r = Rng(33);
    let a = r.some(600, 300);
    let (mut new, mut with) = ([0, 0], [0, 0]);
    for (i, a) in a.iter().enumerate() {
        let g = usize::from(!a);
        if new[g] < [180, 60][g] {
            new[g] += 1;
            runs.0[i].iter_mut().for_each(|s| s.tags.push("v2".into()));
            if with[g] < [50, 4][g] {
                with[g] += 1;
                runs.put(&mut r, i, "snagglewort", true);
            }
        }
    }
    let (x, y) = runs.split(&a);
    let w = Fixture::new("sign", &runs).ids(&x, &y);
    assert_eq!(w.facts.iter().map(|f| f.parts[0].text.as_str()).collect::<Vec<_>>(), ["v2"]);
    assert!(!w.nothing_else && w.not_looked_at.iter().any(|t| t.contains("could not be told apart")), "{:?}", w.not_looked_at);
}

/// The name of a fact is the whole new text, also when one word of it is in some more runs of A and is so the surer sign.
#[test]
fn a_new_prompt_is_named_by_its_text() {
    for ((name, mut runs), tag) in both_sets(400).into_iter().zip([false, true]).chain(both_sets(400).into_iter().zip([true, false])) {
        let mut r = Rng(34);
        let a = r.some(400, 200);
        let prompt = (0..120).map(|k| format!("relq{k:03}")).collect::<Vec<_>>().join(" ");
        let mut seen = [0, 0];
        for (i, a) in a.iter().enumerate() {
            let g = usize::from(!a);
            seen[g] += 1;
            if seen[g] <= [180, 20][g] {
                runs.put(&mut r, i, &prompt, false);
                // With a tag too, the tag is the name, and the count is still the one of the release.
                runs.0[i][0].tags.extend(tag.then(|| "v2".to_string()));
            } else if *a && seen[g] <= 188 {
                runs.put(&mut r, i, "relq005", false);
            }
        }
        let (x, y) = runs.split(&a);
        let w = Fixture::new("named", &runs).ids(&x, &y);
        assert_eq!((w.facts.len(), w.facts[0].a.with, w.facts[0].b.with), (1, 180, 20), "{name}: {:?}", w.facts);
        let all = || w.facts[0].parts.iter().chain(&w.facts[0].same_runs);
        assert!(all().any(|p| p.words.is_some_and(|n| n >= 115)) && tag == all().any(|p| p.text == "v2"), "{name}: {:?}", w.facts[0]);
    }
}

/// Runs so big that the first ones alone are more than the memory of a small container: the runs that were read whole
/// are the sample. Before: an error.
#[test]
fn a_small_memory_and_big_runs_give_a_sample() {
    let mut r = Rng(59);
    let mut runs = Runs::chats(59, 120);
    for i in 0..120 {
        for s in 0..runs.0[i].len() {
            let text = (0..12_000).map(|_| format!("w{:x}", r.next() >> 40)).collect::<Vec<_>>().join(" ");
            runs.put_at(&mut r, i, s, &text, false);
        }
    }
    let (x, y) = runs.split(&r.some(120, 60));
    let fx = Fixture::new("big-runs", &runs);
    let ask = |mb: usize| with_why_limits(WhyLimits { memory_bytes: mb << 20, threads: 2, ..WhyLimits::DEFAULT }, || fx.st.why_traces(&ids(&x, &y)));
    let whole = ask(768).unwrap();
    assert_eq!((whole.a.read, whole.b.read), (60, 60));
    let w = ask(8).unwrap();
    assert!(w.a.read >= 3 && w.b.read >= 3 && w.a.read + w.b.read < 100 && !w.nothing_else, "{:?} {:?}", w.a, w.b);
    assert!(w.not_looked_at[0].starts_with("The time, text or memory limit of the question was reached"), "{:?}", w.not_looked_at);
}

// ---- 2. What came before the failure ----

/// Runs that fail: a bad word comes in early, a step fails in the middle with an error text, and everything after it
/// talks about the error.
fn failing(seed: u64, n: usize, plant: bool) -> (Runs, Vec<bool>) {
    let mut runs = Runs::jobs(seed, n);
    let mut r = Rng(seed);
    let a = r.some(n, n / 3);
    for (i, a) in a.iter().enumerate() {
        if plant && r.chance(if *a { 0.6 } else { 0.05 }) {
            runs.put_at(&mut r, i, 1, "glumbolt", false);
        }
        if *a {
            let len = runs.0[i].len();
            let step = 2 + r.below(len - 2);
            runs.fail(i, step, "upstream timeout: the gateway closed the stream");
            for s in step..len {
                runs.0[i][s].output.push_str(" it failed with an upstream timeout sorry");
            }
            runs.0[i][0].output = "sorry the job failed".into();
        }
    }
    (runs, a)
}

#[test]
fn how_they_fail_and_what_came_before() {
    let (runs, a) = failing(31, 900, true);
    let (x, y) = runs.split(&a);
    let fx = Fixture::new("before", &runs);
    let w = fx.why(&WhyQuery { compare: WhyCompare::Auto, ..ids(&x, &y) });
    assert_eq!(w.compared, WhyCompare::BeforeFailure);
    // How they fail: the words of the error, in one fact.
    assert!(w.errors[0].parts[0].field == "error" || w.errors[0].kind == WhyKind::FailedStep, "{w:#?}");
    assert_eq!((w.errors[0].a.with, w.errors[0].b.with), (300, 0));
    assert!(w.errors[0].fact.contains("upstream timeout: the gateway closed the stream"), "{}", w.errors[0].fact);
    // What came before: the word that came in early, and nothing of what the failure left behind.
    assert_eq!((w.facts.len(), w.facts[0].parts[0].text.as_str()), (1, "glumbolt"), "{:#?}", w.facts);
    // Whole runs, for contrast: there the words after the failure are facts too.
    let whole = fx.why(&ids(&x, &y));
    assert!(whole.facts.iter().any(|f| f.fact.contains("sorry")), "{:#?}", whole.facts);
    // The default of B gives the same answer here: the runs that did not fail, in the same time.
    let q = WhyQuery { a: WhyGroup { filter: TraceFilter { has_error: Some(true), from: Some(T0 - DAY), to: Some(T0 + 100 * DAY), ..Default::default() }, ..Default::default() }, ..Default::default() };
    let d = fx.st.why_traces(&q).unwrap();
    assert_eq!((&d.facts, &d.errors), (&w.facts, &w.errors));
    assert_eq!(d.b.what, "every other run of the same time range that did not fail");
}

/// Runs that fail at random, with nothing before it: the cut takes half of each failed run away, and no kind of fact
/// may come out of that. 60 times.
#[test]
fn the_cut_makes_no_story() {
    let mut wrong = 0;
    for seed in 0..60 {
        let (runs, a) = failing(500 + seed, 300, false);
        let (x, y) = runs.split(&a);
        let w = Fixture::new("cut", &runs).why(&WhyQuery { compare: WhyCompare::Auto, ..ids(&x, &y) });
        assert_eq!(w.compared, WhyCompare::BeforeFailure);
        assert!(!w.errors.is_empty());
        if !w.facts.is_empty() {
            wrong += 1;
            println!("{seed}: {:?}", w.facts.iter().map(|f| &f.fact).collect::<Vec<_>>());
        }
    }
    println!("failures at random with a story of what came before: {wrong} of 60");
    assert!(wrong <= 3, "{wrong} of 60");
}

/// Which step is the first that failed: the one that ended first, not the agent step around it. Its input counts as
/// before, its result and every later thing do not.
#[test]
fn the_moment_of_the_first_failure() {
    let mut runs = Runs(Vec::new());
    for i in 0..120 {
        let (t, bad) = (format!("t{i:03}"), i < 60);
        let sp = |id: &str, kind: &str, name: &str, at: i64, end: i64, input: &str, output: &str| {
            let mut s = Span::new(&t, format!("{t}-{id}"), kind, T0 + i * 10_000 + at);
            (s.name, s.ended_at, s.input, s.output) = (name.into(), Some(T0 + i * 10_000 + end), input.into(), output.into());
            s
        };
        let mut v = vec![
            sp("r", "agent_run", "agent", 0, 900, "start", if bad { "rootword" } else { "fine" }),
            sp("1", "tool_call", "load", 100, 200, "get", if bad { "earlyword" } else { "fine" }),
            // It started before the failure and ended after it.
            sp("2", "tool_call", "slow", 150, 500, if bad { "inputword" } else { "get" }, if bad { "lateword" } else { "fine" }),
            sp("3", "tool_call", "pay", 300, 400, if bad { "triggerword" } else { "get" }, if bad { "brokenword" } else { "fine" }),
            sp("4", "tool_call", "mail", 600, 700, if bad { "afterword" } else { "get" }, "fine"),
        ];
        if bad {
            for k in [0, 3] {
                (v[k].status, v[k].error) = (Status::Error, Some(format!("broke at {}", if k == 0 { "outer" } else { "inner" })));
            }
        }
        runs.0.push(v);
    }
    let a: Vec<bool> = (0..120).map(|i| i < 60).collect();
    let (x, y) = runs.split(&a);
    let w = Fixture::new("moment", &runs).why(&WhyQuery { compare: WhyCompare::BeforeFailure, ..ids(&x, &y) });
    let said = serde_json::to_string(&w.facts).unwrap();
    for (word, there) in [("rootword", false), ("lateword", false), ("brokenword", false), ("afterword", false)] {
        assert_eq!(said.contains(word), there, "{word}: {said}");
    }
    assert!(["earlyword", "inputword", "triggerword"].iter().any(|t| said.contains(t)), "{said}");
    let errors = serde_json::to_string(&w.errors).unwrap();
    assert!(errors.contains("broke at"), "{errors}");
    assert!(w.errors.iter().any(|f| f.parts.iter().chain(&f.same_runs).any(|p| p.kind == WhyKind::FailedStep && p.text == "pay")), "{errors}");
}

/// A sample of failed runs: the index counts the fact on every run, and in each failed run only until its failure.
#[test]
fn a_sample_is_counted_before_the_failure_too() {
    let (mut runs, a) = failing(33, 1200, true);
    // The word comes again after the failure, in many failed runs that did not have it before.
    let mut r = Rng(33);
    for i in (0..1200).filter(|i| a[*i]) {
        let after = runs.add(i, "report", 2.0, "");
        if r.chance(0.5) {
            runs.0[i][after].input = "glumbolt".into();
        }
    }
    let (x, y) = runs.split(&a);
    let fx = Fixture::new("sample-before", &runs);
    let w = fx.st.why_traces(&WhyQuery { compare: WhyCompare::BeforeFailure, max_runs: Some(200), ..ids(&x, &y) }).unwrap();
    assert_eq!((w.a.read, w.b.read, w.facts[0].parts[0].text.as_str()), (200, 200, "glumbolt"), "{w:#?}");
    assert!(w.facts[0].all_runs, "{w:#?}");
    let fact = WhyAnswer { errors: Vec::new(), facts: w.facts[..1].to_vec(), ..w };
    let read = |ids: &[String]| ids.iter().map(|i| fx.st.get_trace(i).unwrap()).collect::<Vec<_>>();
    Slow::count(&fact, &read(&x), &read(&y));
}

// ---- 3. Bounds ----

#[test]
fn a_big_group_is_read_as_a_fixed_sample() {
    let mut runs = Runs::chats(41, 3000);
    let mut r = Rng(41);
    let a = r.some(3000, 1500);
    for (i, a) in a.iter().enumerate() {
        if r.chance(if *a { 0.4 } else { 0.1 }) {
            runs.put(&mut r, i, "zorbelin", true);
        }
    }
    let (x, y) = runs.split(&a);
    let fx = Fixture::new("sample", &runs);
    let q = WhyQuery { max_runs: Some(300), ..ids(&x, &y) };
    let w = fx.st.why_traces(&q).unwrap();
    assert_eq!((w.a.runs, w.a.read, w.b.runs, w.b.read), (1500, 300, 1500, 300));
    assert!(w.sample == "Counted on 300 of 1,500 runs of the first group (20%) and 300 of 1,500 runs of the second group (20%), a fixed random sample. The facts shown were then counted on every run.", "{}", w.sample);
    assert!(!w.nothing_else && w.not_looked_at.iter().any(|t| t.contains("sample")));
    // Shown on every run, not on the sample: the same number as a reader of all runs finds.
    assert!(w.facts[0].all_runs);
    let read = |ids: &[String]| ids.iter().map(|i| fx.st.get_trace(i).unwrap()).collect::<Vec<_>>();
    Slow::count(&w, &read(&x), &read(&y));
    assert_eq!(w.facts[0].a.of, 1500);
    // The same question gives the same answer, whatever the order of the ids.
    let same = |mut w: WhyAnswer| {
        (w.work.ms, w.work.memory_bytes) = (0, 0);
        w
    };
    let w = same(w);
    for _ in 0..3 {
        let mut q = q.clone();
        q.a.trace_ids.as_mut().unwrap().reverse();
        assert_eq!(same(fx.st.why_traces(&q).unwrap()), w);
    }
    // Only the spans of the picked runs are read.
    assert!(w.work.spans_read < 300 * 2 * 5, "{:?}", w.work);
    // An order of steps is not in the index: its counts stay those of the sample, and the answer says it.
    let mut runs = Runs::chats(42, 1000);
    let a = r.some(1000, 500);
    for (i, a) in a.iter().enumerate() {
        runs.add(i, if *a { "one" } else { "two" }, 0.0, "x");
        let last = runs.add(i, if *a { "two" } else { "one" }, 0.0, "x");
        runs.0[i][last].started_at += 1;
        runs.0[i][last].ended_at = Some(runs.0[i][last].started_at);
    }
    let (x, y) = runs.split(&a);
    let w = Fixture::new("sample-order", &runs).st.why_traces(&WhyQuery { max_runs: Some(100), ..ids(&x, &y) }).unwrap();
    assert_eq!((w.facts[0].kind, w.facts[0].all_runs, w.facts[0].a), (WhyKind::Order, false, WhyCount { with: 100, of: 100 }), "{w:#?}");
}

#[test]
fn every_bound_is_said() {
    let mut runs = Runs::jobs(43, 500);
    let mut r = Rng(43);
    let a = r.some(500, 250);
    for (i, a) in a.iter().enumerate() {
        if r.chance(if *a { 0.8 } else { 0.1 }) {
            runs.put(&mut r, i, "zorbelin", true);
        }
    }
    let (x, y) = runs.split(&a);
    let fx = Fixture::new("bounds", &runs);
    let all = fx.ids(&x, &y);
    let total = all.work.text_bytes;
    // The text bound: fewer runs, whole ones, and the fact is still right on them.
    let w = with_why_limits(WhyLimits { text_bytes: total / 2, ..WhyLimits::DEFAULT }, || fx.st.why_traces(&ids(&x, &y)).unwrap());
    assert!(w.a.read < 250 && w.a.read >= 50 && w.a.read.abs_diff(w.b.read) <= 2, "{:?} {:?}", w.a, w.b);
    assert!(w.work.text_bytes <= total * 6 / 10, "{} of {total}", w.work.text_bytes);
    assert!(!w.nothing_else && w.not_looked_at.iter().any(|t| t.contains("limit of the question")), "{:?}", w.not_looked_at);
    assert_eq!(w.facts[0].parts[0].text, "zorbelin");
    // Runs with too many steps are left out of both groups.
    let w = with_why_limits(WhyLimits { run_spans: 20, ..WhyLimits::DEFAULT }, || fx.st.why_traces(&ids(&x, &y)).unwrap());
    let long = |ids: &[String]| ids.iter().filter(|i| fx.st.get_trace(i).unwrap().len() > 20).count() as u64;
    assert_eq!((w.a.read, w.b.read), (250 - long(&x), 250 - long(&y)));
    assert!(!w.nothing_else && w.not_looked_at.iter().any(|t| t.contains("more than 20 steps")), "{:?}", w.not_looked_at);
    // A bound on the spans of both groups.
    let w = with_why_limits(WhyLimits { spans: 2_000, ..WhyLimits::DEFAULT }, || fx.st.why_traces(&ids(&x, &y)).unwrap());
    assert!(w.work.spans_read <= 2_000 && w.a.read < 250 && !w.nothing_else);
    // The memory bound.
    let small = WhyLimits { memory_bytes: 1 << 20, ..WhyLimits::DEFAULT };
    match with_why_limits(small, || fx.st.why_traces(&ids(&x, &y))) {
        Ok(w) => assert!(w.a.read < 250 && !w.nothing_else, "{w:#?}"),
        Err(e) => assert!(e.to_string().contains("before the first runs were read"), "{e}"),
    }
    // One thread gives the same answer as many.
    let one = with_why_limits(WhyLimits { threads: 1, ..WhyLimits::DEFAULT }, || fx.st.why_traces(&ids(&x, &y)).unwrap());
    let many = with_why_limits(WhyLimits { threads: 7, ..WhyLimits::DEFAULT }, || fx.st.why_traces(&ids(&x, &y)).unwrap());
    assert_eq!((&one.facts, &one.summary, one.work.things), (&many.facts, &many.summary, many.work.things));
    assert_eq!(one.facts, all.facts);
}

// ---- 4. nothingElse ----

/// A short time limit gives a sample, not an error: the first runs are read by themselves, also when all runs look
/// small enough to be read at once.
#[test]
fn a_short_time_limit_gives_a_sample() {
    let mut r = Rng(58);
    let mut runs = Runs::chats(58, 1_500);
    for i in 0..1_500 {
        let text = r.words(3_000);
        runs.put(&mut r, i, &text, false);
    }
    let (x, y) = runs.split(&r.some(1_500, 750));
    let fx = Fixture::new("short", &runs);
    let one = WhyLimits { threads: 1, ..WhyLimits::DEFAULT };
    // The other tests of this process ask too: a question that waited too long for them asks again.
    let ask = |ms: u64| loop {
        match with_why_limits(one, || fx.st.why_traces(&WhyQuery { time_limit_ms: Some(ms), ..ids(&x, &y) })) {
            Err(Error::InvalidQuery(m)) if m.contains("another question") => {}
            w => return w.unwrap(),
        }
    };
    let whole = ask(MAX_WHY_MS);
    assert_eq!((whole.a.read, whole.b.read), (750, 750));
    // A third of the time that the whole question takes: enough for the first 100 runs, and not for all.
    let w = ask((whole.work.ms / 3).max(100));
    assert!(w.a.read >= 40 && w.a.read < 750 && !w.nothing_else, "{w:#?}");
}

#[test]
fn nothing_else_is_true_only_when_all_was_seen() {
    // Small groups with few different things: everything fits, and one plant is the whole story.
    let mut runs = Runs(Vec::new());
    let mut r = Rng(51);
    let a = r.some(300, 150);
    for (i, a) in a.iter().enumerate() {
        let mut s = Span::new(format!("t{i}"), format!("s{i}"), "tool_call", T0 + i as i64);
        (s.name, s.ended_at, s.input) = ("get".into(), Some(T0 + i as i64 + 5), format!("{} {}", ["red", "blue"][r.below(2)], ["big", "low"][r.below(2)]));
        s.output = if r.chance(if *a { 0.5 } else { 0.0 }) { "zorbelin".into() } else { "fine".into() };
        runs.0.push(vec![s]);
    }
    let (x, y) = runs.split(&a);
    let fx = Fixture::new("all-seen", &runs);
    let w = fx.ids(&x, &y);
    assert_eq!((w.facts.len(), w.nothing_else, w.not_looked_at.len()), (1, true, 0), "{w:#?}");
    // The same groups, less seen: never true.
    let less = [
        WhyQuery { max_runs: Some(60), ..ids(&x, &y) },
        ids(&x, &[&y[..], &["not-there".to_string()]].concat()),
    ];
    for q in less {
        let w = fx.st.why_traces(&q).unwrap();
        assert!(!w.nothing_else && !w.not_looked_at.is_empty(), "{w:#?}");
    }
    // Groups too small to tell anything: silent, and it does not say that there is nothing.
    let w = fx.ids(&x[..4], &y[..4]);
    assert!(w.facts.is_empty() && !w.nothing_else && w.not_looked_at.iter().any(|t| t.contains("too small")), "{w:#?}");
    // No run in a group.
    let w = fx.st.why_traces(&ids(&x, &["nobody".into()])).unwrap();
    assert!(w.facts.is_empty() && !w.nothing_else && w.summary.contains("There are no runs of the second group to compare"), "{w:#?}");
}

// ---- The groups ----

#[test]
fn groups_by_filters_and_the_default_of_b() {
    let mut runs = Runs::chats(61, 900);
    let mut r = Rng(61);
    let a = r.some(900, 300);
    for (i, a) in a.iter().enumerate() {
        for s in &mut runs.0[i] {
            s.tags.push(if *a { "v2" } else { "v1" }.into());
        }
        if r.chance(if *a { 0.5 } else { 0.1 }) {
            runs.put(&mut r, i, "zorbelin", true);
        }
        // Some runs of both kinds fail: A is not about failures.
        if r.chance(0.2) {
            let k = r.below(runs.0[i].len());
            runs.fail(i, k, "broken pipe");
        }
    }
    let fx = Fixture::new("filters", &runs);
    let tag = |t: &str| WhyGroup { filter: TraceFilter { tag: Some(t.into()), ..Default::default() }, ..Default::default() };
    let w = fx.st.why_traces(&WhyQuery { a: tag("v2"), ..Default::default() }).unwrap();
    assert!(!w.notes.iter().any(|n| n.contains("both groups")), "the question has one group: {:?}", w.notes);
    // B: every other run, also the failed ones. Else "broken" would be a fact that the question made.
    assert_eq!((w.a.runs, w.b.runs, w.b.what.as_str()), (300, 600, "every other run"));
    assert_eq!((w.a.name.as_str(), w.b.name.as_str()), ("runs with the tag \"v2\"", "other runs"));
    assert!(w.b.failed > 50 && w.errors.is_empty(), "{w:#?}");
    assert_eq!(w.compared, WhyCompare::Whole);
    let (x, y) = runs.split(&a);
    // By ids the tag is a fact too: nobody asked for it.
    let by_ids = fx.why(&WhyQuery { compare: WhyCompare::Auto, ..ids(&x, &y) }).facts;
    assert_eq!((by_ids[0].parts[0].text.as_str(), &by_ids[1..]), ("v2", &w.facts[..]));
    // The same two groups by filters, by a span condition, by steps, and by both a filter and ids.
    for b in [
        tag("v1"),
        WhyGroup { any_span: vec![Filter { tag: Some("v1".into()), ..Default::default() }], ..Default::default() },
        WhyGroup { root: Some(Filter { tag: Some("v1".into()), ..Default::default() }), ..Default::default() },
        WhyGroup { steps: vec![Step { span: Filter { tag: Some("v1".into()), ..Default::default() }, ..Default::default() }], ..Default::default() },
        WhyGroup { trace_ids: Some(y.clone()), ..tag("v1") },
    ] {
        let g = fx.st.why_traces(&WhyQuery { a: tag("v2"), b: Some(b), ..Default::default() }).unwrap();
        assert_eq!((&g.facts, g.b.runs), (&w.facts, 600));
    }
    // A by a step: what the step asks for is no fact either.
    let by_step = WhyGroup { steps: vec![Step { span: Filter { tag: Some("v2".into()), ..Default::default() }, ..Default::default() }], ..Default::default() };
    assert_eq!(fx.st.why_traces(&WhyQuery { a: by_step, ..Default::default() }).unwrap().facts, w.facts);
    // A run in both groups counts in A.
    let both = fx.st.why_traces(&WhyQuery { a: tag("v2"), b: Some(WhyGroup { filter: TraceFilter { from: Some(0), ..Default::default() }, ..Default::default() }), ..Default::default() }).unwrap();
    assert_eq!((both.a.runs, both.b.runs), (300, 600));
    assert!(both.notes.iter().any(|n| n.contains("300 runs are in both groups")), "{:?}", both.notes);
    // A time range of A holds for the default of B.
    let mut late = tag("v2");
    (late.filter.from, late.filter.to) = (Some(T0 + 5 * DAY), Some(T0 + 6 * DAY));
    let w = fx.st.why_traces(&WhyQuery { a: late, ..Default::default() }).unwrap();
    assert_eq!(w.b.what, "every other run of the same time range");
    let inside = |want: bool| runs.0.iter().zip(&a).filter(|(v, a)| **a == want && (T0 + 5 * DAY..T0 + 6 * DAY).contains(&v[0].started_at)).count() as u64;
    assert_eq!((w.a.runs, w.b.runs), (inside(true), inside(false)));
}

/// The other runs are those of the time range of the question, not of the time between the first and the last run of A:
/// the good runs before the first failure and after the last one count.
#[test]
fn good_runs_after_the_last_failure_count() {
    let mut runs = Runs::chats(62, 400);
    for i in 0..400 {
        // One run a minute; the failed ones are 100 to 199.
        let first = runs.0[i][0].started_at;
        runs.0[i].iter_mut().for_each(|s| {
            let at = T0 + i as i64 * 60_000 + (s.started_at - first);
            (s.ended_at, s.started_at) = (Some(at + 10), at);
        });
        if (100..200).contains(&i) {
            runs.fail(i, 0, "broken pipe");
        }
    }
    let fx = Fixture::new("range", &runs);
    let ask = |from: Option<i64>, to: Option<i64>| {
        let a = WhyGroup { filter: TraceFilter { has_error: Some(true), from, to, ..Default::default() }, ..Default::default() };
        let w = fx.st.why_traces(&WhyQuery { a, ..Default::default() }).unwrap();
        (w.a.runs, w.b.runs, w.b.what)
    };
    let (all, some) = ("every other run that did not fail".to_string(), "every other run of the same time range that did not fail".to_string());
    assert_eq!(ask(None, None), (100, 300, all));
    assert_eq!(ask(Some(T0 + 50 * 60_000), None), (100, 250, some.clone()));
    assert_eq!(ask(None, Some(T0 + 300 * 60_000)), (100, 200, some.clone()));
    assert_eq!(ask(Some(T0 + 150 * 60_000), Some(T0 + 220 * 60_000)), (50, 20, some));
}

/// The sentences name the groups by what they are, never A and B.
#[test]
fn the_groups_have_names_that_a_person_knows() {
    let (mut runs, a) = failing(63, 300, true);
    for (i, a) in a.iter().enumerate() {
        runs.0[i][0].tags = vec![if *a { "v2" } else { "v1" }.into()];
    }
    let (x, y) = runs.split(&a);
    let fx = Fixture::new("names", &runs);
    let tag = |t: &str| TraceFilter { tag: Some(t.into()), ..Default::default() };
    let filter = |f: TraceFilter| WhyGroup { filter: f, ..Default::default() };
    let failed = |v: bool| TraceFilter { has_error: Some(v), ..Default::default() };
    let both = |f: TraceFilter, g: TraceFilter| TraceFilter { and: vec![f, g], ..Default::default() };
    let wide = TraceFilter { from: Some(T0 - DAY), ..Default::default() };
    for (a, b, an, bn) in [
        (filter(failed(true)), None, "failed runs", "good runs"),
        (filter(both(failed(true), tag("v2"))), Some(filter(failed(false))), "failed runs", "good runs"),
        (filter(failed(false)), Some(filter(failed(true))), "good runs", "failed runs"),
        // Every run of v2 failed and none of v1: that is what the two groups are.
        (filter(tag("v2")), Some(filter(tag("v1"))), "failed runs", "good runs"),
        (ids(&x, &y).a, ids(&x, &y).b, "failed runs", "good runs"),
        (filter(tag("v1")), Some(filter(wide.clone())), "good runs", "failed runs"),
        (filter(wide), Some(filter(tag("v2"))), "runs of the first group", "runs with the tag \"v2\""),
        (filter(failed(true)), Some(filter(tag("not there"))), "failed runs", "runs with the tag \"not there\""),
        (filter(tag("not there")), None, "runs with the tag \"not there\"", "other runs"),
    ] {
        let w = fx.st.why_traces(&WhyQuery { a, b, ..Default::default() }).unwrap();
        assert_eq!((w.a.name.as_str(), w.b.name.as_str()), (an, bn), "{w:#?}");
        let said = format!("{} | {} | {} | {}", w.summary, w.sample, w.notes.join(" "), w.not_looked_at.join(" "));
        assert!(said.contains(an) || said.contains(bn), "{said}");
        assert!(!said.split(|c: char| !c.is_alphanumeric()).any(|word| word == "B" || word == "A" && !said.contains("A sample")), "{said}");
    }
}

/// `by: "user"`: only for words that a user surely wrote, with the counts of those words.
#[test]
fn words_that_a_user_wrote() {
    let mut runs = Runs::jobs(64, 600);
    let mut r = Rng(64);
    let a = r.some(600, 300);
    for (i, a) in a.iter().enumerate() {
        // Every agent has the word in its own later prompt. Only the users of A write it.
        let later = runs.0[i].len() - 2;
        runs.put_at(&mut r, i, later, "giftcard", false);
        if r.chance(if *a { 0.7 } else { 0.05 }) {
            match i % 2 {
                0 => runs.put_at(&mut r, i, 0, "giftcard", false),
                _ => {
                    // As one message of a user, in JSON, in a later step.
                    let words = r.words(5);
                    runs.0[i][1].input = json!([{"role": "system", "content": PROMPT}, {"role": "user", "content": [{"type": "text", "text": format!("my giftcard\nis {words}")}]}]).to_string();
                }
            }
        }
        // The same word from an agent of A and not of a user: an input, and no word about who wrote it.
        if r.chance(if *a { 0.6 } else { 0.02 }) {
            runs.put_at(&mut r, i, 1 + i % 2 * 2, "agentword", false);
        }
    }
    let (x, y) = runs.split(&a);
    let w = Fixture::new("user", &runs).ids(&x, &y);
    let f = find(&w, |p| p.text == "giftcard").unwrap_or_else(|| panic!("{w:#?}"));
    assert_eq!((f.parts[0].field.as_str(), f.parts[0].by), ("input", Some("user")), "{f:#?}");
    assert!(f.fact.starts_with("the user wrote"), "{}", f.fact);
    let f = find(&w, |p| p.text == "agentword").unwrap_or_else(|| panic!("{w:#?}"));
    assert_eq!((f.parts[0].field.as_str(), f.parts[0].by), ("input", None), "{f:#?}");
    // The index does not know who wrote a text: on a sample the counts stay those of the runs that were read. In one
    // run the first step has lines of two roles, so it is not sure who wrote the word there.
    let mut plain = Runs::jobs(65, 900);
    let a = r.some(900, 450);
    for (i, a) in a.iter().enumerate() {
        plain.put_at(&mut r, i, 2, "giftcard", false);
        if r.chance(if *a { 0.7 } else { 0.05 }) {
            plain.put_at(&mut r, i, 0, "giftcard", false);
        }
    }
    let odd = a.iter().position(|a| !a).unwrap();
    plain.0[odd][0].input = "system: say giftcard\nuser: hello".into();
    let (x, y) = plain.split(&a);
    let fx = Fixture::new("user-sample", &plain);
    let w = fx.st.why_traces(&WhyQuery { max_runs: Some(200), ..ids(&x, &y) }).unwrap();
    assert_eq!((w.facts[0].parts[0].by, w.facts[0].all_runs, w.facts[0].a.of, w.facts[0].b.of), (Some("user"), false, 200, 200), "{w:#?}");
    assert!(!w.sample.contains("counted on every run"), "{}", w.sample);
}

/// The text of a fact ends where its line ends: the next line is in every run, and only touches it.
#[test]
fn a_text_stays_on_its_lines() {
    let mut runs = Runs::jobs(66, 400);
    let mut r = Rng(66);
    let a = r.some(400, 200);
    for (i, a) in a.iter().enumerate() {
        let paid = if r.chance(if *a { 0.7 } else { 0.03 }) { "gift card" } else { ["visa", "cash", "transfer"][r.below(3)] };
        runs.add(i, "lookup_order", 0.5, &format!("total: {}\npaid with: {paid}\nstatus: {}", r.below(90), ["sent", "open"][r.below(2)]));
    }
    let (x, y) = runs.split(&a);
    let w = Fixture::new("lines", &runs).ids(&x, &y);
    let p = &w.facts[0].parts[0];
    assert_eq!((p.longer.as_deref(), p.words), (Some("paid with: gift card"), Some(4)), "{w:#?}");
}

#[test]
fn wrong_questions() {
    let runs = Runs::chats(62, 20);
    let fx = Fixture::new("wrong", &runs);
    let a = || WhyGroup { trace_ids: Some(vec![runs.id(0)]), ..Default::default() };
    let err = |q: WhyQuery| fx.st.why_traces(&q).unwrap_err().to_string();
    for (q, want) in [
        (WhyQuery::default(), "why: the group a has no condition"),
        (WhyQuery { a: a(), b: Some(WhyGroup::default()), ..Default::default() }, "why: the group b has no condition"),
        (WhyQuery { a: a(), limit: Some(0), ..Default::default() }, "why: limit must be 1 to 20"),
        (WhyQuery { a: a(), max_runs: Some(9), ..Default::default() }, "why: maxRuns must be 10 to 10000"),
        (WhyQuery { a: a(), time_limit_ms: Some(1), ..Default::default() }, "why: timeLimitMs must be 100 to 60000"),
        (WhyQuery { a: WhyGroup { trace_ids: Some(vec![String::new(); MAX_WHY_IDS + 1]), ..Default::default() }, ..Default::default() }, "why: at most 100000 traceIds"),
    ] {
        assert!(err(q.clone()).contains(want), "{} / {want}", err(q));
    }
    // The depth rule of filters holds in both groups.
    let deep = (0..40).fold(TraceFilter { has_error: Some(true), ..Default::default() }, |f, _| TraceFilter { not: Some(Box::new(f)), ..Default::default() });
    assert!(err(WhyQuery { a: a(), b: Some(WhyGroup { filter: deep, ..Default::default() }), ..Default::default() }).contains("nested deeper"));
    for bad in [r#"{"a": {"traceIds": ["x"]}, "c": 1}"#, r#"{"a": {"ids": ["x"]}}"#, r#"{"b": {}}"#, r#"{"a": {"traceIds": ["x"]}, "compare": "half"}"#] {
        assert!(serde_json::from_str::<WhyQuery>(bad).is_err(), "{bad}");
    }
}

// ---- What may never be shown ----

#[test]
fn no_text_of_a_deleted_run() {
    let mut runs = Runs::chats(71, 500);
    let mut r = Rng(71);
    let a = r.some(500, 250);
    for i in (0..500).filter(|i| a[*i]) {
        runs.put(&mut r, i, "secretword", true);
        runs.0[i][0].service = Some("secret-service".into());
    }
    let (x, y) = runs.split(&a);
    let fx = Fixture::new("deleted", &runs);
    assert!(serde_json::to_string(&fx.ids(&x, &y)).unwrap().contains("secret"));
    // The first 220 runs of A are deleted: 30 are left, with fewer runs of the word.
    fx.st.delete_traces(&DeleteTraces::TraceIds(x[..220].to_vec())).unwrap();
    fx.st.commit().unwrap();
    let w = fx.ids(&x, &y);
    assert_eq!((w.a.runs, w.facts[0].a), (30, WhyCount { with: 30, of: 30 }));
    assert!(w.facts.iter().flat_map(|f| &f.examples).all(|e| !x[..220].contains(&e.trace_id)));
    fx.st.delete_traces(&DeleteTraces::TraceIds(x[220..].to_vec())).unwrap();
    fx.st.commit().unwrap();
    let w = fx.st.why_traces(&ids(&x, &y)).unwrap();
    assert!(w.facts.is_empty() && !serde_json::to_string(&w).unwrap().contains("secret"), "{w:#?}");
    // The same trace ids come again, with other texts. The deleted spans can still be in the files.
    let mut again: Vec<Span> = runs.0.iter().zip(&a).filter(|x| *x.1).flat_map(|x| x.0.clone()).collect();
    for s in &mut again {
        (s.output, s.service) = (s.output.replace("secretword", "plainword"), None);
    }
    fx.st.write(again).unwrap();
    fx.st.commit().unwrap();
    let w = fx.ids(&x, &y);
    assert_eq!((w.a.runs, w.a.read), (250, 250));
    let said = serde_json::to_string(&w).unwrap();
    assert!(said.contains("plainword") && !said.contains("secret"), "{w:#?}");
}

/// A span that is written again takes the place of the old one: the old text is in no fact.
#[test]
fn no_text_of_a_span_that_was_replaced() {
    let mut runs = Runs::chats(73, 400);
    let mut r = Rng(73);
    let a = r.some(400, 200);
    for i in (0..400).filter(|i| a[*i]) {
        runs.put_at(&mut r, i, 0, "oldword", true);
    }
    let (x, y) = runs.split(&a);
    let fx = Fixture::new("replaced", &runs);
    assert!(serde_json::to_string(&fx.ids(&x, &y)).unwrap().contains("oldword"));
    let again: Vec<Span> = (0..400).filter(|i| a[*i]).map(|i| runs.0[i][0].clone()).map(|s| Span { output: s.output.replace("oldword", "newword"), ..s }).collect();
    fx.st.upsert(again).unwrap();
    fx.st.commit().unwrap();
    let said = serde_json::to_string(&fx.ids(&x, &y)).unwrap();
    assert!(said.contains("newword") && !said.contains("oldword"), "{said}");
}

#[test]
fn no_text_that_was_masked() {
    let mut runs = Runs::chats(72, 400);
    let mut r = Rng(72);
    let a = r.some(400, 200);
    for i in (0..400).filter(|i| a[*i]) {
        runs.put(&mut r, i, "write to jane.roe@example.com today", true);
    }
    let (x, y) = runs.split(&a);
    let mask = MaskPolicy { rules: vec![MaskRule::builtin("email")], ..Default::default() };
    let w = Fixture::with("masked", &runs, Options { mask: Some(mask), ..options() }).ids(&x, &y);
    let said = serde_json::to_string(&w).unwrap();
    assert!(!said.contains("jane") && !said.contains("example.com"), "{said}");
    assert!(w.facts[0].parts[0].longer.as_ref().is_some_and(|t| t.contains("write to")), "{said}");
}

// ---- The same answer from every store ----

/// JSON text with `\n` in it: the words are those of the index, with the form that a person reads.
#[test]
fn words_after_an_escape() {
    let mut runs = Runs::chats(81, 400);
    let mut r = Rng(81);
    let a = r.some(400, 200);
    for (i, a) in a.iter().enumerate() {
        runs.0[i][0].input = format!("{{\"text\": \"hello\\n{}\\nbye\"}}", if *a { "Wexlorn now" } else { "nothing now" });
    }
    let (x, y) = runs.split(&a);
    let fx = Fixture::new("escape", &runs);
    let w = fx.st.why_traces(&ids(&x, &y)).unwrap();
    let p = &w.facts[0].parts[0];
    assert_eq!((p.text.as_str(), w.facts[0].a.with, w.facts[0].b.with), ("wexlorn", 200, 0), "{w:#?}");
    // The search finds the same runs with the words of the fact.
    let q = TraceQuery { any_span: vec![Filter { text: Some(Text::phrase(&p.text)), ..Default::default() }], limit: 0, ..Default::default() };
    assert_eq!(fx.st.find_traces(&q).unwrap().count, 200);
}

/// A store that cuts its long texts into pieces, a store with every span written twice, and a store opened again
/// give the answer of the plain store.
#[test]
fn every_store_gives_the_same_answer() {
    let (runs, a) = failing(91, 300, true);
    let (x, y) = runs.split(&a);
    let q = WhyQuery { compare: WhyCompare::Auto, ..ids(&x, &y) };
    let facts = |w: WhyAnswer| (w.facts, w.errors, w.summary);
    let plain = facts(Fixture::new("plain", &runs).why(&q));
    assert!(!plain.0.is_empty() && !plain.1.is_empty());
    let pieces = Fixture::with("pieces", &runs, Options { pieces: true, ..options() });
    assert_eq!(facts(pieces.why(&q)), plain, "pieces");
    let twice = Fixture::new("twice", &runs);
    twice.st.write(runs.0.iter().flatten().cloned().collect::<Vec<_>>()).unwrap();
    twice.st.commit().unwrap();
    assert_eq!(facts(twice.why(&q)), plain, "every span twice");
    let mut again = Fixture::new("again", &runs);
    let path = again.dir.clone();
    let unused = dir("unused");
    again.st = Store::open(&unused, options()).unwrap(); // closes the first
    again.st = Store::open(&path, options()).unwrap();
    std::fs::remove_dir_all(&unused).unwrap();
    assert_eq!(facts(again.why(&q)), plain, "opened again");
    let ro = Store::open(&path, Options { read_only: true, ..options() }).unwrap();
    assert_eq!(facts(ro.why_traces(&q).unwrap()), plain, "read only");
    // While a question runs, the store takes writes and other questions wait for their turn.
    let st = &again.st;
    std::thread::scope(|s| {
        let all: Vec<_> = (0..3).map(|_| s.spawn(|| facts(st.why_traces(&q).unwrap()))).collect();
        for k in 0..20 {
            st.write(vec![Span::new(format!("other-{k}"), format!("o{k}"), "tool_call", T0 - DAY)]).unwrap();
        }
        all.into_iter().for_each(|t| assert_eq!(t.join().unwrap(), plain));
    });
    let mut seen: HashMap<String, usize> = HashMap::new();
    plain.0.iter().for_each(|f| *seen.entry(f.fact.clone()).or_default() += 1);
    assert!(seen.values().all(|n| *n == 1));
}
