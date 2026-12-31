//! Step search (ANU-109, D377 to D384): `TraceQuery::steps`, the traces whose spans meet a list of
//! steps, with order (`after`, `before`, `completedBefore`, `completedAfter`), structure (`childOf`, `parentOf`,
//! `descendantOf`, `ancestorOf`), counts (`count`) and steps that must not happen (`none`). The answer names the span
//! of each step (`TraceRef::step_spans`). `TraceQuery::any_of`: branches of steps, the first that holds is the answer
//! (`TraceRef::step_branch`). Trace contracts (contracts.rs) run the same walk.
//!
//! The rules (the docs page `docs-site/queries/steps.mdx` and the reference of `tests/steps.rs` say the same):
//! - A plain step (no `count`, no `none`) takes one span. Two plain steps never take the same span (span id).
//! - A step with no relation comes after the last plain step above it in the list (if there is one). A step that
//!   names a relation has only the relations it names. A relation names a plain step ABOVE it, by its `as`.
//! - A relation joins two different spans. `after`: this span starts at or after the start of the named span;
//!   `before`: at or before. So two spans with one start (ms) are each after the other. `completedBefore`: this span
//!   has an end, at or before the start of the named span; `completedAfter`: the named span has an end, at or before
//!   the start of this span. A span with no end is never completed. `childOf`: the named span is a parent of this
//!   one; `parentOf`: the other way; `descendantOf`: the named span is reached from this one by parents (one or
//!   more); `ancestorOf`: the other way. The tree uses no clock.
//! - `same`: each field has a value, and the same value as in the span of every step that the step names. A field
//!   `attributes.<path>` has a value when the path leads to exactly one string, number or boolean of the stored
//!   attributes (`a.b` is `{"a": {"b": ..}}` or `{"a.b": ..}`; both at once is no value). Numbers are equal as the
//!   index sees them (1.0 is 1); a string, a number and a boolean are never equal.
//! - A count step (`count`, or `none`: `count` `{"max": 0}`) counts the different spans (span ids) that meet it
//!   and its relations; the count must be in the range. It takes no span, and no step may name it.
//! - Copies (a span id written twice, D140): each copy is a row with its own start, end and values; a span counts
//!   once in a count; its parents are the parents of all its copies.
//! - The answer: of all choices that hold, the least by the rows of the plain steps in list order, each by
//!   (start, span id, the values of the `same` fields, end). A count step gives the spans it counted, by their first
//!   row.
//!
//! The work (D380): the index first. Every plain step, and every count step with a `min` of 1 or more, is an
//! `anySpan` condition of the query: the trace has a span that meets it. A `none` step with no relation is "no span
//! meets it" (`not anySpan`). Those narrow the traces with every other condition of the query. Then, only for the
//! traces that are left: one search per step on the span index, keeping only the spans of those traces (their
//! trace number, start, end and span id from columns); with a tree relation, the parent of every span of those
//! traces (stored only: one read per span); with an `attributes.<path>` in `same`, the stored attributes of each row;
//! and the check, a walk in list order with a memo of the choices that failed. Each part has a bound
//! (`StepLimits`): past it, the query is an error that says how to narrow it, never a short or a wrong answer.

use std::cell::Cell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use tantivy::collector::{Collector, Count, SegmentCollector};
use tantivy::columnar::{Column, NumericalValue, StrColumn};
use tantivy::query::{Query, TermSetQuery};
use tantivy::schema::document::{DeserializeError, DocumentDeserialize, DocumentDeserializer};
use tantivy::schema::{Field, OwnedValue};
use tantivy::{DocAddress, DocId, Searcher, SegmentOrdinal, SegmentReader, Term};

use crate::packs::At;
use crate::query::{DistinctNum, InNumSet, NumRange, NumSet, Plan};
use crate::span::f;
use crate::{Error, Filter, Result, Store, TraceRef};

/// One step of a step search (`TraceQuery::steps`).
///
/// JSON: `{"as": "plan", "span": {"name": "plan"}}`,
/// `{"span": {"kind": "tool_call", "hasError": true}, "childOf": "plan"}`,
/// `{"span": {"name": "search"}, "count": {"min": 3}}`,
/// `{"span": {"kind": "tool_call"}, "same": ["name"], "none": true}`,
/// `{"span": {"name": "refund"}, "completedAfter": "charge", "same": ["attributes.order_id"]}`.
///
/// A step with none of `after`, `before`, `childOf`, `parentOf`, `descendantOf`, `ancestorOf`, `completedBefore`,
/// `completedAfter` comes after the last step above it that has no `count` and no `none` (if there is one).
// The rules are at the top of this file. New fields go at the END: the order of the fields is a JSON shape too (a
// list of the fields by position).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Step {
    /// A name of the step, for the relations of the steps below it.
    #[serde(rename = "as")]
    pub label: Option<String>,
    /// The conditions on the span, as an entry of `anySpan`. The default (`{}`) is any span.
    #[serde(deserialize_with = "crate::null_default")]
    pub span: Filter,
    /// The span starts at or after the start of the span of this step (and is another span).
    pub after: Option<String>,
    /// The span starts at or before the start of the span of this step (and is another span).
    pub before: Option<String>,
    /// The span of this step is the parent of the span.
    pub child_of: Option<String>,
    /// The span is the parent of the span of this step.
    pub parent_of: Option<String>,
    /// The span is inside the span of this step: its parent, or the parent of its parent, and so on.
    pub descendant_of: Option<String>,
    /// The span of this step is inside the span.
    pub ancestor_of: Option<String>,
    /// These fields have a value, the same as in the span of each step that this step names.
    #[serde(deserialize_with = "crate::null_default")]
    pub same: Vec<SameField>,
    /// The number of spans that meet this step must be in this range. Such a step takes no one span.
    pub count: Option<NumRange>,
    /// No span meets this step: `count` `{"max": 0}`.
    #[serde(deserialize_with = "crate::null_default")]
    pub none: bool,
    /// The span has ended, at or before the start of the span of this step (and is another span).
    pub completed_before: Option<String>,
    /// The span of this step has ended, at or before the start of the span (and is another span).
    pub completed_after: Option<String>,
}

/// A field of `Step::same`.
///
/// JSON: `"name"`, `"kind"`, `"model"`, `"userId"`, `"sessionId"`, `"service"`, `"environment"`, or
/// `"attributes.<path>"` (a path of the span's attributes, dots between its parts). A span with no value (an empty
/// name, no model, a path with no single string, number or boolean) is not the same as any span.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SameField {
    Name,
    Kind,
    Model,
    UserId,
    SessionId,
    Service,
    Environment,
    /// `attributes.<path>`: the path, without `attributes.`. 1 to 256 bytes, no empty part between dots, no
    /// backslash and no control character.
    Attribute(String),
}

/// The JSON names of the fields of `SameField` that are columns of a span, in its order, and their columns.
const SAME: [(&str, &str); 7] = [
    ("name", f::NAME),
    ("kind", f::KIND),
    ("model", f::MODEL),
    ("userId", f::USER_ID),
    ("sessionId", f::SESSION_ID),
    ("service", f::SERVICE),
    ("environment", f::ENVIRONMENT),
];

/// The longest path of `attributes.<path>` in `same` and in a contract (bytes).
pub const MAX_ATTRIBUTE_PATH: usize = 256;

/// A path of attributes that `same` and a contract take: 1 to 256 bytes, no empty part between dots, no backslash
/// (the index reads `\.` as a dot inside a key) and no control character.
pub(crate) fn attribute_path_ok(p: &str) -> bool {
    !p.is_empty() && p.len() <= MAX_ATTRIBUTE_PATH && p.split('.').all(|part| !part.is_empty()) && !p.chars().any(|c| c == '\\' || c.is_control())
}

const BAD_SAME_PATH: &str = "a same field `attributes.<path>` needs a path of 1 to 256 bytes, with no empty part between dots and no backslash or control character";

impl SameField {
    const ALL: [SameField; 7] = [SameField::Name, SameField::Kind, SameField::Model, SameField::UserId, SameField::SessionId, SameField::Service, SameField::Environment];

