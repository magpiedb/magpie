//! "Why?" (ANU-135, D569 to D583): two groups of runs, and a short list of plain facts that the runs of A have
//! and the runs of B do not: words, phrases, results of a tool, values, steps in an order, repeated steps, and two
//! of these together. Each fact has its counts and two example runs. When nothing separates the groups, the answer
//! says so. No model is called, and the answer never says what led to what: it shows what goes together.
//!
//! The rules (the docs page `docs-site/queries/why.mdx` and `crates/server/docs/reference.md` say the same):
//! - A run counts once for a fact, however often it has the thing. A text matches as in the search: the words of the
//!   index, a phrase in one text of one step. A run that is in both groups counts in A only.
//! - B left out: every other run of the time range of the question (the one that A asks for, not the time from its
//!   first to its last run; with none, every other run); and when most runs of A failed (80%), only those that did
//!   not fail. Never that last part alone: with an A that is not about failures, every error word would be a "fact"
//!   that the question made itself.
//! - When most runs of A failed (80%) and few of B (20%), the answer has two parts. `errors`: how they fail (the
//!   words of the errors, the first step that failed). `facts`: what came before. For those each failed run of A is
//!   cut at the start of its first failed step (the failed step that ended first): what it had until then, with the
//!   input of that step, and with no result that came later. The runs of B stay whole. So the cut can only take
//!   things away from A, and every kind of fact here is something that a run HAS: a cut can hide a fact, never make
//!   one. For the same reason there is no "the failed runs never did X": a cut would make it. Ask with A and B
//!   swapped for what only the good runs have.
//! - A fact must hold up against chance with every question that was asked (why/score.rs): with labels given out at
//!   random, at most 5 of 100 answers show any fact. It must also hold among runs of one length, of one user, of one
//!   day and of one name, as far as the groups have such runs in common; where they do not, a note says so.
//! - The same runs, one fact. Things that are in the same runs (nine of ten) are one fact: a new prompt of 300 words
//!   is one fact with the start of its text. A thing in clearly fewer runs inside a fact is shown too, with `inside`:
//!   a defect behind a release. Not shown are the phrases on the edge of a text that is a fact already (its last
//!   word and the next one), and what only goes with a fact that is shown (`Teller::beside`).
//! - What a user wrote is told apart from other inputs (`by: "user"`) only where that is sure (`read::by_user`).
//! - No sentence of the answer says A or B: a person did not give these names (`names`).
//! - `nothingElse` is true only when nothing at all was cut, left out or not looked at. `notLookedAt` says what was.
//!
//! The bounds (`WhyLimits`): only the spans of the two groups are read, at most `maxRuns` runs of each group (a fixed
//! random sample: the same question takes the same runs), with a bound on the text and on the memory, and a time
//! limit. It works with half of the CPUs on threads of its own, so the searches of the process keep theirs, and one
//! question at a time per process: the next one waits.

use std::cell::Cell;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tantivy::collector::{Collector, SegmentCollector};
use tantivy::columnar::{Column, StrColumn};
use tantivy::query::{BooleanQuery, PhraseQuery, Query};
use tantivy::{DocAddress, DocId, Score as Relevance, Searcher, SegmentOrdinal, SegmentReader, Term};

use crate::query::{check_levels, term, tokenize, Levels, NumSet, Plan};
use crate::span::f;
use crate::{Error, Filter, Result, ScoreFilter, Store, TraceFilter};

mod mine;
mod read;
mod score;

use mine::{Bench, Mined, Set, What};
use read::{hash, join, value_key, Reader, SpanTexts, Stop, ERROR, INPUT, OUTPUT, VALUES};
use score::{ones, overlap, weight, Strata};

/// Runs read of each group when `max_runs` is left out.
pub const DEFAULT_WHY_RUNS: usize = 2_000;
/// Most runs read of each group (`WhyQuery::max_runs`).
pub const MAX_WHY_RUNS: usize = 10_000;
/// Facts in the answer when `limit` is left out.
pub const DEFAULT_WHY_FACTS: usize = 5;
/// Most facts in the answer (`WhyQuery::limit`).
pub const MAX_WHY_FACTS: usize = 20;
/// The time limit when `time_limit_ms` is left out.
pub const DEFAULT_WHY_MS: u64 = 10_000;
/// The longest time limit (`WhyQuery::time_limit_ms`).
pub const MAX_WHY_MS: u64 = 60_000;
/// Most trace ids of a group (`WhyGroup::trace_ids`).
pub const MAX_WHY_IDS: usize = 100_000;

/// Most facts about the errors.
const ERRORS: usize = 3;
/// Most facts inside one other fact, while there are facts that are not inside one.
const INSIDE: usize = 3;
/// Facts looked for, to count those that are not shown.
const LOOK: usize = 60;
/// Most characters of a text of a fact.
const TEXT_CHARS: usize = 240;

/// The bounds of one question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WhyLimits {
    /// Bytes of text (inputs, outputs, errors, long attributes) read of both groups.
    pub text_bytes: u64,
    /// Bytes of memory for what is kept of the texts.
    pub memory_bytes: usize,
    /// A run with more spans is not read.
    pub run_spans: u64,
    /// Spans of both groups.
    pub spans: u64,
    /// Threads; 0: half of the CPUs, at most 8.
    pub threads: usize,
}

impl WhyLimits {
    pub const DEFAULT: WhyLimits = WhyLimits { text_bytes: 2 << 30, memory_bytes: 768 << 20, run_spans: 5_000, spans: 1_000_000, threads: 0 };
}

thread_local! {
    static LIMITS: Cell<WhyLimits> = const { Cell::new(WhyLimits::DEFAULT) };
}

/// Runs `f` with other bounds on this thread (tests: a bound is hit with a small store).
#[doc(hidden)]
pub fn with_limits<T>(l: WhyLimits, f: impl FnOnce() -> T) -> T {
    struct Back(WhyLimits);
    impl Drop for Back {
        fn drop(&mut self) {
            LIMITS.with(|c| c.set(self.0));
        }
    }
    let _back = Back(LIMITS.with(|c| c.replace(l)));
    f()
}

/// The arguments of `Store::why_traces`: the JSON shape of the call.
///
/// `{"a": {"filter": {"hasError": true, "from": 1733990400000}}}`: what do the failed runs since then have, that the
/// others do not?
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WhyQuery {
    /// The runs to explain (the failed ones, the new release).
    pub a: WhyGroup,
    /// The runs to compare with. None: every other run of the same time range, and when most runs of A failed, only
    /// those that did not.
    #[serde(default)]
    pub b: Option<WhyGroup>,
    /// What is compared of a run that failed.
    #[serde(default, deserialize_with = "crate::null_default")]
    pub compare: WhyCompare,
    /// Facts in the answer: 1 to `MAX_WHY_FACTS`; `DEFAULT_WHY_FACTS` when left out.
    #[serde(default)]
    pub limit: Option<usize>,
    /// Runs read of each group: 10 to `MAX_WHY_RUNS`; `DEFAULT_WHY_RUNS` when left out. Of a bigger group a fixed
    /// random sample is read.
    #[serde(default)]
    pub max_runs: Option<usize>,
    /// 100 to `MAX_WHY_MS`; `DEFAULT_WHY_MS` when left out. At the limit the answer has what was found until then,
    /// and says so. It starts when the question starts: before that it waits for another one, at most as long.
    #[serde(default)]
    pub time_limit_ms: Option<u64>,
}

/// A group of runs: the conditions of a trace search (`TraceQuery`), or trace ids. All that are set must hold.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct WhyGroup {
    /// These traces (at most `MAX_WHY_IDS`). An id that is not in the store is left out, and the answer says so.
    pub trace_ids: Option<Vec<String>>,
    #[serde(deserialize_with = "crate::null_default")]
    pub filter: TraceFilter,
    pub root: Option<Filter>,
    #[serde(deserialize_with = "crate::null_default")]
    pub any_span: Vec<Filter>,
    #[serde(deserialize_with = "crate::null_default")]
    pub any_score: Vec<ScoreFilter>,
    #[serde(deserialize_with = "crate::null_default")]
    pub steps: Vec<crate::steps::Step>,
}

/// `WhyQuery::compare`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WhyCompare {
    /// `BeforeFailure` when at least 80% of the runs of A and at most 20% of the runs of B failed, else `Whole`.
    #[default]
    Auto,
    /// Whole runs.
    Whole,
    /// Each failed run of A until its first failed step, with the whole runs of B.
    BeforeFailure,
}

/// The answer of `Store::why_traces`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WhyAnswer {
    /// The answer in one or two sentences.
    pub summary: String,
    /// How the runs of A fail: words of their errors, and the first step that failed. At most three.
    pub errors: Vec<WhyFact>,
    /// What the runs of A have and the runs of B do not, the surest first.
    pub facts: Vec<WhyFact>,
    /// True: everything was looked at, and no other thing of these kinds separates the groups. False: see
    /// `notLookedAt`.
    pub nothing_else: bool,
    /// What was cut, left out or not looked at, one sentence each.
    pub not_looked_at: Vec<String>,
    /// What else to know about the two groups: they have other lengths, other days.
    pub notes: Vec<String>,
    /// `whole` or `beforeFailure`: what `facts` compared of a failed run of A.
    pub compared: WhyCompare,
    pub a: WhyRuns,
    pub b: WhyRuns,
    /// On how many runs the answer stands: "Read every run: 477 failed runs and 1,023 good runs."
    pub sample: String,
    /// What was compared, for a person.
    pub looked_at: Vec<&'static str>,
    pub work: WhyWork,
}

/// One group.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WhyRuns {
    /// How the sentences of the answer call the runs of the group: `failed runs`, `good runs`, `runs with the tag
    /// "v2"`.
    pub name: String,
    /// The group in words.
    pub what: String,
    /// Runs in the group.
    pub runs: u64,
    /// Of those, the runs that were read.
    pub read: u64,
    /// Of `runs`, those with a failed step.
    pub failed: u64,
    /// The middle run (of those that were read) has this many steps.
    pub steps: u64,
}

/// A fact: the runs of A have it more often than the runs of B.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WhyFact {
    /// In words: `an output has the word "quota"`.
    pub fact: String,
    /// The kind of the first part, or `together` (two parts).
    pub kind: WhyKind,
    /// One part, or two that must both be in the run.
    pub parts: Vec<WhyPart>,
    /// Runs of A with it.
    pub a: WhyCount,
    pub b: WhyCount,
    /// True: the counts are of every run of both groups (every run was read, or the index counted the rest). False: of
    /// the runs that were read.
    pub all_runs: bool,
    /// This fact is in runs of another fact of the list only (its index): a smaller thing inside it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inside: Option<usize>,
    /// Other things in the same runs: the longest text around the words, a model, a step. Never all of them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub same_runs: Vec<WhyPart>,
    /// How many other words, phrases, values and steps go with this fact and say nothing more.
    pub folded: u64,
    /// Two runs of A with it (one, when there is only one).
    pub examples: Vec<WhyExample>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum WhyKind {
    Word,
    Phrase,
    /// A field of a step has a value.
    Value,
    /// A step starts before a step.
    Order,
    /// A step ran this often or more.
    Repeat,
    /// The run has more tokens, or took longer.
    More,
    /// The first step that failed.
    FailedStep,
    /// Two things in one run.
    Together,
}

/// One thing.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WhyPart {
    pub kind: WhyKind,
    /// Where: `input`, `output`, `error`, `toolResult`, `attributes.<path>` (words and phrases); `name`, `kind`,
    /// `model`, `userId`, `service`, `environment`, `tag`, `tool`, `attributes.<path>` (values); `step` (orders,
    /// repeats, the failed step); `tokens`, `durationMs` (more).
    pub field: String,
    /// The words as the search takes them, the value, the name of the (first) step, or the number.
    pub text: String,
    /// `user`: a user wrote these words. They are in the input of the first step of the run (a plain text, not of a
    /// tool or a model call), or in a message with the role `user`. Left out when that is not sure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by: Option<&'static str>,
    /// `toolResult`: the tool.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// An order: the name of the step that starts after it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub then: Option<String>,
    /// A repeat: this many times or more.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub times: Option<u32>,
    /// Words and phrases: how many words the text has that goes with them, when it is longer than `text`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words: Option<usize>,
    /// The start of that text, as it is stored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub longer: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct WhyCount {
    pub with: u64,
    pub of: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WhyExample {
    pub trace_id: String,
    /// The span that has it (of an order, the later step). None: a total of the run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span_id: Option<String>,
}

