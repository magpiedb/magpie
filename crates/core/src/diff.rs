//! Run diff (ANU-110, D482 to D488): two traces lined up step by step, what differs at each pair, and the
//! first step where they differ. "It worked yesterday, it fails today, why?" in one call.
//!
//! The rules (the docs page `docs-site/queries/diff.mdx` and `crates/server/docs/reference.md` say the same):
//! - A run is its spans as steps in tree order: a parent before its children, siblings by start, then by end, kind,
//!   name and tool, and by span id last. A span whose parent is not in the run is a top step. A span id written twice (copies, D140) is one step: the copy
//!   that `get_span` gives (the latest start; of copies with one start, the least by the copy order).
//! - Steps are lined up level by level, as a diff tool lines up lines (the top steps of A with those of B; the
//!   children of a pair with each other): the most pairs with the same kind, name and tool; of those, the pairs most
//!   alike (failed or not, input, output, model). Between two such pairs, steps with the same kind are paired too (a
//!   changed name: another tool). When each run has one top step, the two are a pair. A step with no pair, and every
//!   step inside it, is only in A or only in B.
//! - Siblings that ran in parallel can start in another order in each run (times are whole milliseconds, span ids
//!   are random), so first the same call is paired wherever it is among its siblings: one kind, name and tool and
//!   one input (ids and times aside; not empty), when A and B have as many calls of that input (else the ordered
//!   passes pair them in order: a loop of one call with one call changed), the exact input and the same result
//!   first. In the passes above,
//!   such a step is equal only to its partner, so it stays an anchor of the order: a step before it in A is not
//!   paired with a step after its partner in B. A pair of the same call that crossed another pair is kept. Then a
//!   same call left only in A and one left only in B are a pair wherever they are (calls made a different number
//!   of times that crossed: two calls in parallel in another order in B, and B makes one again later). Last, a
//!   step left only in A and one left only in B with one kind, name and tool (else one kind) are a pair when no
//!   pair ran between them (strictly after one in its run and strictly before the other; steps that started in one
//!   millisecond have no order). The order of two same calls is not compared.
//! - A name is compared without the step's model and tool names, word by word (`chat gpt-4o` and `chat gpt-5` have
//!   one name; their models differ).
//! - Texts (input, output, error) are compared by a 64-bit hash of the exact text, and by a hash of the text with
//!   ids and times taken out (`loose`). Texts that differ only there are `sameExceptIds`: listed, not a difference.
//!   What is taken out is a UUID, a date or time, a run of 10 digits or more and a run of 16 letters and digits or
//!   more with a digit: a changed date, a long number or another hash is also only `sameExceptIds`.
//! - Time, tokens and cost differ when the larger is at least `ratio` times the smaller AND larger by at least the
//!   floor (`DiffThresholds`: 2x and 250 ms, 2x and 100 tokens, 2x and $0.001 by default).
//! - `firstDifference`: the rows of the alignment in order, where what a step starts with (kind, name, tool, model,
//!   input; a step with no pair) counts at its row, and its result (output, error, time, tokens, cost) after the
//!   rows of its children: a parent's output is made from its children's.
//! - `sameInput`: the first input of each run (of the first step in tree order that has one) is the same, ids and
//!   times aside, or neither run has one. When it is not, the runs answered other requests and every text made from
//!   them differs, so `firstDifference` is looked for in rounds, each in the order above: (1) what the runs did (a
//!   step of one run only, another kind, name, tool or model, a failure of one step only), (2) also time, tokens and
//!   cost, (3) everything.
//! - Bounds: at most `maxSteps` steps per run (default 500, at most 2,000), the first by start time, and about 256
//!   MiB of text per run (input, output and error; the bound is looked at before each span, so the last span read
//!   can pass it; attributes and events are not counted). Past either, the run is `truncated`: a step only in the
//!   other run at the end of a list of siblings is then not a first difference (the cut run can have it after its
//!   cut), and the summary of the first difference says that a run was cut. The alignment is O(n x m) per level (at most 16
//!   MB for 2,000 steps on both sides).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hasher, RandomState};

use serde::{Deserialize, Serialize};

use crate::export::SpanReader;
use crate::query::{is_zero, term};
use crate::span::{dollars, f, nanos};
use crate::{Error, Result, Sort, Span, Store};

/// Most steps read of each run (`DiffQuery::max_steps`).
pub const MAX_DIFF_STEPS: usize = 2_000;
/// Steps read of each run when `max_steps` is left out.
pub const DEFAULT_DIFF_STEPS: usize = 500;
/// Most characters of each preview (`DiffQuery::preview_chars`).
pub const MAX_DIFF_PREVIEW_CHARS: usize = 1_000;
/// Characters of each preview when `preview_chars` is left out.
pub const DEFAULT_DIFF_PREVIEW_CHARS: usize = 200;
/// Most bytes of text (input, output, error) read of one run: after the step that passes it, no more steps.
pub const MAX_DIFF_TEXT_BYTES: usize = 256 << 20;

/// The `Pos::list` of the read of a run (no cursor is given out).
const LIST_DIFF: &str = "trace diff";

thread_local! {
    static TEXT_BYTES: Cell<usize> = const { Cell::new(MAX_DIFF_TEXT_BYTES) };
}

/// Runs `f` with another bound of the text read per run on this thread (tests: the bound is hit with small texts).
#[doc(hidden)]
pub fn with_text_bytes<T>(n: usize, f: impl FnOnce() -> T) -> T {
    struct Back(usize);
    impl Drop for Back {
        fn drop(&mut self) {
            TEXT_BYTES.with(|c| c.set(self.0));
        }
    }
    let _back = Back(TEXT_BYTES.with(|c| c.replace(n)));
    f()
}

/// The arguments of `Store::diff_traces`: the JSON shape of the call. `{"a": "run-that-worked", "b": "run-that-failed"}`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiffQuery {
    /// The trace id of the run to compare with (for example the run that worked).
    pub a: String,
    /// The trace id of the other run (for example the run that failed).
    pub b: String,
    /// Steps read of each run, the first by start time: 1 to `MAX_DIFF_STEPS`; `DEFAULT_DIFF_STEPS` when left out.
    #[serde(default)]
    pub max_steps: Option<usize>,
    /// Characters of each preview of a step's input, output and error: 0 to `MAX_DIFF_PREVIEW_CHARS`;
    /// `DEFAULT_DIFF_PREVIEW_CHARS` when left out. The comparison always reads the whole texts.
    #[serde(default)]
    pub preview_chars: Option<usize>,
    /// When a time, a token count or a cost differs. Each left out: its default (`DiffThresholds::DEFAULT`).
    #[serde(default, deserialize_with = "crate::null_default")]
    pub thresholds: DiffThresholds,
}

/// When a time, a token count or a cost of two paired steps differs.
///
/// The larger is at least `*_ratio` times the smaller, and larger by at least the floor (`duration_ms`, `tokens`,
/// `cost`). A field left out (or `null`) is its default; the answer gives every value used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct DiffThresholds {
    /// Default 2.
    pub duration_ratio: Option<f64>,
    /// Default 250.
    pub duration_ms: Option<u64>,
    /// Of the tokens of a step: input plus output. Default 2.
    pub token_ratio: Option<f64>,
    /// Default 100.
    pub tokens: Option<u64>,
    /// Default 2.
    pub cost_ratio: Option<f64>,
    /// US dollars. Default 0.001.
    pub cost: Option<f64>,
}

impl DiffThresholds {
    pub const DEFAULT: DiffThresholds =
        DiffThresholds { duration_ratio: Some(2.0), duration_ms: Some(250), token_ratio: Some(2.0), tokens: Some(100), cost_ratio: Some(2.0), cost: Some(0.001) };

    /// Every value set: the given ones, checked, and the defaults.
    fn resolved(&self) -> Result<DiffThresholds> {
        let d = DiffThresholds::DEFAULT;
        let ratio = |v: Option<f64>, d: Option<f64>, what: &str| match v {
            Some(r) if !(r.is_finite() && r >= 1.0) => Err(Error::InvalidQuery(format!("diff: thresholds.{what} must be a number of 1 or more"))),
            v => Ok(v.or(d)),
        };
        let cost = match self.cost {
            Some(c) if !(c.is_finite() && c >= 0.0) => return Err(Error::InvalidQuery("diff: thresholds.cost must be a number of 0 or more".into())),
            c => c.or(d.cost),
        };
        Ok(DiffThresholds {
            duration_ratio: ratio(self.duration_ratio, d.duration_ratio, "durationRatio")?,
            duration_ms: self.duration_ms.or(d.duration_ms),
            token_ratio: ratio(self.token_ratio, d.token_ratio, "tokenRatio")?,
            tokens: self.tokens.or(d.tokens),
            cost_ratio: ratio(self.cost_ratio, d.cost_ratio, "costRatio")?,
            cost,
        })
    }
}

/// The answer of `Store::diff_traces`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceDiff {
    /// The first row of `alignment` where something that matters differs; None: the runs do the same steps (as far
    /// as they were read: see `truncated`).
    pub first_difference: Option<FirstDifference>,
    /// The first input of each run is the same, ids and times aside, or neither run has one.
    ///
    /// The first input: that of the first step in tree order that has one. False: the runs got other inputs, and
    /// `first_difference` looks first at what the runs did, then at time, tokens and cost, and at the texts last.
    // The rules are at the top of this file.
    pub same_input: bool,
    pub counts: DiffCounts,
    pub a: DiffRun,
    pub b: DiffRun,
    /// Every step of both runs once, lined up: a pair, or a step only in A or only in B. In tree order: a row's
    /// children (of the alignment) right after it.
    pub alignment: Vec<DiffRow>,
    /// The thresholds used (each value set).
    pub thresholds: DiffThresholds,
}

/// The rows of each kind of `TraceDiff::alignment`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffCounts {
    pub same: usize,
    pub changed: usize,
    pub only_a: usize,
    pub only_b: usize,
}