    /// The column of a field of a span; None for an attribute.
    fn column(&self) -> Option<&'static str> {
        Self::ALL.iter().position(|x| x == self).map(|i| SAME[i].1)
    }

    /// The JSON text of the field.
    pub fn as_json(&self) -> std::borrow::Cow<'_, str> {
        match self {
            SameField::Attribute(p) => format!("attributes.{p}").into(),
            other => SAME[Self::ALL.iter().position(|x| x == other).expect("a column field")].0.into(),
        }
    }
}

impl Serialize for SameField {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&self.as_json())
    }
}

impl<'de> Deserialize<'de> for SameField {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<SameField, D::Error> {
        struct V;
        impl serde::de::Visitor<'_> for V {
            type Value = SameField;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a field name or `attributes.<path>`")
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<SameField, E> {
                if let Some(i) = SAME.iter().position(|(name, _)| *name == v) {
                    return Ok(SameField::ALL[i].clone());
                }
                match v.strip_prefix("attributes.") {
                    Some(p) if attribute_path_ok(p) => Ok(SameField::Attribute(p.to_string())),
                    Some(_) => Err(E::custom(BAD_SAME_PATH)),
                    None => Err(E::unknown_variant(v, &["name", "kind", "model", "userId", "sessionId", "service", "environment"])),
                }
            }
        }
        d.deserialize_str(V)
    }
}

/// At most this many steps in one query (D381).
pub const MAX_STEPS: usize = 16;

/// At most this many branches in `TraceQuery::any_of`.
pub const MAX_BRANCHES: usize = 8;

/// At most this many steps in all branches of `TraceQuery::any_of` together.
pub const MAX_BRANCH_STEPS: usize = 64;

/// The bounds of one step search (D381). Past a bound, the query is an error (`Error::InvalidQuery`) that
/// says which bound and how to narrow the query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepLimits {
    /// Traces that meet the other conditions of the query and the span conditions of the steps: each is checked.
    pub traces: usize,
    /// Spans of those traces that meet a step (each copy of a span, each step).
    pub rows: usize,
    /// Spans of those traces whose parent is read, when a step has a tree relation.
    pub tree_spans: usize,
    /// Steps of the check: a row tried, a row counted, a parent followed.
    pub work: u64,
}

impl StepLimits {
    pub const DEFAULT: StepLimits = StepLimits { traces: 50_000, rows: 200_000, tree_spans: 200_000, work: 20_000_000 };
}

thread_local! {
    static LIMITS: Cell<StepLimits> = const { Cell::new(StepLimits::DEFAULT) };
}

/// Runs `f` with other bounds on this thread (tests: a bound is hit with a small store).
#[doc(hidden)]
pub fn with_limits<T>(l: StepLimits, f: impl FnOnce() -> T) -> T {
    struct Back(StepLimits);
    impl Drop for Back {
        fn drop(&mut self) {
            LIMITS.with(|c| c.set(self.0));
        }
    }
    let _back = Back(LIMITS.with(|c| c.replace(l)));
    f()
}

fn bad(m: String) -> Error {
    Error::InvalidQuery(m)
}

const NARROW: &str = "Narrow the query: a time range (filter.from, filter.to), a user or a name in the filter, or a step that fewer spans meet";

/// A relation of a step to a step above it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rel {
    After,
    Before,
    ChildOf,
    ParentOf,
    DescendantOf,
    AncestorOf,
    CompletedBefore,
    CompletedAfter,
}

impl Rel {
    /// A relation of the tree: the parents of the spans are read for it.
    fn tree(self) -> bool {
        matches!(self, Rel::ChildOf | Rel::ParentOf | Rel::DescendantOf | Rel::AncestorOf)
    }
}

/// The steps of a query, checked: relations by index.
pub(crate) struct Pattern<'a> {
    pub(crate) steps: &'a [Step],
    /// For each step: (relation, index of the step it names). The default relation is here too.
    pub(crate) links: Vec<Vec<(Rel, usize)>>,
    /// For each step: the range of its count. None: a plain step.
    pub(crate) range: Vec<Option<NumRange>>,
    /// For each step: its `same` fields (indexes in `fields`).
    same: Vec<Vec<usize>>,
    /// The `same` fields of any step, in the order of `SameField`: a row keeps a value of each.
    pub(crate) fields: Vec<SameField>,
    /// For each step: the fields (indexes in `fields`) that its rows are compared on: its own `same`, and the `same`
    /// of each step that names it.
    pub(crate) need: Vec<Vec<usize>>,
    /// For each step: its rows are compared by their end (`completedBefore` of it, `completedAfter` naming it).
    pub(crate) end: Vec<bool>,
    /// A step has a tree relation: the parents of the spans are read.
    pub(crate) tree: bool,
    /// For each position p: the plain steps above p that a step at p or below names (the memo key), and as a mask.
    frontier: Vec<Vec<usize>>,
    frontier_mask: Vec<u64>,
    /// In a store with packs: the query of each step, from the index part (`plan_steps`) to the check, which takes
    /// it out. It keeps the answer of the packs, so one call asks them once for a step (D-pack-int3-3).
    built: Vec<Mutex<Option<Box<dyn Query>>>>,
}