/// What the answer cost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WhyWork {
    /// Spans whose trace number was looked at, to find those of the runs.
    pub spans_looked_at: u64,
    /// Spans that were read.
    pub spans_read: u64,
    /// Bytes of text in them.
    pub text_bytes: u64,
    /// Of those, the bytes that were split into words (a text that came again is not).
    pub new_text_bytes: u64,
    /// Different things (words, phrases, values, orders) in enough runs to be tested.
    pub things: u64,
    /// Pairs of things that were tested.
    pub pairs: u64,
    /// About the most memory of the texts and the sets of runs.
    pub memory_bytes: u64,
    pub threads: u64,
    pub ms: u64,
}

fn bad(m: String) -> Error {
    Error::InvalidQuery(m)
}

/// 41000 -> "41,000".
fn number(n: u64) -> String {
    let d = n.to_string();
    let mut out = String::with_capacity(d.len() + d.len() / 3);
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn many(n: u64, one: &str) -> String {
    format!("{} {one}{}", number(n), if n == 1 { "" } else { "s" })
}

/// One question at a time in this process: it takes half of the CPUs and some hundred MB.
static ONE: Mutex<()> = Mutex::new(());

fn turn(stop: &Stop) -> Result<MutexGuard<'static, ()>> {
    loop {
        match ONE.try_lock() {
            Ok(g) => return Ok(g),
            Err(TryLockError::Poisoned(g)) => return Ok(g.into_inner()), // it guards no data
            Err(TryLockError::WouldBlock) if stop.now() => {
                return Err(bad("why: another question of this kind is running, and the time limit ended. Ask again, or with a longer timeLimitMs".into()))
            }
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
}

/// A run that was picked for reading.
#[derive(Clone, Debug)]
struct Run {
    num: u64,
    a: bool,
    trace_id: String,
    start: i64,
    spans: u64,
    user: String,
    name: String,
}

/// The runs of a group.
#[derive(Default)]
struct Group {
    nums: NumSet,
    count: u64,
    /// Runs that the other group has too.
    both: u64,
    failed: u64,
    /// Runs with more spans than a run may have.
    long: u64,
    /// The runs with the smallest hashes: a random sample that is always the same. By hash.
    picked: Vec<(u64, u64, DocAddress)>,
}

/// Collects the summaries of a group.
struct GroupRuns {
    skip: Option<Arc<NumSet>>,
    keep: usize,
    run_spans: u64,
}

struct GroupSeg {
    skip: Option<Arc<NumSet>>,
    keep: usize,
    run_spans: u64,
    seg: SegmentOrdinal,
    num: Column<u64>,
    errors: Column<u64>,
    spans: Column<u64>,
    nums: Vec<u64>,
    best: BinaryHeap<(u64, u64, DocAddress)>,
    out: Group,
}

impl Collector for GroupRuns {
    type Fruit = Group;
    type Child = GroupSeg;
    fn for_segment(&self, seg: SegmentOrdinal, r: &SegmentReader) -> tantivy::Result<GroupSeg> {
        let ff = r.fast_fields();
        Ok(GroupSeg {
            skip: self.skip.clone(),
            keep: self.keep,
            run_spans: self.run_spans,
            seg,
            num: ff.u64(f::TRACE_NUM)?,
            errors: ff.u64(f::TR_ERROR_COUNT)?,
            spans: ff.u64(f::TR_SPAN_COUNT)?,
            nums: Vec::new(),
            best: BinaryHeap::new(),
            out: Group::default(),
        })
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<(Vec<u64>, Group)>) -> tantivy::Result<Group> {
        let mut out = Group::default();
        for (nums, g) in fruits {
            for n in nums {
                out.nums.insert(n);
            }
            out.both += g.both;
            out.failed += g.failed;
            out.long += g.long;
            out.picked.extend(g.picked);
        }
        out.count = out.nums.len;
        out.picked.sort_unstable_by_key(|p| (p.0, p.1));
        out.picked.truncate(self.keep);
        Ok(out)
    }
}

impl SegmentCollector for GroupSeg {
    type Fruit = (Vec<u64>, Group);
    fn collect(&mut self, doc: DocId, _: Relevance) {
        let Some(n) = self.num.first(doc) else { return };
        if self.skip.as_ref().is_some_and(|s| s.contains(n)) {
            self.out.both += 1;
            return;
        }
        self.nums.push(n);
        self.out.failed += u64::from(self.errors.first(doc).unwrap_or(0) > 0);
        if self.spans.first(doc).unwrap_or(0) > self.run_spans {
            self.out.long += 1;
            return;
        }
        let h = read::fold(n ^ 0x2545_F491_4F6C_DD1D, 0x9E37_79B9_7F4A_7C15);
        if self.best.len() < self.keep {
            self.best.push((h, n, DocAddress::new(self.seg, doc)));
        } else if self.best.peek().is_some_and(|worst| h < worst.0) {
            self.best.pop();
            self.best.push((h, n, DocAddress::new(self.seg, doc)));
        }
    }
    fn harvest(mut self) -> (Vec<u64>, Group) {
        self.out.picked = self.best.into_vec();
        (self.nums, self.out)
    }
}

impl WhyGroup {
    fn is_empty(&self) -> bool {
        // The default of every field: no condition.
        self.trace_ids.is_none()
            && self.root.is_none()
            && self.any_span.is_empty()
            && self.any_score.is_empty()
            && self.steps.is_empty()
            && serde_json::to_string(&self.filter).ok() == serde_json::to_string(&TraceFilter::default()).ok()
    }
}

impl Store {
    /// What do the runs of group A have that the runs of group B do not? (ANU-135; the rules: why.rs)
    ///
    /// Reads the spans of the runs of both groups as of one commit. An error: a wrong argument, or no run of a group
    /// could be read inside the time limit. A group with no run is not an error: the answer says so.
    pub fn why_traces(&self, q: &WhyQuery) -> Result<WhyAnswer> {
        self.why_traces_unless(q, &Arc::new(AtomicBool::new(false)))
    }

    /// `why_traces` that ends early once `gone` is true: nobody waits for the answer any more (the server: the client
    /// went away). What it gives then is an error or an answer that says what was not read.
    #[doc(hidden)]
    pub fn why_traces_unless(&self, q: &WhyQuery, gone: &Arc<AtomicBool>) -> Result<WhyAnswer> {
        let lim = LIMITS.with(Cell::get);
        let range = |v: Option<u64>, lo: u64, hi: u64, or: u64, what: &str| match v {
            Some(n) if n < lo || n > hi => Err(bad(format!("why: {what} must be {lo} to {hi}"))),
            v => Ok(v.unwrap_or(or)),
        };
        let limit = range(q.limit.map(|n| n as u64), 1, MAX_WHY_FACTS as u64, DEFAULT_WHY_FACTS as u64, "limit")? as usize;
        let keep = range(q.max_runs.map(|n| n as u64), 10, MAX_WHY_RUNS as u64, DEFAULT_WHY_RUNS as u64, "maxRuns")? as usize;
        let time = Duration::from_millis(range(q.time_limit_ms, 100, MAX_WHY_MS, DEFAULT_WHY_MS, "timeLimitMs")?);
        for (g, name) in [(Some(&q.a), "a"), (q.b.as_ref(), "b")] {
            let Some(g) = g else { continue };
            if g.is_empty() {
                return Err(bad(format!("why: the group {name} has no condition: give it a filter or traceIds")));
            }
            if g.trace_ids.as_ref().is_some_and(|v| v.len() > MAX_WHY_IDS) {
                return Err(bad(format!("why: at most {MAX_WHY_IDS} traceIds in a group")));
            }
            let conds = g.root.iter().chain(&g.any_span).chain(crate::steps::filters(&g.steps));
            check_levels([(Levels::Trace(&g.filter), 0)].into_iter().chain(conds.map(|c| (Levels::Span(c), 1))), "")?;
        }
        let _turn = turn(&Stop { until: Instant::now() + time, off: gone.clone() })?;
        // The time limit is for the work: the wait for other questions, at most as long, does not take from it.
        let began = Instant::now();
        let until = began + time;
        let stop = Stop { until, off: gone.clone() };
        let cpus = std::thread::available_parallelism().map_or(2, |n| n.get());
        let threads = if lim.threads > 0 { lim.threads } else { (cpus / 2).clamp(1, 8) };
        let (spans, ts, packs) = self.all();
        let at = crate::packs::At::new(&spans, &packs);
        let packed = !packs.is_empty();

        // The groups.
        let a = self.why_group(&at, &spans, &ts, &q.a, None, keep, &lim)?;
        let a_nums = Arc::new(a.nums.clone());
        let mostly_failed = a.failed * 5 >= a.count * 4 && a.count > 0;
        let (b, b_what) = match &q.b {
            Some(g) => (self.why_group(&at, &spans, &ts, g, Some(a_nums.clone()), keep, &lim)?, describe(g)),
            None if a.count == 0 => (Group::default(), "every other run".into()),
            None => {
                let (from, to) = time_range(&q.a.filter);
                let g = WhyGroup { filter: TraceFilter { from, to, has_error: mostly_failed.then_some(false), ..Default::default() }, ..Default::default() };
                let what = format!("every other run{}{}", if (from, to) == (None, None) { "" } else { " of the same time range" }, if mostly_failed { " that did not fail" } else { "" });
                (self.why_group(&at, &spans, &ts, &g, Some(a_nums), keep, &lim)?, what)
            }
        };
        let [an, bn] = names(q, &a, &b);
        let (an, bn) = (an.as_str(), bn.as_str());
        let mut out = WhyAnswer {
            summary: String::new(),
            errors: Vec::new(),
            facts: Vec::new(),
            nothing_else: false,
            not_looked_at: Vec::new(),
            notes: Vec::new(),
            compared: WhyCompare::Whole,
            a: WhyRuns { name: an.into(), what: describe(&q.a), runs: a.count, failed: a.failed, ..Default::default() },
            b: WhyRuns { name: bn.into(), what: b_what, runs: b.count, failed: b.failed, ..Default::default() },
            sample: String::new(),
            looked_at: LOOKED_AT.to_vec(),
            work: WhyWork { threads: threads as u64, ..Default::default() },
        };
        for (g, q, name) in [(&a, Some(&q.a), an), (&b, q.b.as_ref(), bn)] {
            if let Some(ids) = q.and_then(|q| q.trace_ids.as_ref()) {
                let mut ids: Vec<&String> = ids.iter().collect();
                ids.sort_unstable();
                ids.dedup();
                let missing = (ids.len() as u64).saturating_sub(g.count + g.both);
                if missing > 0 {
                    out.not_looked_at.push(format!("{} of the {} given for the {name} {} not in the store, or a condition of the group leaves {} out.", number(missing), many(ids.len() as u64, "trace id"), if missing == 1 { "is" } else { "are" }, if missing == 1 { "it" } else { "them" }));
                }
            }
            if g.both > 0 && q.is_some() {
                out.notes.push(format!("{} in both groups: counted with the {an} only.", many_are(g.both, "run")));
            }
            if g.long > 0 {
                out.not_looked_at.push(format!("{} of the {name} {} more than {} steps and {} not read.", number(g.long), if g.long == 1 { "has" } else { "have" }, number(lim.run_spans), if g.long == 1 { "was" } else { "were" }));
            }
        }
        if a.picked.is_empty() || b.picked.is_empty() {
            let which = if a.picked.is_empty() { an } else { bn };
            out.summary = format!("There are no {which} to compare. Nothing was compared.");
            out.sample = "Read no run.".into();
            out.not_looked_at.push(format!("Nothing was compared: there are no {which} to read."));
            out.work.ms = began.elapsed().as_millis() as u64;
            return Ok(out);
        }
        let cut = match q.compare {
            WhyCompare::Whole => false,
            WhyCompare::BeforeFailure => a.failed > 0,
            WhyCompare::Auto => mostly_failed && b.failed * 5 <= b.count,
        };
        if cut {
            out.compared = WhyCompare::BeforeFailure;
        }

        // The sample: the runs of both groups in one random order, so that each prefix of it is a fair part of both.
        let (pa, pb) = (self.why_runs(&ts, &a, true, lim.spans / 2)?, self.why_runs(&ts, &b, false, lim.spans / 2)?);
        let (na, nb) = (pa.len() as f64, pb.len() as f64);
        let mut runs: Vec<(f64, Run)> = pa.into_iter().enumerate().map(|(i, r)| ((i as f64 + 0.5) / na, r)).collect();
        runs.extend(pb.into_iter().enumerate().map(|(i, r)| ((i as f64 + 0.5) / nb, r)));
        runs.sort_by(|x, y| x.0.total_cmp(&y.0).then_with(|| y.1.a.cmp(&x.1.a)).then_with(|| x.1.num.cmp(&y.1.num)));
        let mut runs: Vec<Run> = runs.into_iter().map(|r| r.1).collect();

        // The spans of those runs, and the moment of the first failed step of each.
        let mut reader = Reader::new(self.fields, &spans, packs, self.owner_counts.clone());
        let by_num: HashMap<u64, u16> = runs.iter().enumerate().map(|(i, r)| (r.num, i as u16)).collect();
        let from = runs.iter().map(|r| r.start).min().unwrap_or(i64::MIN);
        out.work.spans_looked_at = reader.find(&by_num, from, threads)?;
        drop(by_num);
        reader.cut_at_failures(runs.len(), |r| cut && runs[r].a);

        // The texts, until the bounds.
        let mut found = Vec::new();
        let n = self.why_read(&reader, runs.len(), threads, &lim, &Stop { until: began + time.mul_f64(0.6), off: gone.clone() }, &mut found)?;
        if n < runs.len() {
            out.not_looked_at.push(format!("The time, text or memory limit of the question was reached: {} of {} picked runs were read.", number(n as u64), number(runs.len() as u64)));
            runs.truncate(n);
        }
        let read_a = runs.iter().filter(|r| r.a).count();
        (out.a.read, out.b.read) = (read_a as u64, (n - read_a) as u64);
        out.sample = sample_line(&out.a, &out.b);
        if out.a.read + a.long < out.a.runs || out.b.read + b.long < out.b.runs {
            out.not_looked_at.push(format!("A sample was read, not every run. {}", out.sample));
        }
        for f in &found {
            out.work.spans_read += f.spans;
            out.work.text_bytes += f.bytes;
            out.work.new_text_bytes += f.new_bytes;
        }
        if read_a == 0 || read_a == n {
            out.summary = format!("The runs that could be read are all {}. Nothing was compared.", if read_a == 0 { bn } else { an });
            out.work.ms = began.elapsed().as_millis() as u64;
            return Ok(out);
        }

        // What a fact must hold up against.
        let labels: Vec<bool> = runs.iter().map(|r| r.a).collect();
        let facts = score::Facts::new(n);
        let ceilings = (0..=n).map(|k| facts.ceiling(k, read_a, n)).collect();
        let lanes = n.div_ceil(64);
        let mut bench = Bench { n, a: read_a, spans: runs.iter().map(|r| r.spans).collect(), in_a: mine::bits_of((0..n).filter(|r| labels[*r]), lanes), facts, ceilings, strata: Vec::new() };
        self.why_strata(&runs, &labels, &mut bench, &mut out);

        // The things that the runs have, and those that separate the groups.
        let chunks = reader.chunk_table(&mut found);
        // A copy: the reader still needs its own numbers of the fields for the texts of the example runs.
        let (classes, classes_full) = {
            let c = reader.classes.lock().unwrap();
            (c.list.clone(), c.full)
        };
        let names = mine::field_names(&classes);
        let mut cut_orders = false;
        let mut steps = mine::steps(&bench, &mut found, &mut cut_orders);
        let places = mine::Places::new(&mut found, &classes, chunks.len(), n, threads)?;
        let held = reader.held.load(std::sync::atomic::Ordering::Relaxed);
        let room = (lim.memory_bytes / 4).max(1 << 20);
        let [mut words, errors] = mine::words(&bench, &places, &classes, &chunks, &found, threads, room, &stop)?;
        drop((places, chunks, found));
        out.work.memory_bytes = (held + room) as u64;
        let (pool_steps, pool_words) = (std::mem::take(&mut steps.pool), std::mem::take(&mut words.pool));
        let alone = steps.unpaired + words.unpaired;
        let (pairs, paired) = mine::pairs(&bench, pool_steps, pool_words, threads, &stop)?;
        out.work.things = steps.columns + words.columns + errors.columns;
        out.work.pairs = pairs.asked;
        self.why_left_out(&mut out, &bench, &[&steps, &words, &errors, &pairs], alone + pairs.unpaired, paired, cut_orders, classes_full);

        // The choice, and its words.
        let mut teller = Teller { reader: &reader, runs: &runs, bench: &bench, names: &names, threads, stop: &stop, texts: HashMap::new(), edges: 0, unsure: 0, along: 0 };
        let mut in_errors = errors.sets;
        let mut in_facts = words.sets;
        in_facts.extend(pairs.sets);
        // A value that the group A asks for is the question, not a fact.
        let asked = asked(&q.a);
        for s in steps.sets {
            let whats = s.whats.into_iter().filter(|w| !matches!(w, What::Value { key } if asked.contains(key)));
            let (failed, whats): (Vec<What>, Vec<What>) = whats.partition(|w| matches!(w, What::Failed { .. }));
            for (to, whats) in [(&mut in_errors, failed), (&mut in_facts, whats)] {
                if !whats.is_empty() {
                    to.push(Set { bits: s.bits.clone(), whats, ..s });
                }
            }
        }
        let (errors, more_errors) = teller.choose(in_errors, ERRORS)?;
        let (facts, more) = teller.choose(in_facts, limit)?;
        for (more, about) in [(more, ""), (more_errors, " about the errors")] {
            if more > 0 {
                let at_least = if more >= LOOK as u64 { "at least " } else { "" };
                out.not_looked_at.push(format!("There {} {at_least}{more} more fact{}{about} that the answer does not show.", if more == 1 { "is" } else { "are" }, if more == 1 { "" } else { "s" }));
            }
        }
        if teller.edges > 0 {
            out.not_looked_at.push(format!("{} made of a text that is shown (its words, or its last words with the next ones) {} not shown.", many(teller.edges, "thing"), if teller.edges == 1 { "is" } else { "are" }));
        }
        if teller.unsure > 0 {
            out.not_looked_at.push(format!("{} next to other facts could not be told apart from them and {} not shown.", many(teller.unsure, "thing"), if teller.unsure == 1 { "is" } else { "are" }));
        }
        if teller.along > 0 {
            let one = teller.along == 1;
            out.notes.push(format!("{} {} only together with a fact that is shown, and {} not shown.", many(teller.along, "weaker difference"), if one { "comes" } else { "come" }, if one { "is" } else { "are" }));
        }
        out.errors = teller.tell(&errors)?;
        out.facts = teller.tell(&facts)?;

        // The counts on every run, where the index has them.
        let every = out.a.read == out.a.runs && out.b.read == out.b.runs;
        if every {
            out.errors.iter_mut().chain(&mut out.facts).for_each(|f| f.all_runs = true);
        } else {
            let groups = [&a, &b];
            let mut recount = Recount { st: self, spans: &spans, packed, groups, runs: &runs, cut, cuts: None, stop: &stop };
            for (sets, facts, errors) in [(&errors, &mut out.errors, true), (&facts, &mut out.facts, false)] {
                for (c, fact) in sets.iter().zip(facts) {
                    if let Some([x, y]) = recount.of(fact, &c.bits, errors)? {
                        (fact.a, fact.b, fact.all_runs) = (WhyCount { with: x, of: a.count }, WhyCount { with: y, of: b.count }, true);
                    }
                }
            }
        }
        if !every && out.facts.iter().chain(&out.errors).next().is_some() && out.facts.iter().chain(&out.errors).all(|f| f.all_runs) {
            out.sample.push_str(" The facts shown were then counted on every run.");
        }
        out.nothing_else = out.not_looked_at.is_empty();
        out.summary = summary(&out);
        out.work.ms = began.elapsed().as_millis() as u64;
        Ok(out)
    }

    /// The runs of a group, and a sample of at most `keep` of them. `skip`: runs that are not of this group.
    fn why_group(&self, at: &crate::packs::At, spans: &Searcher, ts: &Searcher, g: &WhyGroup, skip: Option<Arc<NumSet>>, keep: usize, lim: &WhyLimits) -> Result<Group> {
        let steps = (!g.steps.is_empty()).then(|| crate::steps::Pattern::new(&g.steps)).transpose()?;
        let (_scope, _) = crate::fast::ask_scope(&self.scan.reader);
        let mut all = Vec::new();
        if let Some(ids) = &g.trace_ids {
            all.push(Plan::Q(self.in_ids(ids.iter().cloned().collect())));
        }
        self.plan_filter(at, &g.filter, &mut all)?;
        if let Some(root) = &g.root {
            self.plan_root(at, root, &mut all)?;
        }
        self.plan_spans(at, &g.any_span, &mut all)?;
        self.plan_scores(&g.any_score, &mut all);
        if let Some(p) = &steps {
            self.plan_steps(at, p, &mut all)?;
        }
        let Some(mut q) = self.resolve(spans, ts, Plan::All(all))? else { return Ok(Group::default()) };
        if let Some(p) = &steps {
            let found = self.check_steps(at, spans, ts, &*q, p)?;
            if found.is_empty() {
                return Ok(Group::default());
            }
            q = Box::new(BooleanQuery::intersection(vec![q, found.query()]));
        }
        self.run(ts, &*q, &GroupRuns { skip, keep, run_spans: lim.run_spans }, true)
    }

    /// The picked runs of a group with what their summaries say, by hash. At most `spans` spans together.
    fn why_runs(&self, ts: &Searcher, g: &Group, a: bool, spans: u64) -> Result<Vec<Run>> {
        struct Cols {
            id: Option<StrColumn>,
            user: Option<StrColumn>,
            name: Option<StrColumn>,
            start: Column<i64>,
            spans: Column<u64>,
        }
        let mut cols: HashMap<SegmentOrdinal, Cols> = HashMap::new();
        let mut out = Vec::with_capacity(g.picked.len());
        let mut total = 0;
        for &(_, num, at) in &g.picked {
            let c = match cols.entry(at.segment_ord) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    let ff = ts.segment_reader(at.segment_ord).fast_fields();
                    e.insert(Cols { id: ff.str(f::TRACE_ID)?, user: ff.str(f::TR_USER)?, name: ff.str(f::TR_NAME)?, start: ff.i64(f::TR_STARTED_AT)?, spans: ff.u64(f::TR_SPAN_COUNT)? })
                }
            };
            let text = |col: &Option<StrColumn>| -> Result<String> {
                let mut s = String::new();
                if let Some((col, ord)) = col.as_ref().and_then(|c| c.term_ords(at.doc_id).next().map(|o| (c, o))) {
                    col.ord_to_str(ord, &mut s)?;
                }
                Ok(s)
            };
            let n = c.spans.first(at.doc_id).unwrap_or(0);
            total += n;
            if total > spans && !out.is_empty() {
                break;
            }
            out.push(Run { num, a, trace_id: text(&c.id)?, start: c.start.first(at.doc_id).unwrap_or(0), spans: n, user: text(&c.user)?, name: text(&c.name)? });
        }
        Ok(out)
    }

    /// Reads the texts of the first runs, as many as the bounds let: a hundred first, run by run, and then as many as fit
    /// by what those cost. Gives the number of runs that were read whole.
    fn why_read(&self, reader: &Reader, runs: usize, threads: usize, lim: &WhyLimits, stop: &Stop, found: &mut Vec<read::Found>) -> Result<usize> {
        let began = Instant::now();
        let mut done = 0;
        while done < runs {
            let (bytes, held) = (found.iter().map(|f| f.bytes).sum::<u64>(), reader.held.load(std::sync::atomic::Ordering::Relaxed));
            let next = if done == 0 {
                100
            } else {
                // What is left of each bound, in runs, by what the runs so far took.
                let of = |left: f64, used: f64| left.max(0.0) / used.max(1.0) * done as f64 * 0.8;
                let time = stop.until.saturating_duration_since(Instant::now()).as_secs_f64() * 1e6;
                of(lim.text_bytes as f64 - bytes as f64, bytes as f64)
                    .min(of(lim.memory_bytes as f64 - held as f64, held as f64))
                    .min(of(time, began.elapsed().as_secs_f64() * 1e6)) as usize
            };
            if done > 0 && next < (runs - done).min(done / 10 + 1) {
                break;
            }
            let to = (done + next).min(runs);
            let run = |i: &u32| reader.rows[*i as usize].run as usize;
            let mut rows: Vec<u32> = (0..reader.rows.len() as u32).filter(|i| (done..to).contains(&run(i))).collect();
            if done == 0 {
                // One run after the other: when a bound ends this, the first of them were read whole. (Later ones go in
                // the order of the index, which unpacks each block once.)
                rows.sort_by_key(run);
            }
            let read = reader.read(&rows, threads, stop, lim.memory_bytes, found)?;
            if read < rows.len() {
                done = if done == 0 { run(&rows[read]) } else { done };
                break;
            }
            done = to;
        }
        if done == 0 {
            return Err(bad("why: the time or memory limit ended before the first runs were read. Ask with a longer timeLimitMs, or for groups with smaller runs".into()));
        }
        Ok(done)
    }

    /// Splits the runs by what is not a story: their length, user, day and name.
    fn why_strata(&self, runs: &[Run], labels: &[bool], bench: &mut Bench, out: &mut WhyAnswer) {
        let n = runs.len();
        let (an, bn) = (out.a.name.clone(), out.b.name.clone());
        let middle = |a: bool| {
            let mut v: Vec<u64> = runs.iter().filter(|r| r.a == a).map(|r| r.spans).collect();
            v.sort_unstable();
            v[v.len() / 2]
        };
        (out.a.steps, out.b.steps) = (middle(true), middle(false));
        let (la, lb) = (out.a.steps, out.b.steps);
        if la.max(lb) as f64 >= la.min(lb) as f64 * 1.25 {
            out.notes.push(format!("The {an} are {}: the middle one has {}, the middle one of the {bn} {}. Facts are compared between runs of about one length.", if la > lb { "longer" } else { "shorter" }, many(la, "step"), number(lb)));
        }
        let length = score::by_size(&bench.spans);
        fn codes<T: std::hash::Hash + Eq>(keys: impl Iterator<Item = T>) -> Vec<u32> {
            let mut seen = HashMap::new();
            keys.map(|k| {
                let next = seen.len() as u32;
                *seen.entry(k).or_insert(next)
            })
            .collect()
        }
        let user = codes(runs.iter().map(|r| r.user.as_str()));
        let day = codes(runs.iter().map(|r| r.start.div_euclid(86_400_000)));
        let name = codes(runs.iter().map(|r| r.name.as_str()));
        for (what, codes, note) in [
            ("length", length, format!("Most of the {an} have a length that none of the {bn} has, so a fact here can go with the length.")),
            ("user", user, format!("Most of the {an} are of users with none of the {bn}, so a fact here can go with the users.")),
            ("day", day, format!("Most of the {an} ran on days with none of the {bn}, so a fact here can go with the day.")),
            ("name", name, format!("Most of the {an} have a name that none of the {bn} has, so a fact here can go with the name.")),
        ] {
            let s = Strata::new(codes, labels);
            if s.count() < 2 {
                continue; // every run is alike in this
            }
            if s.mixed_a * 2 >= bench.a {
                bench.strata.push((what, s));
            } else if s.count() * 2 <= n {
                // Else nearly every run has one of its own (a user with one run): that says nothing about the groups.
                out.notes.push(note);
            }
        }
    }

    /// Says what the search left out, and what fell away.
    #[allow(clippy::too_many_arguments)]
    fn why_left_out(&self, out: &mut WhyAnswer, bench: &Bench, mined: &[&Mined], unpaired: u64, paired: usize, cut_orders: bool, classes_full: bool) {
        let not = &mut out.not_looked_at;
        if mined.iter().any(|m| m.stopped) {
            not.push("The time limit ended before every word, phrase and pair was looked at.".into());
        }
        let left: u64 = mined.iter().map(|m| m.left_out).sum();
        if left > 0 {
            not.push(format!("{} that separate the groups too were not looked at any further: the groups differ in very many things.", many(left, "weaker thing")));
        }
        if cut_orders {
            not.push(format!("Steps in an order: only the {} most common step names were compared.", mine::ORDER_NAMES));
        }
        if classes_full {
            not.push("There are too many tools or long attributes: the results of some tools were compared as outputs only.".into());
        }
        if unpaired > 0 {
            not.push(format!("Two things together: only the {} things that split the runs most evenly were paired.", number(paired as u64)));
        }
        // The smallest perfect fact that a few thousand questions leave standing.
        if bench.ceilings.iter().cloned().fold(0.0, f64::max) < (3_000.0 / score::ALPHA[1]).ln() {
            not.push(format!("The groups are too small to tell: {} and {}. Even a word in all of the first and in none of the second could be chance.", some(out.a.read, &out.a.name), some(out.b.read, &out.b.name)));
        }
        for (i, (what, _)) in bench.strata.iter().enumerate() {
            let n: u64 = mined.iter().map(|m| m.fell[i]).sum();
            if n > 0 {
                out.notes.push(format!("{} gone when only runs of the same {what} are compared. {} not shown.", many_are(n, "difference"), if n == 1 { "It is" } else { "They are" }));
            }
        }
    }
}

