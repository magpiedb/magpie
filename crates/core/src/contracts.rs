//! Executable trace contracts (D702): a rule that every trace of a scope must keep, checked against the store as it
//! is now, with a verdict that says PASS, FAIL or UNKNOWN and the evidence of each trace that failed.
//!
//! A contract is `mode` (`forbid` or `require`) of a predicate: steps (steps.rs), branches of steps (`anyOf`), or a
//! budget of cost (`costAbove`). With `forEach`, the predicate is asked once for each span that meets the `forEach`
//! span (its "anchor"), as a first step of each branch that takes only that span.
//!
//! Three values, per trace: a predicate holds (a match with every value it needs), does not hold (no match, and no
//! value it needs is missing), or is UNKNOWN: a span that could take a step (it meets the step's span conditions
//! other than `attributes`) has no value of an attribute that the step tests, of a field of `same` it is compared
//! on, or no end where a `completedBefore`/`completedAfter` needs one. A contract never guesses a missing value.
//!
//! - `forbid`: holds -> FAIL, does not hold -> PASS, UNKNOWN -> UNKNOWN. With `forEach`: FAIL when it holds for one
//!   anchor; else UNKNOWN when it is UNKNOWN for one; else PASS.
//! - `require`: holds -> PASS, does not hold -> FAIL. With `forEach`: FAIL when it does not hold for one anchor;
//!   else UNKNOWN when it is UNKNOWN for one; else PASS.
//! - `anyOf`: holds when a branch holds (the first one is the evidence), else UNKNOWN when a branch is UNKNOWN.
//! - `costAbove` (only `forbid`, no `forEach`): the sum of `costNanos` of the spans (each copy) that meet its span is
//!   above `nanos`. No such span, or one with no cost: UNKNOWN.
//!
//! The population (`scopedTraces`): the traces that meet `scope` (and `heldOut` of a verify), and with `forEach`,
//! that have an anchor. Every part of a check has a bound (`ContractLimits`): past it, the check stops with the
//! bound in `limitHit`, and the traces it did not check are UNKNOWN. A bound is never an error and never a PASS.
//!
//! One call reads ONE commit of both indexes (`Store::both`), so a commit during the check changes nothing of it.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering as AtomicOrdering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tantivy::collector::{Collector, Count, SegmentCollector};
use tantivy::columnar::{Column, StrColumn};
use tantivy::query::{BooleanQuery, Query, TermSetQuery};
use tantivy::{DocId, Searcher, SegmentOrdinal, SegmentReader, Term};

use crate::packs::At;
use crate::query::{check_levels, DistinctNum, InNumSet, Levels, NumRange, NumSet, Plan, Text};
use crate::span::{f, DOC_TRACE};
use crate::steps::{attribute_path_ok, columns, Budget, Charge, Cut, Pattern, RawRow, Rows, SameField, Scalar, StepRows, TraceData, Values, Walk, WithParent, MAX_STEPS};
use crate::termfile::After;
use crate::{Error, Filter, Result, Step, Store, TraceFilter};

/// The `version` of a contract that this build takes.
pub const CONTRACT_VERSION: u16 = 1;
/// The most contracts in one `Store::check_contracts`.
pub const MAX_CONTRACTS: usize = 8;
/// The most trace ids in `knownFailures` and `knownSuccesses` together.
pub const MAX_VERIFY_IDS: usize = 1000;
/// The largest `minTraces`: the bound of the traces of a check.
pub const MAX_MIN_TRACES: u32 = 50_000;
/// The most filters (each `Filter` and `TraceFilter`, nested ones too) in one contract.
pub const MAX_CONTRACT_FILTERS: usize = 256;
/// The most different attribute paths that one branch tests or compares.
pub const MAX_BRANCH_PATHS: usize = 16;
/// The most failures and the most unknowns that a report shows (the first by trace id).
pub const MAX_SAMPLES: usize = 10;
/// The most steps of all branches of `anyOf` together, with the `forEach` span once in each.
pub const MAX_CONTRACT_STEPS: usize = 64;
/// The most branches of `anyOf`.
pub const MAX_CONTRACT_BRANCHES: usize = 8;

/// A rule that every trace of a scope must keep (module docs).
///
/// JSON: `{"version": 1, "scope": {"name": "checkout"}, "mode": "forbid", "predicate": {"steps": [{"span":
/// {"kind": "tool_call", "hasError": true}}]}}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Contract {
    /// Must be 1 (`CONTRACT_VERSION`).
    pub version: u16,
    /// The traces the rule is for. `{}`: every trace. Required, so that "all traces" is written on purpose.
    pub scope: TraceFilter,
    /// Fewer traces in the population than this: the verdict is UNKNOWN. 1 to 50,000; 1 when left out.
    #[serde(default = "one")]
    pub min_traces: u32,
    pub mode: ContractMode,
    /// Ask the predicate once for each span of the trace that meets this span ("anchor").
    #[serde(default)]
    pub for_each: Option<Anchor>,
    pub predicate: Predicate,
}

fn one() -> u32 {
    1
}

/// JSON: `"forbid"` or `"require"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContractMode {
    /// No trace may meet the predicate.
    Forbid,
    /// Every trace must meet the predicate.
    Require,
}

/// The span that `forEach` pins: `{"as": "charge", "span": {"name": "charge"}}`. The steps name it by `as`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Anchor {
    #[serde(rename = "as")]
    pub label: String,
    pub span: Filter,
}

/// What a contract asks of a trace: exactly one of these. JSON: `{"steps": [...]}`, `{"anyOf": [[...], [...]]}`,
/// `{"costAbove": {"span": {...}, "nanos": 1000000000}}`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum Predicate {
    /// The trace matches these steps (1 to 16), as `TraceQuery::steps`.
    Steps(Vec<Step>),
    /// The trace matches the steps of one branch (1 to 8 branches, each of 1 to 16 steps, at most 64 in all).
    AnyOf(Vec<Vec<Step>>),
    /// The sum of the cost of the spans that meet `span` is above `nanos`.
    CostAbove(CostAbove),
}

impl PartialEq for Predicate {
    fn eq(&self, other: &Predicate) -> bool {
        serde_json::to_value(self).ok() == serde_json::to_value(other).ok()
    }
}

/// A budget of cost: the spans (each copy) that meet `span`, and the most their `costNanos` may sum to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CostAbove {
    pub span: Filter,
    /// Nano-dollars: one dollar is 1000000000. The predicate holds when the sum is strictly above it.
    pub nanos: u64,
}

/// A contract and traces whose verdict is known: does the contract catch the failures and pass the successes?
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VerifyQuery {
    pub contract: Contract,
    /// Traces that must FAIL. Required (`[]` for none).
    pub known_failures: Vec<String>,
    /// Traces that must PASS. Required (`[]` for none).
    pub known_successes: Vec<String>,
    /// Only the traces that also meet this filter (traces not used to write the contract).
    #[serde(default)]
    pub held_out: Option<TraceFilter>,
}

/// JSON: `"PASS"`, `"FAIL"` or `"UNKNOWN"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Verdict {
    Pass,
    Fail,
    Unknown,
}

/// The bound a check stopped at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LimitHit {
    /// More traces in the population than `ContractLimits::traces`.
    Traces,
    /// More spans in those traces than `ContractLimits::spans`.
    Spans,
    /// More spans that could take a step (each copy, each step) than `ContractLimits::rows`.
    Rows,
    /// More spans whose parent is read (a tree relation) than `ContractLimits::tree_spans`.
    TreeSpans,
    /// More steps of work than `ContractLimits::work`.
    Work,
    /// More bytes of stored spans read than `ContractLimits::stored_bytes`.
    StoredBytes,
    /// More bytes kept in memory than `ContractLimits::retained_bytes`.
    RetainedBytes,
    /// More keys in the memo of one trace than `ContractLimits::memo`.
    Memo,
    /// More bytes of evidence than `ContractLimits::evidence_bytes`.
    EvidenceBytes,
}

/// Why a trace has its verdict. JSON: camelCase.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EvidenceCode {
    ForbiddenMatch,
    RequiredMatch,
    RequirementMissing,
    ForbiddenAbsent,
    BudgetExceeded,
    WithinBudget,
    MissingScalar,
    MissingEnd,
    MissingCost,
    NoCostRows,
    LimitHit,
}

impl EvidenceCode {
    /// The fixed words of the code: never a value of a span.
    pub fn reason(self) -> &'static str {
        match self {
            EvidenceCode::ForbiddenMatch => "the spans in stepSpans match the forbidden steps",
            EvidenceCode::RequiredMatch => "the spans in stepSpans match the required steps",
            EvidenceCode::RequirementMissing => "no spans of the trace match the required steps",
            EvidenceCode::ForbiddenAbsent => "no spans of the trace match the forbidden steps",
            EvidenceCode::BudgetExceeded => "the sum of costNanos of the spans in costSpanIds is above the budget",
            EvidenceCode::WithinBudget => "the sum of costNanos of the spans in costSpanIds is at or under the budget",
            EvidenceCode::MissingScalar => "a span that could take a step has no single value of an attribute or field that the step tests or compares",
            EvidenceCode::MissingEnd => "a span that could take a step has no end, and a completed relation needs it",
            EvidenceCode::MissingCost => "a span that counts toward the budget has no costNanos",
            EvidenceCode::NoCostRows => "no span of the trace counts toward the budget",
            EvidenceCode::LimitHit => "the check stopped at a bound before this trace",
        }
    }
}