impl<'a> Pattern<'a> {
    /// Checks the steps of a query: every error that does not need the store.
    pub(crate) fn new(steps: &'a [Step]) -> Result<Pattern<'a>> {
        Self::with_max(steps, MAX_STEPS)
    }

    /// `new` with room for `max` steps: a contract puts its `forEach` span in front of the steps of a branch.
    pub(crate) fn with_max(steps: &'a [Step], max: usize) -> Result<Pattern<'a>> {
        if steps.len() > max {
            return Err(bad(format!("steps: at most {MAX_STEPS} steps (this query has {})", steps.len())));
        }
        let mut names: HashMap<&str, usize> = HashMap::new();
        let (mut links, mut range, mut own, mut tree) = (Vec::new(), Vec::new(), Vec::<Vec<SameField>>::new(), false);
        for (i, st) in steps.iter().enumerate() {
            let n = i + 1;
            if st.none && st.count.is_some() {
                return Err(bad(format!("steps: a step has both `none` and `count`: write `none: true` or `count: {{\"max\": 0}}`, not both (step {n})")));
            }
            range.push(if st.none { Some(NumRange { min: None, max: Some(0) }) } else { st.count });
            let mut mine = Vec::new();
            for (rel, word, target) in [
                (Rel::After, "after", &st.after),
                (Rel::Before, "before", &st.before),
                (Rel::ChildOf, "childOf", &st.child_of),
                (Rel::ParentOf, "parentOf", &st.parent_of),
                (Rel::DescendantOf, "descendantOf", &st.descendant_of),
                (Rel::AncestorOf, "ancestorOf", &st.ancestor_of),
                (Rel::CompletedBefore, "completedBefore", &st.completed_before),
                (Rel::CompletedAfter, "completedAfter", &st.completed_after),
            ] {
                let Some(target) = target else { continue };
                let Some(&k) = names.get(target.as_str()) else {
                    return Err(bad(format!(
                        "steps: a relation names no step above it (a step can name only a step above it in the list, by its `as`): step {n}, `{word}`: {target:?}"
                    )));
                };
                if range[k].is_some() {
                    return Err(bad(format!(
                        "steps: a relation names a step with `count` or `none`, which takes no one span to compare with: step {n}, `{word}`: {target:?}"
                    )));
                }
                tree |= rel.tree();
                mine.push((rel, k));
            }
            if mine.is_empty() {
                // The default: after the last plain step above.
                if let Some(k) = (0..i).rev().find(|k| range[*k].is_none()) {
                    mine.push((Rel::After, k));
                }
            }
            let mut fs = st.same.clone();
            if fs.iter().any(|x| matches!(x, SameField::Attribute(p) if !attribute_path_ok(p))) {
                return Err(bad(format!("steps: {BAD_SAME_PATH}")));
            }
            fs.sort_unstable();
            fs.dedup();
            if !fs.is_empty() && mine.is_empty() {
                return Err(bad(format!(
                    "steps: `same` needs a step to compare with: give the step a relation (after, childOf, ...) or put it below a step without `count` or `none` (step {n})"
                )));
            }
            own.push(fs);
            links.push(mine);
            if let Some(label) = &st.label {
                if label.is_empty() {
                    return Err(bad(format!("steps: a name (`as`) must not be empty (step {n})")));
                }
                if names.insert(label.as_str(), i).is_some() {
                    return Err(bad(format!("steps: two steps have one name (`as`): {label:?}")));
                }
            }
        }
        let mut fields: Vec<SameField> = own.iter().flatten().cloned().collect();
        fields.sort_unstable();
        fields.dedup();
        let at = |x: &SameField| fields.binary_search(x).expect("every field is in the list");
        let same: Vec<Vec<usize>> = own.iter().map(|fs| fs.iter().map(at).collect()).collect();
        let n = steps.len();
        let (mut need, mut end) = (same.clone(), vec![false; n]);
        for (j, ls) in links.iter().enumerate() {
            for (rel, k) in ls {
                need[*k].extend(same[j].iter().copied());
                match rel {
                    Rel::CompletedBefore => end[j] = true,
                    Rel::CompletedAfter => end[*k] = true,
                    _ => {}
                }
            }
        }
        for x in &mut need {
            x.sort_unstable();
            x.dedup();
        }
        let mut frontier = vec![Vec::new(); n + 1];
        let mut frontier_mask = vec![0u64; n + 1];
        for p in 0..=n {
            let mut ks: Vec<usize> = links[p..].iter().flatten().map(|(_, k)| *k).filter(|k| *k < p).collect();
            ks.sort_unstable();
            ks.dedup();
            frontier_mask[p] = ks.iter().fold(0, |m, k| m | 1 << k);
            frontier[p] = ks;
        }
        Ok(Pattern { steps, links, range, same, fields, need, end, tree, frontier, frontier_mask, built: steps.iter().map(|_| Mutex::new(None)).collect() })
    }

    /// The attribute paths of `same` of any step.
    pub(crate) fn paths(&self) -> impl Iterator<Item = &str> {
        self.fields.iter().filter_map(|x| match x {
            SameField::Attribute(p) => Some(p.as_str()),
            _ => None,
        })
    }
}

/// The checks of `TraceQuery::any_of` that need no store: 1 to `MAX_BRANCHES` branches, each of 1 to `MAX_STEPS`
/// steps, at most `MAX_BRANCH_STEPS` in all. Relations and names stay inside their branch.
pub(crate) fn branches(any_of: &[Vec<Step>]) -> Result<Vec<Pattern<'_>>> {
    if any_of.is_empty() || any_of.len() > MAX_BRANCHES {
        return Err(bad(format!("steps: anyOf needs 1 to {MAX_BRANCHES} branches")));
    }
    if any_of.iter().any(Vec::is_empty) {
        return Err(bad("steps: a branch of anyOf needs at least one step".into()));
    }
    if any_of.iter().map(Vec::len).sum::<usize>() > MAX_BRANCH_STEPS {
        return Err(bad(format!("steps: anyOf has at most {MAX_BRANCH_STEPS} steps in all its branches")));
    }
    any_of.iter().map(|b| Pattern::new(b)).collect()
}

/// What the check found: the trace numbers that match and, for each, the branch of `any_of` (None: `steps`) and the
/// spans of each step.
pub(crate) struct Found {
    nums: NumSet,
    spans: HashMap<u64, (Option<usize>, Vec<Vec<String>>)>,
}

impl Found {
    /// The summaries of the traces that matched.
    pub(crate) fn query(&self) -> Box<dyn Query> {
        Box::new(InNumSet(Arc::new(self.nums.clone())))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.nums.len == 0
    }

    /// Gives each trace of a page (summaries at `addrs` in `s`) the spans of its steps.
    pub(crate) fn attach(&self, s: &Searcher, addrs: &[DocAddress], traces: &mut [TraceRef]) -> Result<()> {
        let mut cols: HashMap<SegmentOrdinal, Column<u64>> = HashMap::new();
        for (a, t) in addrs.iter().zip(traces) {
            let col = match cols.entry(a.segment_ord) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => e.insert(s.segment_reader(a.segment_ord).fast_fields().u64(f::TRACE_NUM)?),
            };
            let found = col.first(a.doc_id).and_then(|n| self.spans.get(&n));
            t.step_spans = Some(found.map(|x| x.1.clone()).unwrap_or_default());
            t.step_branch = found.and_then(|x| x.0);
        }
        Ok(())
    }
}

/// Why a walk stopped before its answer: the bound of the work, or of the memo (contracts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cut {
    Work,
    Memo,
}

/// Bytes that a read of stored spans is charged for: the stored documents read, and the values kept of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Charge {
    Stored,
    Retained,
}

/// A meter of stored reads: true while the charge fits.
pub(crate) type Meter<'m> = &'m mut dyn FnMut(Charge, u64) -> bool;

impl Store {
    /// The index part of the steps (see the top of steps.rs): conditions that every matching trace meets. Builds
    /// the query of every step, so a wrong span filter is an error before anything runs.
    pub(crate) fn plan_steps(&self, at: &At, p: &Pattern, out: &mut Vec<Plan>) -> Result<()> {
        for (i, st) in p.steps.iter().enumerate() {
            match p.range[i] {
                None => self.plan_step(at, p, i, out)?,
                Some(r) if r.min.unwrap_or(0) >= 1 => self.plan_step(at, p, i, out)?,
                Some(r) if r.max == Some(0) && p.links[i].is_empty() => {
                    let mut some = Vec::new();
                    self.plan_step(at, p, i, &mut some)?;
                    out.push(Plan::Not(Box::new(Plan::All(some))));
                }
                Some(_) => {
                    self.build(at, &st.span)?;
                }
            }
        }
        Ok(())
    }

