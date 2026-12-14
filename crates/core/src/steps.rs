//! Step search (ANU-109, D377 to D384): `TraceQuery::steps`, the traces whose spans meet a list of
//! steps, with order (`after`, `before`), structure (`childOf`, `parentOf`, `descendantOf`, `ancestorOf`), counts
//! (`count`) and steps that must not happen (`none`). The answer names the span of each step
//! (`TraceRef::step_spans`).
//!
//! The rules (the docs page `docs-site/queries/steps.mdx` and the reference of `tests/steps.rs` say the same):
//! - A plain step (no `count`, no `none`) takes one span. Two plain steps never take the same span (span id).
//! - A step with no relation comes after the last plain step above it in the list (if there is one). A step that
//!   names a relation has only the relations it names. A relation names a plain step ABOVE it, by its `as`.
//! - A relation joins two different spans. `after`: this span starts at or after the start of the named span;
//!   `before`: at or before. So two spans with one start (ms) are each after the other. `childOf`: the named span
//!   is a parent of this one; `parentOf`: the other way; `descendantOf`: the named span is reached from this one
//!   by parents (one or more); `ancestorOf`: the other way. The tree uses no clock.
//! - `same`: each field has a value, and the same value as in the span of every step that the step names.
//! - A count step (`count`, or `none`: `count` `{"max": 0}`) counts the different spans (span ids) that meet it
//!   and its relations; the count must be in the range. It takes no span, and no step may name it.
//! - Copies (a span id written twice, D140): each copy is a row with its own start and values; a span counts once
//!   in a count; its parents are the parents of all its copies.
//! - The answer: of all choices that hold, the least by the rows of the plain steps in list order, each by
//!   (start, span id, the values of the `same` fields). A count step gives the spans it counted, by their first row.
//!
//! The work (D380): the index first. Every plain step, and every count step with a `min` of 1 or more, is an
//! `anySpan` condition of the query: the trace has a span that meets it. A `none` step with no relation is "no span
//! meets it" (`not anySpan`). Those narrow the traces with every other condition of the query. Then, only for the
//! traces that are left: one search per step on the span index, keeping only the spans of those traces (their
//! trace number, start and span id from columns); with a tree relation, the parent of every span of those traces
//! (stored only: one read per span); and the check, a walk in list order with a memo of the choices that failed.
//! Each part has a bound (`StepLimits`): past it, the query is an error that says how to narrow it, never a short
//! or a wrong answer.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tantivy::collector::{Collector, Count, SegmentCollector};
use tantivy::columnar::{Column, StrColumn};
use tantivy::query::{Query, TermSetQuery};
use tantivy::schema::document::{DeserializeError, DocumentDeserialize, DocumentDeserializer};
use tantivy::schema::{Field, OwnedValue};
use tantivy::{DocAddress, DocId, Searcher, SegmentOrdinal, SegmentReader, Term};

use crate::query::{DistinctNum, InNumSet, NumRange, NumSet, Plan};
use crate::span::f;
use crate::{Error, Filter, Result, Store, TraceRef};

/// One step of a step search (`TraceQuery::steps`).
///
/// JSON: `{"as": "plan", "span": {"name": "plan"}}`,
/// `{"span": {"kind": "tool_call", "hasError": true}, "childOf": "plan"}`,
/// `{"span": {"name": "search"}, "count": {"min": 3}}`,
/// `{"span": {"kind": "tool_call"}, "same": ["name"], "none": true}`.
///
/// A step with none of `after`, `before`, `childOf`, `parentOf`, `descendantOf`, `ancestorOf` comes after the last step
/// above it that has no `count` and no `none` (if there is one).
// The rules are at the top of this file.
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
}

/// A field of `Step::same`.
///
/// JSON: `"name"`, `"kind"`, `"model"`, `"userId"`, `"sessionId"`, `"service"`, `"environment"`. A span with no value
/// (an empty name, no model) is not the same as any span.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SameField {
    Name,
    Kind,
    Model,
    UserId,
    SessionId,
    Service,
    Environment,
}