/// The evidence of the verdict of one trace.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Evidence {
    pub trace_id: String,
    pub code: EvidenceCode,
    /// Fixed words of the code (`EvidenceCode::reason`).
    pub reason: String,
    /// With `forEach`: the anchor span this evidence is of.
    pub anchor_span_id: Option<String>,
    /// The branch of a match (0 for `steps`); for an UNKNOWN, the branch where the value is missing.
    pub branch: Option<usize>,
    /// A match: the spans of each step of the branch (the `forEach` span left out), as `TraceRef::step_spans`.
    pub step_spans: Vec<Vec<String>>,
    /// `costAbove`: the spans that count toward the budget (each copy), by start.
    pub cost_span_ids: Vec<String>,
    /// An UNKNOWN: the span with the missing value.
    pub missing_span_id: Option<String>,
}

impl Evidence {
    fn new(trace_id: &str, code: EvidenceCode) -> Evidence {
        Evidence {
            trace_id: trace_id.to_string(),
            code,
            reason: code.reason().to_string(),
            anchor_span_id: None,
            branch: None,
            step_spans: Vec::new(),
            cost_span_ids: Vec::new(),
            missing_span_id: None,
        }
    }
}

/// The answer of `Store::check_contract`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckReport {
    /// UNKNOWN when `belowMinimum`, `truncated` or `unknownTraces` > 0 (even with failures); else FAIL when a trace
    /// failed; else PASS.
    pub verdict: Verdict,
    /// The population: passed + failed + unknown.
    pub scoped_traces: u64,
    /// The traces that were checked (an UNKNOWN of a missing value is checked).
    pub checked_traces: u64,
    pub passed_traces: u64,
    pub failed_traces: u64,
    /// UNKNOWN traces, and the traces a bound left unchecked.
    pub unknown_traces: u64,
    /// A bound stopped the check (`limitHit`).
    pub truncated: bool,
    pub limit_hit: Option<LimitHit>,
    /// `scopedTraces` < `minTraces`.
    pub below_minimum: bool,
    /// The first 10 failures by trace id.
    pub failures: Vec<Evidence>,
    /// The first 10 checked UNKNOWN traces by trace id.
    pub unknowns: Vec<Evidence>,
    /// More than 10 failures or checked unknowns.
    pub samples_omitted: bool,
}

/// `caught` of all `knownFailures`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Recall {
    pub numerator: u32,
    pub denominator: u32,
}

/// One trace of `knownFailures` or `knownSuccesses`, in their order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VerifyCase {
    pub trace_id: String,
    pub expected: Verdict,
    /// None: the trace is missing or out of scope.
    pub actual: Option<Verdict>,
    /// A FAIL or an UNKNOWN: its evidence. A PASS: one for each anchor (or one). None of a missing trace.
    pub evidence: Vec<Evidence>,
}

/// The answer of `Store::verify_contract`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VerifyReport {
    /// UNKNOWN when the check is below its minimum or truncated, or a trace is missing, out of scope or UNKNOWN;
    /// else FAIL when a known failure passed or a known success failed; else PASS.
    pub verdict: Verdict,
    /// The check of the contract on the population (`scope` and `heldOut`).
    pub check: CheckReport,
    /// Known failures that FAIL.
    pub caught: Vec<String>,
    /// Known failures that PASS.
    pub missed: Vec<String>,
    /// Known successes that FAIL.
    pub false_positives: Vec<String>,
    /// Known successes that PASS.
    pub true_negatives: Vec<String>,
    /// Ids with no trace summary (a trace with only scores too).
    pub missing: Vec<String>,
    /// Traces not in the population (not in `scope` and `heldOut`, or no `forEach` span).
    pub out_of_scope: Vec<String>,
    /// Traces that are UNKNOWN (a missing value, or a bound).
    pub unknown: Vec<String>,
    pub false_positive_count: u32,
    /// `caught` / `knownFailures`, only when every known failure is caught or missed.
    pub recall: Option<Recall>,
    pub cases: Vec<VerifyCase>,
}

/// The bounds of one contract check (D702). Past one, the check stops with it in `limitHit`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContractLimits {
    /// Traces in the population (counted in the index first).
    pub traces: u64,
    /// Spans of those traces.
    pub spans: u64,
    /// Spans that could take a step, the `forEach` span or count toward a budget (each copy, each step).
    pub rows: u64,
    /// Spans whose parent is read, for a tree relation.
    pub tree_spans: u64,
    /// Steps of work: a row checked or tried, a row counted, a parent followed.
    pub work: u64,
    /// Bytes of stored spans read (parents, attributes).
    pub stored_bytes: u64,
    /// Bytes kept in memory: ids, rows, values of attributes, parents.
    pub retained_bytes: u64,
    /// Keys in the memo of the walk of one trace (its anchors and branches together).
    pub memo: u64,
    /// Bytes of the evidence kept for the answer (JSON).
    pub evidence_bytes: u64,
}

impl ContractLimits {
    pub const DEFAULT: ContractLimits = ContractLimits {
        traces: 50_000,
        spans: 200_000,
        rows: 200_000,
        tree_spans: 200_000,
        work: 20_000_000,
        stored_bytes: 64 << 20,
        retained_bytes: 64 << 20,
        memo: 100_000,
        evidence_bytes: 4 << 20,
    };
}

thread_local! {
    static LIMITS: Cell<ContractLimits> = const { Cell::new(ContractLimits::DEFAULT) };
}

/// Runs `f` with other bounds on this thread (tests: a bound is hit with a small store).
#[doc(hidden)]
pub fn with_limits<T>(l: ContractLimits, f: impl FnOnce() -> T) -> T {
    struct Back(ContractLimits);
    impl Drop for Back {
        fn drop(&mut self) {
            LIMITS.with(|c| c.set(self.0));
        }
    }
    let _back = Back(LIMITS.with(|c| c.replace(l)));
    f()
}

// The reasons of a refused contract: `<word>: <path>: <reason>`, with a path of field names and indexes only
// (`$.predicate.steps[0].span`). The server shows such a message whole (redact.rs): no value of the request is in it.
pub const R_VERSION: &str = "version must be 1";
pub const R_MIN_TRACES: &str = "minTraces must be from 1 to 50000";
pub const R_ATTRIBUTE_PLACE: &str = "attributes are taken only at the top level of the span of a step (not in and, or, not, scope, heldOut, forEach or costAbove)";
pub const R_TEXT: &str = "contains and prefix are not taken in a contract: use words or phrase";
pub const R_PATH: &str = "an attribute path needs 1 to 256 bytes, with no empty part between dots and no backslash or control character";
pub const R_VALUE: &str = "an attribute value must be a string, a number or a boolean";
pub const R_FILTERS: &str = "a contract has at most 256 filters";
pub const R_PATHS: &str = "a branch tests and compares at most 16 different attribute paths";
pub const R_RANGE: &str = "min is above max";
pub const R_COUNT_ALWAYS: &str = "a count with no max and a min of 0 always holds: give a min of 1 or more, or a max";
pub const R_COST_MODE: &str = "costAbove is taken only with mode forbid and no forEach";
pub const R_STEPS: &str = "steps needs 1 to 16 steps";
pub const R_BRANCHES: &str = "anyOf needs 1 to 8 branches";
pub const R_BRANCH: &str = "a branch needs 1 to 16 steps";
pub const R_ALL_STEPS: &str = "anyOf has at most 64 steps in all its branches, the forEach span counted once in each";
pub const R_LABEL_EMPTY: &str = "a name (as) must not be empty";
pub const R_LABEL_TWICE: &str = "two steps of one branch have one name (as), the forEach span too";
pub const R_RELATION: &str = "a relation names no step above it in its branch (by its as)";
pub const R_RELATION_COUNT: &str = "a relation names a step with count or none, which takes no one span";
pub const R_SAME_ALONE: &str = "same needs a step to compare with: a relation, or a step without count or none above it";
pub const R_NONE_COUNT: &str = "a step has both none and count";
pub const R_IDS: &str = "knownFailures and knownSuccesses together need 1 to 1000 trace ids";
pub const R_ID_EMPTY: &str = "a trace id must not be empty";
pub const R_ID_TWICE: &str = "a trace id is given twice";
pub const R_BATCH: &str = "a check needs 1 to 8 contracts";
pub const R_SHAPE: &str = "an object is needed here, not a list of its fields by position";