    /// `plan_spans` for the span of one step. With packs the pattern keeps the query for the check.
    fn plan_step(&self, at: &At, p: &Pattern, i: usize, out: &mut Vec<Plan>) -> Result<()> {
        let from = out.len();
        self.plan_spans(at, std::slice::from_ref(&p.steps[i].span), out)?;
        if at.has_packs() {
            if let [Plan::Spans(q)] = &out[from..] {
                *p.built[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(q.box_clone());
            }
        }
        Ok(())
    }

    /// The index part of `any_of`: the trace meets the index part of one branch at least.
    pub(crate) fn plan_branches(&self, at: &At, ps: &[Pattern], out: &mut Vec<Plan>) -> Result<()> {
        let mut any = Vec::with_capacity(ps.len());
        for p in ps {
            let mut all = Vec::new();
            self.plan_steps(at, p, &mut all)?;
            any.push(Plan::All(all));
        }
        out.push(Plan::Any(any));
        Ok(())
    }

    /// The check of the steps on the traces whose summaries `q` (on `s`) matches. `spans` is the span searcher of
    /// the same commit.
    pub(crate) fn check_steps(&self, at: &At, spans: &Searcher, s: &Searcher, q: &dyn Query, p: &Pattern) -> Result<Found> {
        self.check_patterns(at, spans, s, q, std::slice::from_ref(p), false)
    }

    /// The check of the branches of `any_of`: the first branch (in list order) that holds is the answer of a trace.
    /// The bounds are for all branches together.
    pub(crate) fn check_branches(&self, at: &At, spans: &Searcher, s: &Searcher, q: &dyn Query, ps: &[Pattern]) -> Result<Found> {
        self.check_patterns(at, spans, s, q, ps, true)
    }

    fn check_patterns(&self, at: &At, spans: &Searcher, s: &Searcher, q: &dyn Query, ps: &[Pattern], branches: bool) -> Result<Found> {
        let lim = LIMITS.with(Cell::get);
        let n = s.search(q, &Count)?;
        if n > lim.traces {
            return Err(bad(format!(
                "steps: more than {} traces meet the other conditions and the span conditions of the steps ({n}), and each must be checked. {NARROW}",
                lim.traces
            )));
        }
        let cands = Arc::new(self.run(s, q, &DistinctNum, true)?);
        // The rows of each step of each branch: its spans in those traces.
        let cols = columns(ps.iter().flat_map(|p| p.fields.iter()));
        let used = Arc::new(AtomicUsize::new(0));
        let mut rows = Rows::default();
        let mut sel: Vec<Vec<usize>> = Vec::with_capacity(ps.len());
        for p in ps {
            let mut mine = Vec::with_capacity(p.steps.len());
            for (i, st) in p.steps.iter().enumerate() {
                let kept = p.built[i].lock().unwrap_or_else(|e| e.into_inner()).take();
                let step = match kept {
                    Some(q) => q,
                    None => self.build(at, &st.span)?,
                };
                let c = StepRows { cands: cands.clone(), cols: cols.clone(), used: used.clone(), cap: lim.rows, budget: Budget::unbounded() };
                mine.push(rows.add(self.run(spans, &*step, &c, true)?));
                if used.load(AtomicOrdering::Relaxed) > lim.rows {
                    return Err(bad(format!("steps: the steps meet more than {} spans in the traces to check. {NARROW}", lim.rows)));
                }
            }
            sel.push(mine);
        }
        // The parents of every span of those traces.
        let parents = if ps.iter().any(|p| p.tree) {
            let ids = self.run(s, q, &TraceIds, true)?;
            let in_traces = TermSetQuery::new(ids.iter().map(|t| Term::from_field_text(self.fields.trace_id, t)));
            let n = spans.search(&in_traces, &Count)?;
            if n > lim.tree_spans {
                return Err(bad(format!(
                    "steps: a tree relation (childOf, parentOf, descendantOf, ancestorOf) reads the parent of every span of the traces to check, and they have more than {} spans ({n}). {NARROW}",
                    lim.tree_spans
                )));
            }
            match self.parents(spans, &in_traces, &mut |_, _| true)? {
                Ok(p) => p,
                Err(_) => unreachable!("no bound on the reads of a step search"),
            }
        } else {
            HashMap::new()
        };
        // The stored attributes of the rows of a branch that compares one.
        let mut paths: Vec<String> = ps.iter().flat_map(|p| p.paths().map(str::to_string)).collect();
        paths.sort_unstable();
        paths.dedup();
        let attrs = if paths.is_empty() {
            HashMap::new()
        } else {
            let addrs = ps.iter().zip(&sel).filter(|(p, _)| p.paths().next().is_some()).flat_map(|(_, s)| s.iter().flat_map(|x| rows.sel[*x].values().flatten())).map(|i| rows.all[*i as usize].addr).collect();
            match self.read_attributes(spans, addrs, &paths, &mut |_, _| true)? {
                Ok(a) => a,
                Err(_) => unreachable!("no bound on the reads of a step search"),
            }
        };
        let mut values = Values::new(&cols, &paths, &attrs);
        let mut fuel = lim.work;
        let mut memo = u64::MAX;
        let work = |_: Cut| {
            bad(format!(
                "steps: the check of the steps needs more than {} steps of work in the traces to check. {NARROW}, or name fewer steps that each meet many spans of one trace",
                lim.work
            ))
        };
        let mut found = Found { nums: NumSet::default(), spans: HashMap::new() };
        let empty = Vec::new();
        for num in iter_nums(&cands) {
            for (b, (p, sel)) in ps.iter().zip(&sel).enumerate() {
                let raw: Vec<Vec<&RawRow>> = sel.iter().map(|x| rows.of(*x, num)).collect();
                let data = TraceData::new(p, &raw, parents.get(&num).unwrap_or(&empty), &mut values);
                let mut walk = Walk::new(p, &data, &mut fuel, &mut memo);
                if let Some(out) = walk.run().map_err(|c| work(c))? {
                    found.nums.insert(num);
                    found.spans.insert(num, (branches.then_some(b), out));
                    break;
                }
            }
        }
        Ok(found)
    }

    /// For each trace number of the spans `in_traces` matches: (span id, parent id) of each span with a parent. Each
    /// stored span read is charged to `meter` (`Charge::Stored`, its bytes); Err(Charge) when it does not fit.
    pub(crate) fn parents(&self, spans: &Searcher, in_traces: &dyn Query, meter: Meter) -> Result<std::result::Result<HashMap<u64, Vec<(String, String)>>, Charge>> {
        let mut out: HashMap<u64, Vec<(String, String)>> = HashMap::new();
        for (ord, mut docs) in self.run(spans, in_traces, &TreeRows, true)? {
            docs.sort_unstable_by_key(|d| d.2);
            // One block: the spans of a trace are mostly next to each other (as `Store::trace_spans`).
            let store = spans.segment_reader(ord).get_store_reader(1)?;
            PARENT.set(Some(self.fields.parent_span_id));
            for (num, id, doc) in docs {
                if !meter(Charge::Stored, store.get_document_bytes(doc)?.len() as u64) {
                    return Ok(Err(Charge::Stored));
                }
                if let Some(parent) = store.get::<ParentId>(doc)?.0 {
                    out.entry(num).or_default().push((id, parent));
                }
            }
        }
        Ok(Ok(out))
    }

    /// The values at `paths` of the stored attributes of the spans at `addrs`: each document read once, in the order
    /// of the doc store. Each read is charged to `meter` before it is read (`Charge::Stored`), and the values kept
    /// before they are kept (`Charge::Retained`); Err(Charge) when a charge does not fit.
    pub(crate) fn read_attributes(
        &self,
        spans: &Searcher,
        mut addrs: Vec<DocAddress>,
        paths: &[String],
        meter: Meter,
    ) -> Result<std::result::Result<HashMap<DocAddress, Vec<Option<Scalar>>>, Charge>> {
        addrs.sort_unstable();
        addrs.dedup();
        let parts: Vec<Vec<&str>> = paths.iter().map(|p| p.split('.').collect()).collect();
        let mut out = HashMap::with_capacity(addrs.len());
        ATTRIBUTES.set(Some(self.fields.attributes));
        for run in addrs.chunk_by(|a, b| a.segment_ord == b.segment_ord) {
            let store = spans.segment_reader(run[0].segment_ord).get_store_reader(1)?;
            for a in run {
                if !meter(Charge::Stored, store.get_document_bytes(a.doc_id)?.len() as u64) {
                    return Ok(Err(Charge::Stored));
                }
                let doc = store.get::<AttributesOf>(a.doc_id)?;
                let vals: Vec<Option<Scalar>> = parts.iter().map(|p| doc.0.as_ref().and_then(|v| Scalar::at(v, p))).collect();
                let kept = 16 + vals.iter().map(|v| v.as_ref().map_or(0, Scalar::bytes) + 16).sum::<u64>();
                if !meter(Charge::Retained, kept) {
                    return Ok(Err(Charge::Retained));
                }
                out.insert(*a, vals);
            }
        }
        Ok(Ok(out))
    }
}

/// The columns of the fields of `same` that are columns of a span, in the order of `SameField`.
pub(crate) fn columns<'x>(fields: impl Iterator<Item = &'x SameField>) -> Vec<&'static str> {
    let mut cols: Vec<&SameField> = fields.filter(|x| x.column().is_some()).collect();
    cols.sort_unstable();
    cols.dedup();
    cols.into_iter().filter_map(SameField::column).collect()
}

/// The set bits of a `NumSet`, ascending.
pub(crate) fn iter_nums(set: &NumSet) -> impl Iterator<Item = u64> + '_ {
    set.words.iter().enumerate().flat_map(|(w, bits)| (0..64).filter(move |b| bits >> b & 1 == 1).map(move |b| (w as u64) << 6 | b))
}

/// A value of a `same` field or of an attribute, as the index compares it: a number in its one canonical type (1.0
/// is the integer 1). Values of two kinds are never equal. The order: booleans, integers, unsigned integers above
/// `i64::MAX`, other numbers, strings.
#[derive(Clone, Debug)]
pub(crate) enum Scalar {
    Bool(bool),
    I64(i64),
    U64(u64),
    F64(f64),
    Str(String),
}