const LOOKED_AT: [&str; 8] = [
    "words and phrases of up to three words in inputs, outputs, errors and long attributes",
    "the same in the results of each tool",
    "the values of the fields and of the attributes",
    "the first step that failed",
    "steps in an order",
    "steps that ran again and again",
    "tokens and time of a run",
    "two of these together",
];

fn many_are(n: u64, one: &str) -> String {
    format!("{} {}", many(n, one), if n == 1 { "is" } else { "are" })
}

/// The time range that a filter asks for, also in its `and` (the short forms of the server put it there).
fn time_range(f: &TraceFilter) -> (Option<i64>, Option<i64>) {
    f.and.iter().map(time_range).fold((f.from, f.to), |(a, b), (c, d)| (a.max(c), b.into_iter().chain(d).min()))
}

/// The names of the fields that a filter asks for, also in its `and`. `hasError` in words.
fn fields_of(f: &TraceFilter, out: &mut Vec<String>) {
    let words = match f.has_error {
        Some(true) => Some("failed"),
        Some(false) => Some("did not fail"),
        None => None,
    };
    let plain = TraceFilter { from: None, to: None, has_error: None, and: Vec::new(), ..f.clone() };
    let fields = match serde_json::to_value(&plain) {
        Ok(Value::Object(o)) => o.into_iter().filter(|(_, v)| !(v.is_null() || v.as_array().is_some_and(Vec::is_empty))).map(|(k, _)| k).collect(),
        _ => Vec::new(),
    };
    for w in words.map(str::to_string).into_iter().chain(fields) {
        if !out.contains(&w) {
            out.push(w);
        }
    }
    f.and.iter().for_each(|f| fields_of(f, out));
}