/// One run of a diff: its totals over the steps read, and the steps.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffRun {
    pub trace_id: String,
    /// Spans of the trace in the store (each copy of a span id counts).
    pub span_count: u64,
    /// `steps.len()`.
    pub step_count: usize,
    /// Not every span was read: more than `maxSteps`, or about `MAX_DIFF_TEXT_BYTES` of text. The steps are the
    /// first by start time; a step after them is in neither the steps nor the alignment, and a step only in the
    /// other run at the end of a list of siblings is not a first difference (it can be one of those).
    pub truncated: bool,
    /// The end of the last step minus the start of the first (a step with no end counts with its start).
    pub duration_ms: i64,
    /// Steps that failed.
    pub errors: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub input_tokens: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub output_tokens: u64,
    /// The sum of the costs of the steps that have one; None: no step has a cost.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    pub steps: Vec<DiffStep>,
}

/// One step (span) of a run, with previews of its texts.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffStep {
    /// Its place in `DiffRun::steps` (tree order).
    pub index: usize,
    pub span_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_span_id: Option<String>,
    /// 0 for a top step.
    pub depth: usize,
    pub name: String,
    pub kind: String,
    /// The attribute `gen_ai.tool.name`, when the span has it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub started_at: i64,
    /// `started_at` minus the start of the run's first step.
    pub offset_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    /// None: the span has no end (it was still running).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    /// `status` is `Error` or `error` is set.
    #[serde(skip_serializing_if = "is_false")]
    pub has_error: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_preview: Option<String>,
    #[serde(skip_serializing_if = "is_false")]
    pub error_cut: bool,
    #[serde(skip_serializing_if = "is_zero")]
    pub input_tokens: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub output_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    /// The first `previewChars` characters of the input.
    pub input_preview: String,
    /// The characters of the whole input.
    pub input_chars: usize,
    /// The input is longer than its preview.
    #[serde(skip_serializing_if = "is_false")]
    pub input_cut: bool,
    pub output_preview: String,
    pub output_chars: usize,
    #[serde(skip_serializing_if = "is_false")]
    pub output_cut: bool,
}

/// A row of the alignment.
///
/// It is a pair (`a` and `b`), or a step only in A (`b` null) or only in B (`a` null).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffRow {
    /// The index of the step in `TraceDiff::a.steps`.
    pub a: Option<usize>,
    /// The index of the step in `TraceDiff::b.steps`.
    pub b: Option<usize>,
    /// Its depth in the alignment (0: a top row).
    pub depth: usize,
    pub change: Change,
    /// What differs and matters, in the order of `DiffField`. Empty for `same` and for a step of one run.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub differs: Vec<DiffField>,
    /// Texts that differ only in ids and times (input, output, error): not a difference.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub same_except_ids: Vec<DiffField>,
    /// B's time over A's, when the time differs and both have one (two decimals).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ratio: Option<f64>,
    /// B's tokens over A's, when the tokens differ and A has some.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_ratio: Option<f64>,
    /// B's cost over A's, when the cost differs and A's is above 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_ratio: Option<f64>,
}

/// What a row is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Change {
    /// A pair where nothing that matters differs.
    Same,
    /// A pair where something that matters differs (`DiffRow::differs`).
    Changed,
    /// A step of A with no pair in B.
    OnlyA,
    /// A step of B with no pair in A.
    OnlyB,
}

/// A field of a pair that differs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffField {
    /// Only for the pair of the two top steps.
    Kind,
    /// The name without the model and the tool names.
    Name,
    /// The attribute `gen_ai.tool.name`.
    Tool,
    Model,
    Input,
    Output,
    /// One failed and the other did not, or both failed with other messages.
    Error,
    /// Duration, by `DiffThresholds`; or one step has an end and the other has none.
    Duration,
    /// Input plus output tokens, by `DiffThresholds`.
    Tokens,
    /// By `DiffThresholds`, when both steps have a cost.
    Cost,
}

impl DiffField {
    /// Known when the step starts (else: its result, known when it ends).
    fn at_start(self) -> bool {
        matches!(self, DiffField::Kind | DiffField::Name | DiffField::Tool | DiffField::Model | DiffField::Input)
    }
}

/// When in a step a difference shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Moment {
    /// What the step starts with: kind, name, tool, model, input; or the step is in one run only.
    Start,
    /// Its result: output, error, time, tokens, cost (after the rows of its children).
    End,
}

/// The first difference: a row of the alignment and why.
///
/// Of runs with other inputs (`TraceDiff::same_input` false), what the runs did comes first, then time, tokens and
/// cost, then the texts.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstDifference {
    /// The index of the row in `TraceDiff::alignment`.
    pub row: usize,
    pub a: Option<usize>,
    pub b: Option<usize>,
    pub change: Change,
    /// Every field that differs at the row (as `DiffRow::differs`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub differs: Vec<DiffField>,
    pub at: Moment,
    /// The difference in words, for a person or an agent: `A[2] and B[2], tool_call "lookup": failed only in B`.
    /// `A[i]` is `a.steps[i]`. When a run was cut (`DiffRun::truncated`), the words end with that
    /// (`TraceDiff::cut_note`).
    pub summary: String,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn bad(m: impl Into<String>) -> Error {
    Error::InvalidQuery(m.into())
}

impl Store {
    /// Run diff: "It worked yesterday, it fails today, why?" in one call. Two runs lined up step by step.
    ///
    /// The answer (`TraceDiff`) has both runs as steps in tree order, the alignment (pairs, and steps only in A or only
    /// in B), what differs at each pair, and the first difference with its reason. The docs page "Run diff" has the
    /// rules with an example.
    ///
    /// Errors: `InvalidQuery` for an empty id, a `max_steps` of 0 or above `MAX_DIFF_STEPS`, a `preview_chars` above
    /// `MAX_DIFF_PREVIEW_CHARS`, a wrong threshold, and a trace with no span (`diff: trace a not found ...`).
    ///
    /// It reads the first `max_steps` spans of each run by start, up to about `MAX_DIFF_TEXT_BYTES` of text per run
    /// (the last span read can pass it). Memory holds the previews, not the texts, and at most 16 MB for the alignment
    /// of 2,000 and 2,000 steps.
    // The rules are at the top of this file. Per run: one list of the spans by start (columns), then one read of each
    // span (the one that `get_span` gives, in the order of the doc store), whose texts are hashed and dropped. The alignment: at most 4 bytes for each pair of steps
    // of two lists lined up.
    pub fn diff_traces(&self, q: &DiffQuery) -> Result<TraceDiff> {
        self.still_live()?;
        if q.a.is_empty() || q.b.is_empty() {
            return Err(bad("diff: a and b must be trace ids (not empty)"));
        }
        let max_steps = q.max_steps.unwrap_or(DEFAULT_DIFF_STEPS);
        if max_steps == 0 || max_steps > MAX_DIFF_STEPS {
            return Err(bad(format!("diff: maxSteps must be from 1 to {MAX_DIFF_STEPS}")));
        }
        let preview = q.preview_chars.unwrap_or(DEFAULT_DIFF_PREVIEW_CHARS);
        if preview > MAX_DIFF_PREVIEW_CHARS {
            return Err(bad(format!("diff: previewChars must be at most {MAX_DIFF_PREVIEW_CHARS}")));
        }
        let thresholds = q.thresholds.resolved()?;
        // One key for the hashes of both runs: a hash is compared only with a hash of this call.
        let keys = RandomState::new();
        let a = self.diff_run(&q.a, max_steps, preview, &keys)?.ok_or_else(|| bad("diff: trace a not found: no span has its trace id"))?;
        let b = self.diff_run(&q.b, max_steps, preview, &keys)?.ok_or_else(|| bad("diff: trace b not found: no span has its trace id"))?;
        Ok(compare(a, b, thresholds))
    }

    /// The steps of one run, in tree order. None: no span has this trace id.
    fn diff_run(&self, trace_id: &str, max_steps: usize, preview: usize, keys: &RandomState) -> Result<Option<Run>> {
        // One searcher for the whole run: its list and its texts are of one commit.
        let (s, packs) = self.spans();
        let q = term(self.fields.trace_id, trace_id);
        let (count, mut hits, next) = self.count_and_page(&s, &*q, f::STARTED_AT, f::SPAN_ID, LIST_DIFF, Sort::Oldest, max_steps, None, &packs)?;
        if count == 0 {
            return Ok(None);
        }
        let mut seen = HashSet::new();
        hits.retain(|h| seen.insert(h.id.clone())); // a copy of a span id listed already is no step
        let places = self.latest_copies(&s, trace_id, &hits)?;
        let mut spans = SpanReader::new(self, &s, packs);
        // In the order of the doc store, then of the packs: each block and each frame is unpacked once. Up to the budget:
        // past it the run is cut.
        let mut by_place = Vec::with_capacity(hits.len());
        for i in (0..hits.len()).filter(|i| !places[*i].is_empty()) {
            by_place.push((spans.place(places[i][0])?, i));
        }
        by_place.sort_unstable();
        let mut step = |i: usize| -> Result<(Read, usize)> {
            let span = spans.span(&places[i])?;
            let bytes = span.input.len() + span.output.len() + span.error.as_ref().map_or(0, String::len);
            Ok((Read::of(span, preview, keys), bytes))
        };
        let budget = TEXT_BYTES.with(Cell::get);
        let mut done: Vec<Option<(Read, usize)>> = hits.iter().map(|_| None).collect();
        let mut bytes = 0usize;
        for (_, i) in by_place {
            if bytes >= budget {
                break;
            }
            let x = step(i)?;
            bytes = bytes.saturating_add(x.1);
            done[i] = Some(x);
        }
        // In the order of the start: the budget cuts here. Only a run that is cut has a step to read now.
        let mut truncated = next.is_some();
        bytes = 0;
        let mut read = Vec::with_capacity(hits.len());
        for (i, done) in done.into_iter().enumerate() {
            if bytes >= budget {
                truncated = true;
                break;
            }
            if places[i].is_empty() {
                continue; // `get_span` has no such span (`latest_copies`)
            }
            let (r, n) = done.map_or_else(|| step(i), Ok)?;
            bytes = bytes.saturating_add(n);
            read.push(r);
        }
        Ok(Some(Run::new(trace_id.to_owned(), count, truncated, read)))
    }
}