impl Scalar {
    fn rank(&self) -> u8 {
        match self {
            Scalar::Bool(_) => 0,
            Scalar::I64(_) => 1,
            Scalar::U64(_) => 2,
            Scalar::F64(_) => 3,
            Scalar::Str(_) => 4,
        }
    }

    fn number(v: NumericalValue) -> Scalar {
        match v.normalize() {
            NumericalValue::I64(x) => Scalar::I64(x),
            NumericalValue::U64(x) => Scalar::U64(x),
            NumericalValue::F64(x) => Scalar::F64(x),
        }
    }

    /// A value of a condition on an attribute: a string, a number or a boolean.
    pub(crate) fn of_json(v: &serde_json::Value) -> Option<Scalar> {
        match v {
            serde_json::Value::Bool(b) => Some(Scalar::Bool(*b)),
            serde_json::Value::String(s) => Some(Scalar::Str(s.clone())),
            serde_json::Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
                (Some(x), _, _) => Some(Scalar::number(NumericalValue::I64(x))),
                (_, Some(x), _) => Some(Scalar::number(NumericalValue::U64(x))),
                (_, _, Some(x)) if x.is_finite() => Some(Scalar::number(NumericalValue::F64(x))),
                _ => None,
            },
            _ => None,
        }
    }

    fn of_stored(v: &OwnedValue) -> Option<Scalar> {
        match v {
            OwnedValue::Bool(b) => Some(Scalar::Bool(*b)),
            OwnedValue::Str(s) => Some(Scalar::Str(s.clone())),
            OwnedValue::I64(x) => Some(Scalar::number(NumericalValue::I64(*x))),
            OwnedValue::U64(x) => Some(Scalar::number(NumericalValue::U64(*x))),
            OwnedValue::F64(x) if x.is_finite() => Some(Scalar::number(NumericalValue::F64(*x))),
            _ => None,
        }
    }

    /// The value at a path (its parts) of stored attributes: exactly one place on the path (a key may hold dots:
    /// `a.b` is `{"a": {"b": ..}}` or `{"a.b": ..}`) that holds a string, a number or a boolean. Two places, a list,
    /// an object, null: no value.
    pub(crate) fn at(attributes: &OwnedValue, path: &[&str]) -> Option<Scalar> {
        let mut hits = Vec::new();
        let mut todo = vec![(attributes, path)];
        while let Some((v, rest)) = todo.pop() {
            let OwnedValue::Object(pairs) = v else { continue };
            for (k, child) in pairs {
                let mut left = rest;
                let fits = k.split('.').all(|part| match left.split_first() {
                    Some((p, r)) if *p == part => {
                        left = r;
                        true
                    }
                    _ => false,
                });
                if !fits {
                    continue;
                }
                if left.is_empty() {
                    hits.push(child);
                    if hits.len() > 1 {
                        return None;
                    }
                } else {
                    todo.push((child, left));
                }
            }
        }
        match hits[..] {
            [one] => Scalar::of_stored(one),
            _ => None,
        }
    }

    /// The bytes of the value, for the meter of what a contract keeps.
    pub(crate) fn bytes(&self) -> u64 {
        match self {
            Scalar::Str(s) => s.len() as u64,
            _ => 8,
        }
    }
}

impl PartialEq for Scalar {
    fn eq(&self, other: &Scalar) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Scalar {}

impl PartialOrd for Scalar {
    fn partial_cmp(&self, other: &Scalar) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Scalar {
    fn cmp(&self, other: &Scalar) -> Ordering {
        match (self, other) {
            (Scalar::Bool(a), Scalar::Bool(b)) => a.cmp(b),
            (Scalar::I64(a), Scalar::I64(b)) => a.cmp(b),
            (Scalar::U64(a), Scalar::U64(b)) => a.cmp(b),
            (Scalar::F64(a), Scalar::F64(b)) => a.total_cmp(b),
            (Scalar::Str(a), Scalar::Str(b)) => a.cmp(b),
            _ => self.rank().cmp(&other.rank()),
        }
    }
}

impl std::hash::Hash for Scalar {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.rank().hash(h);
        match self {
            Scalar::Bool(x) => x.hash(h),
            Scalar::I64(x) => x.hash(h),
            Scalar::U64(x) => x.hash(h),
            Scalar::F64(x) => x.to_bits().hash(h),
            Scalar::Str(x) => x.hash(h),
        }
    }
}

/// A span (one copy) that meets a selector: trace number, start, end, cost, span id, its place in the index, and the
/// values of the columns asked for (`columns`).
pub(crate) struct RawRow {
    pub(crate) num: u64,
    pub(crate) start: i64,
    pub(crate) end: Option<i64>,
    pub(crate) cost: Option<u64>,
    pub(crate) id: String,
    pub(crate) addr: DocAddress,
    cols: Vec<Option<String>>,
}

/// The rows of several selectors: each row once, and for each selector its rows by trace number.
#[derive(Default)]
pub(crate) struct Rows {
    pub(crate) all: Vec<RawRow>,
    pub(crate) sel: Vec<HashMap<u64, Vec<u32>>>,
}

impl Rows {
    /// Adds the rows of a selector; returns its index.
    pub(crate) fn add(&mut self, rows: Vec<RawRow>) -> usize {
        let mut by: HashMap<u64, Vec<u32>> = HashMap::new();
        for r in rows {
            by.entry(r.num).or_default().push(self.all.len() as u32);
            self.all.push(r);
        }
        self.sel.push(by);
        self.sel.len() - 1
    }

    /// The rows of selector `x` in trace `num`.
    pub(crate) fn of(&self, x: usize, num: u64) -> Vec<&RawRow> {
        self.sel[x].get(&num).map_or_else(Vec::new, |is| is.iter().map(|i| &self.all[*i as usize]).collect())
    }
}

/// Bytes kept in memory by several readers together, and their bound: a reader charges what it would keep BEFORE it
/// keeps it, and keeps nothing once the sum is past the bound (the caller sees `over`).
#[derive(Clone)]
pub(crate) struct Budget {
    pub(crate) used: Arc<std::sync::atomic::AtomicU64>,
    pub(crate) cap: u64,
}

impl Budget {
    pub(crate) fn unbounded() -> Budget {
        Budget { used: Arc::default(), cap: u64::MAX }
    }

    /// Charges `n` bytes: true while the sum fits.
    pub(crate) fn take(&self, n: u64) -> bool {
        let was = self.used.fetch_add(n, AtomicOrdering::Relaxed);
        was.saturating_add(n) <= self.cap
    }