/// The values that every run of a group has because the group asks for them (`value_key`).
fn asked(g: &WhyGroup) -> HashSet<u64> {
    fn of_run(f: &TraceFilter, out: &mut HashSet<u64>) {
        for (i, v) in [(0, &f.name), (3, &f.user_id), (4, &f.service), (5, &f.environment), (6, &f.tag)] {
            out.extend(v.as_ref().map(|v| value_key(VALUES[i], v)));
        }
        f.root.iter().chain(&f.any_span).for_each(|f| of_span(f, out));
        f.and.iter().for_each(|f| of_run(f, out));
    }
    fn of_span(f: &Filter, out: &mut HashSet<u64>) {
        for (i, v) in [(0, &f.name), (1, &f.kind), (2, &f.model), (3, &f.user_id), (4, &f.service), (5, &f.environment), (6, &f.tag)] {
            out.extend(v.as_ref().map(|v| value_key(VALUES[i], v)));
        }
        out.extend(f.attributes.iter().filter_map(|(path, v)| Some(value_key(&format!("attributes.{path}"), v.as_str()?))));
        f.and.iter().for_each(|f| of_span(f, out));
    }
    let mut out = HashSet::new();
    of_run(&g.filter, &mut out);
    g.root.iter().chain(&g.any_span).chain(crate::steps::filters(&g.steps)).for_each(|f| of_span(f, &mut out));
    out
}

/// The conditions of a group in words: which fields it names, never their values (a filter can be long):
/// `runs that failed, by service and tag, in a time range`.
fn describe(g: &WhyGroup) -> String {
    let mut fields = Vec::new();
    fields_of(&g.filter, &mut fields);
    for (there, name) in [(g.root.is_some(), "root"), (!g.any_span.is_empty(), "anySpan"), (!g.any_score.is_empty(), "anyScore"), (!g.steps.is_empty(), "steps")] {
        if there && !fields.iter().any(|f| f == name) {
            fields.push(name.into());
        }
    }
    let has = |w: &str| fields.iter().any(|f| f == w);
    let mut parts = vec![match (has("failed"), has("did not fail")) {
        (true, false) => "runs that failed".to_string(),
        (false, true) => "runs that did not fail".to_string(),
        _ => "runs".to_string(),
    }];
    if let Some(ids) = &g.trace_ids {
        parts.push(format!("of {}", many(ids.len() as u64, "trace id")));
    }
    fields.retain(|f| f != "failed" && f != "did not fail");
    if let Some((last, rest)) = fields.split_last() {
        parts.push(if rest.is_empty() { format!("by {last}") } else { format!("by {} and {last}", rest.join(", ")) });
    }
    if time_range(&g.filter) != (None, None) {
        parts.push("in a time range".into());
    }
    parts.join(", ")
}

/// "3 failed runs", "1 run with the tag "v2"".
fn some(n: u64, name: &str) -> String {
    format!("{} {}", number(n), if n == 1 { name.replacen("runs", "run", 1) } else { name.to_string() })
}

fn sample_line(a: &WhyRuns, b: &WhyRuns) -> String {
    if a.read == a.runs && b.read == b.runs {
        return format!("Read every run: {} and {}.", some(a.runs, &a.name), some(b.runs, &b.name));
    }
    let one = |r: &WhyRuns| {
        if r.read == r.runs {
            return format!("all {}", some(r.runs, &r.name));
        }
        // Never "100%" for a part, and never "0%".
        let share = r.read as f64 * 100.0 / r.runs.max(1) as f64;
        let share = if share < 1.0 { "less than 1%".into() } else { format!("{:.0}%", share.min(99.0)) };
        format!("{} of {} ({share})", number(r.read), some(r.runs, &r.name))
    };
    format!("Counted on {} and {}, a fixed random sample.", one(a), one(b))
}

fn counts(f: &WhyFact, a: &WhyRuns, b: &WhyRuns) -> String {
    format!("{} of {}, {} of {}", number(f.a.with), some(f.a.of, &a.name), number(f.b.with), some(f.b.of, &b.name))
}

fn summary(a: &WhyAnswer) -> String {
    let before = a.compared == WhyCompare::BeforeFailure;
    let (an, bn) = (&a.a.name, &a.b.name);
    let mut out = match a.facts.first() {
        Some(f) => {
            let n = a.facts.len();
            format!(
                "{} the {an} have and the {bn} do not{}. The surest: {} ({}).",
                if n == 1 { "One thing that".to_string() } else { format!("{n} things that") },
                if before { ", from before the first failed step" } else { "" },
                f.fact,
                counts(f, &a.a, &a.b)
            )
        }
        None => format!("Nothing that was compared separates the {an} from the {bn}{}.", if before { " before the first failed step" } else { "" }),
    };
    if let Some(e) = a.errors.first() {
        out.push_str(&format!(" How the {an} fail: {} ({}).", e.fact, counts(e, &a.a, &a.b)));
    }
    out
}

/// What the sentences of the answer call the runs of each group. `failed runs` and `good runs` when all runs of one
/// group failed and none of the other; else by the one condition of the group (`runs with the tag "v2"`); else the
/// first and the second group, as they stand in the question. Always with the word `runs` (`some`).
fn names(q: &WhyQuery, a: &Group, b: &Group) -> [String; 2] {
    let wants = |g: &WhyGroup, failed: bool| {
        let mut f = Vec::new();
        fields_of(&g.filter, &mut f);
        f.iter().any(|f| f == if failed { "failed" } else { "did not fail" })
    };
    let failed = |g: &Group, q: Option<&WhyGroup>| if g.count > 0 { g.failed == g.count } else { q.is_some_and(|q| wants(q, true)) };
    let good = |g: &Group, q: Option<&WhyGroup>| if g.count > 0 { g.failed == 0 } else { q.is_none_or(|q| wants(q, false)) };
    if failed(a, Some(&q.a)) && good(b, q.b.as_ref()) {
        return ["failed runs".into(), "good runs".into()];
    }
    if good(a, Some(&q.a)) && q.b.as_ref().is_some_and(|g| failed(b, Some(g))) {
        return ["good runs".into(), "failed runs".into()];
    }
    let an = name_of(&q.a).unwrap_or_else(|| "runs of the first group".into());
    match &q.b {
        None => [an, "other runs".into()],
        Some(g) => match name_of(g) {
            Some(bn) if bn != an => [an, bn],
            Some(_) => ["runs of the first group".into(), "runs of the second group".into()],
            None => [an, "runs of the second group".into()],
        },
    }
}