// ---- reading ----

/// The hashes of one text: of the exact text, and of the text with ids and times taken out (`loose`).
#[derive(Clone, Copy, PartialEq, Eq)]
struct Hashes {
    exact: u64,
    loose: u64,
}

impl Hashes {
    fn of(text: &str, keys: &RandomState) -> Hashes {
        let mut h = keys.build_hasher();
        h.write(text.as_bytes());
        let exact = h.finish();
        let mut h = keys.build_hasher();
        loose(text, &mut h);
        Hashes { exact, loose: h.finish() }
    }
}

/// How two texts compare.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Alike {
    Same,
    ExceptIds,
    Different,
}

fn alike(a: Hashes, b: Hashes) -> Alike {
    if a.exact == b.exact {
        Alike::Same
    } else if a.loose == b.loose {
        Alike::ExceptIds
    } else {
        Alike::Different
    }
}

/// A preview: the first `n` characters, the count of all, and whether it is shorter than the text.
fn preview(text: &str, n: usize) -> (String, usize, bool) {
    let end = text.char_indices().nth(n).map_or(text.len(), |(i, _)| i);
    (text[..end].to_owned(), text.chars().count(), end < text.len())
}

/// One span as read, its texts hashed and dropped.
struct Read {
    step: DiffStep,
    input: Hashes,
    output: Hashes,
    error: Option<Hashes>,
}

impl Read {
    fn of(span: Span, n: usize, keys: &RandomState) -> Read {
        let tool = attr_str(span.attributes.as_ref(), "gen_ai.tool.name");
        let (input_preview, input_chars, input_cut) = preview(&span.input, n);
        let (output_preview, output_chars, output_cut) = preview(&span.output, n);
        let error = span.error.as_deref().map(|e| (preview(e, n), Hashes::of(e, keys)));
        let has_error = span.has_error();
        Read {
            input: Hashes::of(&span.input, keys),
            output: Hashes::of(&span.output, keys),
            error: error.as_ref().map(|e| e.1),
            step: DiffStep {
                index: 0,
                span_id: span.span_id,
                parent_span_id: span.parent_span_id,
                depth: 0,
                name: span.name,
                kind: span.kind,
                tool,
                model: span.model,
                started_at: span.started_at,
                offset_ms: 0,
                ended_at: span.ended_at,
                duration_ms: span.ended_at.map(|e| e.saturating_sub(span.started_at).max(0)),
                has_error,
                error_cut: error.as_ref().is_some_and(|e| e.0 .2),
                error_preview: error.map(|e| e.0 .0),
                input_tokens: span.input_tokens,
                output_tokens: span.output_tokens,
                cost: span.cost,
                input_preview,
                input_chars,
                input_cut,
                output_preview,
                output_chars,
                output_cut,
            },
        }
    }
}

/// A string at a dotted path of the attributes: a flat key (`gen_ai.tool.name`), nested objects, or a mix.
fn attr_str(v: Option<&serde_json::Value>, path: &str) -> Option<String> {
    fn walk(v: &serde_json::Value, parts: &[&str]) -> Option<String> {
        if parts.is_empty() {
            return v.as_str().map(str::to_owned);
        }
        let obj = v.as_object()?;
        (1..=parts.len()).find_map(|k| obj.get(&parts[..k].join(".")).and_then(|x| walk(x, &parts[k..])))
    }
    walk(v?, &path.split('.').collect::<Vec<_>>())
}

/// The name without the model and the tool names: each word (split at white space) equal to one becomes a mark.
fn bare_name(name: &str, model: Option<&str>, tool: Option<&str>) -> String {
    let mark = |w: &str| Some(w) == model.filter(|m| !m.is_empty()) || Some(w) == tool.filter(|t| !t.is_empty());
    name.split_whitespace().map(|w| if mark(w) { "\u{FFFC}" } else { w }).collect::<Vec<_>>().join(" ")
}

/// Feeds `text` to `h` with every id and time in it as one byte 0xFF (never in UTF-8), so two texts that differ only
/// there give one hash. Such a part starts at an ASCII letter or digit that has none before it, and is:
/// - a UUID: 8-4-4-4-12 hex digits;
/// - a date `2026-12-11`, with a time after `T` or a space (`10:30`, `10:30:15`, `10:30:15.123`, then `Z` or an
///   offset `+05:30`);
/// - a run of 10 or more digits (a time in s or ms, a long number);
/// - a run of 16 or more ASCII letters and digits with a digit in it (hex ids, keys; in `call_Ab3...` the part
///   after the `_`).
///
/// A UUID or a date must end where a letter or digit does not follow.
pub(crate) fn loose(text: &str, h: &mut impl Hasher) {
    let b = text.as_bytes();
    let (mut i, mut plain) = (0, 0);
    while i < b.len() {
        if !b[i].is_ascii_alphanumeric() {
            i += 1;
            continue;
        }
        let run = run_end(b, i);
        match volatile(b, i, run) {
            Some(end) => {
                h.write(&b[plain..i]);
                h.write(&[0xFF]);
                plain = end;
                i = end;
            }
            None => i = run,
        }
    }
    h.write(&b[plain..]);
}

fn run_end(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_alphanumeric() {
        i += 1;
    }
    i
}

/// The end of the id or time that starts at `i` (`loose`), if one does. `run`: the end of the letters and digits.
fn volatile(b: &[u8], i: usize, run: usize) -> Option<usize> {
    let clean = |e: usize| (e == b.len() || !b[e].is_ascii_alphanumeric()).then_some(e);
    if let Some(e) = uuid(b, i).and_then(clean) {
        return Some(e);
    }
    if let Some(e) = date_time(b, i).and_then(clean) {
        return Some(e);
    }
    let t = &b[i..run];
    if (t.len() >= 10 && t.iter().all(u8::is_ascii_digit)) || (t.len() >= 16 && t.iter().any(u8::is_ascii_digit)) {
        return Some(run);
    }
    None
}

fn digits(b: &[u8], at: usize, n: usize) -> bool {
    at + n <= b.len() && b[at..at + n].iter().all(u8::is_ascii_digit)
}

fn uuid(b: &[u8], i: usize) -> Option<usize> {
    let mut at = i;
    for (k, n) in [8, 4, 4, 4, 12].into_iter().enumerate() {
        if k > 0 {
            (b.get(at) == Some(&b'-')).then_some(())?;
            at += 1;
        }
        (at + n <= b.len() && b[at..at + n].iter().all(u8::is_ascii_hexdigit)).then_some(())?;
        at += n;
    }
    Some(at)
}

fn date_time(b: &[u8], i: usize) -> Option<usize> {
    let date = digits(b, i, 4) && b.get(i + 4) == Some(&b'-') && digits(b, i + 5, 2) && b.get(i + 7) == Some(&b'-') && digits(b, i + 8, 2);
    if !date {
        return None;
    }
    let mut e = i + 10;
    if matches!(b.get(e), Some(b'T' | b't' | b' ')) && digits(b, e + 1, 2) && b.get(e + 3) == Some(&b':') && digits(b, e + 4, 2) {
        e += 6;
        if b.get(e) == Some(&b':') && digits(b, e + 1, 2) {
            e += 3;
            if matches!(b.get(e), Some(b'.' | b',')) && digits(b, e + 1, 1) {
                e += 1;
                while e < b.len() && b[e].is_ascii_digit() {
                    e += 1;
                }
            }
        }
        if matches!(b.get(e), Some(b'Z' | b'z')) {
            e += 1;
        } else if matches!(b.get(e), Some(b'+' | b'-')) && digits(b, e + 1, 2) {
            let z = if b.get(e + 3) == Some(&b':') { e + 4 } else { e + 3 };
            if digits(b, z, 2) {
                e = z + 2;
            }
        }
    }
    Some(e)
}

// ---- a run in tree order ----

/// One run, read and put in tree order.
struct Run {
    trace_id: String,
    span_count: u64,
    truncated: bool,
    steps: Vec<DiffStep>,
    input: Vec<Hashes>,
    output: Vec<Hashes>,
    error: Vec<Option<Hashes>>,
    /// The name without model and tool (`bare_name`).
    bare: Vec<String>,
    /// The steps inside each step (of the tree order: a span of a cycle of parents is inside the one that reached it).
    children: Vec<Vec<usize>>,
    tops: Vec<usize>,
}