    pub(crate) fn over(&self) -> bool {
        self.used.load(AtomicOrdering::Relaxed) > self.cap
    }
}

/// The bytes a row keeps besides its strings (numbers, the place, the lists).
pub(crate) const ROW_BYTES: u64 = 64;

/// The rows of one selector in the candidate traces. `used` counts the rows of every selector; past `cap` none is
/// kept. The bytes of the rows are charged to `budget` (per row: `ROW_BYTES`, its span id and its values).
pub(crate) struct StepRows {
    pub(crate) cands: Arc<NumSet>,
    pub(crate) cols: Vec<&'static str>,
    pub(crate) used: Arc<AtomicUsize>,
    pub(crate) cap: usize,
    pub(crate) budget: Budget,
}

pub(crate) struct StepRowsSeg {
    seg: SegmentOrdinal,
    cands: Arc<NumSet>,
    num: Column<u64>,
    start: Column<i64>,
    end: Column<i64>,
    cost: Column<u64>,
    id: Option<StrColumn>,
    cols: Vec<Option<StrColumn>>,
    used: Arc<AtomicUsize>,
    cap: usize,
    budget: Budget,
    /// (trace number, start, end, cost, span id ordinal, value ordinals: u64::MAX for none, doc)
    #[allow(clippy::type_complexity)]
    rows: Vec<(u64, i64, Option<i64>, Option<u64>, u64, Vec<u64>, DocId)>,
}

impl Collector for StepRows {
    type Fruit = Vec<RawRow>;
    type Child = StepRowsSeg;
    fn for_segment(&self, seg_ord: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<StepRowsSeg> {
        let ff = seg.fast_fields();
        Ok(StepRowsSeg {
            seg: seg_ord,
            cands: self.cands.clone(),
            num: ff.u64(f::TRACE_NUM)?,
            start: ff.i64(f::STARTED_AT)?,
            end: ff.i64(f::ENDED_AT)?,
            cost: ff.u64(f::COST_NANOS)?,
            id: ff.str(f::SPAN_ID)?,
            cols: self.cols.iter().map(|c| ff.str(c)).collect::<tantivy::Result<_>>()?,
            used: self.used.clone(),
            cap: self.cap,
            budget: self.budget.clone(),
            rows: Vec::new(),
        })
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<Vec<RawRow>>) -> tantivy::Result<Vec<RawRow>> {
        Ok(fruits.into_iter().flatten().collect())
    }
}

impl SegmentCollector for StepRowsSeg {
    type Fruit = Vec<RawRow>;
    fn collect(&mut self, doc: DocId, _: tantivy::Score) {
        let Some(n) = self.num.first(doc) else { return };
        if !self.cands.contains(n) {
            return;
        }
        // Counted past the cap too, so the caller sees that the cap was passed; kept only up to it.
        if self.used.fetch_add(1, AtomicOrdering::Relaxed) >= self.cap {
            return;
        }
        let (Some(start), Some(id)) = (self.start.first(doc), self.id.as_ref().and_then(|c| c.term_ords(doc).next())) else { return };
        let vals = self.cols.iter().map(|c| c.as_ref().and_then(|c| c.term_ords(doc).next()).unwrap_or(u64::MAX)).collect();
        self.rows.push((n, start, self.end.first(doc), self.cost.first(doc), id, vals, doc));
    }
    fn harvest(self) -> Vec<RawRow> {
        // Ordinals are per segment: strings before the segments are merged.
        let Some(id_col) = &self.id else { return Vec::new() };
        if self.budget.cap != u64::MAX {
            // The bytes of every row, from the lengths of its strings, before any string is kept.
            let id_len = Names::lengths(id_col, self.rows.iter().map(|r| r.4).collect());
            let col_len: Vec<Option<Lengths>> =
                self.cols.iter().enumerate().map(|(i, c)| c.as_ref().map(|c| Names::lengths(c, self.rows.iter().map(|r| r.5[i]).filter(|o| *o != u64::MAX).collect()))).collect();
            let bytes: u64 = self
                .rows
                .iter()
                .map(|r| {
                    let vals: u64 = r.5.iter().enumerate().filter(|(_, o)| **o != u64::MAX).map(|(i, o)| col_len[i].as_ref().map_or(0, |n| n.len(*o))).sum();
                    ROW_BYTES + id_len.len(r.4) + vals
                })
                .sum();
            if !self.budget.take(bytes) {
                return Vec::new();
            }
        }
        let ids = Names::of(id_col, self.rows.iter().map(|r| r.4).collect());
        let names: Vec<Option<Names>> =
            self.cols.iter().enumerate().map(|(i, c)| c.as_ref().map(|c| Names::of(c, self.rows.iter().map(|r| r.5[i]).filter(|o| *o != u64::MAX).collect()))).collect();
        let seg = self.seg;
        self.rows
            .into_iter()
            .map(|(num, start, end, cost, id, vals, doc)| RawRow {
                num,
                start,
                end,
                cost,
                id: ids.get(id).to_string(),
                addr: DocAddress::new(seg, doc),
                cols: vals.iter().enumerate().map(|(i, o)| (*o != u64::MAX).then(|| names[i].as_ref().map(|n| n.get(*o).to_string())).flatten()).collect(),
            })
            .collect()
    }
}

/// The strings of some ordinals of a column.
struct Names {
    ords: Vec<u64>,
    strings: Vec<String>,
}

impl Names {
    fn of(col: &StrColumn, mut ords: Vec<u64>) -> Names {
        ords.sort_unstable();
        ords.dedup();
        let mut strings = Vec::with_capacity(ords.len());
        let found = col.dictionary().sorted_ords_to_term_cb(&ords, |b| strings.push(String::from_utf8_lossy(b).into_owned())).expect("read term dictionary");
        assert!(found, "term ordinal missing from its own dictionary");
        Names { ords, strings }
    }

    /// The byte lengths of the strings of some ordinals, with no string kept.
    fn lengths(col: &StrColumn, mut ords: Vec<u64>) -> Lengths {
        ords.sort_unstable();
        ords.dedup();
        let mut lens = Vec::with_capacity(ords.len());
        let found = col.dictionary().sorted_ords_to_term_cb(&ords, |b| lens.push(b.len() as u64)).expect("read term dictionary");
        assert!(found, "term ordinal missing from its own dictionary");
        Lengths { ords, lens }
    }