/// The name of a group with one condition (a time range is none). None: it has more, or another kind.
fn name_of(g: &WhyGroup) -> Option<String> {
    /// The conditions of a filter, also of its `and` and of a single `anySpan`.
    fn walk(v: Value, out: &mut Vec<(String, Value)>) {
        let Value::Object(o) = v else { return };
        for (k, v) in o {
            match (k.as_str(), v) {
                ("from" | "to", _) | (_, Value::Null) => {}
                (_, Value::Array(a)) if a.is_empty() => {}
                ("and", Value::Array(a)) => a.into_iter().for_each(|v| walk(v, out)),
                ("anySpan", Value::Array(mut a)) if a.len() == 1 => walk(a.remove(0), out),
                (_, v) => out.push((k, v)),
            }
        }
    }
    if g.trace_ids.is_some() || g.root.is_some() || !g.any_score.is_empty() || !g.steps.is_empty() {
        return None;
    }
    let mut all = Vec::new();
    walk(serde_json::to_value(&g.filter).ok()?, &mut all);
    walk(serde_json::json!({ "anySpan": serde_json::to_value(&g.any_span).ok()? }), &mut all);
    let [(key, value)] = &all[..] else { return None };
    if let ("hasError", Value::Bool(failed)) = (key.as_str(), value) {
        return Some(if *failed { "failed runs" } else { "good runs" }.into());
    }
    let Value::String(value) = value else { return None };
    let with = match key.as_str() {
        "tag" => "with the tag",
        "service" => "of the service",
        "environment" => "of the environment",
        "userId" => "of the user",
        "sessionId" => "of the session",
        "name" => "with the name",
        "model" => "with the model",
        _ => return None,
    };
    (value.chars().count() <= 60).then(|| format!("runs {with} {value:?}"))
}

/// A fact that was chosen.
struct Chosen {
    bits: Box<[u64]>,
    k: usize,
    x: usize,
    /// What is told: the name of the set that says most first, then the rest of exactly these runs.
    whats: Vec<What>,
    /// Every phrase of the fact as a key (with its field): also of the sets with nearly the same runs.
    phrases: HashSet<u64>,
    /// Every word and phrase inside the text of the fact, in an example run (`parts`): more runs can have them.
    parts: Option<HashSet<u64>>,
    inside: Option<usize>,
    folded: u64,
}

/// The texts of an example run, split into words.
struct Split {
    field: u16,
    span: usize,
    words: Vec<u64>,
    /// For each position: its place in `words`, and its bytes in the text.
    at: Vec<(usize, usize, usize)>,
}

/// The texts of an example run.
struct Told {
    spans: Vec<SpanTexts>,
    texts: Vec<Split>,
}

/// Chooses the facts and puts them into words, with the texts of a few example runs.
struct Teller<'t, 'a> {
    reader: &'t Reader<'a>,
    runs: &'t [Run],
    bench: &'t Bench,
    names: &'t [String],
    threads: usize,
    stop: &'t Stop,
    texts: HashMap<u16, Arc<Told>>,
    /// Phrases on the edge of a text that is a fact.
    edges: u64,
    /// Things that could not be told from a fact.
    unsure: u64,
    /// Things that separate the groups in all runs, and surely less next to a fact that was chosen before them.
    along: u64,
}

/// Most example runs that are read to tell the edge of a text from a new thing.
const ASKS: usize = 200;
/// The example runs of one such question, in rounds.
const EXAMPLES: [usize; 3] = [4, 16, 64];
/// A set goes with a fact when it separates the groups next to it this many spreads less than it would by itself: that
/// happens to one in a hundred sets that have nothing to do with the fact.
const SURELY_LESS: f64 = 2.33;
/// One in a hundred (nats): a sign, but no proof when thousands of things are asked.
const SOME_SIGN: f64 = 4.6;
/// What the runs must reach that have a part of the text of a fact in another place (nats). Less than the bar of all
/// things: here only the words of that text are asked.
const ALONE: f64 = 11.5;

impl Teller<'_, '_> {
    /// The key of a phrase in a field.
    fn key(&self, field: u16, gram: u64) -> u64 {
        join(gram, hash(self.names[field as usize].as_bytes()))
    }

    /// The field that a text of this field counts for too: the result of a tool is an output, the words of a user are an
    /// input.
    fn also(&self, field: u16) -> Option<u16> {
        let name = (field > ERROR).then(|| self.names[field as usize].as_str())?;
        if name == mine::BY_USER {
            Some(INPUT)
        } else {
            name.starts_with("toolResult:").then_some(OUTPUT)
        }
    }

    /// Does a text of the field `text` count for the field `field`? (Two numbers can have one name: `BY_USER`.)
    fn counts_for(&self, text: u16, field: u16) -> bool {
        text == field || self.also(text) == Some(field) || self.names[text as usize] == self.names[field as usize]
    }

    /// Is this phrase of a text of `field` one of `phrases`?
    fn is_in(&self, phrases: &HashSet<u64>, field: u16, gram: u64) -> bool {
        phrases.contains(&self.key(field, gram)) || self.also(field).is_some_and(|f| phrases.contains(&self.key(f, gram)))
    }

    fn phrases<'w>(&'w self, whats: &'w [What]) -> impl Iterator<Item = u64> + 'w {
        whats.iter().filter_map(|w| match w {
            What::Words { field, len, words, .. } => Some(self.key(*field, mine::gram(&words[..*len as usize]))),
            _ => None,
        })
    }

    /// The words and phrases inside the text of a fact: in its first run of A, the places that its phrases cover.
    fn parts(&mut self, c: &Chosen) -> Result<HashSet<u64>> {
        let mut out = HashSet::new();
        let Some(run) = ones(&c.bits).find(|r| self.runs[*r].a && !c.phrases.is_empty() && !self.stop.now()) else { return Ok(out) };
        let told = self.told(run)?;
        for t in &told.texts {
            let mut text = vec![false; t.words.len()];
            let place = |at| t.at.partition_point(|x| x.0 < at);
            mine::grams(&t.words, t.words.len(), &mut |l, g, at, _| {
                if self.is_in(&c.phrases, t.field, g) {
                    text[place(at)..][..l as usize].fill(true);
                }
            });
            mine::grams(&t.words, t.words.len(), &mut |l, g, at, _| {
                if text[place(at)..][..l as usize].iter().all(|x| *x) {
                    out.insert(self.key(t.field, g));
                    out.extend(self.also(t.field).map(|f| self.key(f, g)));
                }
            });
        }
        Ok(out)
    }

    /// Is this thing a fact that was chosen, or a part of its text?
    fn is_told(&mut self, w: &What, c: &mut Chosen) -> Result<bool> {
        let What::Words { field, len, words, .. } = w else { return Ok(c.whats.iter().any(|x| x == w || x.same_measure(w))) };
        if c.parts.is_none() {
            c.parts = Some(self.parts(c)?);
        }
        Ok(c.parts.as_ref().is_some_and(|p| self.is_in(p, *field, mine::gram(&words[..*len as usize]))))
    }