/// The fields of `SameField`, in its order: the columns that a row keeps a value of.
const SAME: [(SameField, &str); 7] = [
    (SameField::Name, f::NAME),
    (SameField::Kind, f::KIND),
    (SameField::Model, f::MODEL),
    (SameField::UserId, f::USER_ID),
    (SameField::SessionId, f::SESSION_ID),
    (SameField::Service, f::SERVICE),
    (SameField::Environment, f::ENVIRONMENT),
];

/// At most this many steps in one query (D381).
pub const MAX_STEPS: usize = 16;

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
enum Rel {
    After,
    Before,
    ChildOf,
    ParentOf,
    DescendantOf,
    AncestorOf,
}

/// The steps of a query, checked: relations by index.
pub(crate) struct Pattern<'a> {
    steps: &'a [Step],
    /// For each step: (relation, index of the step it names). The default relation is here too.
    links: Vec<Vec<(Rel, usize)>>,
    /// For each step: the range of its count. None: a plain step.
    range: Vec<Option<NumRange>>,
    /// For each step: its `same` fields (indexes in `SAME`).
    same: Vec<Vec<usize>>,
    /// The `same` fields of any step: a row keeps a value of each.
    fields: Vec<usize>,
    /// A step has a tree relation: the parents of the spans are read.
    tree: bool,
    /// For each position p: the plain steps above p that a step at p or below names (the memo key), and as a mask.
    frontier: Vec<Vec<usize>>,
    frontier_mask: Vec<u64>,
}

impl<'a> Pattern<'a> {
    /// Checks the steps of a query: every error that does not need the store.
    pub(crate) fn new(steps: &'a [Step]) -> Result<Pattern<'a>> {
        if steps.len() > MAX_STEPS {
            return Err(bad(format!("steps: at most {MAX_STEPS} steps (this query has {})", steps.len())));
        }
        let mut names: HashMap<&str, usize> = HashMap::new();
        let (mut links, mut range, mut same, mut fields, mut tree) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), false);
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
                tree |= !matches!(rel, Rel::After | Rel::Before);
                mine.push((rel, k));
            }
            let explicit = !mine.is_empty();
            if !explicit {
                // The default: after the last plain step above.
                if let Some(k) = (0..i).rev().find(|k| range[*k].is_none()) {
                    mine.push((Rel::After, k));
                }
            }
            let mut fs: Vec<usize> = st.same.iter().map(|s| SAME.iter().position(|(x, _)| x == s).expect("every field is in SAME")).collect();
            fs.sort_unstable();
            fs.dedup();
            if !fs.is_empty() && mine.is_empty() {
                return Err(bad(format!(
                    "steps: `same` needs a step to compare with: give the step a relation (after, childOf, ...) or put it below a step without `count` or `none` (step {n})"
                )));
            }
            fields.extend(fs.iter().copied());
            same.push(fs);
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
        fields.sort_unstable();
        fields.dedup();
        let n = steps.len();
        let mut frontier = vec![Vec::new(); n + 1];
        let mut frontier_mask = vec![0u64; n + 1];
        for p in 0..=n {
            let mut ks: Vec<usize> = links[p..].iter().flatten().map(|(_, k)| *k).filter(|k| *k < p).collect();
            ks.sort_unstable();
            ks.dedup();
            frontier_mask[p] = ks.iter().fold(0, |m, k| m | 1 << k);
            frontier[p] = ks;
        }
        Ok(Pattern { steps, links, range, same, fields, tree, frontier, frontier_mask })
    }
}

/// What the check found: the trace numbers that match and the spans of each step of each.
pub(crate) struct Found {
    nums: NumSet,
    spans: HashMap<u64, Vec<Vec<String>>>,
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
            let num = col.first(a.doc_id);
            t.step_spans = Some(num.and_then(|n| self.spans.get(&n)).cloned().unwrap_or_default());
        }
        Ok(())
    }
}