impl Run {
    fn new(trace_id: String, span_count: u64, truncated: bool, read: Vec<Read>) -> Run {
        let n = read.len();
        let by_id: HashMap<&str, usize> = read.iter().enumerate().map(|(i, r)| (r.step.span_id.as_str(), i)).collect();
        let mut kids: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut tops = Vec::new();
        for (i, r) in read.iter().enumerate() {
            match r.step.parent_span_id.as_deref().and_then(|p| by_id.get(p)).copied() {
                Some(p) if p != i => kids[p].push(i),
                _ => tops.push(i),
            }
        }
        // Siblings by start, then by end (a step of 0 ms before the step that starts with it), kind, name and tool, and
        // the span id last. Ids are random: two siblings that start in the same millisecond can be in the other order
        // in another run, and `Sides::ops` pairs them by what they are, not by this order.
        let key = |i: &usize| {
            let s = &read[*i].step;
            (s.started_at, s.ended_at.unwrap_or(i64::MAX), s.kind.as_str(), s.name.as_str(), s.tool.as_deref(), s.span_id.as_str())
        };
        for k in &mut kids {
            k.sort_by(|x, y| key(x).cmp(&key(y)));
        }
        tops.sort_by(|x, y| key(x).cmp(&key(y)));
        // Preorder from the top steps; a cycle of parents has no top step: its earliest span starts a walk.
        let mut all: Vec<usize> = (0..n).collect();
        all.sort_by(|x, y| key(x).cmp(&key(y)));
        let mut order = Vec::with_capacity(n);
        let mut depth = vec![0usize; n];
        let mut up: Vec<Option<usize>> = vec![None; n];
        let mut seen = vec![false; n];
        for root in tops.iter().chain(all.iter()).copied() {
            if seen[root] {
                continue;
            }
            let mut stack = vec![(root, 0usize, None)];
            while let Some((i, d, p)) = stack.pop() {
                if seen[i] {
                    continue;
                }
                seen[i] = true;
                order.push(i);
                depth[i] = d;
                up[i] = p;
                stack.extend(kids[i].iter().rev().filter(|c| !seen[**c]).map(|&c| (c, d + 1, Some(i))));
            }
        }
        let mut place = vec![0usize; n];
        for (k, &i) in order.iter().enumerate() {
            place[i] = k;
        }
        let start = read.iter().map(|r| r.step.started_at).min().unwrap_or(0);
        let mut children = vec![Vec::new(); n];
        let mut new_tops = Vec::new();
        for &i in &order {
            match up[i] {
                Some(p) => children[place[p]].push(place[i]),
                None => new_tops.push(place[i]),
            }
        }
        let mut slots: Vec<Option<Read>> = read.into_iter().map(Some).collect();
        let (mut steps, mut input, mut output, mut error, mut bare) = (Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n));
        for (k, &i) in order.iter().enumerate() {
            let r = slots[i].take().expect("each span once in the order");
            let mut step = r.step;
            step.index = k;
            step.depth = depth[i];
            step.offset_ms = step.started_at.saturating_sub(start);
            bare.push(bare_name(&step.name, step.model.as_deref(), step.tool.as_deref()));
            steps.push(step);
            input.push(r.input);
            output.push(r.output);
            error.push(r.error);
        }
        Run { trace_id, span_count, truncated, steps, input, output, error, bare, children, tops: new_tops }
    }

    fn answer(self) -> DiffRun {
        let steps = self.steps;
        let start = steps.iter().map(|s| s.started_at).min().unwrap_or(0);
        let end = steps.iter().map(|s| s.ended_at.unwrap_or(s.started_at).max(s.started_at)).max().unwrap_or(start);
        let costs: Vec<u64> = steps.iter().filter_map(|s| s.cost.map(nanos)).collect();
        DiffRun {
            trace_id: self.trace_id,
            span_count: self.span_count,
            step_count: steps.len(),
            truncated: self.truncated,
            duration_ms: end.saturating_sub(start),
            errors: steps.iter().filter(|s| s.has_error).count(),
            input_tokens: steps.iter().fold(0u64, |t, s| t.saturating_add(s.input_tokens)),
            output_tokens: steps.iter().fold(0u64, |t, s| t.saturating_add(s.output_tokens)),
            cost: (!costs.is_empty()).then(|| dollars(costs.iter().fold(0u64, |t, c| t.saturating_add(*c)))),
            steps,
        }
    }
}

// ---- the alignment ----

/// The most a pair of `bonus` gives.
const MAX_BONUS: u32 = 4;

/// The pairs `(x, y)`, both rising, of the longest list of pairs with `eq(x, y)` of a list of `n` and one of `m`
/// (a longest common subsequence); of the longest lists, one with the most `bonus` (each 0 to `MAX_BONUS`). Pairs
/// that are alike in everything at the start and at the end are taken first (a pair with `MAX_BONUS` there is in
/// some best list). Memory: 4 bytes for each pair of the rest.
fn lcs(n: usize, m: usize, eq: impl Fn(usize, usize) -> bool, bonus: impl Fn(usize, usize) -> u32) -> Vec<(usize, usize)> {
    let full = |x: usize, y: usize| eq(x, y) && bonus(x, y) == MAX_BONUS;
    let mut lo = 0;
    while lo < n && lo < m && full(lo, lo) {
        lo += 1;
    }
    let (mut ha, mut hb) = (n, m);
    while ha > lo && hb > lo && full(ha - 1, hb - 1) {
        ha -= 1;
        hb -= 1;
    }
    let mut out: Vec<(usize, usize)> = (0..lo).map(|k| (k, k)).collect();
    let (na, nb) = (ha - lo, hb - lo);
    if na > 0 && nb > 0 {
        // A pair is worth more than all the bonus of the others: the most pairs first, then the most bonus.
        let w = MAX_BONUS * na.min(nb) as u32 + 1;
        let cols = nb + 1;
        let mut dp = vec![0u32; (na + 1) * cols];
        for x in (0..na).rev() {
            for y in (0..nb).rev() {
                let mut best = dp[(x + 1) * cols + y].max(dp[x * cols + y + 1]);
                if eq(lo + x, lo + y) {
                    best = best.max(dp[(x + 1) * cols + y + 1] + w + bonus(lo + x, lo + y));
                }
                dp[x * cols + y] = best;
            }
        }
        let (mut x, mut y) = (0, 0);
        while x < na && y < nb {
            let here = dp[x * cols + y];
            if eq(lo + x, lo + y) && here == dp[(x + 1) * cols + y + 1] + w + bonus(lo + x, lo + y) {
                out.push((lo + x, lo + y));
                x += 1;
                y += 1;
            } else if here == dp[(x + 1) * cols + y] {
                x += 1;
            } else {
                y += 1;
            }
        }
    }
    out.extend((0..n - ha).map(|k| (ha + k, hb + k)));
    out
}

/// A step of the alignment, before it is a row.
#[derive(Clone, Copy)]
enum Op {
    Pair(usize, usize),
    A(usize),
    B(usize),
}

/// The two runs, for the alignment: what makes two steps one step (kind, name, tool) as small numbers.
struct Sides<'r> {
    a: &'r Run,
    b: &'r Run,
    key_a: Vec<u32>,
    key_b: Vec<u32>,
    kind_a: Vec<u32>,
    kind_b: Vec<u32>,
    model_a: Vec<u32>,
    model_b: Vec<u32>,
}