/// Every reason of a refused contract.
pub const REASONS: &[&str] = &[
    R_VERSION,
    R_MIN_TRACES,
    R_ATTRIBUTE_PLACE,
    R_TEXT,
    R_PATH,
    R_VALUE,
    R_FILTERS,
    R_PATHS,
    R_RANGE,
    R_COUNT_ALWAYS,
    R_COST_MODE,
    R_STEPS,
    R_BRANCHES,
    R_BRANCH,
    R_ALL_STEPS,
    R_LABEL_EMPTY,
    R_LABEL_TWICE,
    R_RELATION,
    R_RELATION_COUNT,
    R_SAME_ALONE,
    R_NONE_COUNT,
    R_IDS,
    R_ID_EMPTY,
    R_ID_TWICE,
    R_BATCH,
    R_SHAPE,
];

/// Is `m` a refusal of a contract (`<word>: <path>: <reason>`) with a path of names and indexes and a reason of
/// `REASONS`? Then it holds no value of the request. The words: `contract`, `verify`.
pub fn is_refusal(m: &str) -> bool {
    let Some((word, rest)) = m.split_once(": ") else { return false };
    if word != "contract" && word != "verify" {
        return false;
    }
    let Some((path, reason)) = rest.split_once(": ") else { return false };
    REASONS.contains(&reason) && path_ok(path)
}

/// `$`, then `.name` (ASCII letters) or `[n]` (digits), any number of times.
fn path_ok(p: &str) -> bool {
    let Some(mut rest) = p.strip_prefix('$') else { return false };
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('.') {
            let n = r.bytes().take_while(u8::is_ascii_alphabetic).count();
            if n == 0 {
                return false;
            }
            rest = &r[n..];
        } else if let Some(r) = rest.strip_prefix('[') {
            let n = r.bytes().take_while(u8::is_ascii_digit).count();
            if n == 0 || r.as_bytes().get(n) != Some(&b']') {
                return false;
            }
            rest = &r[n + 1..];
        } else {
            return false;
        }
    }
    true
}

fn refuse(word: &str, path: &str, reason: &'static str) -> Error {
    Error::InvalidQuery(format!("{word}: {path}: {reason}"))
}

/// The relations of a step, with their JSON names.
fn relations(st: &Step) -> [(&'static str, &Option<String>); 8] {
    [
        ("after", &st.after),
        ("before", &st.before),
        ("childOf", &st.child_of),
        ("parentOf", &st.parent_of),
        ("descendantOf", &st.descendant_of),
        ("ancestorOf", &st.ancestor_of),
        ("completedBefore", &st.completed_before),
        ("completedAfter", &st.completed_after),
    ]
}

impl Contract {
    /// The branches of the predicate: `steps` is one branch. None for `costAbove`.
    fn branches(&self) -> Option<Vec<&[Step]>> {
        match &self.predicate {
            Predicate::Steps(s) => Some(vec![s.as_slice()]),
            Predicate::AnyOf(b) => Some(b.iter().map(Vec::as_slice).collect()),
            Predicate::CostAbove(_) => None,
        }
    }

    /// Every span filter of the contract with its path and whether `attributes` may be at its top.
    fn span_filters<'a>(&'a self, root: &str, out: &mut Vec<(&'a Filter, String, bool)>) {
        if let Some(a) = &self.for_each {
            out.push((&a.span, format!("{root}.forEach.span"), false));
        }
        match &self.predicate {
            Predicate::Steps(s) => out.extend(s.iter().enumerate().map(|(i, st)| (&st.span, format!("{root}.predicate.steps[{i}].span"), true))),
            Predicate::AnyOf(b) => {
                for (bi, steps) in b.iter().enumerate() {
                    out.extend(steps.iter().enumerate().map(|(i, st)| (&st.span, format!("{root}.predicate.anyOf[{bi}][{i}].span"), true)));
                }
            }
            Predicate::CostAbove(c) => out.push((&c.span, format!("{root}.predicate.costAbove.span"), false)),
        }
    }

    /// The checks of a contract that need no store (module docs of the rules). `word`: `contract` or `verify`;
    /// `root`: the path of the contract (`$`, `$.contract`, `$[2]`).
    pub(crate) fn check(&self, word: &str, root: &str, held_out: Option<&TraceFilter>) -> Result<()> {
        let mut spans = Vec::new();
        self.span_filters(root, &mut spans);
        // The depth first, with a work list: every later check, the clone and the build of a query call themselves
        // for each level.
        let tops = [Some(&self.scope), held_out].into_iter().flatten().map(|t| (Levels::Trace(t), 0)).chain(spans.iter().map(|(f, _, _)| (Levels::Span(*f), 1)));
        check_levels(tops, &format!("{word}: "))?;
        if self.version != CONTRACT_VERSION {
            return Err(refuse(word, &format!("{root}.version"), R_VERSION));
        }
        if !(1..=MAX_MIN_TRACES).contains(&self.min_traces) {
            return Err(refuse(word, &format!("{root}.minTraces"), R_MIN_TRACES));
        }
        if matches!(self.predicate, Predicate::CostAbove(_)) && (self.mode != ContractMode::Forbid || self.for_each.is_some()) {
            return Err(refuse(word, &format!("{root}.predicate.costAbove"), R_COST_MODE));
        }
        let mut nodes = 0usize;
        trace_filter(word, &self.scope, format!("{root}.scope"), &mut nodes, root)?;
        if let Some(h) = held_out {
            trace_filter(word, h, "$.heldOut".into(), &mut nodes, root)?;
        }
        for (f, path, attributes) in &spans {
            span_filter(word, f, path.clone(), *attributes, &mut nodes, root)?;
        }
        if let Some(a) = &self.for_each {
            if a.label.is_empty() {
                return Err(refuse(word, &format!("{root}.forEach.as"), R_LABEL_EMPTY));
            }
        }
        match &self.predicate {
            Predicate::Steps(s) => {
                if s.is_empty() || s.len() > MAX_STEPS {
                    return Err(refuse(word, &format!("{root}.predicate.steps"), R_STEPS));
                }
                branch(word, s, self.for_each.as_ref(), &format!("{root}.predicate.steps"))?;
            }
            Predicate::AnyOf(b) => {
                if b.is_empty() || b.len() > MAX_CONTRACT_BRANCHES {
                    return Err(refuse(word, &format!("{root}.predicate.anyOf"), R_BRANCHES));
                }
                for (bi, steps) in b.iter().enumerate() {
                    if steps.is_empty() || steps.len() > MAX_STEPS {
                        return Err(refuse(word, &format!("{root}.predicate.anyOf[{bi}]"), R_BRANCH));
                    }
                }
                let all: usize = b.iter().map(|s| s.len() + usize::from(self.for_each.is_some())).sum();
                if all > MAX_CONTRACT_STEPS {
                    return Err(refuse(word, &format!("{root}.predicate.anyOf"), R_ALL_STEPS));
                }
                for (bi, steps) in b.iter().enumerate() {
                    branch(word, steps, self.for_each.as_ref(), &format!("{root}.predicate.anyOf[{bi}]"))?;
                }
            }
            Predicate::CostAbove(_) => {}
        }
        Ok(())
    }
}

/// The checks of a trace filter of a contract (`scope`, `heldOut`) and of the filters in it.
fn trace_filter(word: &str, t: &TraceFilter, path: String, nodes: &mut usize, root: &str) -> Result<()> {
    let mut todo = vec![(t, path)];
    while let Some((t, path)) = todo.pop() {
        *nodes += 1;
        if *nodes > MAX_CONTRACT_FILTERS {
            return Err(refuse(word, root, R_FILTERS));
        }
        for (name, r) in [
            ("spanCount", t.span_count),
            ("errorCount", t.error_count),
            ("inputTokens", t.input_tokens),
            ("outputTokens", t.output_tokens),
            ("totalTokens", t.total_tokens),
            ("costNanos", t.cost_nanos),
            ("durationMs", t.duration_ms),
        ] {
            if let Some(NumRange { min: Some(lo), max: Some(hi) }) = r {
                if lo > hi {
                    return Err(refuse(word, &format!("{path}.{name}"), R_RANGE));
                }
            }
        }
        if let Some(r) = &t.root {
            span_filter(word, r, format!("{path}.root"), false, nodes, root)?;
        }
        for (i, s) in t.any_span.iter().enumerate() {
            span_filter(word, s, format!("{path}.anySpan[{i}]"), false, nodes, root)?;
        }
        // Pushed in reverse, so the first error in the text is the one given.
        if let Some(n) = &t.not {
            todo.push((n, format!("{path}.not")));
        }
        for (i, o) in t.or.iter().flatten().enumerate().collect::<Vec<_>>().into_iter().rev() {
            todo.push((o, format!("{path}.or[{i}]")));
        }
        for (i, a) in t.and.iter().enumerate().rev() {
            todo.push((a, format!("{path}.and[{i}]")));
        }
    }
    Ok(())
}

/// The checks of a span filter of a contract; `attributes` only at its top when `top_attributes`.
fn span_filter(word: &str, f: &Filter, path: String, top_attributes: bool, nodes: &mut usize, root: &str) -> Result<()> {
    let mut todo = vec![(f, path, top_attributes)];
    while let Some((f, path, attributes)) = todo.pop() {
        *nodes += 1;
        if *nodes > MAX_CONTRACT_FILTERS {
            return Err(refuse(word, root, R_FILTERS));
        }
        for (name, t) in [("text", &f.text), ("inputText", &f.input_text), ("outputText", &f.output_text), ("errorText", &f.error_text)] {
            if matches!(t, Some(Text::Contains(_) | Text::Prefix(_))) {
                return Err(refuse(word, &format!("{path}.{name}"), R_TEXT));
            }
        }
        if !f.attributes.is_empty() {
            if !attributes {
                return Err(refuse(word, &format!("{path}.attributes"), R_ATTRIBUTE_PLACE));
            }
            for (k, v) in &f.attributes {
                if !attribute_path_ok(k) {
                    return Err(refuse(word, &format!("{path}.attributes"), R_PATH));
                }
                if Scalar::of_json(v).is_none() {
                    return Err(refuse(word, &format!("{path}.attributes"), R_VALUE));
                }
            }
        }
        if let Some(n) = &f.not {
            todo.push((n, format!("{path}.not"), false));
        }
        for (i, o) in f.or.iter().flatten().enumerate().collect::<Vec<_>>().into_iter().rev() {
            todo.push((o, format!("{path}.or[{i}]"), false));
        }
        for (i, a) in f.and.iter().enumerate().rev() {
            todo.push((a, format!("{path}.and[{i}]"), false));
        }
    }
    Ok(())
}

/// The checks of the steps of one branch, with the `forEach` span as a plain step above them.
fn branch(word: &str, steps: &[Step], anchor: Option<&Anchor>, path: &str) -> Result<()> {
    // name -> the step takes one span (no count, no none)
    let mut names: HashMap<&str, bool> = HashMap::new();
    if let Some(a) = anchor {
        names.insert(a.label.as_str(), true);
    }
    let mut plain_above = anchor.is_some();
    let mut paths: HashSet<&str> = HashSet::new();
    for (i, st) in steps.iter().enumerate() {
        let at = format!("{path}[{i}]");
        if st.none && st.count.is_some() {
            return Err(refuse(word, &at, R_NONE_COUNT));
        }
        if let Some(r) = st.count {
            if r.min.zip(r.max).is_some_and(|(lo, hi)| lo > hi) {
                return Err(refuse(word, &format!("{at}.count"), R_RANGE));
            }
            if r.max.is_none() && r.min.unwrap_or(0) == 0 {
                return Err(refuse(word, &format!("{at}.count"), R_COUNT_ALWAYS));
            }
        }
        let mut linked = false;
        for (name, target) in relations(st) {
            let Some(target) = target else { continue };
            match names.get(target.as_str()) {
                None => return Err(refuse(word, &format!("{at}.{name}"), R_RELATION)),
                Some(false) => return Err(refuse(word, &format!("{at}.{name}"), R_RELATION_COUNT)),
                Some(true) => linked = true,
            }
        }
        if !st.same.is_empty() && !linked && !plain_above {
            return Err(refuse(word, &format!("{at}.same"), R_SAME_ALONE));
        }
        for (j, x) in st.same.iter().enumerate() {
            if let SameField::Attribute(p) = x {
                if !attribute_path_ok(p) {
                    return Err(refuse(word, &format!("{at}.same[{j}]"), R_PATH));
                }
                paths.insert(p);
            }
        }
        paths.extend(st.span.attributes.iter().map(|(k, _)| k.as_str()));
        if let Some(label) = &st.label {
            if label.is_empty() {
                return Err(refuse(word, &format!("{at}.as"), R_LABEL_EMPTY));
            }
            if names.insert(label.as_str(), st.count.is_none() && !st.none).is_some() {
                return Err(refuse(word, &format!("{at}.as"), R_LABEL_TWICE));
            }
        }
        plain_above |= st.count.is_none() && !st.none;
    }
    if paths.len() > MAX_BRANCH_PATHS {
        return Err(refuse(word, path, R_PATHS));
    }
    Ok(())
}

impl VerifyQuery {
    /// The checks that need no store: the contract (its paths from `$.contract`), `heldOut`, and the trace ids.
    pub(crate) fn check(&self) -> Result<()> {
        self.contract.check("verify", "$.contract", self.held_out.as_ref())?;
        let n = self.known_failures.len() + self.known_successes.len();
        if !(1..=MAX_VERIFY_IDS).contains(&n) {
            return Err(refuse("verify", "$", R_IDS));
        }
        let mut seen: HashSet<&str> = HashSet::with_capacity(n);
        for (name, ids) in [("knownFailures", &self.known_failures), ("knownSuccesses", &self.known_successes)] {
            for (i, id) in ids.iter().enumerate() {
                if id.is_empty() {
                    return Err(refuse("verify", &format!("$.{name}[{i}]"), R_ID_EMPTY));
                }
                if !seen.insert(id) {
                    return Err(refuse("verify", &format!("$.{name}[{i}]"), R_ID_TWICE));
                }
            }
        }
        Ok(())
    }
}

/// The kinds of objects of a contract, for the check of its JSON shape (`shape`).
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Contract,
    Verify,
    Trace,
    Span,
    Range,
    Score,
    Step,
    Anchor,
    Predicate,
    Cost,
}