impl Store {
    /// The index part of the steps (see the top of steps.rs): conditions that every matching trace meets. Builds
    /// the query of every step, so a wrong span filter is an error before anything runs.
    pub(crate) fn plan_steps(&self, p: &Pattern, out: &mut Vec<Plan>) -> Result<()> {
        for (i, st) in p.steps.iter().enumerate() {
            match p.range[i] {
                None => self.plan_spans(std::slice::from_ref(&st.span), out)?,
                Some(r) if r.min.unwrap_or(0) >= 1 => self.plan_spans(std::slice::from_ref(&st.span), out)?,
                Some(r) if r.max == Some(0) && p.links[i].is_empty() => {
                    let mut some = Vec::new();
                    self.plan_spans(std::slice::from_ref(&st.span), &mut some)?;
                    out.push(Plan::Not(Box::new(Plan::All(some))));
                }
                Some(_) => {
                    self.build(&st.span)?;
                }
            }
        }
        Ok(())
    }

    /// The check of the steps on the traces whose summaries `q` (on `s`) matches. `spans` is the span searcher of
    /// the same commit.
    pub(crate) fn check_steps(&self, spans: &Searcher, s: &Searcher, q: &dyn Query, p: &Pattern) -> Result<Found> {
        let lim = LIMITS.with(Cell::get);
        let n = s.search(q, &Count)?;
        if n > lim.traces {
            return Err(bad(format!(
                "steps: more than {} traces meet the other conditions and the span conditions of the steps ({n}), and each must be checked. {NARROW}",
                lim.traces
            )));
        }
        let cands = Arc::new(self.run(s, q, &DistinctNum, true)?);
        // The rows of each step: its spans in those traces.
        let used = Arc::new(AtomicUsize::new(0));
        let cols: Vec<&'static str> = p.fields.iter().map(|i| SAME[*i].1).collect();
        let mut rows: Vec<Vec<RawRow>> = Vec::with_capacity(p.steps.len());
        for st in p.steps {
            let c = StepRows { cands: cands.clone(), cols: cols.clone(), used: used.clone(), cap: lim.rows };
            rows.push(self.run(spans, &*self.build(&st.span)?, &c, true)?);
            if used.load(Ordering::Relaxed) > lim.rows {
                return Err(bad(format!("steps: the steps meet more than {} spans in the traces to check. {NARROW}", lim.rows)));
            }
        }
        // The parents of every span of those traces.
        let parents = if p.tree { self.parents(spans, s, q, lim.tree_spans)? } else { HashMap::new() };
        // Values of `same` fields: one number per string.
        let mut values: HashMap<String, u32> = HashMap::new();
        let mut text_of: Vec<String> = Vec::new();
        let mut by_trace: HashMap<u64, Vec<Vec<RawRow>>> = HashMap::new();
        for (i, step_rows) in rows.into_iter().enumerate() {
            for r in step_rows {
                by_trace.entry(r.num).or_insert_with(|| (0..p.steps.len()).map(|_| Vec::new()).collect())[i].push(r);
            }
        }
        let mut fuel = lim.work;
        let mut found = Found { nums: NumSet::default(), spans: HashMap::new() };
        let empty = Vec::new();
        for num in iter_nums(&cands) {
            let raw = by_trace.remove(&num);
            let data = TraceData::new(p, raw.unwrap_or_else(|| (0..p.steps.len()).map(|_| Vec::new()).collect()), parents.get(&num).unwrap_or(&empty), &mut values, &mut text_of);
            let mut walk = Walk::new(p, &data, &mut fuel, lim.work);
            if let Some(out) = walk.run()? {
                found.nums.insert(num);
                found.spans.insert(num, out);
            }
        }
        Ok(found)
    }