    fn get(&self, ord: u64) -> &str {
        &self.strings[self.ords.binary_search(&ord).expect("collected above")]
    }
}

/// The byte lengths of the strings of some ordinals of a column (`Names::lengths`).
struct Lengths {
    ords: Vec<u64>,
    lens: Vec<u64>,
}

impl Lengths {
    fn len(&self, ord: u64) -> u64 {
        self.lens[self.ords.binary_search(&ord).expect("collected above")]
    }
}

/// The trace ids of the summaries that match.
struct TraceIds;
struct TraceIdsSeg(Option<StrColumn>, Vec<u64>);

impl Collector for TraceIds {
    type Fruit = Vec<String>;
    type Child = TraceIdsSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<TraceIdsSeg> {
        Ok(TraceIdsSeg(seg.fast_fields().str(f::TRACE_ID)?, Vec::new()))
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<Vec<String>>) -> tantivy::Result<Vec<String>> {
        let mut all: Vec<String> = fruits.into_iter().flatten().collect();
        all.sort_unstable();
        all.dedup();
        Ok(all)
    }
}

impl SegmentCollector for TraceIdsSeg {
    type Fruit = Vec<String>;
    fn collect(&mut self, doc: DocId, _: tantivy::Score) {
        if let Some(col) = &self.0 {
            self.1.extend(col.term_ords(doc));
        }
    }
    fn harvest(self) -> Vec<String> {
        match &self.0 {
            Some(col) => Names::of(col, self.1).strings,
            None => Vec::new(),
        }
    }
}

/// The spans with a parent, of the traces of a query on the span index: (segment, [(trace number, span id, doc)]).
struct TreeRows;
struct TreeRowsSeg(SegmentOrdinal, Column<u64>, Column<bool>, Option<StrColumn>, Vec<(u64, u64, DocId)>);

impl Collector for TreeRows {
    type Fruit = Vec<(SegmentOrdinal, Vec<(u64, String, DocId)>)>;
    type Child = TreeRowsSeg;
    fn for_segment(&self, ord: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<TreeRowsSeg> {
        let ff = seg.fast_fields();
        Ok(TreeRowsSeg(ord, ff.u64(f::TRACE_NUM)?, ff.bool(f::IS_ROOT)?, ff.str(f::SPAN_ID)?, Vec::new()))
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<(SegmentOrdinal, Vec<(u64, String, DocId)>)>) -> tantivy::Result<Self::Fruit> {
        Ok(fruits.into_iter().filter(|f| !f.1.is_empty()).collect())
    }
}

impl SegmentCollector for TreeRowsSeg {
    type Fruit = (SegmentOrdinal, Vec<(u64, String, DocId)>);
    fn collect(&mut self, doc: DocId, _: tantivy::Score) {
        // A span with no parent has nothing to read (`is_root` is "no parent id").
        if self.2.first(doc).unwrap_or(false) {
            return;
        }
        let (Some(n), Some(id)) = (self.1.first(doc), self.3.as_ref().and_then(|c| c.term_ords(doc).next())) else { return };
        self.4.push((n, id, doc));
    }
    fn harvest(self) -> Self::Fruit {
        let Some(col) = &self.3 else { return (self.0, Vec::new()) };
        let names = Names::of(col, self.4.iter().map(|r| r.1).collect());
        (self.0, self.4.iter().map(|(n, id, doc)| (*n, names.get(*id).to_string(), *doc)).collect())
    }
}

/// The count of the spans with a parent that a query on the span index matches (`TreeRows` reads their parents).
pub(crate) struct WithParent;
pub(crate) struct WithParentSeg(Column<bool>, usize);

impl Collector for WithParent {
    type Fruit = usize;
    type Child = WithParentSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<WithParentSeg> {
        Ok(WithParentSeg(seg.fast_fields().bool(f::IS_ROOT)?, 0))
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<usize>) -> tantivy::Result<usize> {
        Ok(fruits.into_iter().sum())
    }
}

impl SegmentCollector for WithParentSeg {
    type Fruit = usize;
    fn collect(&mut self, doc: DocId, _: tantivy::Score) {
        if !self.0.first(doc).unwrap_or(false) {
            self.1 += 1;
        }
    }
    fn harvest(self) -> usize {
        self.1
    }
}

/// The parent id of a stored span, and nothing else of it: the read stops at the parent id, which comes before
/// the texts (`Fields::to_doc`; as `export::ParentOf`).
struct ParentId(Option<String>);

thread_local! {
    /// The field `ParentId` looks for, set from the store right before its reads (see `export.rs`, `PARENT`).
    static PARENT: std::cell::Cell<Option<Field>> = const { std::cell::Cell::new(None) };
    /// The field `AttributesOf` looks for, set from the store right before its reads.
    static ATTRIBUTES: std::cell::Cell<Option<Field>> = const { std::cell::Cell::new(None) };
}

impl DocumentDeserialize for ParentId {
    fn deserialize<'de, D: DocumentDeserializer<'de>>(mut d: D) -> std::result::Result<ParentId, DeserializeError> {
        let parent = PARENT.get();
        while let Some((field, value)) = d.next_field::<OwnedValue>()? {
            if Some(field) == parent {
                return Ok(ParentId(match value {
                    OwnedValue::Str(id) => Some(id),
                    _ => None,
                }));
            }
        }
        Ok(ParentId(None))
    }
}

/// The stored attributes of a span, and nothing after them.
struct AttributesOf(Option<OwnedValue>);

impl DocumentDeserialize for AttributesOf {
    fn deserialize<'de, D: DocumentDeserializer<'de>>(mut d: D) -> std::result::Result<AttributesOf, DeserializeError> {
        let want = ATTRIBUTES.get();
        while let Some((field, value)) = d.next_field::<OwnedValue>()? {
            if Some(field) == want {
                return Ok(AttributesOf(Some(value)));
            }
        }
        Ok(AttributesOf(None))
    }
}

/// No value of a field.
const NONE: u32 = u32::MAX;

/// The values of the rows of a check: one number per value (`Scalar`), and where a row's value of each field is.
pub(crate) struct Values<'a> {
    cols: &'a [&'static str],
    paths: &'a [String],
    attrs: &'a HashMap<DocAddress, Vec<Option<Scalar>>>,
    number: HashMap<Scalar, u32>,
    value_of: Vec<Scalar>,
}

impl<'a> Values<'a> {
    pub(crate) fn new(cols: &'a [&'static str], paths: &'a [String], attrs: &'a HashMap<DocAddress, Vec<Option<Scalar>>>) -> Values<'a> {
        Values { cols, paths, attrs, number: HashMap::new(), value_of: Vec::new() }
    }

    /// The value of a field of a row. None: no value (or not read).
    pub(crate) fn get(&self, r: &RawRow, x: &SameField) -> Option<Scalar> {
        match x.column() {
            Some(c) => self.cols.iter().position(|k| *k == c).and_then(|i| r.cols[i].clone()).map(Scalar::Str),
            None => {
                let SameField::Attribute(p) = x else { return None };
                self.attribute(r, p)
            }
        }
    }

    /// The value of an attribute path of a row (one of `paths`).
    pub(crate) fn attribute(&self, r: &RawRow, path: &str) -> Option<Scalar> {
        let i = self.paths.binary_search_by(|p| p.as_str().cmp(path)).ok()?;
        self.attrs.get(&r.addr).and_then(|v| v[i].clone())
    }

    fn number(&mut self, v: Option<Scalar>) -> u32 {
        let Some(v) = v else { return NONE };
        if let Some(n) = self.number.get(&v) {
            return *n;
        }
        self.value_of.push(v.clone());
        let n = (self.value_of.len() - 1) as u32;
        self.number.insert(v, n);
        n
    }

    fn cmp(&self, a: u32, b: u32) -> Ordering {
        match (a, b) {
            (NONE, NONE) => Ordering::Equal,
            (NONE, _) => Ordering::Less,
            (_, NONE) => Ordering::Greater,
            _ => self.value_of[a as usize].cmp(&self.value_of[b as usize]),
        }
    }
}

/// A row of one trace: a span by its number in the trace (span ids in their order), its start, its end, and where
/// its values of the fields of the pattern are (`TraceData::vals`).
#[derive(Clone, Copy)]
struct Row {
    span: u32,
    start: i64,
    end: Option<i64>,
    at: u32,
    /// Place of this row in the list given to `TraceData::new`, before the sort.
    src: u32,
}

/// One trace, ready for the check.
pub(crate) struct TraceData {
    /// For each step: its rows, by (start, span id, values of the compared fields, end).
    rows: Vec<Vec<Row>>,
    /// The value numbers of the rows: `fields.len()` for each row, from `Row::at`.
    vals: Vec<u32>,
    /// For each span number: the numbers of its parents (of all its copies). Empty without a tree relation.
    parents: Vec<Vec<u32>>,
    /// Span number -> span id.
    ids: Vec<String>,
}

impl TraceData {
    /// `raw`: the rows of each step of `p` in this trace. `edges`: (span id, parent id) of the spans of the trace.
    pub(crate) fn new(p: &Pattern, raw: &[Vec<&RawRow>], edges: &[(String, String)], values: &mut Values) -> TraceData {
        let mut ids: Vec<String> = raw.iter().flatten().map(|r| r.id.clone()).chain(edges.iter().flat_map(|(a, b)| [a.clone(), b.clone()])).collect();
        ids.sort_unstable();
        ids.dedup();
        let num = |id: &str| ids.binary_search_by(|x| x.as_str().cmp(id)).expect("every id is in the list") as u32;
        let width = p.fields.len();
        let mut vals: Vec<u32> = Vec::with_capacity(raw.iter().map(Vec::len).sum::<usize>() * width);
        let mut rows: Vec<Vec<Row>> = raw
            .iter()
            .map(|step| {
                step.iter()
                    .enumerate()
                    .map(|(src, r)| {
                        let at = vals.len() as u32;
                        for x in &p.fields {
                            let v = values.get(r, x);
                            vals.push(values.number(v));
                        }
                        Row { span: num(&r.id), start: r.start, end: r.end, at, src: src as u32 }
                    })
                    .collect()
            })
            .collect();
        for step in &mut rows {
            step.sort_by(|a, b| {
                a.start
                    .cmp(&b.start)
                    .then(a.span.cmp(&b.span))
                    .then_with(|| (0..width).map(|i| values.cmp(vals[a.at as usize + i], vals[b.at as usize + i])).find(|o| o.is_ne()).unwrap_or(Ordering::Equal))
                    .then(a.end.cmp(&b.end))
            });
        }
        let mut parents = vec![Vec::new(); if edges.is_empty() { 0 } else { ids.len() }];
        for (child, parent) in edges {
            parents[num(child) as usize].push(num(parent));
        }
        for ps in &mut parents {
            ps.sort_unstable();
            ps.dedup();
        }
        TraceData { rows, vals, parents, ids }
    }

    fn parents_of(&self, span: u32) -> &[u32] {
        self.parents.get(span as usize).map_or(&[], Vec::as_slice)
    }

    /// The sorted row of step `step` that was at `src` in the list given to `new`.
    pub(crate) fn place(&self, step: usize, src: usize) -> usize {
        self.rows[step].iter().position(|r| r.src as usize == src).expect("every source row is kept")
    }
}