impl<'r> Sides<'r> {
    fn new(a: &'r Run, b: &'r Run) -> Sides<'r> {
        let mut keys: HashMap<(&str, &str, Option<&str>), u32> = HashMap::new();
        let mut kinds: HashMap<&str, u32> = HashMap::new();
        let mut models: HashMap<Option<&str>, u32> = HashMap::new();
        let mut ids = |r: &'r Run| {
            let mut key = Vec::with_capacity(r.steps.len());
            let mut kind = Vec::with_capacity(r.steps.len());
            let mut model = Vec::with_capacity(r.steps.len());
            for (s, bare) in r.steps.iter().zip(&r.bare) {
                let n = keys.len() as u32;
                key.push(*keys.entry((s.kind.as_str(), bare.as_str(), s.tool.as_deref())).or_insert(n));
                let n = kinds.len() as u32;
                kind.push(*kinds.entry(s.kind.as_str()).or_insert(n));
                let n = models.len() as u32;
                model.push(*models.entry(s.model.as_deref()).or_insert(n));
            }
            (key, kind, model)
        };
        let (key_a, kind_a, model_a) = ids(a);
        let (key_b, kind_b, model_b) = ids(b);
        Sides { a, b, key_a, key_b, kind_a, kind_b, model_a, model_b }
    }

    /// How alike two steps are: one point for each of failed or not, input, output, model.
    fn bonus(&self, i: usize, j: usize) -> u32 {
        let (a, b) = (self.a, self.b);
        u32::from(a.steps[i].has_error == b.steps[j].has_error)
            + u32::from(a.input[i].loose == b.input[j].loose)
            + u32::from(a.output[i].loose == b.output[j].loose)
            + u32::from(self.model_a[i] == self.model_b[j])
    }

    /// The steps of two lists of siblings lined up (rows in the order of A): (0) the pairs of the same call, wherever
    /// it is in the lists (`same_calls`); then on the whole lists, in order (`ordered`), (1) pairs with one kind, name
    /// and tool and (2) between two of those, pairs with one kind, where a step of (0) is equal only to its partner;
    /// a pair of (0) that the ordered passes do not take (it crossed another pair) is put in by `merge`; then the
    /// same call left in A and in B, wherever it is (`same_left`: a group with other counts, which pass 0 left to the
    /// ordered passes, that crossed another pair); (3) a step left in A and one left in B with one kind, name and
    /// tool (else one kind), when no pair ran between them (`crossed`). Passes 0, `same_left` and 3 are for siblings
    /// that ran in parallel: their order by start (and by span id, which
    /// is random) can be another in each run. The steps of (0) stay anchors of the order: a step before one of them
    /// in A is never paired in (1) or (2) with a step after its partner in B. `top`: the lists are the top steps (one
    /// and one are a pair).
    fn ops(&self, la: &[usize], lb: &[usize], top: bool) -> Vec<Op> {
        let calls = self.same_calls(la, lb);
        let mut ops = self.ordered(la, lb, &calls);
        let mut left = Vec::new();
        if !calls.is_empty() {
            // A pair of pass 0 that the ordered passes did not take: its two steps are left (only in A, only in B).
            let taken: HashSet<(usize, usize)> = ops.iter().filter_map(|op| if let Op::Pair(i, j) = *op { Some((i, j)) } else { None }).collect();
            left = calls.into_iter().filter(|p| !taken.contains(p)).collect();
            let in_a: HashSet<usize> = left.iter().map(|p| p.0).collect();
            let in_b: HashSet<usize> = left.iter().map(|p| p.1).collect();
            ops.retain(|op| match *op {
                Op::A(i) => !in_a.contains(&i),
                Op::B(j) => !in_b.contains(&j),
                Op::Pair(..) => true,
            });
        }
        let mut ops = merge(ops, left);
        self.same_left(&mut ops);
        self.crossed(&mut ops);
        if top && la.len() == 1 && lb.len() == 1 && ops.len() == 2 {
            return vec![Op::Pair(la[0], lb[0])];
        }
        ops
    }

    /// Pass 0 of `ops`, the same call: steps with one kind, name and tool and one input (ids and times aside; not
    /// empty), when A and B have as many calls of that input, paired by `bind`. The pairs, rising in A.
    fn same_calls(&self, la: &[usize], lb: &[usize]) -> Vec<(usize, usize)> {
        let (a, b) = (self.a, self.b);
        let mut groups: HashMap<(u32, u64), (Vec<usize>, Vec<usize>)> = HashMap::new();
        for &j in lb {
            if b.steps[j].input_chars > 0 {
                groups.entry((self.key_b[j], b.input[j].loose)).or_default().1.push(j);
            }
        }
        for &i in la {
            if a.steps[i].input_chars > 0 {
                if let Some(g) = groups.get_mut(&(self.key_a[i], a.input[i].loose)) {
                    g.0.push(i);
                }
            }
        }
        let mut pairs = Vec::new();
        // A group with other counts in A and B is left to the ordered passes: here no rule can know which call of the
        // longer list has no partner (the first free one is often wrong: in a loop of one call with one call changed,
        // A's next call took B's call after the changed one, and A's last call was left).
        for (ga, gb) in groups.into_values().filter(|(ga, gb)| ga.len() == gb.len()) {
            self.bind(&ga, &gb, &mut pairs);
        }
        pairs.sort_unstable();
        pairs
    }

    /// The calls of one group of the same call (`same_calls`, `same_left`) paired: a call of A takes the first call
    /// of B left with, in turn: the exact input and the same result, the exact input, the same result, any.
    fn bind(&self, ga: &[usize], gb: &[usize], pairs: &mut Vec<(usize, usize)>) {
        let (a, b) = (self.a, self.b);
        let exact = |i: usize, j: usize| a.input[i].exact == b.input[j].exact;
        let tests: [&dyn Fn(usize, usize) -> bool; 4] = [&|i, j| exact(i, j) && self.same_result(i, j), &exact, &|i, j| self.same_result(i, j), &|_, _| true];
        let (mut done_a, mut done_b) = (vec![false; ga.len()], vec![false; gb.len()]);
        for test in tests {
            for (x, &i) in ga.iter().enumerate() {
                if done_a[x] {
                    continue;
                }
                if let Some(y) = (0..gb.len()).find(|&y| !done_b[y] && test(i, gb[y])) {
                    (done_a[x], done_b[y]) = (true, true);
                    pairs.push((i, gb[y]));
                }
            }
        }
    }

    /// The same call, left over: steps left only in A and only in B with one kind, name and tool and one input (ids
    /// and times aside; not empty) are paired wherever they are, by the rounds of pass 0 (`bind`). Pass 0 leaves a
    /// group with other counts in A and B to the ordered passes, and those cannot pair two calls that crossed another
    /// pair: two calls in parallel in another order in B, and B makes one of them again later. The pair takes the
    /// place of the step of A.
    fn same_left(&self, ops: &mut Vec<Op>) {
        let (a, b) = (self.a, self.b);
        let mut groups: HashMap<(u32, u64), (Vec<usize>, Vec<usize>)> = HashMap::new();
        let mut place_b = HashMap::new();
        for (k, op) in ops.iter().enumerate() {
            if let Op::B(j) = *op {
                if b.steps[j].input_chars > 0 {
                    groups.entry((self.key_b[j], b.input[j].loose)).or_default().1.push(j);
                    place_b.insert(j, k);
                }
            }
        }
        if groups.is_empty() {
            return;
        }
        for op in ops.iter() {
            if let Op::A(i) = *op {
                if a.steps[i].input_chars > 0 {
                    if let Some(g) = groups.get_mut(&(self.key_a[i], a.input[i].loose)) {
                        g.0.push(i);
                    }
                }
            }
        }
        let mut pairs = Vec::new();
        for (ga, gb) in groups.values_mut().filter(|(ga, _)| !ga.is_empty()) {
            gb.sort_unstable();
            self.bind(ga, gb, &mut pairs);
        }
        if pairs.is_empty() {
            return;
        }
        let partner: HashMap<usize, usize> = pairs.iter().copied().collect();
        let gone: HashSet<usize> = pairs.iter().map(|(_, j)| place_b[j]).collect();
        let mut k = 0;
        ops.retain_mut(|op| {
            k += 1;
            if let Op::A(i) = *op {
                if let Some(&j) = partner.get(&i) {
                    *op = Op::Pair(i, j);
                }
            }
            !gone.contains(&(k - 1))
        });
    }

    /// Two steps ended alike: failed or not, the error and the output (ids and times aside), the model.
    fn same_result(&self, i: usize, j: usize) -> bool {
        let (a, b) = (self.a, self.b);
        a.steps[i].has_error == b.steps[j].has_error
            && a.error[i].map(|h| h.loose) == b.error[j].map(|h| h.loose)
            && a.output[i].loose == b.output[j].loose
            && self.model_a[i] == self.model_b[j]
    }

    /// Pass 3 of `ops`: a step left only in A and one left only in B are a pair, first those with one kind, name and
    /// tool, then those with one kind, when no pair of the ops ran between them: none started strictly before one in
    /// its run and strictly after the other in its run (steps that started in one millisecond have no order). So
    /// siblings that ran in parallel and crossed are paired, and a pair of steps one after the other stays an anchor.
    /// A step of A takes, of the steps of B left, the one with the exact input, then the input ids and times aside,
    /// then the most alike (`bonus`), then the first. The pair takes the place of the step of A.
    fn crossed(&self, ops: &mut Vec<Op>) {
        let left_b: Vec<(usize, usize)> = ops.iter().enumerate().filter_map(|(k, op)| if let Op::B(j) = *op { Some((k, j)) } else { None }).collect();
        if left_b.is_empty() || !ops.iter().any(|op| matches!(op, Op::A(_))) {
            return;
        }
        let (a, b) = (self.a, self.b);
        // The pairs by start in A, with the latest start in B of those before and the earliest of those after.
        let mut anchors: Vec<(i64, i64)> = ops.iter().filter_map(|op| if let Op::Pair(i, j) = *op { Some((a.steps[i].started_at, b.steps[j].started_at)) } else { None }).collect();
        anchors.sort_unstable();
        let mut latest = vec![i64::MIN; anchors.len() + 1];
        for (k, &(_, sb)) in anchors.iter().enumerate() {
            latest[k + 1] = latest[k].max(sb);
        }
        let mut earliest = vec![i64::MAX; anchors.len() + 1];
        for k in (0..anchors.len()).rev() {
            earliest[k] = earliest[k + 1].min(anchors[k].1);
        }
        let apart = |i: usize, j: usize| {
            let (sa, sb) = (a.steps[i].started_at, b.steps[j].started_at);
            latest[anchors.partition_point(|&(x, _)| x < sa)] > sb || earliest[anchors.partition_point(|&(x, _)| x <= sa)] < sb
        };
        let mut gone = vec![false; ops.len()];
        for by_kind in [false, true] {
            for k in 0..ops.len() {
                let Op::A(i) = ops[k] else { continue };
                let best = left_b
                    .iter()
                    .enumerate()
                    .filter(|&(_, &(place, j))| !gone[place] && if by_kind { self.kind_a[i] == self.kind_b[j] } else { self.key_a[i] == self.key_b[j] } && !apart(i, j))
                    .max_by_key(|&(n, &(_, j))| (a.input[i].exact == b.input[j].exact, a.input[i].loose == b.input[j].loose, self.bonus(i, j), std::cmp::Reverse(n)));
                if let Some((_, &(place, j))) = best {
                    gone[place] = true;
                    ops[k] = Op::Pair(i, j);
                }
            }
        }
        let mut k = 0;
        ops.retain(|_| {
            k += 1;
            !gone[k - 1]
        });
    }

    /// Passes 1 and 2 of `ops`, in order: pairs with one kind, name and tool; then, between two of those, pairs with
    /// one kind. A step of a pair of `calls` (pass 0) is equal only to its partner, with the most bonus.
    fn ordered(&self, la: &[usize], lb: &[usize], calls: &[(usize, usize)]) -> Vec<Op> {
        // The place of each step's partner of pass 0 in the other list.
        let (mut pa, mut pb) = (vec![None; la.len()], vec![None; lb.len()]);
        if !calls.is_empty() {
            let place_a: HashMap<usize, usize> = la.iter().enumerate().map(|(x, &i)| (i, x)).collect();
            let place_b: HashMap<usize, usize> = lb.iter().enumerate().map(|(y, &j)| (j, y)).collect();
            for (i, j) in calls {
                let (x, y) = (place_a[i], place_b[j]);
                (pa[x], pb[y]) = (Some(y), Some(x));
            }
        }
        let alike = |x: usize, y: usize, same: &dyn Fn(usize, usize) -> bool| match (pa[x], pb[y]) {
            (None, None) => same(la[x], lb[y]),
            (p, _) => p == Some(y),
        };
        let bonus = |x: usize, y: usize| if pa[x] == Some(y) { MAX_BONUS } else { self.bonus(la[x], lb[y]) };
        let key = |i: usize, j: usize| self.key_a[i] == self.key_b[j];
        let kind = |i: usize, j: usize| self.kind_a[i] == self.kind_b[j];
        let firsts = lcs(la.len(), lb.len(), |x, y| alike(x, y, &key), bonus);
        let mut ops = Vec::with_capacity(la.len() + lb.len());
        let (mut x0, mut y0) = (0, 0);
        for (x, y) in firsts.into_iter().chain(std::iter::once((la.len(), lb.len()))) {
            let (ga, gb) = (&la[x0..x], &lb[y0..y]);
            let seconds = lcs(ga.len(), gb.len(), |u, v| alike(x0 + u, y0 + v, &kind), |u, v| bonus(x0 + u, y0 + v));
            let (mut u0, mut v0) = (0, 0);
            for (u, v) in seconds {
                ops.extend(ga[u0..u].iter().map(|&i| Op::A(i)));
                ops.extend(gb[v0..v].iter().map(|&j| Op::B(j)));
                ops.push(Op::Pair(ga[u], gb[v]));
                (u0, v0) = (u + 1, v + 1);
            }
            ops.extend(ga[u0..].iter().map(|&i| Op::A(i)));
            ops.extend(gb[v0..].iter().map(|&j| Op::B(j)));
            if x < la.len() {
                ops.push(Op::Pair(la[x], lb[y]));
            }
            (x0, y0) = (x + 1, y + 1);
        }
        ops
    }
}