    /// For each trace number of the summaries `q` matches: (span id, parent id) of each span with a parent.
    fn parents(&self, spans: &Searcher, s: &Searcher, q: &dyn Query, cap: usize) -> Result<HashMap<u64, Vec<(String, String)>>> {
        let ids = self.run(s, q, &TraceIds, true)?;
        let in_traces = TermSetQuery::new(ids.iter().map(|t| Term::from_field_text(self.fields.trace_id, t)));
        let n = spans.search(&in_traces, &Count)?;
        if n > cap {
            return Err(bad(format!(
                "steps: a tree relation (childOf, parentOf, descendantOf, ancestorOf) reads the parent of every span of the traces to check, and they have more than {cap} spans ({n}). {NARROW}"
            )));
        }
        let mut out: HashMap<u64, Vec<(String, String)>> = HashMap::new();
        for (ord, mut docs) in self.run(spans, &in_traces, &TreeRows, true)? {
            docs.sort_unstable_by_key(|d| d.2);
            // One block: the spans of a trace are mostly next to each other (as `Store::trace_spans`).
            let store = spans.segment_reader(ord).get_store_reader(1)?;
            PARENT.set(Some(self.fields.parent_span_id));
            for (num, id, doc) in docs {
                if let Some(parent) = store.get::<ParentId>(doc)?.0 {
                    out.entry(num).or_default().push((id, parent));
                }
            }
        }
        Ok(out)
    }
}

/// The set bits of a `NumSet`, ascending.
fn iter_nums(set: &NumSet) -> impl Iterator<Item = u64> + '_ {
    set.words.iter().enumerate().flat_map(|(w, bits)| (0..64).filter(move |b| bits >> b & 1 == 1).map(move |b| (w as u64) << 6 | b))
}

/// A span (one copy) that meets a step: trace number, start, span id, and the values of the `same` fields of the
/// pattern (in `Pattern::fields` order).
struct RawRow {
    num: u64,
    start: i64,
    id: String,
    vals: Vec<Option<String>>,
}

/// The rows of one step in the candidate traces. `used` counts the rows of every step; past `cap` none is kept.
struct StepRows {
    cands: Arc<NumSet>,
    cols: Vec<&'static str>,
    used: Arc<AtomicUsize>,
    cap: usize,
}

struct StepRowsSeg {
    cands: Arc<NumSet>,
    num: Column<u64>,
    start: Column<i64>,
    id: Option<StrColumn>,
    cols: Vec<Option<StrColumn>>,
    used: Arc<AtomicUsize>,
    cap: usize,
    /// (trace number, start, span id ordinal, value ordinals: u64::MAX for none)
    rows: Vec<(u64, i64, u64, Vec<u64>)>,
}