    /// When a set is only two things together, and one of them is always a fact that was chosen, and the other one is a
    /// part of it too or a difference by itself (`single`): that fact.
    fn alone(&mut self, s: &Set, single: &HashSet<&What>, chosen: &mut [Chosen]) -> Result<Option<usize>> {
        let mut fact = None;
        'pairs: for w in &s.whats {
            let What::Both(x, y) = w else { return Ok(None) };
            for (i, c) in chosen.iter_mut().enumerate() {
                let (a, b) = (self.is_told(x, c)?, self.is_told(y, c)?);
                if a && (b || single.contains(&**y)) || b && single.contains(&**x) {
                    fact.get_or_insert(i);
                    continue 'pairs;
                }
            }
            return Ok(None);
        }
        Ok(fact)
    }

    /// The facts to show, the surest first, and how many more there are.
    ///
    /// Each set of runs is taken in the order of its score, against each one that was taken before (`c`):
    /// - nearly the same runs (nine of ten of both together, or nine of ten of its own and about as many): the same
    ///   fact. So a fact inside another one always has clearly fewer runs;
    /// - another limit of the same measure (more than 5 and more than 9 seconds), also with a second thing next to it:
    ///   the same fact, the surest limit;
    /// - it separates the groups among the runs with `c`, among those with none, or in both together (`beside`): a
    ///   fact of its own;
    /// - it surely separates them less there: it goes with `c` and is not shown. When nearly all its runs have `c`, that
    ///   is no surprise: it is shown when it is the surer sign inside `c`, or when no run of B can tell, as a defect
    ///   behind a release (`is_more`);
    /// - those runs cannot tell, as a release that every run of A has and few of B: it is shown, when it is no part of
    ///   the text of `c` (`edge`).
    ///
    /// And the runs with any of the facts are asked together as one `c`: an error word of two kinds of failure.
    ///
    /// Two things together are no fact when one of them is told by a fact that was chosen, and the other one is a difference
    /// by itself or told by it too.
    ///
    /// A set that would be taken waits for a purer one in nearly the same runs of A (`purer`), and is asked again after it.
    fn choose(&mut self, mut sets: Vec<Set>, limit: usize) -> Result<(Vec<Chosen>, u64)> {
        // One entry for each set of runs: words, values and steps were tested apart.
        let mut by: HashMap<Box<[u64]>, usize> = HashMap::new();
        let mut one: Vec<Set> = Vec::with_capacity(sets.len());
        for s in sets.drain(..) {
            match by.get(&s.bits) {
                Some(&i) => {
                    if s.score - s.bar > one[i].score - one[i].bar {
                        (one[i].score, one[i].bar) = (s.score, s.bar);
                    }
                    one[i].whats.extend(s.whats);
                }
                None => {
                    by.insert(s.bits.clone(), one.len());
                    one.push(s);
                }
            }
        }
        drop(by);
        for s in &mut one {
            s.whats.sort_by_key(What::rank);
        }
        one.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.whats[0].rank().cmp(&b.whats[0].rank())));
        let mut chosen: Vec<Chosen> = Vec::new();
        let mut asks = 0;
        let single: HashSet<&What> = one.iter().flat_map(|s| &s.whats).filter(|w| !matches!(w, What::Both(..))).collect();
        let pure: Vec<f64> = one.iter().map(|s| self.bench.facts.exact(s.x, s.k, self.bench.a, self.bench.n)).collect();
        let mut left: VecDeque<usize> = (0..one.len()).collect();
        let mut waited = vec![false; one.len()];
        'sets: while chosen.len() < LOOK {
            let Some(at) = left.pop_front() else { break };
            let s = &one[at];
            let mut inside: Option<usize> = None;
            for (i, c) in chosen.iter().enumerate() {
                let both = overlap(&s.bits, &c.bits);
                let within = both * 10 >= s.k * 9;
                let same = both * 10 >= (s.k + c.k - both) * 9 || within && s.k * 10 > c.k * 9;
                if same || s.whats.iter().all(|w| c.whats.iter().any(|x| w.same_measure(x))) {
                    let more: Vec<u64> = self.phrases(&s.whats).collect();
                    chosen[i].phrases.extend(more);
                    chosen[i].folded += s.whats.len() as u64;
                    continue 'sets;
                }
                if within && inside.is_none_or(|j| c.k < chosen[j].k) {
                    inside = Some(i);
                }
            }
            // A fact that was chosen together with a thing that is a difference by itself: that thing is asked alone.
            if let Some(i) = self.alone(s, &single, &mut chosen)? {
                chosen[i].folded += s.whats.len() as u64;
                continue;
            }
            // The facts whose runs cannot tell: is it a part of their text?
            let mut ask = Vec::new();
            let mut others = vec![0u64; self.bench.lanes()]; // the runs with a fact that it is not inside of
            let mut next_to = 0;
            for (i, c) in chosen.iter().enumerate() {
                let within = overlap(&s.bits, &c.bits) * 10 >= s.k * 9;
                if !within {
                    others.iter_mut().zip(&c.bits).for_each(|(o, b)| *o |= b);
                    next_to += 1;
                }
                match self.beside(s, &c.bits) {
                    Beside::Holds => {}
                    Beside::CannotTell => ask.push(i),
                    Beside::Less if !within => {
                        self.along += 1;
                        chosen[i].folded += s.whats.len() as u64;
                        continue 'sets;
                    }
                    Beside::Less if inside == Some(i) => match self.is_more(s, c) {
                        Some(true) => {}
                        None => ask.push(i),
                        Some(false) => {
                            chosen[i].folded += s.whats.len() as u64;
                            continue 'sets;
                        }
                    },
                    Beside::Less => {}
                }
            }
            if next_to > 1 && matches!(self.beside(s, &others), Beside::Less) {
                self.along += 1;
                continue;
            }
            for i in ask {
                match self.edge(s, &chosen[i], &mut asks)? {
                    Edge::New => continue,
                    Edge::Longer => chosen[i].folded += s.whats.len() as u64,
                    Edge::Edge => self.edges += 1,
                    Edge::Unsure => self.unsure += 1,
                }
                continue 'sets;
            }
            if !std::mem::replace(&mut waited[at], true) {
                if let Some(first) = self.purer(&one, &pure, &left, at).and_then(|i| left.remove(i)) {
                    left.push_front(at);
                    left.push_front(first);
                    continue;
                }
            }
            let phrases = self.phrases(&s.whats).collect();
            chosen.push(Chosen { bits: s.bits.clone(), k: s.k, x: s.x, whats: s.whats.clone(), phrases, parts: None, inside, folded: 0 });
        }
        // What is shown: not more than a few inside one fact while other facts wait.
        let mut show: Vec<usize> = Vec::new();
        let mut in_it = vec![0; chosen.len()];
        for (i, c) in chosen.iter().enumerate() {
            if let Some(p) = c.inside {
                in_it[p] += 1;
                if in_it[p] > INSIDE {
                    continue;
                }
            }
            show.push(i);
        }
        show.truncate(limit);
        for i in 0..chosen.len() {
            if show.len() < limit && !show.contains(&i) {
                show.push(i);
            }
        }
        show.sort_unstable();
        let more = (chosen.len() - show.len()) as u64 + if left.is_empty() { 0 } else { LOOK as u64 };
        let mut out: Vec<Chosen> = Vec::with_capacity(show.len());
        for (i, mut c) in chosen.into_iter().enumerate() {
            if show.contains(&i) {
                c.inside = c.inside.and_then(|p| show.iter().position(|s| *s == p));
                out.push(c);
            }
        }
        Ok((out, more))
    }

    /// The set that goes before the one that is to be taken (its place in `left`): nearly the same runs of A have it, and
    /// it separates the groups better, when only the numbers of runs are asked. A score says less: in a small group with
    /// few users, many sets reach one highest score, and a word of a new prompt that some runs of B have by chance would
    /// be the fact in place of the prompt. A long text also goes before a word of it, or two, that one more run of A has.
    fn purer(&self, one: &[Set], pure: &[f64], left: &VecDeque<usize>, at: usize) -> Option<usize> {
        let s = &one[at];
        let word = |w: &What| matches!(w, What::Words { .. });
        // Is the first one a long text, and the other one only a word or two?
        let text = |t: &Set, s: &Set| {
            let words = |w: &What| word(w) || matches!(w, What::Both(x, y) if word(x) && word(y));
            let many = 10 * s.whats.len();
            t.whats.len() >= many && t.whats.iter().filter(|w| word(w)).count() >= many && s.whats.iter().all(words)
        };
        let near = |both: usize, t: &Set| both * 10 >= (s.x + t.x - both) * 9;
        left.iter()
            .enumerate()
            .filter_map(|(place, &i)| {
                let t = &one[i];
                let long = text(t, s) && t.k - t.x <= s.k - s.x;
                if !(long || pure[i] > pure[at] && !text(s, t)) || matches!(t.whats[0], What::Both(..)) || !near(s.x.min(t.x), t) {
                    return None;
                }
                let both = s.bits.iter().zip(&t.bits).zip(self.bench.in_a.iter()).map(|((s, t), a)| (s & t & a).count_ones() as usize).sum();
                near(both, t).then_some((place, long, pure[i]))
            })
            .max_by(|x, y| x.1.cmp(&y.1).then_with(|| x.2.total_cmp(&y.2)).then_with(|| y.0.cmp(&x.0)))
            .map(|x| x.0)
    }

    /// What do the runs say about a set next to a fact (`c`: the runs that have it)? The runs with the fact are compared
    /// with each other, and so are those without it. A set that has nothing to do with the fact separates A and B there
    /// as it does in all runs; a set that only goes with the fact does not.
    fn beside(&self, s: &Set, c: &[u64]) -> Beside {
        let b = self.bench;
        let x = s.bits.iter().zip(c).zip(b.in_a.iter()).map(|((s, c), a)| (s & c & a).count_ones() as usize).sum::<usize>();
        let (k, ca, cn) = (overlap(&s.bits, c), overlap(c, &b.in_a), weight(c));
        let (share_a, share_b) = (s.x as f64 / b.a as f64, (s.k - s.x) as f64 / (b.n - b.a) as f64);
        // Over the parts with runs of both groups: the runs of A that have it, all that have it, how many of A that
        // would be by chance; how many more there are than that, how many more it would be if the set had nothing to do
        // with the fact, and the spread of that number.
        let (mut hits, mut of, mut chance, mut usual, mut spread) = (0, 0, 0.0, 0.0, 0.0);
        for (x, k, a, n) in [(x, k, ca, cn), (s.x - x, s.k - k, b.a - ca, b.n - cn)] {
            if a == 0 || a == n {
                continue;
            }
            if b.facts.exact(x, k, a, n) >= s.bar {
                return Beside::Holds;
            }
            let (of_a, of_b) = (a as f64 / n as f64, (n - a) as f64 / n as f64);
            (hits, of, chance) = (hits + x, of + k, chance + k as f64 * of_a);
            usual += a as f64 * of_b * (share_a - share_b);
            spread += a as f64 * of_b * of_b * share_a * (1.0 - share_a) + (n - a) as f64 * of_a * of_a * share_b * (1.0 - share_b);
        }
        if score::bound(hits, of, chance) >= s.bar {
            Beside::Holds
        } else if hits as f64 - chance + 0.5 < usual - SURELY_LESS * spread.sqrt() {
            Beside::Less
        } else {
            Beside::CannotTell
        }
    }

    /// A set whose runs have (nearly) all the fact `c`: is it a surer sign than `c`, among the runs with `c`? None: too
    /// few runs of B have `c` to tell.
    fn is_more(&mut self, s: &Set, c: &Chosen) -> Option<bool> {
        let x = s.bits.iter().zip(&c.bits).zip(self.bench.in_a.iter()).map(|((s, c), a)| (s & c & a).count_ones() as usize).sum::<usize>();
        let (k, ca) = (overlap(&s.bits, &c.bits), overlap(&c.bits, &self.bench.in_a));
        let sure = self.bench.facts.exact(x, k, ca, c.k);
        // The runs of B that it would have there if it said nothing new.
        let expected = k as f64 * (c.k - ca) as f64 / c.k as f64;
        if sure >= s.bar {
            Some(true)
        } else if expected < 3.0 {
            None
        } else {
            // A sign that it is more, but not a sure one: the answer says that something was left out.
            self.unsure += u64::from(sure >= SOME_SIGN);
            Some(false)
        }
    }

    /// Is a set next to the fact `c` a new thing, or a part of the text of `c`, also with the words next to it? Such a
    /// part is in every run with the fact. So only the runs count that have it in a free place, where no phrase of the
    /// fact touches it. Their share comes from example runs.
    fn edge(&mut self, s: &Set, c: &Chosen, asks: &mut usize) -> Result<Edge> {
        let both = overlap(&s.bits, &c.bits);
        let mut examples: Vec<usize> = ones(&s.bits).filter(|r| self.runs[*r].a && c.bits[*r / 64] >> (*r % 64) & 1 == 1).collect();
        examples.sort_by_key(|r| !self.texts.contains_key(&(*r as u16)));
        let (bench, inside) = (self.bench, examples.len());
        // Does it separate the groups with only this share of its runs of A that have the fact?
        let alone = |share: f64| {
            let x = s.x - inside + (inside as f64 * share) as usize;
            bench.facts.exact(x, s.k - s.x + x, bench.a, bench.n) >= s.bar.min(ALONE)
        };
        let mut result = Edge::Longer;
        'whats: for w in &s.whats {
            let pair = match w {
                What::Both(x, y) => vec![&**x, &**y],
                w => vec![w],
            };
            let mut ask: Vec<(u16, usize, &[u64])> = Vec::new();
            let (mut skip, mut on_edge) = (false, false);
            for w in &pair {
                let What::Words { field, len, words, natural } = w else { continue };
                let len = *len as usize;
                let wide = self.also(*field);
                skip |= !natural && s.whats.iter().any(|w| matches!(w, What::Words { natural: true, .. }));
                // The fact says it of every input (or output), this set of some of them.
                skip |= wide.is_some_and(|f| c.phrases.contains(&self.key(f, mine::gram(&words[..len]))));
                // It has words of the fact, and others.
                let parts = (1..len).flat_map(|l| (0..=len - l).map(move |i| (i, l)));
                on_edge |= parts.into_iter().any(|(i, l)| self.is_in(&c.phrases, *field, mine::gram(&words[i..i + l])));
                // A word that clearly not all runs with the fact have is no word of its text. In a narrower field it can
                // be one: the new text of a release has common words, and where a user wrote it they are rare.
                if len > 1 || wide.is_some() || both * 10 >= c.k * 9 {
                    ask.push((*field, len, &words[..len]));
                }
            }
            if skip || on_edge {
                result = match result {
                    Edge::Unsure => Edge::Unsure,
                    _ if on_edge || pair.len() > 1 => Edge::Edge,
                    r => r,
                };
                continue;
            }
            if ask.is_empty() || c.phrases.is_empty() {
                return Ok(Edge::New);
            }
            if examples.is_empty() {
                return Ok(Edge::New);
            }
            let (mut free, mut seen) = (0, 0);
            for round in EXAMPLES {
                if self.stop.now() {
                    return Ok(Edge::Unsure);
                }
                let some = &examples[seen.min(examples.len())..round.min(examples.len())];
                let new = some.iter().filter(|r| !self.texts.contains_key(&(**r as u16))).count();
                if new > 0 && *asks + new > ASKS {
                    return Ok(Edge::Unsure);
                }
                *asks += new;
                self.load(some)?;
                for &r in some {
                    let told = self.told(r)?;
                    free += usize::from(ask.iter().all(|(field, len, words)| self.is_free(&told, *field, *len, mine::gram(words), c)));
                    seen += 1;
                }
                // All of them were read, or it is the least share that those that were not read let.
                let least = if seen == examples.len() { free as f64 / seen as f64 } else { score::at_least(free, seen) };
                if alone(least) {
                    return Ok(Edge::New);
                }
                if !alone(free as f64 / seen as f64) {
                    result = if matches!(result, Edge::Unsure) { Edge::Unsure } else { Edge::Edge };
                    continue 'whats;
                }
            }
            result = Edge::Unsure;
        }
        Ok(result)
    }

    /// Has a run this phrase in a place that no phrase of the fact touches?
    fn is_free(&self, told: &Told, field: u16, len: usize, gram: u64, c: &Chosen) -> bool {
        told.texts.iter().filter(|t| self.counts_for(t.field, field)).any(|t| {
            let spans = |want: &dyn Fn(u8, u64) -> bool| {
                let mut v = Vec::new();
                mine::grams(&t.words, t.words.len(), &mut |l, g, at, _| {
                    if want(l, g) {
                        let p = t.at.partition_point(|x| x.0 < at);
                        v.push((p, p + l as usize));
                    }
                });
                v
            };
            let mine = spans(&|l, g| l as usize == len && g == gram);
            if mine.is_empty() {
                return false;
            }
            let theirs = spans(&|_, g| self.is_in(&c.phrases, field, g) || self.is_in(&c.phrases, t.field, g));
            mine.iter().any(|m| !theirs.iter().any(|o| o.0 < m.1 && m.0 < o.1))
        })
    }

    /// The texts of an example run.
    fn told(&mut self, run: usize) -> Result<Arc<Told>> {
        self.load(&[run])?;
        Ok(self.texts[&(run as u16)].clone())
    }

    /// Reads the texts of example runs, all of them at once: `told` finds them.
    fn load(&mut self, runs: &[usize]) -> Result<()> {
        let mut runs: Vec<u16> = runs.iter().map(|r| *r as u16).collect();
        runs.sort_unstable();
        runs.dedup();
        if self.texts.len() + runs.len() > 64 {
            self.texts.retain(|r, _| runs.contains(r));
        }
        runs.retain(|r| !self.texts.contains_key(r));
        if runs.is_empty() {
            return Ok(());
        }
        let read = self.reader.texts_of(&runs, self.threads, |analyzer, s| {
            s.texts
                .iter()
                .map(|(field, t)| {
                    let mut split = Split { field: *field, span: 0, words: Vec::new(), at: Vec::new() };
                    read::split_at(analyzer, t, &mut split.words, &mut split.at);
                    split
                })
                .collect::<Vec<_>>()
        })?;
        for (run, all) in runs.into_iter().zip(read) {
            let mut told = Told { spans: Vec::with_capacity(all.len()), texts: Vec::new() };
            for (span, (s, splits)) in all.into_iter().enumerate() {
                told.spans.push(s);
                told.texts.extend(splits.into_iter().map(|x| Split { span, ..x }));
            }
            self.texts.insert(run, Arc::new(told));
        }
        Ok(())
    }

    fn tell(&mut self, chosen: &[Chosen]) -> Result<Vec<WhyFact>> {
        let mut out = Vec::with_capacity(chosen.len());
        let examples: Vec<Vec<usize>> = chosen.iter().map(|c| ones(&c.bits).filter(|r| self.runs[*r].a).take(2).collect()).collect();
        self.load(&examples.concat())?;
        for (c, runs) in chosen.iter().zip(examples) {
            let first = self.told(runs[0])?;
            let lead = self.lead(&first, c);
            let (mut parts, mut examples) = (Vec::new(), Vec::new());
            let both = match &lead {
                What::Both(x, y) => vec![(**x).clone(), (**y).clone()],
                w => vec![w.clone()],
            };
            for w in &both {
                let Some((part, _)) = self.part(&first, w, (both.len() == 1).then_some(&c.phrases)) else {
                    return Err(Error::Io(std::io::Error::other("why: a thing that was counted in a run is not in it")));
                };
                parts.push(part);
            }
            for &r in &runs {
                let told = self.told(r)?;
                examples.push(WhyExample { trace_id: self.runs[r].trace_id.clone(), span_id: self.part(&told, &both[0], None).and_then(|p| p.1) });
            }
            // Other things in exactly these runs, each of another field: at most three.
            let mut same_runs: Vec<WhyPart> = Vec::new();
            for w in c.whats.iter().filter(|w| **w != lead && !matches!(w, What::Both(..))) {
                if same_runs.len() == 3 {
                    break;
                }
                // The result of a tool is an output too: that says nothing new.
                let again = |field: &str| field == "output" && parts.iter().chain(&same_runs).any(|x| x.field == "toolResult") || field == "toolResult" && parts.iter().any(|x| x.field == "output");
                let place = |p: &WhyPart| (matches!(p.kind, WhyKind::Word | WhyKind::Phrase), p.field.clone(), p.tool.clone(), p.kind == WhyKind::Order);
                // A new prompt has many hundred phrases, and each look for one goes over all texts of the run.
                if let What::Words { field, .. } = w {
                    let (field, tool) = self.field_of(*field);
                    if again(field) || parts.iter().chain(&same_runs).any(|x| place(x) == (true, field.into(), tool.map(str::to_string), false)) {
                        continue;
                    }
                }
                let Some((p, _)) = self.part(&first, w, Some(&c.phrases)) else { continue };
                if !again(&p.field) && !parts.iter().chain(&same_runs).any(|x| place(x) == place(&p)) {
                    same_runs.push(p);
                }
            }
            let kind = if parts.len() > 1 { WhyKind::Together } else { parts[0].kind };
            let mut fact = parts.iter().map(say).collect::<Vec<_>>().join(", and ");
            // The step that failed and what it said are one fact: its sentence has both.
            if kind == WhyKind::FailedStep {
                if let Some(p) = same_runs.iter().find(|p| p.field == "error") {
                    fact = format!("{fact}, and {}", say(p));
                }
            }
            let count = |with: usize, of: usize| WhyCount { with: with as u64, of: of as u64 };
            out.push(WhyFact {
                fact,
                kind,
                parts,
                a: count(c.x, self.bench.a),
                b: count(c.k - c.x, self.bench.n - self.bench.a),
                all_runs: false,
                inside: c.inside,
                same_runs,
                folded: c.folded + c.whats.len() as u64 - 1,
                examples,
            });
        }
        Ok(out)
    }

    /// The name of the fact: a value when there is one; of words, the first ones of the longest text that goes with
    /// the fact in an example run.
    fn lead(&self, told: &Told, c: &Chosen) -> What {
        if !matches!(c.whats[0], What::Words { .. }) {
            return c.whats[0].clone();
        }
        let mine: HashMap<u64, &What> = c
            .whats
            .iter()
            .filter_map(|w| match w {
                What::Words { field, len, words, natural } if *natural || !matches!(c.whats[0], What::Words { natural: true, .. }) => Some((self.key(*field, mine::gram(&words[..*len as usize])), w)),
                _ => None,
            })
            .collect();
        let mut best: Option<(usize, What)> = None;
        // Words of a user are told as such, not as words of the whole input that holds them.
        let users = |field: u16| self.names[field as usize] == mine::BY_USER;
        let by_user = mine.values().any(|w| matches!(w, What::Words { field, .. } if users(*field)));
        for t in told.texts.iter().filter(|t| !by_user || users(t.field)) {
            for (from, to) in self.blocks(t, &c.phrases) {
                if best.as_ref().is_some_and(|b| b.0 >= to - from) {
                    continue;
                }
                // The shortest phrase of exactly these runs, the first in the text.
                let mut lead: Option<(u8, usize, &What)> = None;
                mine::grams(&t.words, t.words.len(), &mut |l, g, at, _| {
                    let p = t.at.partition_point(|x| x.0 < at);
                    if p >= from && p + l as usize <= to && lead.is_none_or(|x| (l, p) < (x.0, x.1)) {
                        let w = [Some(t.field), self.also(t.field)].into_iter().flatten().find_map(|f| mine.get(&self.key(f, g)));
                        if let Some(w) = w {
                            lead = Some((l, p, w));
                        }
                    }
                });
                if let Some((_, _, w)) = lead {
                    best = Some((to - from, w.clone()));
                }
            }
        }
        best.map_or_else(|| c.whats[0].clone(), |b| b.1)
    }

    /// The parts of a text (as positions) that phrases of a fact cover with no gap.
    fn blocks(&self, t: &Split, phrases: &HashSet<u64>) -> Vec<(usize, usize)> {
        let mut out: Vec<(usize, usize)> = Vec::new();
        mine::grams(&t.words, t.words.len(), &mut |l, g, at, _| {
            if self.is_in(phrases, t.field, g) {
                let p = t.at.partition_point(|x| x.0 < at);
                match out.last_mut() {
                    Some(b) if p <= b.1 => b.1 = b.1.max(p + l as usize),
                    _ => out.push((p, p + l as usize)),
                }
            }
        });
        out
    }

    /// The text of a fact without the lines at its ends that only touch it. Words that every run has stand next to those
    /// that separate the groups: `paid: gift card` and the next line `status: ...` give the phrase `card status`, which is
    /// in exactly the same runs. A line is kept when it has one of the shortest phrases of the fact.
    fn lines(&self, t: &Split, text: &str, block: (usize, usize), own: (usize, usize), phrases: &HashSet<u64>) -> (usize, usize) {
        let (mut least, mut first, mut last) = (u8::MAX, own.0, own.1);
        mine::grams(&t.words, t.words.len(), &mut |l, g, at, _| {
            let p = t.at.partition_point(|x| x.0 < at);
            let to = p + l as usize;
            if l > least || p < block.0 || to > block.1 || !self.is_in(phrases, t.field, g) {
                return;
            }
            if l < least {
                (least, first, last) = (l, own.0.min(p), own.1.max(to));
            } else {
                (first, last) = (first.min(p), last.max(to));
            }
        });
        let ends = |q: usize| {
            let gap = &text[t.at[q].2..t.at[q + 1].1];
            gap.contains('\n') || gap.contains("\\n")
        };
        let from = (block.0..first).rev().find(|q| ends(*q)).map_or(block.0, |q| q + 1);
        let to = (last - 1..block.1 - 1).find(|q| ends(*q)).map_or(block.1, |q| q + 1);
        (from, to)
    }

    /// What the answer calls a text field, and the tool when it is the result of one.
    fn field_of(&self, field: u16) -> (&str, Option<&str>) {
        let name = self.names[field as usize].as_str();
        name.strip_prefix("toolResult:").map_or((if name == mine::BY_USER { "input" } else { name }, None), |t| ("toolResult", Some(t)))
    }

    /// A thing in words, as an example run has it, and the span that has it. None: the run does not have it.
    fn part(&self, told: &Told, w: &What, phrases: Option<&HashSet<u64>>) -> Option<(WhyPart, Option<String>)> {
        let part = |kind, field: &str, text: String| WhyPart { kind, field: field.into(), text, by: None, tool: None, then: None, times: None, words: None, longer: None };
        let label = |key: u64| told.spans.iter().rev().find(|s| s.label.as_ref().is_some_and(|l| hash(l.as_bytes()) == key));
        match w {
            What::Words { field, len, words, .. } => {
                let want = mine::gram(&words[..*len as usize]);
                // Of all places the one in the longest text of the fact.
                let mut best: Option<(usize, usize, (usize, usize))> = None; // (text, position, its block)
                for (i, t) in told.texts.iter().enumerate().filter(|(_, t)| self.counts_for(t.field, *field)) {
                    let blocks = phrases.map(|p| self.blocks(t, p)).unwrap_or_default();
                    mine::grams(&t.words, t.words.len(), &mut |l, g, at, _| {
                        if l == *len && g == want {
                            let p = t.at.partition_point(|x| x.0 < at);
                            let block = blocks.iter().find(|b| b.0 <= p && p < b.1).copied().unwrap_or((p, p + l as usize));
                            if best.is_none_or(|b| block.1 - block.0 > b.2 .1 - b.2 .0) {
                                best = Some((i, p, block));
                            }
                        }
                    });
                }
                let (i, p, block) = best?;
                let t = &told.texts[i];
                let text = &told.spans[t.span].texts.iter().filter(|x| x.0 == t.field).nth(told.texts[..i].iter().filter(|x| x.span == t.span && x.field == t.field).count())?.1;
                let by = (self.names[*field as usize] == mine::BY_USER).then_some("user");
                let (name, tool) = self.field_of(*field);
                let block = phrases.map_or(block, |f| self.lines(t, text, block, (p, p + *len as usize), f));
                let said: Vec<String> = (p..p + *len as usize).map(|q| text[t.at[q].1..t.at[q].2].to_lowercase()).collect();
                let mut out = part(if *len == 1 { WhyKind::Word } else { WhyKind::Phrase }, name, said.join(" "));
                (out.by, out.tool) = (by, tool.map(str::to_string));
                if block.1 - block.0 > *len as usize {
                    let whole = &text[t.at[block.0].1..t.at[block.1 - 1].2];
                    let cut = whole.char_indices().nth(TEXT_CHARS).map(|c| c.0);
                    out.words = Some(block.1 - block.0);
                    out.longer = Some(cut.map_or_else(|| whole.to_string(), |c| format!("{}...", &whole[..c])));
                }
                Some((out, Some(told.spans[t.span].span_id.clone())))
            }
            What::Value { key } => told.spans.iter().find_map(|s| {
                let (field, v) = s.values.iter().find(|(f, v)| value_key(f, v) == *key)?;
                Some((part(WhyKind::Value, field, v.clone()), Some(s.span_id.clone())))
            }),
            What::Failed { key } => told.spans.iter().find_map(|s| {
                let l = s.failed.as_ref().filter(|l| hash(l.as_bytes()) == *key)?;
                Some((part(WhyKind::FailedStep, "step", l.clone()), Some(s.span_id.clone())))
            }),
            What::Order { first, second } => {
                let (x, y) = (label(*first)?, label(*second)?);
                let mut out = part(WhyKind::Order, "step", x.label.clone()?);
                out.then = y.label.clone();
                Some((out, Some(y.span_id.clone())))
            }
            What::Repeat { name, times } => {
                let s = label(*name)?;
                let mut out = part(WhyKind::Repeat, "step", s.label.clone()?);
                out.times = Some(*times);
                Some((out, Some(s.span_id.clone())))
            }
            What::More { of, than } => Some((part(WhyKind::More, if *of == 0 { "tokens" } else { "durationMs" }, than.to_string()), None)),
            What::Both(..) => None,
        }
    }
}