impl Kind {
    /// The kind of the value of a key of this kind of object, and whether it is a list of them (1) or a list of
    /// lists (2).
    fn child(self, key: &str) -> Option<(Kind, u8)> {
        Some(match (self, key) {
            (Kind::Contract, "scope") => (Kind::Trace, 0),
            (Kind::Contract, "forEach") => (Kind::Anchor, 0),
            (Kind::Contract, "predicate") => (Kind::Predicate, 0),
            (Kind::Verify, "contract") => (Kind::Contract, 0),
            (Kind::Verify, "heldOut") => (Kind::Trace, 0),
            (Kind::Trace, "spanCount" | "errorCount" | "inputTokens" | "outputTokens" | "totalTokens" | "costNanos" | "durationMs") => (Kind::Range, 0),
            (Kind::Trace, "root" | "not") if key == "root" => (Kind::Span, 0),
            (Kind::Trace, "not") => (Kind::Trace, 0),
            (Kind::Trace, "anySpan") => (Kind::Span, 1),
            (Kind::Trace, "anyScore") => (Kind::Score, 1),
            (Kind::Trace, "and" | "or") => (Kind::Trace, 1),
            (Kind::Span, "and" | "or") => (Kind::Span, 1),
            (Kind::Span, "not") => (Kind::Span, 0),
            (Kind::Step, "span") => (Kind::Span, 0),
            (Kind::Step, "count") => (Kind::Range, 0),
            (Kind::Anchor, "span") => (Kind::Span, 0),
            (Kind::Predicate, "steps") => (Kind::Step, 1),
            (Kind::Predicate, "anyOf") => (Kind::Step, 2),
            (Kind::Predicate, "costAbove") => (Kind::Cost, 0),
            (Kind::Cost, "span") => (Kind::Span, 0),
            _ => return None,
        })
    }
}

/// A JSON value read with the plain reader (json.rs `Plain`), for `shape`.
struct PlainDoc(serde_json::Value);

impl<'de> Deserialize<'de> for PlainDoc {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<PlainDoc, D::Error> {
        serde::de::DeserializeSeed::deserialize(crate::json::Plain, d).map(PlainDoc)
    }
}