impl Collector for StepRows {
    type Fruit = Vec<RawRow>;
    type Child = StepRowsSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<StepRowsSeg> {
        let ff = seg.fast_fields();
        Ok(StepRowsSeg {
            cands: self.cands.clone(),
            num: ff.u64(f::TRACE_NUM)?,
            start: ff.i64(f::STARTED_AT)?,
            id: ff.str(f::SPAN_ID)?,
            cols: self.cols.iter().map(|c| ff.str(c)).collect::<tantivy::Result<_>>()?,
            used: self.used.clone(),
            cap: self.cap,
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
        if self.used.fetch_add(1, Ordering::Relaxed) >= self.cap {
            return;
        }
        let (Some(start), Some(id)) = (self.start.first(doc), self.id.as_ref().and_then(|c| c.term_ords(doc).next())) else { return };
        let vals = self.cols.iter().map(|c| c.as_ref().and_then(|c| c.term_ords(doc).next()).unwrap_or(u64::MAX)).collect();
        self.rows.push((n, start, id, vals));
    }
    fn harvest(self) -> Vec<RawRow> {
        // Ordinals are per segment: strings before the segments are merged.
        let Some(id_col) = &self.id else { return Vec::new() };
        let ids = Names::of(id_col, self.rows.iter().map(|r| r.2).collect());
        let names: Vec<Option<Names>> =
            self.cols.iter().enumerate().map(|(i, c)| c.as_ref().map(|c| Names::of(c, self.rows.iter().map(|r| r.3[i]).filter(|o| *o != u64::MAX).collect()))).collect();
        self.rows
            .into_iter()
            .map(|(num, start, id, vals)| RawRow {
                num,
                start,
                id: ids.get(id).to_string(),
                vals: vals.iter().enumerate().map(|(i, o)| (*o != u64::MAX).then(|| names[i].as_ref().map(|n| n.get(*o).to_string())).flatten()).collect(),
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

    fn get(&self, ord: u64) -> &str {
        &self.strings[self.ords.binary_search(&ord).expect("collected above")]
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

/// The parent id of a stored span, and nothing else of it: the read stops at the parent id, which comes before
/// the texts (`Fields::to_doc`; as `export::ParentOf`).
struct ParentId(Option<String>);

thread_local! {
    /// The field `ParentId` looks for, set from the store right before its reads (see `export.rs`, `PARENT`).
    static PARENT: std::cell::Cell<Option<Field>> = const { std::cell::Cell::new(None) };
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

/// No value of a field.
const NONE: u32 = u32::MAX;

/// A row of one trace: a span by its number in the trace (span ids in their order), its start, and a value number
/// for each field of `SAME` (`NONE`: no value, or a field that no step compares).
#[derive(Clone)]
struct Row {
    span: u32,
    start: i64,
    vals: [u32; SAME.len()],
}

/// One trace, ready for the check.
struct TraceData {
    /// For each step: its rows, by (start, span id, values of the compared fields).
    rows: Vec<Vec<Row>>,
    /// For each span number: the numbers of its parents (of all its copies). Empty without a tree relation.
    parents: Vec<Vec<u32>>,
    /// Span number -> span id.
    ids: Vec<String>,
}

impl TraceData {
    fn new(p: &Pattern, raw: Vec<Vec<RawRow>>, edges: &[(String, String)], values: &mut HashMap<String, u32>, text_of: &mut Vec<String>) -> TraceData {
        let mut ids: Vec<String> = raw.iter().flatten().map(|r| r.id.clone()).chain(edges.iter().flat_map(|(a, b)| [a.clone(), b.clone()])).collect();
        ids.sort_unstable();
        ids.dedup();
        let num = |id: &str| ids.binary_search_by(|x| x.as_str().cmp(id)).expect("every id is in the list") as u32;
        let mut value = |v: &Option<String>| -> u32 {
            let Some(v) = v else { return NONE };
            *values.entry(v.clone()).or_insert_with(|| {
                text_of.push(v.clone());
                (text_of.len() - 1) as u32
            })
        };
        let mut rows: Vec<Vec<Row>> = raw
            .iter()
            .map(|step| {
                step.iter()
                    .map(|r| {
                        let mut vals = [NONE; SAME.len()];
                        for (i, v) in p.fields.iter().zip(&r.vals) {
                            vals[*i] = value(v);
                        }
                        Row { span: num(&r.id), start: r.start, vals }
                    })
                    .collect()
            })
            .collect();
        let text = |v: u32| (v != NONE).then(|| text_of[v as usize].as_str());
        for step in &mut rows {
            step.sort_by(|a, b| {
                a.start.cmp(&b.start).then(a.span.cmp(&b.span)).then_with(|| p.fields.iter().map(|i| text(a.vals[*i]).cmp(&text(b.vals[*i]))).find(|o| o.is_ne()).unwrap_or(std::cmp::Ordering::Equal))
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
        TraceData { rows, parents, ids }
    }

    fn parents_of(&self, span: u32) -> &[u32] {
        self.parents.get(span as usize).map_or(&[], Vec::as_slice)
    }
}

/// The check of one trace: a walk over the steps in list order. A plain step tries its rows in order; a count
/// step counts. The first choice that holds is the least (rows are in order), so it is the answer. A failure from
/// position p depends only on the rows of the steps above p that the steps from p on name (the frontier), and on
/// the spans taken by the plain steps above (two plain steps never take one span): a failure is kept in the memo
/// only when no span of a step outside the frontier ruled out a row (`blocked`).
struct Walk<'a> {
    p: &'a Pattern<'a>,
    t: &'a TraceData,
    /// The row of each plain step (usize::MAX: none yet).
    bound: Vec<usize>,
    /// The spans each count step counted on the current path.
    counted: Vec<Vec<u32>>,
    dead: HashSet<Vec<u32>>,
    fuel: &'a mut u64,
    limit: u64,
    /// The walk up the parents: a mark per span number, and the mark of this walk.
    seen: Vec<u32>,
    mark: u32,
}

impl<'a> Walk<'a> {
    fn new(p: &'a Pattern<'a>, t: &'a TraceData, fuel: &'a mut u64, limit: u64) -> Walk<'a> {
        let n = p.steps.len();
        Walk { p, t, bound: vec![usize::MAX; n], counted: vec![Vec::new(); n], dead: HashSet::new(), fuel, limit, seen: vec![0; t.parents.len()], mark: 0 }
    }

    fn burn(&mut self, n: u64) -> Result<()> {
        if *self.fuel < n {
            return Err(bad(format!(
                "steps: the check of the steps needs more than {} steps of work in the traces to check. {NARROW}, or name fewer steps that each meet many spans of one trace",
                self.limit
            )));
        }
        *self.fuel -= n;
        Ok(())
    }

    /// The spans of each step, if the trace matches.
    fn run(&mut self) -> Result<Option<Vec<Vec<String>>>> {
        if !self.go(0)?.0 {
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
    fn go(&mut self, i: usize) -> Result<(bool, u64)> {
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
            self.dead.insert(key);
        }
        Ok((false, outer))
    }

    /// The rows of plain step `i` that its `after` and `before` relations leave: a range of its sorted rows.
    fn window(&self, i: usize) -> (usize, usize) {
        let rows = &self.t.rows[i];
        let (mut lo, mut hi) = (0, rows.len());
        for (rel, k) in &self.p.links[i] {
            let at = self.t.rows[*k][self.bound[*k]].start;
            match rel {
                Rel::After => lo = lo.max(rows.partition_point(|r| r.start < at)),
                Rel::Before => hi = hi.min(rows.partition_point(|r| r.start <= at)),
                _ => {}
            }
        }
        (lo, hi.max(lo))
    }

    /// Do the relations and `same` of step `i` hold for its row `ri`, against the rows taken by the steps it names?
    fn holds(&mut self, i: usize, ri: usize) -> Result<bool> {
        let r = &self.t.rows[i][ri];
        let (span, start, vals) = (r.span, r.start, r.vals);
        for li in 0..self.p.links[i].len() {
            let (rel, k) = self.p.links[i][li];
            let a = &self.t.rows[k][self.bound[k]];
            let (aspan, astart, avals) = (a.span, a.start, a.vals);
            if span == aspan {
                return Ok(false);
            }
            let ok = match rel {
                Rel::After => start >= astart,
                Rel::Before => start <= astart,
                Rel::ChildOf => self.t.parents_of(span).contains(&aspan),
                Rel::ParentOf => self.t.parents_of(aspan).contains(&span),
                Rel::DescendantOf => self.reaches(span, aspan)?,
                Rel::AncestorOf => self.reaches(aspan, span)?,
            };
            if !ok || !self.p.same[i].iter().all(|f| vals[*f] != NONE && vals[*f] == avals[*f]) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Is `to` reached from `from` by parents (one step or more)? Each span is visited once (a cycle in the data
    /// ends), and each visit is a step of work.
    fn reaches(&mut self, from: u32, to: u32) -> Result<bool> {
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