/// The check of one trace: a walk over the steps in list order. A plain step tries its rows in order; a count
/// step counts. The first choice that holds is the least (rows are in order), so it is the answer. A failure from
/// position p depends only on the rows of the steps above p that the steps from p on name (the frontier), and on
/// the spans taken by the plain steps above (two plain steps never take one span): a failure is kept in the memo
/// only when no span of a step outside the frontier ruled out a row (`blocked`).
pub(crate) struct Walk<'a> {
    p: &'a Pattern<'a>,
    t: &'a TraceData,
    /// The row of each plain step (usize::MAX: none yet).
    bound: Vec<usize>,
    /// The spans each count step counted on the current path.
    counted: Vec<Vec<u32>>,
    dead: HashSet<Vec<u32>>,
    fuel: &'a mut u64,
    /// Keys the memo may still take.
    memo: &'a mut u64,
    /// The walk up the parents: a mark per span number, and the mark of this walk.
    seen: Vec<u32>,
    mark: u32,
}

impl<'a> Walk<'a> {
    pub(crate) fn new(p: &'a Pattern<'a>, t: &'a TraceData, fuel: &'a mut u64, memo: &'a mut u64) -> Walk<'a> {
        let n = p.steps.len();
        Walk { p, t, bound: vec![usize::MAX; n], counted: vec![Vec::new(); n], dead: HashSet::new(), fuel, memo, seen: vec![0; t.parents.len()], mark: 0 }
    }

    fn burn(&mut self, n: u64) -> std::result::Result<(), Cut> {
        if *self.fuel < n {
            return Err(Cut::Work);
        }
        *self.fuel -= n;
        Ok(())
    }

    /// A walk whose first step is already the row `ri` (a contract pins its `forEach` span).
    pub(crate) fn pinned(p: &'a Pattern<'a>, t: &'a TraceData, fuel: &'a mut u64, memo: &'a mut u64, ri: usize) -> Walk<'a> {
        let mut walk = Walk::new(p, t, fuel, memo);
        walk.bound[0] = ri;
        walk
    }

    /// The spans of each step, if the trace matches.
    pub(crate) fn run(&mut self) -> std::result::Result<Option<Vec<Vec<String>>>, Cut> {
        let from = usize::from(self.bound.first().is_some_and(|b| *b != usize::MAX));
        if !self.go(from)?.0 {
            return Ok(None);
        }
        let ids = &self.t.ids;
        Ok(Some(
            (0..self.p.steps.len())
                .map(|i| match self.p.range[i] {
                    None => vec![ids[self.t.rows[i][self.bound[i]].span as usize].clone()],
                    Some(_) => self.counted[i].iter().map(|s| ids[*s as usize].clone()).collect(),
                })
                .collect(),
        ))
    }

    /// The walk from step `i` on. Returns (found, the steps above `i` whose taken span ruled out a row).
    fn go(&mut self, i: usize) -> std::result::Result<(bool, u64), Cut> {
        if i == self.p.steps.len() {
            return Ok((true, 0));
        }
        self.burn(1)?;
        let key: Vec<u32> = std::iter::once(i as u32).chain(self.p.frontier[i].iter().map(|k| self.bound[*k] as u32)).collect();
        if self.dead.contains(&key) {
            return Ok((false, 0));
        }
        let mut blocked = 0u64;
        match self.p.range[i] {
            None => {
                let (lo, hi) = self.window(i);
                for ri in lo..hi {
                    self.burn(1)?;
                    let span = self.t.rows[i][ri].span;
                    if !self.holds(i, ri)? {
                        continue;
                    }
                    if let Some(k) = (0..i).find(|k| self.p.range[*k].is_none() && self.t.rows[*k][self.bound[*k]].span == span) {
                        blocked |= 1 << k;
                        continue;
                    }
                    self.bound[i] = ri;
                    let (ok, b) = self.go(i + 1)?;
                    if ok {
                        return Ok((true, 0));
                    }
                    blocked |= b;
                }
                self.bound[i] = usize::MAX;
            }
            Some(range) => {
                let mut spans: Vec<u32> = Vec::new();
                for ri in 0..self.t.rows[i].len() {
                    self.burn(1)?;
                    let span = self.t.rows[i][ri].span;
                    if !spans.contains(&span) && self.holds(i, ri)? {
                        spans.push(span);
                    }
                }
                let n = spans.len() as u64;
                if range.min.is_none_or(|m| n >= m) && range.max.is_none_or(|m| n <= m) {
                    self.counted[i] = spans;
                    let (ok, b) = self.go(i + 1)?;
                    if ok {
                        return Ok((true, 0));
                    }
                    blocked |= b;
                }
            }
        }
        let outer = blocked & ((1u64 << i) - 1);
        if outer & !self.p.frontier_mask[i] == 0 {
            if *self.memo == 0 {
                return Err(Cut::Memo);
            }
            *self.memo -= 1;
            self.dead.insert(key);
        }
        Ok((false, outer))
    }

    /// The rows of plain step `i` that its time relations leave: a range of its sorted rows (by start). The end of a
    /// row for `completedBefore` is checked in `holds`.
    fn window(&self, i: usize) -> (usize, usize) {
        let rows = &self.t.rows[i];
        let (mut lo, mut hi) = (0, rows.len());
        for (rel, k) in &self.p.links[i] {
            let a = &self.t.rows[*k][self.bound[*k]];
            match rel {
                Rel::After => lo = lo.max(rows.partition_point(|r| r.start < a.start)),
                Rel::Before | Rel::CompletedBefore => hi = hi.min(rows.partition_point(|r| r.start <= a.start)),
                Rel::CompletedAfter => match a.end {
                    Some(end) => lo = lo.max(rows.partition_point(|r| r.start < end)),
                    None => lo = rows.len(),
                },
                _ => {}
            }
        }
        (lo, hi.max(lo))
    }

    /// Do the relations and `same` of step `i` hold for its row `ri`, against the rows taken by the steps it names?
    fn holds(&mut self, i: usize, ri: usize) -> std::result::Result<bool, Cut> {
        let r = self.t.rows[i][ri];
        for li in 0..self.p.links[i].len() {
            let (rel, k) = self.p.links[i][li];
            let a = self.t.rows[k][self.bound[k]];
            if r.span == a.span {
                return Ok(false);
            }
            let ok = match rel {
                Rel::After => r.start >= a.start,
                Rel::Before => r.start <= a.start,
                Rel::CompletedBefore => r.end.is_some_and(|e| e <= a.start),
                Rel::CompletedAfter => a.end.is_some_and(|e| e <= r.start),
                Rel::ChildOf => self.t.parents_of(r.span).contains(&a.span),
                Rel::ParentOf => self.t.parents_of(a.span).contains(&r.span),
                Rel::DescendantOf => self.reaches(r.span, a.span)?,
                Rel::AncestorOf => self.reaches(a.span, r.span)?,
            };
            let vals = &self.t.vals;
            if !ok
                || !self.p.same[i].iter().all(|&x| {
                    let (v, w) = (vals[r.at as usize + x], vals[a.at as usize + x]);
                    v != NONE && v == w
                })
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Is `to` reached from `from` by parents (one step or more)? Each span is visited once (a cycle in the data
    /// ends), and each visit is a step of work.
    fn reaches(&mut self, from: u32, to: u32) -> std::result::Result<bool, Cut> {
        self.mark += 1;
        let mark = self.mark;
        let mut todo = vec![from];
        while let Some(x) = todo.pop() {
            for pi in 0..self.t.parents_of(x).len() {
                let parent = self.t.parents_of(x)[pi];
                self.burn(1)?;
                if parent == to {
                    return Ok(true);
                }
                if self.seen[parent as usize] != mark {
                    self.seen[parent as usize] = mark;
                    todo.push(parent);
                }
            }
        }
        Ok(false)
    }
}

/// The depth rule (`query::check_levels`): the span filter of each step is one level, as an entry of `anySpan`.
pub(crate) fn filters(steps: &[Step]) -> impl Iterator<Item = &Filter> {
    steps.iter().map(|s| &s.span)
}