/// The pairs of pass 0 (rising in A) put into the ops of the other passes (rising in A), so that the ops stay rising
/// in A: each before the first op of a later step of A, and before a step only in B that comes after it in B.
fn merge(ops: Vec<Op>, calls: Vec<(usize, usize)>) -> Vec<Op> {
    if calls.is_empty() {
        return ops;
    }
    // The step of A of each op or of the first op after it that has one.
    let mut next_a = vec![usize::MAX; ops.len() + 1];
    for k in (0..ops.len()).rev() {
        next_a[k] = match ops[k] {
            Op::Pair(i, _) | Op::A(i) => i,
            Op::B(_) => next_a[k + 1],
        };
    }
    let mut out = Vec::with_capacity(ops.len() + calls.len());
    let mut calls = calls.into_iter().peekable();
    for (k, op) in ops.into_iter().enumerate() {
        let before = |&(ci, cj): &(usize, usize)| ci < next_a[k] && (!matches!(op, Op::B(j) if cj > j));
        while let Some((ci, cj)) = calls.next_if(before) {
            out.push(Op::Pair(ci, cj));
        }
        out.push(op);
    }
    out.extend(calls.map(|(i, j)| Op::Pair(i, j)));
    out
}

/// `much(a, b)`: the larger is at least `ratio` times the smaller and larger by at least `floor`.
fn much(a: f64, b: f64, ratio: f64, floor: f64) -> bool {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    hi > lo && hi - lo >= floor && (lo <= 0.0 || hi / lo >= ratio)
}

/// `b / a` with two decimals, when `a` is above 0.
fn ratio(a: f64, b: f64) -> Option<f64> {
    (a > 0.0).then(|| (b / a * 100.0).round() / 100.0)
}

/// A pair's row: what differs.
fn judge(a: &Run, i: usize, b: &Run, j: usize, t: &DiffThresholds, depth: usize) -> DiffRow {
    let (sa, sb) = (&a.steps[i], &b.steps[j]);
    let mut row = DiffRow { a: Some(i), b: Some(j), depth, change: Change::Same, differs: vec![], same_except_ids: vec![], duration_ratio: None, token_ratio: None, cost_ratio: None };
    let mut text = |field: DiffField, how: Alike| match how {
        Alike::Same => {}
        Alike::ExceptIds => row.same_except_ids.push(field),
        Alike::Different => row.differs.push(field),
    };
    text(DiffField::Input, alike(a.input[i], b.input[j]));
    text(DiffField::Output, alike(a.output[i], b.output[j]));
    if sa.has_error != sb.has_error {
        row.differs.push(DiffField::Error);
    } else if sa.has_error {
        match (a.error[i], b.error[j]) {
            (Some(x), Some(y)) => text(DiffField::Error, alike(x, y)),
            (None, None) => {}
            _ => row.differs.push(DiffField::Error),
        }
    }
    if sa.kind != sb.kind {
        row.differs.push(DiffField::Kind);
    }
    if a.bare[i] != b.bare[j] {
        row.differs.push(DiffField::Name);
    }
    if sa.tool != sb.tool {
        row.differs.push(DiffField::Tool);
    }
    if sa.model != sb.model {
        row.differs.push(DiffField::Model);
    }
    let (dr, dm) = (t.duration_ratio.unwrap_or(2.0), t.duration_ms.unwrap_or(0) as f64);
    match (sa.duration_ms, sb.duration_ms) {
        (Some(x), Some(y)) if much(x as f64, y as f64, dr, dm) => {
            row.differs.push(DiffField::Duration);
            row.duration_ratio = ratio(x as f64, y as f64);
        }
        (Some(_), None) | (None, Some(_)) => row.differs.push(DiffField::Duration),
        _ => {}
    }
    let tokens = |s: &DiffStep| s.input_tokens.saturating_add(s.output_tokens) as f64;
    if much(tokens(sa), tokens(sb), t.token_ratio.unwrap_or(2.0), t.tokens.unwrap_or(0) as f64) {
        row.differs.push(DiffField::Tokens);
        row.token_ratio = ratio(tokens(sa), tokens(sb));
    }
    if let (Some(x), Some(y)) = (sa.cost, sb.cost) {
        if much(x, y, t.cost_ratio.unwrap_or(2.0), t.cost.unwrap_or(0.0)) {
            row.differs.push(DiffField::Cost);
            row.cost_ratio = ratio(x, y);
        }
    }
    row.differs.sort_unstable();
    row.same_except_ids.sort_unstable();
    if !row.differs.is_empty() {
        row.change = Change::Changed;
    }
    row
}

fn only(a: Option<usize>, b: Option<usize>, depth: usize) -> DiffRow {
    let change = if a.is_some() { Change::OnlyA } else { Change::OnlyB };
    DiffRow { a, b, depth, change, differs: vec![], same_except_ids: vec![], duration_ratio: None, token_ratio: None, cost_ratio: None }
}

/// The rows of the alignment, in tree order (iterative: a chain of 2,000 nested spans needs no stack).
fn rows(a: &Run, b: &Run, t: &DiffThresholds) -> Vec<DiffRow> {
    let sides = Sides::new(a, b);
    let mut rows = Vec::with_capacity(a.steps.len() + b.steps.len());
    let mut stack: Vec<(std::vec::IntoIter<Op>, usize)> = vec![(sides.ops(&a.tops, &b.tops, true).into_iter(), 0)];
    while let Some((ops, depth)) = stack.last_mut() {
        let depth = *depth;
        let Some(op) = ops.next() else {
            stack.pop();
            continue;
        };
        let inside = match op {
            Op::Pair(i, j) => {
                rows.push(judge(a, i, b, j, t, depth));
                sides.ops(&a.children[i], &b.children[j], false)
            }
            Op::A(i) => {
                rows.push(only(Some(i), None, depth));
                a.children[i].iter().map(|&c| Op::A(c)).collect()
            }
            Op::B(j) => {
                rows.push(only(None, Some(j), depth));
                b.children[j].iter().map(|&c| Op::B(c)).collect()
            }
        };
        if !inside.is_empty() {
            stack.push((inside.into_iter(), depth + 1));
        }
    }
    rows
}

/// The first difference (rules at the top of the file): a row's start at the row, its end after its children. Only
/// the fields that `counts` takes count; a step of one run only counts when `only` says so (`only_counts`).
fn first_difference(rows: &[DiffRow], only: &[bool], counts: impl Fn(&DiffRow, DiffField) -> bool) -> Option<(usize, Moment)> {
    let starts = |k: usize, r: &DiffRow| match r.change {
        Change::OnlyA | Change::OnlyB => only[k],
        _ => r.differs.iter().any(|&d| d.at_start() && counts(r, d)),
    };
    let ends = |r: &DiffRow| r.differs.iter().any(|&d| !d.at_start() && counts(r, d));
    let mut open: Vec<usize> = Vec::new();
    for (k, row) in rows.iter().enumerate() {
        while let Some(&top) = open.last() {
            if rows[top].depth < row.depth {
                break;
            }
            open.pop();
            if ends(&rows[top]) {
                return Some((top, Moment::End));
            }
        }
        if starts(k, row) {
            return Some((k, Moment::Start));
        }
        open.push(k);
    }
    open.into_iter().rev().find(|&k| ends(&rows[k])).map(|k| (k, Moment::End))
}

/// For each row: does it count for `first_difference` as a step of one run only? A run that was cut (`truncated`)
/// has steps after its cut that are in neither its steps nor the alignment, so a step of the other run that is
/// only in that run can be one of those. Such a step (only in A when B was cut, only in B when A was cut) counts only
/// when one of its siblings in the alignment is a pair with a later step of its run: the cut run got past it. The
/// steps at the end of a list of siblings stay in the alignment and in `counts`; they are not a first difference.
fn only_counts(rows: &[DiffRow], a_cut: bool, b_cut: bool) -> Vec<bool> {
    let mut out = vec![true; rows.len()];
    if !a_cut && !b_cut {
        return out;
    }
    // The list of siblings of each row (rows in tree order: a list goes on until a row of a smaller depth).
    let mut list = vec![0usize; rows.len()];
    let mut open: Vec<usize> = Vec::new();
    let mut lists = 0;
    for (k, r) in rows.iter().enumerate() {
        open.truncate(r.depth + 1);
        while open.len() <= r.depth {
            open.push(lists);
            lists += 1;
        }
        list[k] = open[r.depth];
    }
    // The last step of A and of B (tree order) that is in a pair, in each list.
    let mut last: Vec<Option<(usize, usize)>> = vec![None; lists];
    for (k, r) in rows.iter().enumerate() {
        if let (Some(i), Some(j)) = (r.a, r.b) {
            let l = &mut last[list[k]];
            *l = Some(l.map_or((i, j), |(x, y)| (x.max(i), y.max(j))));
        }
    }
    for (k, r) in rows.iter().enumerate() {
        let last = last[list[k]];
        match (r.change, r.a, r.b) {
            (Change::OnlyA, Some(i), _) => out[k] = !b_cut || last.is_some_and(|(x, _)| x > i),
            (Change::OnlyB, _, Some(j)) => out[k] = !a_cut || last.is_some_and(|(_, y)| y > j),
            _ => {}
        }
    }
    out
}