/// What the runs say about a set next to a fact: `Teller::beside`.
enum Beside {
    /// It separates the groups there too.
    Holds,
    /// It surely separates them less than it does in all runs.
    Less,
    /// There are too few runs to tell.
    CannotTell,
}

enum Edge {
    /// Another thing.
    New,
    /// The set has no phrase to show: raw forms of words only.
    Longer,
    /// Words of the fact and the words next to them.
    Edge,
    /// Too many were asked.
    Unsure,
}

/// A part in words.
fn say(p: &WhyPart) -> String {
    let text = &p.text;
    let place = match (p.field.as_str(), &p.tool) {
        _ if p.by.is_some() => "the user wrote".into(),
        (_, Some(t)) => format!("a result of the tool {t:?} has"),
        ("input", _) => "an input has".into(),
        ("output", _) => "an output has".into(),
        ("error", _) => "an error has".into(),
        (f, _) => format!("the attribute {:?} of a step has", f.strip_prefix("attributes.").unwrap_or(f)),
    };
    match p.kind {
        WhyKind::Word | WhyKind::Phrase => match (&p.longer, p.words) {
            (Some(t), Some(n)) if t.len() > text.len() + 3 => format!("{place} the text {t:?} ({})", many(n as u64, "word")),
            _ if p.kind == WhyKind::Word => format!("{place} the word {text:?}"),
            _ => format!("{place} the words {text:?}"),
        },
        WhyKind::Value => match p.field.as_str() {
            "name" => format!("a step has the name {text:?}"),
            "tool" => format!("the tool {text:?} was called"),
            "tag" => format!("a step has the tag {text:?}"),
            f => format!("{} is {text:?}", f.strip_prefix("attributes.").map_or_else(|| f.to_string(), |a| format!("the attribute {a:?}"))),
        },
        WhyKind::Order => format!("a step {text:?} starts before a step {:?}", p.then.as_deref().unwrap_or_default()),
        WhyKind::Repeat => format!("the step {text:?} ran {} times or more", p.times.unwrap_or(0)),
        WhyKind::FailedStep => format!("the first step that failed is {text:?}"),
        WhyKind::More if p.field == "tokens" => format!("the run has more than {} tokens", number(text.parse().unwrap_or(0))),
        WhyKind::More => format!("the run took more than {} ms", number(text.parse().unwrap_or(0))),
        WhyKind::Together => text.clone(),
    }
}