/// Every object of a contract is a JSON object: serde also reads a struct from a list of its fields by position
/// (`[1, {}, 1, "forbid", null, ...]`), which no one writes on purpose and which moves its meaning when a field is
/// added. A work list over the value, never a call per level.
fn shape(v: &serde_json::Value, kind: Kind, word: &str) -> serde_json::Result<()> {
    use serde::de::Error as _;
    let mut todo: Vec<(&serde_json::Value, Kind, u8, String)> = vec![(v, kind, 0, "$".into())];
    while let Some((v, kind, lists, path)) = todo.pop() {
        match (v, lists) {
            (serde_json::Value::Array(items), 1..) => {
                for (i, item) in items.iter().enumerate().rev() {
                    todo.push((item, kind, lists - 1, format!("{path}[{i}]")));
                }
            }
            (serde_json::Value::Array(_), 0) => return Err(serde_json::Error::custom(format!("{word}: {path}: {R_SHAPE}"))),
            (serde_json::Value::Object(m), 0) => {
                for (k, child) in m.iter().rev() {
                    if let Some((c, l)) = kind.child(k) {
                        todo.push((child, c, l, format!("{path}.{k}")));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// A text of a contract: the typed value, after the check of its shape (`shape`). The checks of the rules are in
/// `Store::check_contract`.
pub(crate) fn read<T: serde::de::DeserializeOwned + Send>(text: &[u8], kind: Kind, word: &str) -> serde_json::Result<T> {
    let typed: T = crate::json::read(text)?;
    let plain: PlainDoc = crate::json::read(text)?;
    let shaped = shape(&plain.0, kind, word);
    crate::json::drop_flat(plain.0);
    shaped.map(|_| typed)
}

/// `read` of a contract (`POST /v1/contracts/check`, `checkContract`).
pub fn read_contract(text: &[u8]) -> serde_json::Result<Contract> {
    read(text, Kind::Contract, "contract")
}

/// `read` of a verify query (`POST /v1/contracts/verify`, `verifyContract`).
pub fn read_verify(text: &[u8]) -> serde_json::Result<VerifyQuery> {
    read(text, Kind::Verify, "verify")
}

// ---------------------------------------------------------------------------------------------------------------
// The check.

/// A contract ready to run: its branches as steps (the `forEach` span first, the attributes of each step's span
/// taken out of its filter), the values those attributes must have, and the paths of attributes to read.
struct Compiled {
    branches: Vec<Vec<Step>>,
    /// For each branch, each step: (index in `paths`, value) of its attribute conditions.
    literals: Vec<Vec<Vec<(usize, Scalar)>>>,
    /// Every attribute path that a branch tests or compares, sorted.
    paths: Vec<String>,
    cost: Option<(Filter, u64)>,
}

impl Compiled {
    fn new(c: &Contract) -> Compiled {
        let anchor = c.for_each.as_ref().map(|a| Step { label: Some(a.label.clone()), span: a.span.clone(), ..Default::default() });
        let mut branches: Vec<Vec<Step>> = c.branches().unwrap_or_default().into_iter().map(|b| anchor.iter().cloned().chain(b.iter().cloned()).collect()).collect();
        let mut paths: Vec<String> = branches.iter().flatten().flat_map(|st| st.span.attributes.iter().map(|(k, _)| k.clone())).collect();
        paths.extend(branches.iter().flatten().flat_map(|st| &st.same).filter_map(|x| match x {
            SameField::Attribute(p) => Some(p.clone()),
            _ => None,
        }));
        paths.sort_unstable();
        paths.dedup();
        let literals = branches
            .iter_mut()
            .map(|b| {
                b.iter_mut()
                    .map(|st| {
                        std::mem::take(&mut st.span.attributes)
                            .into_iter()
                            .map(|(k, v)| (paths.binary_search(&k).expect("every path is in the list"), Scalar::of_json(&v).expect("checked")))
                            .collect()
                    })
                    .collect()
            })
            .collect();
        let cost = match &c.predicate {
            Predicate::CostAbove(x) => Some((x.span.clone(), x.nanos)),
            _ => None,
        };
        Compiled { branches, literals, paths, cost }
    }
}

/// The value of the predicate for one trace (or one anchor).
enum Value {
    /// A match: the branch and the spans of each of its steps (the anchor left out).
    Holds(usize, Vec<Vec<String>>),
    Fails,
    /// A value a span that could take a step needs is missing: the code, the span, the branch.
    Unknown(EvidenceCode, String, usize),
}

/// What a check found in one trace.
struct Outcome {
    verdict: Verdict,
    /// The evidence of the verdict: one, or one per anchor for a PASS with `forEach`.
    evidence: Vec<Evidence>,
}

/// Why the check stopped.
fn limit(c: Cut) -> LimitHit {
    match c {
        Cut::Work => LimitHit::Work,
        Cut::Memo => LimitHit::Memo,
    }
}

fn limit_of(c: Charge) -> LimitHit {
    match c {
        Charge::Stored => LimitHit::StoredBytes,
        Charge::Retained => LimitHit::RetainedBytes,
    }
}

/// The trace numbers and ids of the summaries a query matches. The bytes of the ids are charged to a budget before
/// they are kept (32 and the id, per trace).
struct NumIds(Budget);
struct NumIdsSeg(Column<u64>, Option<StrColumn>, Vec<(u64, u64)>, Budget);

impl Collector for NumIds {
    type Fruit = Vec<(u64, String)>;
    type Child = NumIdsSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<NumIdsSeg> {
        let ff = seg.fast_fields();
        Ok(NumIdsSeg(ff.u64(f::TRACE_NUM)?, ff.str(f::TRACE_ID)?, Vec::new(), self.0.clone()))
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<Vec<(u64, String)>>) -> tantivy::Result<Vec<(u64, String)>> {
        Ok(fruits.into_iter().flatten().collect())
    }
}

impl SegmentCollector for NumIdsSeg {
    type Fruit = Vec<(u64, String)>;
    fn collect(&mut self, doc: DocId, _: tantivy::Score) {
        if let (Some(n), Some(id)) = (self.0.first(doc), self.1.as_ref().and_then(|c| c.term_ords(doc).next())) {
            self.2.push((n, id));
        }
    }
    fn harvest(self) -> Vec<(u64, String)> {
        let Some(col) = &self.1 else { return Vec::new() };
        let mut ords: Vec<u64> = self.2.iter().map(|x| x.1).collect();
        ords.sort_unstable();
        ords.dedup();
        let mut bytes = 0u64;
        col.dictionary().sorted_ords_to_term_cb(&ords, |b| bytes += 32 + b.len() as u64).expect("read term dictionary");
        if !self.3.take(bytes) {
            return Vec::new();
        }
        let mut strings = Vec::with_capacity(ords.len());
        col.dictionary().sorted_ords_to_term_cb(&ords, |b| strings.push(String::from_utf8_lossy(b).into_owned())).expect("read term dictionary");
        self.2.iter().map(|(n, o)| (*n, strings[ords.binary_search(o).expect("collected above")].clone())).collect()
    }
}

/// Trace ids longer than a term. The scan reads each summary id and keeps only an id that was asked for.
struct LongIds {
    want: Arc<HashSet<String>>,
    read: Budget,
    kept: Budget,
}
struct LongIdsSeg {
    nums: Column<u64>,
    ids: Option<StrColumn>,
    want: Arc<HashSet<String>>,
    read: Budget,
    kept: Budget,
    found: Vec<(u64, String)>,
}

impl Collector for LongIds {
    type Fruit = Vec<(u64, String)>;
    type Child = LongIdsSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<LongIdsSeg> {
        let ff = seg.fast_fields();
        Ok(LongIdsSeg { nums: ff.u64(f::TRACE_NUM)?, ids: ff.str(f::TRACE_ID)?, want: self.want.clone(), read: self.read.clone(), kept: self.kept.clone(), found: Vec::new() })
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<Vec<(u64, String)>>) -> tantivy::Result<Vec<(u64, String)>> {
        Ok(fruits.into_iter().flatten().collect())
    }
}

impl SegmentCollector for LongIdsSeg {
    type Fruit = Vec<(u64, String)>;
    fn collect(&mut self, doc: DocId, _: tantivy::Score) {
        if self.read.over() || self.kept.over() {
            return;
        }
        let (Some(n), Some(col)) = (self.nums.first(doc), self.ids.as_ref()) else { return };
        let Some(ord) = col.term_ords(doc).next() else { return };
        let mut id = String::new();
        if col.ord_to_str(ord, &mut id).is_err() {
            return;
        }
        if !self.read.take(id.len() as u64) {
            return;
        }
        if id.len() > TERM_ID && self.want.contains(id.as_str()) && self.kept.take(32 + id.len() as u64) {
            self.found.push((n, id));
        }
    }
    fn harvest(self) -> Vec<(u64, String)> {
        self.found
    }
}

/// The trace ids no longer than this have a term in the index; a longer id is only in the column.
const TERM_ID: usize = 65_530;

/// What the check of one contract found, with the evidence of the traces a verify asked for.
struct Run {
    report: CheckReport,
    labeled: HashMap<String, Outcome>,
    /// The trace numbers of the population, when they were read (no bound before them).
    unchecked_labeled: bool,
}

impl Store {
    /// Checks a contract against the store as it is now (one commit). A refused contract is an error
    /// (`Error::InvalidQuery`); every verdict, a bound too, is an answer.
    pub fn check_contract(&self, c: &Contract) -> Result<CheckReport> {
        c.check("contract", "$", None)?;
        let (_scope, _) = crate::fast::ask_scope(&self.scan.reader);
        let _after = After(self.terms());
        self.still_live()?;
        let (spans, s, packs) = self.all();
        crate::store::testing::after_contract_snapshot();
        Ok(self.run_contract(&At::new(&spans, &packs), &spans, &s, c, None, &HashSet::new())?.report)
    }

    /// Checks 1 to 8 contracts against one commit: every contract is checked for its rules first, and each has its
    /// own bounds.
    pub fn check_contracts(&self, cs: &[Contract]) -> Result<Vec<CheckReport>> {
        if cs.is_empty() || cs.len() > MAX_CONTRACTS {
            return Err(refuse("contract", "$", R_BATCH));
        }
        for (i, c) in cs.iter().enumerate() {
            c.check("contract", &format!("$[{i}]"), None)?;
        }
        let (_scope, _) = crate::fast::ask_scope(&self.scan.reader);
        let _after = After(self.terms());
        self.still_live()?;
        let (spans, s, packs) = self.all();
        crate::store::testing::after_contract_snapshot();
        cs.iter().map(|c| Ok(self.run_contract(&At::new(&spans, &packs), &spans, &s, c, None, &HashSet::new())?.report)).collect()
    }

    /// Checks a contract against traces whose verdict is known (`VerifyQuery`), on one commit.
    pub fn verify_contract(&self, v: &VerifyQuery) -> Result<VerifyReport> {
        v.check()?;
        let (_scope, _) = crate::fast::ask_scope(&self.scan.reader);
        let _after = After(self.terms());
        self.still_live()?;
        let (spans, s, packs) = self.all();
        crate::store::testing::after_contract_snapshot();
        let ids: HashSet<&str> = v.known_failures.iter().chain(&v.known_successes).map(String::as_str).collect();
        let mut run = self.run_contract(&At::new(&spans, &packs), &spans, &s, &v.contract, v.held_out.as_ref(), &ids)?;
        // Where each id is: no summary, or not in the population, or in it.
        let (summaries, scan_stopped) = self.summaries_of(&s, &ids)?;
        if scan_stopped {
            run.report.truncated = true;
            run.report.limit_hit = Some(LimitHit::StoredBytes);
            run.unchecked_labeled = true;
        }
        let population = self.population(&At::new(&spans, &packs), &spans, &s, &v.contract, v.held_out.as_ref())?;
        let nums: NumSet = summaries.values().fold(NumSet::default(), |mut set, n| {
            set.insert(*n);
            set
        });
        let inside = match population {
            Some(q) => self.run(&s, &BooleanQuery::intersection(vec![q, Box::new(InNumSet(Arc::new(nums)))]), &DistinctNum, true)?,
            None => NumSet::default(),
        };
        let mut r = VerifyReport {
            verdict: Verdict::Unknown,
            check: run.report.clone(),
            caught: vec![],
            missed: vec![],
            false_positives: vec![],
            true_negatives: vec![],
            missing: vec![],
            out_of_scope: vec![],
            unknown: vec![],
            false_positive_count: 0,
            recall: None,
            cases: vec![],
        };
        let labeled = v.known_failures.iter().map(|id| (id, Verdict::Fail)).chain(v.known_successes.iter().map(|id| (id, Verdict::Pass)));
        for (id, expected) in labeled {
            let (actual, evidence) = match summaries.get(id.as_str()) {
                None if scan_stopped && id.len() > TERM_ID => {
                    r.unknown.push(id.clone());
                    (Some(Verdict::Unknown), vec![Evidence::new(id, EvidenceCode::LimitHit)])
                }
                None => {
                    r.missing.push(id.clone());
                    (None, vec![])
                }
                Some(n) if !inside.contains(*n) => {
                    r.out_of_scope.push(id.clone());
                    (None, vec![])
                }
                Some(_) => match run.labeled.remove(id.as_str()) {
                    Some(o) => (Some(o.verdict), o.evidence),
                    None => {
                        debug_assert!(run.unchecked_labeled);
                        (Some(Verdict::Unknown), vec![Evidence::new(id, EvidenceCode::LimitHit)])
                    }
                },
            };
            match (expected, actual) {
                (_, None) => {}
                (_, Some(Verdict::Unknown)) => r.unknown.push(id.clone()),
                (Verdict::Fail, Some(Verdict::Fail)) => r.caught.push(id.clone()),
                (Verdict::Fail, Some(Verdict::Pass)) => r.missed.push(id.clone()),
                (_, Some(Verdict::Fail)) => r.false_positives.push(id.clone()),
                (_, Some(Verdict::Pass)) => r.true_negatives.push(id.clone()),
            }
            r.cases.push(VerifyCase { trace_id: id.clone(), expected, actual, evidence });
        }
        r.false_positive_count = r.false_positives.len() as u32;
        let failures = v.known_failures.len() as u32;
        let classified = r.caught.len() + r.missed.len() == v.known_failures.len();
        r.recall = (failures > 0 && classified).then(|| Recall { numerator: r.caught.len() as u32, denominator: failures });
        r.verdict = if r.check.below_minimum || r.check.truncated || !r.missing.is_empty() || !r.out_of_scope.is_empty() || !r.unknown.is_empty() {
            Verdict::Unknown
        } else if !r.missed.is_empty() || !r.false_positives.is_empty() {
            Verdict::Fail
        } else {
            Verdict::Pass
        };
        Ok(r)
    }

    /// The trace numbers of the ids that have a summary (not only scores). The flag is true when a long id
    /// stopped the column scan at `stored_bytes`: an id not found then is not known to be absent.
    fn summaries_of(&self, s: &Searcher, ids: &HashSet<&str>) -> Result<(HashMap<String, u64>, bool)> {
        let budget = Budget::unbounded();
        let short = TermSetQuery::new(ids.iter().filter(|id| id.len() <= TERM_ID).map(|id| Term::from_field_text(self.fields.tr_id, id)));
        let q = BooleanQuery::intersection(vec![Box::new(short), self.of_type(DOC_TRACE)]);
        let mut out: HashMap<String, u64> = self.run(s, &q, &NumIds(budget), true)?.into_iter().map(|(n, id)| (id, n)).collect();
        let mut stopped = false;
        // A longer id has no term: its summary is found by the column. Only the ids asked for are kept.
        if ids.iter().any(|id| id.len() > TERM_ID) {
            let lim = LIMITS.with(Cell::get);
            let read = Budget { used: Arc::new(AtomicU64::new(0)), cap: lim.stored_bytes };
            let kept = Budget { used: Arc::new(AtomicU64::new(0)), cap: lim.retained_bytes };
            let want = Arc::new(ids.iter().filter(|id| id.len() > TERM_ID).map(|id| (*id).to_string()).collect());
            for (n, id) in self.run(s, &*self.of_type(DOC_TRACE), &LongIds { want, read: read.clone(), kept: kept.clone() }, true)? {
                out.insert(id, n);
            }
            stopped = read.over() || kept.over();
        }
        out.retain(|id, _| ids.contains(id.as_str()));
        Ok((out, stopped))
    }

    /// The summaries of the population of a contract: `scope`, `heldOut`, and a `forEach` span. None: no trace.
    fn population(&self, at: &At, spans: &Searcher, s: &Searcher, c: &Contract, held_out: Option<&TraceFilter>) -> Result<Option<Box<dyn Query>>> {
        let mut all = Vec::new();
        self.plan_filter(at, &c.scope, &mut all)?;
        if let Some(h) = held_out {
            self.plan_filter(at, h, &mut all)?;
        }
        if let Some(a) = &c.for_each {
            self.plan_spans(at, std::slice::from_ref(&a.span), &mut all)?;
        }
        self.resolve(spans, s, Plan::All(all))
    }

    /// The check of one contract on one commit. `labeled`: the traces whose evidence is kept whole (a verify).
    fn run_contract(&self, at: &At, spans: &Searcher, s: &Searcher, c: &Contract, held_out: Option<&TraceFilter>, labeled: &HashSet<&str>) -> Result<Run> {
        let lim = LIMITS.with(Cell::get);
        let compiled = Compiled::new(c);
        let patterns: Vec<Pattern> = compiled.branches.iter().map(|b| Pattern::with_max(b, MAX_STEPS + 1)).collect::<Result<_>>()?;
        // Every query is built before any runs: a filter that cannot be built is an error even when no trace is in
        // scope.
        let anchor_q = c.for_each.as_ref().map(|a| self.build(at, &a.span)).transpose()?;
        let first = usize::from(c.for_each.is_some());
        let step_q: Vec<Vec<Box<dyn Query>>> = compiled.branches.iter().map(|b| b[first..].iter().map(|st| self.build(at, &st.span)).collect::<Result<_>>()).collect::<Result<_>>()?;
        let cost_q = compiled.cost.as_ref().map(|(f, _)| self.build(at, f)).transpose()?;
        let population = self.population(at, spans, s, c, held_out)?;
        let mut run = Run {
            report: CheckReport {
                verdict: Verdict::Unknown,
                scoped_traces: 0,
                checked_traces: 0,
                passed_traces: 0,
                failed_traces: 0,
                unknown_traces: 0,
                truncated: false,
                limit_hit: None,
                below_minimum: false,
                failures: vec![],
                unknowns: vec![],
                samples_omitted: false,
            },
            labeled: HashMap::new(),
            unchecked_labeled: false,
        };
        let Some(q) = population else {
            finish(&mut run.report, c.min_traces);
            return Ok(run);
        };
        let n = s.search(&*q, &Count)? as u64;
        run.report.scoped_traces = n;
        let stop = |run: &mut Run, hit: LimitHit| {
            run.report.truncated = true;
            run.report.limit_hit = Some(hit);
            run.unchecked_labeled = true;
        };
        if n > lim.traces {
            stop(&mut run, LimitHit::Traces);
            finish(&mut run.report, c.min_traces);
            return Ok(run);
        }
        let retained = Budget { used: Arc::new(AtomicU64::new(0)), cap: lim.retained_bytes };
        let mut traces = self.run(s, &*q, &NumIds(retained.clone()), true)?;
        if retained.over() {
            stop(&mut run, LimitHit::RetainedBytes);
            finish(&mut run.report, c.min_traces);
            return Ok(run);
        }
        traces.sort_unstable_by(|a, b| a.1.cmp(&b.1));
        let mut cands = NumSet::default();
        for (num, _) in &traces {
            cands.insert(*num);
        }
        let cands = Arc::new(cands);
        let in_traces = InNumSet(cands.clone());
        if spans.search(&in_traces, &Count)? as u64 > lim.spans {
            stop(&mut run, LimitHit::Spans);
            finish(&mut run.report, c.min_traces);
            return Ok(run);
        }
        // The rows: the anchor, the spans that could take each step (each branch), the spans of the budget.
        let fields: Vec<SameField> = {
            let mut x: Vec<SameField> = patterns.iter().flat_map(|p| p.fields.iter().cloned()).collect();
            x.sort_unstable();
            x.dedup();
            x
        };
        let cols = columns(fields.iter());
        let used = Arc::new(AtomicUsize::new(0));
        let mut rows = Rows::default();
        let cap = usize::try_from(lim.rows).unwrap_or(usize::MAX);
        let collect = |q: &dyn Query, rows: &mut Rows| -> Result<Option<usize>> {
            let c = StepRows { cands: cands.clone(), cols: cols.clone(), used: used.clone(), cap, budget: retained.clone() };
            let got = self.run(spans, q, &c, true)?;
            if used.load(AtomicOrdering::Relaxed) as u64 > lim.rows || retained.over() {
                return Ok(None);
            }
            Ok(Some(rows.add(got)))
        };
        let over = |used: &AtomicUsize| if used.load(AtomicOrdering::Relaxed) as u64 > lim.rows { LimitHit::Rows } else { LimitHit::RetainedBytes };
        let anchor_sel = match &anchor_q {
            Some(q) => match collect(&**q, &mut rows)? {
                Some(x) => Some(x),
                None => {
                    stop(&mut run, over(&used));
                    finish(&mut run.report, c.min_traces);
                    return Ok(run);
                }
            },
            None => None,
        };
        let mut step_sel: Vec<Vec<usize>> = Vec::with_capacity(step_q.len());
        for qs in &step_q {
            let mut mine: Vec<usize> = anchor_sel.into_iter().collect();
            for q in qs {
                match collect(&**q, &mut rows)? {
                    Some(x) => mine.push(x),
                    None => {
                        stop(&mut run, over(&used));
                        finish(&mut run.report, c.min_traces);
                        return Ok(run);
                    }
                }
            }
            step_sel.push(mine);
        }
        let cost_sel = match &cost_q {
            Some(q) => match collect(&**q, &mut rows)? {
                Some(x) => Some(x),
                None => {
                    stop(&mut run, over(&used));
                    finish(&mut run.report, c.min_traces);
                    return Ok(run);
                }
            },
            None => None,
        };
        // The stored reads: parents for a tree relation, attributes of the rows that test or compare one.
        let mut stored = 0u64;
        let mut meter = |what: Charge, n: u64| -> bool {
            match what {
                Charge::Stored => {
                    stored = stored.saturating_add(n);
                    stored <= lim.stored_bytes
                }
                Charge::Retained => retained.take(n),
            }
        };
        let parents = if patterns.iter().any(|p| p.tree) {
            if self.run(spans, &in_traces, &WithParent, true)? as u64 > lim.tree_spans {
                stop(&mut run, LimitHit::TreeSpans);
                finish(&mut run.report, c.min_traces);
                return Ok(run);
            }
            match self.parents(spans, &in_traces, &mut meter)? {
                Ok(p) => p,
                Err(what) => {
                    stop(&mut run, limit_of(what));
                    finish(&mut run.report, c.min_traces);
                    return Ok(run);
                }
            }
        } else {
            HashMap::new()
        };
        let attrs = if compiled.paths.is_empty() {
            HashMap::new()
        } else {
            let mut addrs = Vec::new();
            for (b, p) in patterns.iter().enumerate() {
                for (i, x) in step_sel[b].iter().enumerate() {
                    let tests = !compiled.literals[b][i].is_empty() || p.need[i].iter().any(|k| matches!(p.fields[*k], SameField::Attribute(_)));
                    if tests {
                        addrs.extend(rows.sel[*x].values().flatten().map(|r| rows.all[*r as usize].addr));
                    }
                }
            }
            match self.read_attributes(spans, addrs, &compiled.paths, &mut meter)? {
                Ok(a) => a,
                Err(what) => {
                    stop(&mut run, limit_of(what));
                    finish(&mut run.report, c.min_traces);
                    return Ok(run);
                }
            }
        };
        // The walk, trace by trace in the order of their ids.
        let mut values = Values::new(&cols, &compiled.paths, &attrs);
        let empty = Vec::new();
        let mut eval = Eval { c, compiled: &compiled, patterns: &patterns, rows: &rows, step_sel: &step_sel, anchor_sel, cost_sel, fields: &fields, fuel: lim.work };
        let mut evidence_bytes = 0u64;
        let (mut failed_seen, mut unknown_seen) = (0u64, 0u64);
        for (num, id) in &traces {
            let mut memo = lim.memo;
            let keep = labeled.contains(id.as_str());
            let room = if keep { lim.evidence_bytes - evidence_bytes } else { 0 };
            let outcome = match eval.trace(*num, id, parents.get(num).unwrap_or(&empty), &mut values, &mut memo, keep.then_some(room)) {
                Ok(o) => o,
                Err(cut) => {
                    stop(&mut run, limit(cut));
                    break;
                }
            };
            let sample = match outcome.verdict {
                Verdict::Fail => (failed_seen < MAX_SAMPLES as u64).then(|| outcome.evidence[0].clone()),
                Verdict::Unknown => (unknown_seen < MAX_SAMPLES as u64).then(|| outcome.evidence[0].clone()),
                Verdict::Pass => None,
            };
            let mut bytes = sample.as_ref().map_or(0, |e| serde_json::to_vec(e).map_or(0, |v| v.len() as u64));
            if keep {
                bytes += outcome.evidence.iter().map(|e| serde_json::to_vec(e).map_or(0, |v| v.len() as u64)).sum::<u64>();
            }
            if evidence_bytes + bytes > lim.evidence_bytes {
                stop(&mut run, LimitHit::EvidenceBytes);
                break;
            }
            evidence_bytes += bytes;
            run.report.checked_traces += 1;
            match outcome.verdict {
                Verdict::Pass => run.report.passed_traces += 1,
                Verdict::Fail => {
                    failed_seen += 1;
                    run.report.failed_traces += 1;
                    run.report.failures.extend(sample);
                }
                Verdict::Unknown => {
                    unknown_seen += 1;
                    run.report.unknown_traces += 1;
                    run.report.unknowns.extend(sample);
                }
            }
            if keep {
                run.labeled.insert(id.clone(), outcome);
            }
        }
        run.report.samples_omitted = failed_seen > MAX_SAMPLES as u64 || unknown_seen > MAX_SAMPLES as u64;
        finish(&mut run.report, c.min_traces);
        Ok(run)
    }
}

/// The counts and the verdict of a report, from what was checked.
fn finish(r: &mut CheckReport, min_traces: u32) {
    r.unknown_traces = r.scoped_traces - r.passed_traces - r.failed_traces;
    r.below_minimum = r.scoped_traces < u64::from(min_traces);
    r.verdict = if r.below_minimum || r.truncated || r.unknown_traces > 0 {
        Verdict::Unknown
    } else if r.failed_traces > 0 {
        Verdict::Fail
    } else {
        Verdict::Pass
    };
}

/// The check of the traces of one contract.
struct Eval<'a> {
    c: &'a Contract,
    compiled: &'a Compiled,
    patterns: &'a [Pattern<'a>],
    rows: &'a Rows,
    /// For each branch, each step of its pattern: its selector in `rows`.
    step_sel: &'a [Vec<usize>],
    anchor_sel: Option<usize>,
    cost_sel: Option<usize>,
    /// Every `same` field of any branch, in the order of `SameField`: the order of the anchors.
    fields: &'a [SameField],
    fuel: u64,
}

/// A branch of one trace, ready for its walks: the rows of each step that meet its attribute conditions, the data of
/// the walk, and the first missing value of a span that could take a step (the anchor's own values aside).
struct Ready {
    data: Option<TraceData>,
    missing: Option<(EvidenceCode, String)>,
}

impl Eval<'_> {
    fn burn(&mut self, n: u64) -> std::result::Result<(), Cut> {
        if self.fuel < n {
            return Err(Cut::Work);
        }
        self.fuel -= n;
        Ok(())
    }

    /// The first value that a row of step `i` of branch `b` needs and does not have.
    fn missing(&self, b: usize, i: usize, r: &RawRow, values: &Values) -> Option<(EvidenceCode, String)> {
        let p = &self.patterns[b];
        for (path, _) in &self.compiled.literals[b][i] {
            if values.attribute(r, &self.compiled.paths[*path]).is_none() {
                return Some((EvidenceCode::MissingScalar, r.id.clone()));
            }
        }
        for k in &p.need[i] {
            if values.get(r, &p.fields[*k]).is_none() {
                return Some((EvidenceCode::MissingScalar, r.id.clone()));
            }
        }
        if p.end[i] && r.end.is_none() {
            return Some((EvidenceCode::MissingEnd, r.id.clone()));
        }
        None
    }

    /// Branch `b` of trace `num`: the missing values of the spans that could take its steps, then the data of its walk.
    fn ready(&mut self, b: usize, num: u64, edges: &[(String, String)], values: &mut Values) -> std::result::Result<Ready, Cut> {
        let first = usize::from(self.anchor_sel.is_some());
        let mut raw: Vec<Vec<&RawRow>> = Vec::with_capacity(self.step_sel[b].len());
        for (i, x) in self.step_sel[b].iter().enumerate() {
            let mut rows = self.rows.of(*x, num);
            if i < first {
                raw.push(rows);
                continue;
            }
            self.burn(rows.len() as u64)?;
            rows.sort_by(|a, b| (a.start, &a.id, a.end, a.addr).cmp(&(b.start, &b.id, b.end, b.addr)));
            if let Some(m) = rows.iter().find_map(|r| self.missing(b, i, r, values)) {
                return Ok(Ready { data: None, missing: Some(m) });
            }
            let lits = &self.compiled.literals[b][i];
            rows.retain(|r| lits.iter().all(|(path, v)| values.attribute(r, &self.compiled.paths[*path]).as_ref() == Some(v)));
            raw.push(rows);
        }
        self.burn(raw.iter().map(Vec::len).sum::<usize>() as u64 + edges.len() as u64)?;
        Ok(Ready { data: Some(TraceData::new(&self.patterns[b], &raw, edges, values)), missing: None })
    }

    /// The value of branch `b` (ready), with the anchor at `pin` (its place in the rows of the anchor).
    fn walk(&mut self, b: usize, ready: &Ready, pin: Option<usize>, memo: &mut u64) -> std::result::Result<Value, Cut> {
        if let Some((code, span)) = &ready.missing {
            return Ok(Value::Unknown(*code, span.clone(), b));
        }
        let data = ready.data.as_ref().expect("no missing value: the data is made");
        let p = &self.patterns[b];
        let mut fuel = self.fuel;
        let found = {
            let mut walk = match pin {
                Some(src) => Walk::pinned(p, data, &mut fuel, memo, data.place(0, src)),
                None => Walk::new(p, data, &mut fuel, memo),
            };
            walk.run()
        };
        self.fuel = fuel;
        Ok(match found? {
            Some(mut spans) => {
                if pin.is_some() {
                    spans.remove(0);
                }
                Value::Holds(b, spans)
            }
            None => Value::Fails,
        })
    }

    /// The verdict of one trace, and its evidence. A PASS with `forEach` has evidence for each anchor, and each can name
    /// every span of the trace: it is kept only for a trace of `verify_contract` (`room`: the bytes of evidence that are
    /// left), and no more of it than the first bytes over that. The caller then stops at `LimitHit::EvidenceBytes`.
    #[allow(clippy::too_many_arguments)]
    fn trace(&mut self, num: u64, id: &str, edges: &[(String, String)], values: &mut Values, memo: &mut u64, mut room: Option<u64>) -> std::result::Result<Outcome, Cut> {
        if let (Some(x), Some((_, nanos))) = (self.cost_sel, &self.compiled.cost) {
            return self.cost(x, *nanos, num, id);
        }
        let n = self.patterns.len();
        let mut ready: Vec<Option<Ready>> = (0..n).map(|_| None).collect();
        let forbid = self.c.mode == ContractMode::Forbid;
        let Some(anchor_sel) = self.anchor_sel else {
            let v = self.value(&mut ready, None, num, edges, values, memo)?;
            return Ok(outcome(id, forbid, None, v));
        };
        // The anchors, in order: (start, span id, their values of the compared fields, end).
        let anchors = self.rows.of(anchor_sel, num);
        let mut order: Vec<(usize, Vec<Option<Scalar>>)> = anchors.iter().enumerate().map(|(i, r)| (i, self.fields.iter().map(|x| values.get(r, x)).collect())).collect();
        order.sort_by(|(i, vi), (j, vj)| {
            let (a, b) = (anchors[*i], anchors[*j]);
            (a.start, &a.id).cmp(&(b.start, &b.id)).then_with(|| vi.cmp(vj)).then((a.end, a.addr).cmp(&(b.end, b.addr)))
        });
        let mut unknown: Option<Evidence> = None;
        let mut passes = Vec::new();
        for (src, _) in order {
            let a = anchors[src];
            let v = self.value(&mut ready, Some((src, a)), num, edges, values, memo)?;
            let mut e = outcome(id, forbid, Some(&a.id), v);
            match e.verdict {
                Verdict::Fail => return Ok(e),
                Verdict::Unknown => {
                    if unknown.is_none() {
                        unknown = e.evidence.pop();
                    }
                }
                Verdict::Pass => {
                    if let Some(left) = room {
                        let bytes = e.evidence.iter().map(|e| serde_json::to_vec(e).map_or(0, |v| v.len() as u64)).sum::<u64>();
                        room = left.checked_sub(bytes);
                        passes.append(&mut e.evidence);
                    }
                }
            }
        }
        Ok(match unknown {
            Some(e) => Outcome { verdict: Verdict::Unknown, evidence: vec![e] },
            None => Outcome { verdict: Verdict::Pass, evidence: passes },
        })
    }

    /// The value of the predicate (its branches) for a trace, or for one anchor (its place in the anchor rows).
    fn value(
        &mut self,
        ready: &mut [Option<Ready>],
        anchor: Option<(usize, &RawRow)>,
        num: u64,
        edges: &[(String, String)],
        values: &mut Values,
        memo: &mut u64,
    ) -> std::result::Result<Value, Cut> {
        let mut unknown = None;
        for b in 0..self.patterns.len() {
            // The anchor's own values first: a value it is compared on, its end for a completed relation.
            if let Some((_, a)) = anchor {
                if let Some((code, span)) = self.missing(b, 0, a, values) {
                    unknown.get_or_insert(Value::Unknown(code, span, b));
                    continue;
                }
            }
            if ready[b].is_none() {
                ready[b] = Some(self.ready(b, num, edges, values)?);
            }
            let r = ready[b].take().expect("made above");
            let v = self.walk(b, &r, anchor.map(|(src, _)| src), memo);
            ready[b] = Some(r);
            match v? {
                Value::Holds(b, spans) => return Ok(Value::Holds(b, spans)),
                Value::Fails => {}
                u @ Value::Unknown(..) => {
                    unknown.get_or_insert(u);
                }
            }
        }
        Ok(unknown.unwrap_or(Value::Fails))
    }

    /// `costAbove` of one trace.
    fn cost(&mut self, x: usize, nanos: u64, num: u64, id: &str) -> std::result::Result<Outcome, Cut> {
        let mut rows = self.rows.of(x, num);
        self.burn(rows.len() as u64)?;
        rows.sort_by(|a, b| (a.start, &a.id, a.end, a.cost, a.addr).cmp(&(b.start, &b.id, b.end, b.cost, b.addr)));
        if rows.is_empty() {
            return Ok(Outcome { verdict: Verdict::Unknown, evidence: vec![Evidence::new(id, EvidenceCode::NoCostRows)] });
        }
        if let Some(r) = rows.iter().find(|r| r.cost.is_none()) {
            let mut e = Evidence::new(id, EvidenceCode::MissingCost);
            e.missing_span_id = Some(r.id.clone());
            return Ok(Outcome { verdict: Verdict::Unknown, evidence: vec![e] });
        }
        let sum: u128 = rows.iter().map(|r| u128::from(r.cost.unwrap_or(0))).sum();
        let (verdict, code) = if sum > u128::from(nanos) { (Verdict::Fail, EvidenceCode::BudgetExceeded) } else { (Verdict::Pass, EvidenceCode::WithinBudget) };
        let mut e = Evidence::new(id, code);
        e.cost_span_ids = rows.iter().map(|r| r.id.clone()).collect();
        Ok(Outcome { verdict, evidence: vec![e] })
    }
}

/// The verdict of a value of the predicate (for a trace, or for one anchor) and its evidence.
fn outcome(id: &str, forbid: bool, anchor: Option<&str>, v: Value) -> Outcome {
    let (verdict, mut e) = match v {
        Value::Holds(b, spans) => {
            let mut e = Evidence::new(id, if forbid { EvidenceCode::ForbiddenMatch } else { EvidenceCode::RequiredMatch });
            e.branch = Some(b);
            e.step_spans = spans;
            (if forbid { Verdict::Fail } else { Verdict::Pass }, e)
        }
        Value::Fails => (if forbid { Verdict::Pass } else { Verdict::Fail }, Evidence::new(id, if forbid { EvidenceCode::ForbiddenAbsent } else { EvidenceCode::RequirementMissing })),
        Value::Unknown(code, span, b) => {
            let mut e = Evidence::new(id, code);
            e.branch = Some(b);
            e.missing_span_id = Some(span);
            (Verdict::Unknown, e)
        }
    };
    e.anchor_span_id = anchor.map(str::to_string);
    Outcome { verdict, evidence: vec![e] }
}