/// The words that say a run was cut (`DiffRun::truncated`), or None.
fn cut_words(a: &DiffRun, b: &DiffRun) -> Option<String> {
    let rest = "a step after the cut is not compared";
    match (a.truncated, b.truncated) {
        (true, true) => Some(format!("A and B were cut: {} of {} spans read in A, {} of {} in B; {rest}", a.step_count, a.span_count, b.step_count, b.span_count)),
        (true, false) => Some(format!("A was cut: {} of {} spans read; {rest}", a.step_count, a.span_count)),
        (false, true) => Some(format!("B was cut: {} of {} spans read; {rest}", b.step_count, b.span_count)),
        (false, false) => None,
    }
}

impl TraceDiff {
    /// When a run was cut (`DiffRun::truncated`), the words that say so, as at the end of `FirstDifference::summary`:
    /// `A and B were cut: 30 of 43 spans read in A, 30 of 43 in B; a step after the cut is not compared`.
    pub fn cut_note(&self) -> Option<String> {
        cut_words(&self.a, &self.b)
    }
}

/// The round of `first_difference` in which a field of a row counts when the runs got other inputs: 0 what the runs
/// did (another kind, name, tool or model; a failure of one step only), 1 time, tokens and cost, 2 the texts.
fn round(a: &Run, b: &Run, row: &DiffRow, d: DiffField) -> u8 {
    match d {
        DiffField::Kind | DiffField::Name | DiffField::Tool | DiffField::Model => 0,
        DiffField::Error if row.a.zip(row.b).is_some_and(|(i, j)| a.steps[i].has_error != b.steps[j].has_error) => 0,
        DiffField::Duration | DiffField::Tokens | DiffField::Cost => 1,
        DiffField::Input | DiffField::Output | DiffField::Error => 2,
    }
}

/// The input of the first step (tree order) that has one: what the run was asked.
fn first_input(r: &Run) -> Option<Hashes> {
    r.steps.iter().position(|s| s.input_chars > 0).map(|i| r.input[i])
}

/// `kind "name"` of a step, for a summary.
fn label(s: &DiffStep) -> String {
    if s.name.is_empty() {
        s.kind.clone()
    } else {
        format!("{} {:?}", s.kind, s.name)
    }
}

/// The words of a first difference.
fn summary(a: &DiffRun, b: &DiffRun, row: &DiffRow) -> String {
    let opt = |v: &Option<String>| v.as_deref().map_or_else(|| "none".to_string(), |s| format!("{s:?}"));
    match (row.a, row.b) {
        (Some(i), None) => format!("A[{i}] ({}) has no step like it in B", label(&a.steps[i])),
        (None, Some(j)) => {
            let s = &b.steps[j];
            format!("B[{j}] ({}) has no step like it in A{}", label(s), if s.has_error { "; it failed" } else { "" })
        }
        (Some(i), Some(j)) => {
            let (sa, sb) = (&a.steps[i], &b.steps[j]);
            let parts: Vec<String> = row
                .differs
                .iter()
                .map(|d| match d {
                    DiffField::Kind => format!("kind {} in A, {} in B", sa.kind, sb.kind),
                    DiffField::Name => format!("name {:?} in A, {:?} in B", sa.name, sb.name),
                    DiffField::Tool => format!("tool {} in A, {} in B", opt(&sa.tool), opt(&sb.tool)),
                    DiffField::Model => format!("model {} in A, {} in B", opt(&sa.model), opt(&sb.model)),
                    DiffField::Input => "another input".into(),
                    DiffField::Output => "another output".into(),
                    DiffField::Error if sa.has_error && !sb.has_error => "failed only in A".into(),
                    DiffField::Error if sb.has_error && !sa.has_error => "failed only in B".into(),
                    DiffField::Error => "another error".into(),
                    DiffField::Duration => {
                        let ms = |v: Option<i64>| v.map_or_else(|| "no end".to_string(), |v| format!("{v} ms"));
                        let x = row.duration_ratio.map_or(String::new(), |r| format!(" ({r}x)"));
                        format!("time {} in A, {} in B{x}", ms(sa.duration_ms), ms(sb.duration_ms))
                    }
                    DiffField::Tokens => format!("tokens {} in A, {} in B", sa.input_tokens + sa.output_tokens, sb.input_tokens + sb.output_tokens),
                    DiffField::Cost => format!("cost ${} in A, ${} in B", sa.cost.unwrap_or(0.0), sb.cost.unwrap_or(0.0)),
                })
                .collect();
            let what = if sa.kind == sb.kind && sa.name == sb.name { label(sb) } else { format!("{} / {}", label(sa), label(sb)) };
            format!("A[{i}] and B[{j}], {what}: {}", parts.join("; "))
        }
        (None, None) => String::new(),
    }
}