/// Counts a fact on every run of both groups with the index, when only a sample was read.
struct Recount<'t> {
    st: &'t Store,
    spans: &'t Searcher,
    /// The snapshot has packs (docs/agent-pack-store-search.md, D-pack-6b-5).
    packed: bool,
    groups: [&'t Group; 2],
    runs: &'t [Run],
    cut: bool,
    /// The start of the first failed step of each failed run of A.
    cuts: Option<Arc<HashMap<u64, i64>>>,
    stop: &'t Stop,
}

impl Recount<'_> {
    /// The runs of A and of B with the fact. None: the index cannot say it (a step in an order), it would take too
    /// long, or it does not say the same as the runs that were read.
    fn of(&mut self, fact: &WhyFact, bits: &[u64], errors: bool) -> Result<Option<[u64; 2]>> {
        let mut all: Option<NumSet> = None;
        for p in &fact.parts {
            let Some((q, output, rows)) = self.query(p)? else { return Ok(None) };
            if rows > 20_000_000 || self.stop.now() {
                return Ok(None);
            }
            let cuts = if self.cut && !errors { Some(self.cuts()?) } else { None };
            let nums = self.st.run(self.spans, &*q, &Before { cuts, output }, true)?;
            all = Some(match all {
                None => nums,
                Some(a) => a.and(&nums),
            });
        }
        let Some(all) = all else { return Ok(None) };
        // The index and the reader must say the same of every run that was read.
        if self.runs.iter().enumerate().any(|(i, r)| all.contains(r.num) != (bits[i / 64] >> (i % 64) & 1 == 1)) {
            return Ok(None);
        }
        Ok(Some(self.groups.map(|g| g.nums.clone().and(&all).len)))
    }

    /// The spans with a part; if the part is in their output; and about how many there are.
    fn query(&self, p: &WhyPart) -> Result<Option<(Box<dyn Query>, bool, u64)>> {
        if p.by.is_some() {
            return Ok(None); // who wrote a text is not in the index
        }
        let fs = &self.st.fields;
        let one = |q: Box<dyn Query>, t: Term| -> Result<Option<(Box<dyn Query>, bool, u64)>> { Ok(Some((q, false, self.spans.doc_freq(&t)?))) };
        let exact = |field, v: &str| one(term(field, v), Term::from_field_text(field, v));
        match (p.kind, p.field.as_str()) {
            (WhyKind::Word | WhyKind::Phrase, f) => {
                let field = match f {
                    "input" => fs.input,
                    "output" | "toolResult" => fs.output,
                    "error" => fs.error,
                    _ => return Ok(None),
                };
                // A packed span has no word in a list, and the search inside packs says "the input or the output has
                // it", not which of the two. So with packs the index cannot count a word of one text field: the fact
                // keeps the counts of the runs that were read, and says so (`all_runs` stays false).
                if self.packed && field != fs.error {
                    return Ok(None);
                }
                let words = tokenize(&p.text);
                let mut rows = u64::MAX;
                for (_, w) in &words {
                    rows = rows.min(self.spans.doc_freq(&Term::from_field_text(field, w))?);
                }
                let mut q = self.st.why_phrase(field, &words);
                if let Some(tool) = &p.tool {
                    let mut t = Term::from_field_json_path(fs.attributes, "gen_ai.tool.name", true);
                    t.append_type_and_str(tool);
                    let by_attribute: Box<dyn Query> = Box::new(tantivy::query::TermQuery::new(t, tantivy::schema::IndexRecordOption::Basic));
                    let kinds = ["tool_call", "tool", "execute_tool"].map(|k| term(fs.kind, k)).into();
                    let by_name: Box<dyn Query> = Box::new(BooleanQuery::intersection(vec![term(fs.name, tool), Box::new(BooleanQuery::union(kinds))]));
                    q = Box::new(BooleanQuery::intersection(vec![Box::new(BooleanQuery::union(vec![by_attribute, by_name])), q]));
                }
                Ok(Some((q, field == fs.output, rows)))
            }
            (WhyKind::Value, "name") => exact(fs.name, &p.text),
            (WhyKind::Value, "kind") => exact(fs.kind, &p.text),
            (WhyKind::Value, "model") => exact(fs.model, &p.text),
            (WhyKind::Value, "userId") => exact(fs.user_id, &p.text),
            (WhyKind::Value, "service") => exact(fs.service, &p.text),
            (WhyKind::Value, "environment") => exact(fs.environment, &p.text),
            (WhyKind::Value, "tag") => exact(fs.tags, &p.text),
            _ => Ok(None),
        }
    }

    /// The first failed step of every failed run of A.
    fn cuts(&mut self) -> Result<Arc<HashMap<u64, i64>>> {
        if let Some(c) = &self.cuts {
            return Ok(c.clone());
        }
        let q = tantivy::query::TermQuery::new(Term::from_field_bool(self.st.fields.has_error, true), tantivy::schema::IndexRecordOption::Basic);
        let c = Arc::new(self.st.run(self.spans, &q, &FirstFailed(Arc::new(self.groups[0].nums.clone())), true)?);
        self.cuts = Some(c.clone());
        Ok(c)
    }
}

impl Store {
    /// A word or a phrase in one text field, as the search finds it (`Store::build`).
    fn why_phrase(&self, field: tantivy::schema::Field, words: &[(usize, String)]) -> Box<dyn Query> {
        let fs = &self.fields;
        let today: Box<dyn Query> = match words {
            [(_, w)] => term(field, w),
            _ => Box::new(PhraseQuery::new_with_offset(words.iter().map(|(p, w)| (p - words[0].0, Term::from_field_text(field, w))).collect())),
        };
        let Some(which) = [fs.input, fs.output].iter().position(|x| *x == field) else { return today };
        let (_scope, ask) = crate::fast::ask_scope(&self.scan.reader);
        Box::new(crate::scan::Scan {
            today,
            which,
            fields: *fs,
            state: self.scan.clone(),
            every: self.scan.on.load(std::sync::atomic::Ordering::Relaxed),
            fast: crate::fast::Part::new(words, None, ask.clone()).map(Arc::new),
            pattern: None,
            cells: None,
            range: (None, None),
            ask,
            needs: Arc::new(crate::scan_stream::Needs::new(crate::scan_stream::needs_of(words, None))),
        })
    }
}

/// The trace numbers of the matching spans that are compared: of a run with a cut, the spans until then, and with
/// `output` only those that ended by then with no error.
struct Before {
    cuts: Option<Arc<HashMap<u64, i64>>>,
    output: bool,
}

struct BeforeSeg {
    cuts: Option<Arc<HashMap<u64, i64>>>,
    output: bool,
    num: Column<u64>,
    start: Column<i64>,
    end: Column<i64>,
    err: Column<bool>,
    out: Vec<u64>,
}

impl Collector for Before {
    type Fruit = NumSet;
    type Child = BeforeSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<BeforeSeg> {
        let ff = seg.fast_fields();
        Ok(BeforeSeg { cuts: self.cuts.clone(), output: self.output, num: ff.u64(f::TRACE_NUM)?, start: ff.i64(f::STARTED_AT)?, end: ff.i64(f::ENDED_AT)?, err: ff.bool(f::HAS_ERROR)?, out: Vec::new() })
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<Vec<u64>>) -> tantivy::Result<NumSet> {
        let mut set = NumSet::default();
        fruits.into_iter().flatten().for_each(|n| {
            set.insert(n);
        });
        Ok(set)
    }
}

impl SegmentCollector for BeforeSeg {
    type Fruit = Vec<u64>;
    fn collect(&mut self, doc: DocId, _: Relevance) {
        let Some(n) = self.num.first(doc) else { return };
        if self.out.last() == Some(&n) {
            return;
        }
        if let Some(at) = self.cuts.as_ref().and_then(|c| c.get(&n)) {
            let before = self.start.first(doc).is_some_and(|s| s <= *at);
            let after = !self.err.first(doc).unwrap_or(false) && self.end.first(doc).is_some_and(|e| e <= *at);
            if !before || self.output && !after {
                return;
            }
        }
        self.out.push(n);
    }
    fn harvest(self) -> Vec<u64> {
        self.out
    }
}

/// The start of the first failed step of each run of a set, over the failed spans.
struct FirstFailed(Arc<NumSet>);

struct FirstFailedSeg {
    of: Arc<NumSet>,
    num: Column<u64>,
    start: Column<i64>,
    end: Column<i64>,
    first: HashMap<u64, (i64, i64)>,
}

impl Collector for FirstFailed {
    type Fruit = HashMap<u64, i64>;
    type Child = FirstFailedSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<FirstFailedSeg> {
        let ff = seg.fast_fields();
        Ok(FirstFailedSeg { of: self.0.clone(), num: ff.u64(f::TRACE_NUM)?, start: ff.i64(f::STARTED_AT)?, end: ff.i64(f::ENDED_AT)?, first: HashMap::new() })
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<HashMap<u64, (i64, i64)>>) -> tantivy::Result<HashMap<u64, i64>> {
        let mut all: HashMap<u64, (i64, i64)> = HashMap::new();
        for (n, at) in fruits.into_iter().flatten() {
            let e = all.entry(n).or_insert(at);
            *e = (*e).min(at);
        }
        Ok(all.into_iter().map(|(n, at)| (n, at.1)).collect())
    }
}

impl SegmentCollector for FirstFailedSeg {
    type Fruit = HashMap<u64, (i64, i64)>;
    fn collect(&mut self, doc: DocId, _: Relevance) {
        if let Some(n) = self.num.first(doc).filter(|n| self.of.contains(*n)) {
            let start = self.start.first(doc).unwrap_or(0);
            // As `read::Row::over`: by the end of the step, then by its start.
            let at = (self.end.first(doc).unwrap_or(start), start);
            let e = self.first.entry(n).or_insert(at);
            *e = (*e).min(at);
        }
    }
    fn harvest(self) -> HashMap<u64, (i64, i64)> {
        self.first
    }
}