/// The diff of two runs that were read.
fn compare(a: Run, b: Run, thresholds: DiffThresholds) -> TraceDiff {
    let alignment = rows(&a, &b, &thresholds);
    let mut counts = DiffCounts::default();
    for r in &alignment {
        match r.change {
            Change::Same => counts.same += 1,
            Change::Changed => counts.changed += 1,
            Change::OnlyA => counts.only_a += 1,
            Change::OnlyB => counts.only_b += 1,
        }
    }
    let same_input = match (first_input(&a), first_input(&b)) {
        (Some(x), Some(y)) => alike(x, y) != Alike::Different,
        (x, y) => x.is_none() && y.is_none(),
    };
    let only = only_counts(&alignment, a.truncated, b.truncated);
    let first = if same_input {
        first_difference(&alignment, &only, |_, _| true)
    } else {
        (0..=2).find_map(|n| first_difference(&alignment, &only, |r, d| round(&a, &b, r, d) <= n))
    };
    let (a, b) = (a.answer(), b.answer());
    let first_difference = first.map(|(k, at)| {
        let r = &alignment[k];
        let mut summary = summary(&a, &b, r);
        if let Some(cut) = cut_words(&a, &b) {
            summary = format!("{summary}; {cut}");
        }
        FirstDifference { row: k, a: r.a, b: r.b, change: r.change, differs: r.differs.clone(), at, summary }
    });
    TraceDiff { first_difference, same_input, counts, a, b, alignment, thresholds }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new empty folder, made at once, deleted at the end.
    struct Tmp(std::path::PathBuf);

    impl Tmp {
        fn new() -> Tmp {
            static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let d = std::env::temp_dir().join(format!("magpie-diff-read-{}-{}-{nanos}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
            std::fs::create_dir(&d).expect("a new folder");
            Tmp(d)
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The old read of a run, the reference: `get_span` for each step, in the order of the start.
    fn run_by_get_span(st: &Store, trace_id: &str, max_steps: usize, preview: usize, keys: &RandomState) -> Option<Run> {
        let (count, hits, next) = {
            let s = st.searcher();
            let q = term(st.fields.trace_id, trace_id);
            st.count_and_page(&s, &*q, f::STARTED_AT, f::SPAN_ID, LIST_DIFF, Sort::Oldest, max_steps, None, &st.spans().1).unwrap()
        };
        if count == 0 {
            return None;
        }
        let budget = TEXT_BYTES.with(Cell::get);
        let mut truncated = next.is_some();
        let mut seen = HashSet::new();
        let mut bytes = 0usize;
        let mut read = Vec::new();
        for h in hits {
            if !seen.insert(h.id.clone()) {
                continue;
            }
            if bytes >= budget {
                truncated = true;
                break;
            }
            let Some(span) = st.get_span(trace_id, &h.id).unwrap() else { continue };
            bytes = bytes.saturating_add(span.input.len() + span.output.len() + span.error.as_ref().map_or(0, String::len));
            read.push(Read::of(span, preview, keys));
        }
        Some(Run::new(trace_id.to_owned(), count, truncated, read))
    }

    /// The two reads of `trace` give the same steps with the same texts (by their hashes). Returns the run.
    fn same_read(st: &Store, trace: &str, max_steps: usize, budget: usize, ctx: &str) -> DiffRun {
        with_text_bytes(budget, || {
            let keys = RandomState::new();
            let new = st.diff_run(trace, max_steps, 40, &keys).unwrap().unwrap_or_else(|| panic!("{ctx}: no run"));
            let old = run_by_get_span(st, trace, max_steps, 40, &keys).unwrap();
            let d = compare(new, old, DiffThresholds::default().resolved().unwrap());
            assert_eq!(d.a, d.b, "{ctx}: the steps");
            assert_eq!((d.counts.same, &d.first_difference), (d.a.step_count, &None), "{ctx}: the texts");
            assert!(d.alignment.iter().all(|r| r.same_except_ids.is_empty()), "{ctx}: the ids in the texts");
            d.a
        })
    }

    /// The next number of a made-up row (xorshift), below `n`.
    fn below(x: &mut u64, n: u64) -> u64 {
        *x ^= *x << 13;
        *x ^= *x >> 7;
        *x ^= *x << 17;
        *x % n
    }

    fn text(x: &mut u64, words: u64) -> String {
        (0..words).map(|_| format!("w{} ", below(x, 100_000))).collect()
    }

    #[test]
    fn a_run_read_in_store_order_is_the_run_read_span_by_span() {
        // What the cases had, so that none passes by an empty case: a cut by steps, a cut by text, a run in many
        // segments, equal starts of copies, owners of pieces.
        let mut had = [0u64; 5];
        for seed in 1..=24u64 {
            let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let dir = Tmp::new();
            let pieces = seed % 2 == 0;
            let block = [16_384, 1 << 20][(seed / 2 % 2) as usize];
            let st = Store::open(&dir.0, crate::Options { pieces, docstore_block_bytes: block, durability: crate::Durability::None, commit_interval: None, ..Default::default() }).unwrap();
            let shared: Vec<String> = (0..4).map(|_| text(&mut x, 900)).collect();
            let ids = 20 + below(&mut x, 100);
            let t0 = 1_700_000_000_000i64;
            for batch in 0..1 + below(&mut x, 14) {
                let mut spans = Vec::new();
                for _ in 0..1 + below(&mut x, 60) {
                    let (id, trace) = (below(&mut x, ids), ["a", "a", "a", "b"][below(&mut x, 4) as usize]);
                    // Few different starts: copies of one id with one start and with others.
                    let mut s = Span::new(trace, format!("s{id}"), "tool_call", t0 + (id * 10 + below(&mut x, 3) * 400) as i64);
                    s.name = format!("n{}", below(&mut x, 3));
                    s.parent_span_id = (id > 0).then(|| format!("s{}", id / 3));
                    s.input = match below(&mut x, 3) {
                        0 => shared[below(&mut x, 4) as usize].clone() + &text(&mut x, 5),
                        n => text(&mut x, n * 40),
                    };
                    s.output = if below(&mut x, 4) == 0 { shared[below(&mut x, 4) as usize].clone() } else { text(&mut x, 8) };
                    s.error = (below(&mut x, 9) == 0).then(|| text(&mut x, 6));
                    if below(&mut x, 5) == 0 {
                        spans.push(s.clone()); // the same line twice
                    }
                    spans.push(s);
                }
                // An upsert deletes the copies before it; a trace deleted and written again.
                match below(&mut x, 5) {
                    0 => {
                        let mut once = HashSet::new();
                        spans.retain(|s| once.insert((s.trace_id.clone(), s.span_id.clone())));
                        st.upsert(spans).unwrap();
                    }
                    1 if batch > 3 => {
                        st.delete_trace("b").unwrap();
                        st.write(spans).unwrap();
                    }
                    _ => {
                        st.write(spans).unwrap();
                    }
                }
                st.commit().unwrap();
            }
            for trace in ["a", "b"] {
                if st.get_trace(trace).unwrap().is_empty() {
                    continue;
                }
                let s = st.searcher();
                had[2] += u64::from(s.segment_readers().len() > 3);
                let hits = st.count_and_page(&s, &*term(st.fields.trace_id, trace), f::STARTED_AT, f::SPAN_ID, LIST_DIFF, Sort::Oldest, 1, None, &st.spans().1).unwrap().1;
                had[3] += u64::from(st.latest_copies(&s, trace, &hits).unwrap()[0].len() > 1);
                for max_steps in [1, 7, 40, MAX_DIFF_STEPS] {
                    for budget in [1, 900, 20_000, MAX_DIFF_TEXT_BYTES] {
                        let run = same_read(&st, trace, max_steps, budget, &format!("seed {seed}, {trace}, {max_steps} steps, {budget} bytes"));
                        had[0] += u64::from(run.truncated && budget == MAX_DIFF_TEXT_BYTES);
                        had[1] += u64::from(run.truncated && max_steps == MAX_DIFF_STEPS);
                    }
                }
            }
            had[4] += crate::store::testing::owner_counts(&st)[3];
        }
        println!("cut by steps, cut by text, in many segments, copies with one start, owners read: {had:?}");
        assert!(had.iter().all(|n| *n > 0), "a case that never came: {had:?}");
    }

    #[test]
    fn a_span_id_with_no_term_is_no_step_as_get_span_does_not_find_it() {
        let dir = Tmp::new();
        let st = Store::open(&dir.0, crate::Options { durability: crate::Durability::None, commit_interval: None, ..Default::default() }).unwrap();
        crate::store::testing::OLD_IDS.set(true); // a store of an older build
        for (i, n) in [3, 65_530, 65_531].into_iter().enumerate() {
            st.write(vec![Span::new("a", "x".repeat(n), "tool_call", 1000 + i as i64)]).unwrap();
        }
        st.commit().unwrap();
        assert_eq!(same_read(&st, "a", 10, MAX_DIFF_TEXT_BYTES, "long ids").step_count, 2);
    }

    fn h(text: &str) -> (u64, u64) {
        let keys = RandomState::new();
        let x = Hashes::of(text, &keys);
        (x.exact, x.loose)
    }

    fn loose_same(x: &str, y: &str) -> bool {
        let keys = RandomState::new();
        Hashes::of(x, &keys).loose == Hashes::of(y, &keys).loose
    }

    #[test]
    fn ids_and_times_are_taken_out_of_the_loose_hash() {
        // Each pair differs only in an id or a time.
        for (x, y) in [
            ("order 550e8400-e29b-41d4-a716-446655440000 done", "order 123e4567-e89b-12d3-a456-426614174000 done"),
            ("today is 2026-12-11.", "today is 2026-12-12."),
            ("at 2026-12-11T10:30:15.123Z ok", "at 2026-12-12T08:01:59.9+05:30 ok"),
            ("at 2026-12-11 10:30 ok", "at 2027-01-01 23:59 ok"),
            ("ts=1765432100000", "ts=1765432199999"),
            ("trace 4bf92f3577b34da6a3ce929d0e0e4736 x", "trace 0af7651916cd43dd8448eb211c80319c x"),
            ("tool_call_id: call_Ab3dEfGh7JkLmN0pQr", "tool_call_id: call_Zz9yXwVu1TsRqPoN2m"),
        ] {
            assert!(loose_same(x, y), "{x:?} vs {y:?}");
            assert_ne!(h(x).0, h(y).0);
        }
        // Not ids or times: these must differ.
        for (x, y) in [
            ("refund 42", "refund 43"),
            ("short id a1b2c3d4", "short id a1b2c3d5"),
            ("the order is late", "the order is lost"),
            ("123456789", "123456788"), // 9 digits: kept
            ("abcdefghijklmnopq", "abcdefghijklmnopr"), // no digit: a word
            ("2026-12-11x", "2026-12-12x"),             // not a whole date
        ] {
            assert!(!loose_same(x, y), "{x:?} vs {y:?}");
        }
        // A text with no id has the same hash both ways.
        let (e, l) = h("plain words");
        assert_eq!(e, l);
    }

    #[test]
    fn a_preview_counts_characters() {
        assert_eq!(preview("héllo", 2), ("hé".into(), 5, true));
        assert_eq!(preview("héllo", 5), ("héllo".into(), 5, false));
        assert_eq!(preview("héllo", 9), ("héllo".into(), 5, false));
        assert_eq!(preview("", 0), ("".into(), 0, false));
        assert_eq!(preview("ab", 0), ("".into(), 2, true));
    }

    #[test]
    fn names_are_compared_without_model_and_tool() {
        assert_eq!(bare_name("chat gpt-4o", Some("gpt-4o"), None), bare_name("chat gpt-5", Some("gpt-5"), None));
        assert_eq!(bare_name("execute_tool search", None, Some("search")), bare_name("execute_tool fetch", None, Some("fetch")));
        assert_ne!(bare_name("chat a", Some("a"), None), bare_name("talk b", Some("b"), None));
        assert_eq!(bare_name("plan", Some(""), None), "plan");
    }

    #[test]
    fn attributes_by_flat_and_nested_paths() {
        let flat = serde_json::json!({"gen_ai.tool.name": "lookup"});
        let nested = serde_json::json!({"gen_ai": {"tool": {"name": "lookup"}}});
        let mixed = serde_json::json!({"gen_ai": {"tool.name": "lookup"}});
        for v in [flat, nested, mixed] {
            assert_eq!(attr_str(Some(&v), "gen_ai.tool.name").as_deref(), Some("lookup"), "{v}");
        }
        assert_eq!(attr_str(Some(&serde_json::json!({"gen_ai.tool.name": 3})), "gen_ai.tool.name"), None);
        assert_eq!(attr_str(None, "gen_ai.tool.name"), None);
    }

    #[test]
    fn lcs_takes_the_most_pairs_then_the_most_alike() {
        // keys: a b c vs a x b c -> pairs a-a, b-b, c-c
        let (ka, kb) = (["a", "b", "c"], ["a", "x", "b", "c"]);
        assert_eq!(lcs(3, 4, |x, y| ka[x] == kb[y], |_, _| 0), vec![(0, 0), (1, 2), (2, 3)]);
        // One S in A, two in B: the pair is with the S most alike (bonus), not the first.
        let (ka, kb) = (["s"], ["s", "s"]);
        assert_eq!(lcs(1, 2, |x, y| ka[x] == kb[y], |_, y| if y == 1 { 4 } else { 1 }), vec![(0, 1)]);
        assert_eq!(lcs(1, 2, |x, y| ka[x] == kb[y], |_, y| if y == 0 { 4 } else { 1 }), vec![(0, 0)]);
        // A pair more is worth more than any bonus.
        let (ka, kb) = (["p", "q"], ["q", "p", "q"]);
        assert_eq!(lcs(2, 3, |x, y| ka[x] == kb[y], |x, y| if (x, y) == (1, 0) { 4 } else { 0 }).len(), 2);
        // Empty lists.
        assert!(lcs(0, 3, |_, _| true, |_, _| 0).is_empty());
        assert!(lcs(2, 0, |_, _| true, |_, _| 0).is_empty());
        // Alike at the start and at the end: taken first, the middle by the table.
        let (ka, kb) = (["a", "m", "z"], ["a", "n", "m", "z"]);
        assert_eq!(lcs(3, 4, |x, y| ka[x] == kb[y], |_, _| MAX_BONUS), vec![(0, 0), (1, 2), (2, 3)]);
    }

    #[test]
    fn much_needs_the_ratio_and_the_floor() {
        assert!(much(100.0, 400.0, 2.0, 250.0));
        assert!(!much(100.0, 300.0, 2.0, 250.0)); // 200 more: under the floor
        assert!(!much(1000.0, 1900.0, 2.0, 250.0)); // 1.9x
        assert!(much(0.0, 300.0, 2.0, 250.0));
        assert!(!much(0.0, 0.0, 2.0, 0.0));
        assert!(much(400.0, 100.0, 2.0, 250.0)); // faster counts too
    }
}
