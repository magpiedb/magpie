//! Sums of scores (`Store::aggregate_scores`): of the scores with one name, the count, the average, percentiles
//! and the count per label, per time bucket of the score's own time and per value of a field of the score's trace.
//!
//! A score document has no field of its trace: a score is often written before its trace is complete, and the
//! fields of a trace can change later. So a group by a trace field, and a filter on the trace side, is a join at
//! query time, on the fields that the trace has at the commit the query reads:
//!
//! 1. One pass over the columns of the matching scores (time, value, label, type, and the trace id for a join).
//! 2. For a join: the summaries of those traces, found by trace id (one set of ids against the id dictionary of each
//!    segment of the traces index), with the trace filter. The key comes from the summary: a column (user, session,
//!    name) or the terms of its facts (model, tag, environment, service; for each value, a jump in its list to each
//!    of those summaries).
//! 3. For a key that is an attribute of the root span: the root spans of those traces in the span index (found by
//!    trace id and span id), and for each value of the attribute path a jump in its list to each of those spans.
//!
//! No document is read from the document store, and nothing is kept at write time.
// ponytail: every matching score is held in memory until the groups are made (about 32 bytes, and once the id of each
// trace for a join). Group inside each segment if a store gets hundreds of millions of scores.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tantivy::collector::{Collector, SegmentCollector};
use tantivy::columnar::{Column, StrColumn};
use tantivy::query::{BooleanQuery, Query};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::{DocId, DocSet, InvertedIndexReader, SegmentOrdinal, SegmentReader, Term, TERMINATED};

use crate::percentile::rank;
use crate::group::attr_key;
use crate::query::{ords_to_strings, Order, Percentile, Plan};
use crate::score::ScoreType;
use crate::span::f;
use crate::store::testing::{self, HELD};
use crate::termfile::After;
use crate::{Error, GroupKey, Result, ScoreFilter, Store, TraceFilter};

/// A field of the trace of a score. JSON: `"model"`, `"userId"`, `"sessionId"`, `"name"`, `"tag"`, `"environment"`,
/// `"service"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TraceField {
    /// Every model that a span of the trace has. A trace with two models is in both groups (as a span with two
    /// tags is, `StrField::Tag`), so the counts of the groups can add up to more than the scores.
    Model,
    /// The user of the trace (`TraceRef::user_id`).
    UserId,
    /// The session of the trace (`TraceRef::session_id`).
    SessionId,
    /// The name of the root span (`TraceRef::name`).
    Name,
    /// Every tag that a span of the trace has.
    Tag,
    /// Every environment that a span of the trace has.
    Environment,
    /// Every service that a span of the trace has.
    Service,
}

/// What makes a group of scores.
///
/// JSON: `"all"`, `{"time": {"bucketMs": 86400000}}`, `{"traceField": "model"}` or
/// `{"rootAttribute": "prompt.version"}`.
///
/// The two keys of the trace are read from the trace as it is when the query runs, not as it was when the score was
/// written.
///
/// A score with no such value is in the group with the key `null` (`GroupKey::Missing`): a score on a session, a score
/// that came before its trace, a score of a trace with no value for the field.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum ScoreGroupBy {
    /// One group for all matching scores.
    #[default]
    All,
    /// Buckets of the score's own time (`Score::at`), `bucket_ms` wide, aligned to the Unix epoch. Only buckets with
    /// a score are returned.
    Time { bucket_ms: i64 },
    /// One group per value of this field of the score's trace.
    TraceField(TraceField),
    /// One group per value at this attribute path of the root span of the score's trace (the root that the summary
    /// names, `TraceRef::root_span_id`). Values and paths as in `GroupBy::Attribute`: a string, a number or a
    /// boolean; a list gives one group per value.
    RootAttribute(String),
}

/// What rows of scores are sorted by. JSON: `"count"` or `"avg"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScoreSortBy {
    Count,
    Avg,
}

/// Rows by one value instead of by key.
///
/// Ties: key ascending. Rows with no average come last in both orders. JSON: `{"by": "avg", "order": "asc"}`; `order`
/// defaults to `"desc"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScoreSort {
    pub by: ScoreSortBy,
    #[serde(default, deserialize_with = "crate::null_default")]
    pub order: Order,
}

/// The arguments of `Store::aggregate_scores`: the JSON shape of the call.
///
/// The average of `quality` per day: `{"score": {"name": "quality"}, "groupBy": {"time": {"bucketMs": 86400000}}}`.
/// Per model, for the traces of one environment:
/// `{"score": {"name": "quality"}, "traces": {"environment": "prod"}, "groupBy": {"traceField": "model"}}`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct ScoreAggregateQuery {
    /// Which scores: the name (it must be given), and conditions on the score itself. `from` and `to` are the time
    /// range of a chart.
    #[serde(deserialize_with = "crate::null_default")]
    pub score: ScoreFilter,
    /// Only the scores of the traces that meet this filter (the filter of `Store::find_traces`): scores on such a
    /// trace and on its spans. A score with no trace in the store does not count then. To compare two groups of
    /// traces (two experiments, two environments), run the query once per group.
    pub traces: Option<TraceFilter>,
    #[serde(deserialize_with = "crate::null_default")]
    pub group_by: ScoreGroupBy,
    /// A second key, for a time series per value: a trace field or a root attribute.
    ///
    /// `group_by` must be a time bucket, else it is an error. One row per bucket and value: `key` is the bucket, `key2`
    /// the value.
    ///
    /// `sort` and `limit` are then about the series, as in `AggregateQuery::then_by`:
    ///
    /// - the series are put in order by their count or average over ALL matching scores
    /// - the first `limit` series are kept, and every bucket of a kept series is returned
    pub then_by: Option<ScoreGroupBy>,
    /// Percentiles of the value, each from 0 to 100 with at most 4 decimals. Exact, by the nearest-rank rule
    /// (`Percentile`): always a value that occurred. Memory: 8 bytes per score.
    #[serde(deserialize_with = "crate::null_default")]
    pub percentiles: Vec<f64>,
    /// None: rows by key.
    pub sort: Option<ScoreSort>,
    /// Keep the first `limit` rows (after `sort`). None: every row. With `then_by`: the first `limit` series.
    pub limit: Option<usize>,
}

/// One group of `Store::aggregate_scores`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ScoreRow {
    pub key: GroupKey,
    /// The value of `then_by`; `key` is then the time bucket. Left out of the JSON when the query has no `thenBy`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key2: Option<GroupKey>,
    /// Scores in the group, of every type.
    pub count: u64,
    /// The average value of the scores that are not a category: of numbers, and of booleans (the share of true).
    /// None when the group has only categories. It is the exact sum, rounded once, divided by the count of those
    /// scores: the same on every run, whatever the order of the scores.
    pub avg: Option<f64>,
    /// One value per requested percentile, of the same scores as `avg`. Left out of the JSON when the query asks
    /// for none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub percentiles: Vec<Option<f64>>,
    /// The scores of the group that have a label, counted per label (of every type).
    pub labels: BTreeMap<String, u64>,
}

/// "None" in a `Fact`.
const NONE: u32 = u32::MAX;

/// What a sum needs from one score.
#[derive(Clone, Copy)]
struct Fact {
    at: i64,
    value: f64,
    /// Not a category: the value counts in the average and the percentiles.
    counts: bool,
    /// Index of the label and of the trace id in the lists that come with the facts. `NONE`: the score has none.
    label: u32,
    trace: u32,
}

/// The facts of the matching scores, with their labels and (for a join) the ids of their traces.
#[derive(Default)]
struct Facts {
    rows: Vec<Fact>,
    labels: Vec<String>,
    traces: Vec<String>,
}

/// Collects `Facts`. `ids`: read the trace id of each score too.
struct ScoreFacts {
    ids: bool,
}

struct ScoreFactsSeg {
    at: Column<i64>,
    value: Column<f64>,
    label: Option<StrColumn>,
    /// The type column and the number that "category" has in it.
    category: Option<(StrColumn, u64)>,
    trace: Option<StrColumn>,
    /// (fact, label number, trace id number), numbers of this segment's columns.
    rows: Vec<(Fact, Option<u64>, Option<u64>)>,
}

impl Collector for ScoreFacts {
    type Fruit = Facts;
    type Child = ScoreFactsSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<ScoreFactsSeg> {
        let ff = seg.fast_fields();
        let category = match ff.str(f::SC_TYPE)? {
            Some(col) => col.dictionary().term_ord(ScoreType::CATEGORY.as_bytes())?.map(|ord| (col, ord)),
            None => None,
        };
        Ok(ScoreFactsSeg {
            at: ff.i64(f::SC_AT)?,
            value: ff.f64(f::SC_VALUE)?,
            label: ff.str(f::SC_LABEL)?,
            category,
            trace: if self.ids { ff.str(f::TRACE_ID)? } else { None },
            rows: Vec::new(),
        })
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<tantivy::Result<Facts>>) -> tantivy::Result<Facts> {
        // The label and trace lists of the segments become one list each.
        fn one_list(all: &mut Vec<String>, at: &mut HashMap<String, u32>, part: Vec<String>) -> Vec<u32> {
            part.into_iter()
                .map(|s| match at.get(&s) {
                    Some(i) => *i,
                    None => {
                        at.insert(s.clone(), all.len() as u32);
                        all.push(s);
                        all.len() as u32 - 1
                    }
                })
                .collect()
        }
        let mut out = Facts::default();
        let (mut label_at, mut trace_at) = (HashMap::new(), HashMap::new());
        for part in fruits {
            let part = part?;
            let labels = one_list(&mut out.labels, &mut label_at, part.labels);
            let traces = one_list(&mut out.traces, &mut trace_at, part.traces);
            let place = |i: u32, list: &[u32]| if i == NONE { NONE } else { list[i as usize] };
            out.rows.extend(part.rows.into_iter().map(|r| Fact { label: place(r.label, &labels), trace: place(r.trace, &traces), ..r }));
        }
        Ok(out)
    }
}

impl SegmentCollector for ScoreFactsSeg {
    type Fruit = tantivy::Result<Facts>;
    fn collect(&mut self, doc: DocId, _: tantivy::Score) {
        let first = |col: &Option<StrColumn>| col.as_ref().and_then(|c| c.term_ords(doc).next());
        let fact = Fact {
            at: self.at.first(doc).unwrap_or(0),
            value: self.value.first(doc).unwrap_or(0.0),
            counts: !self.category.as_ref().is_some_and(|(col, ord)| col.term_ords(doc).next() == Some(*ord)),
            label: NONE,
            trace: NONE,
        };
        self.rows.push((fact, first(&self.label), first(&self.trace)));
    }
    fn harvest(self) -> tantivy::Result<Facts> {
        // Numbers of a column are per segment: turn them into strings here, each string once.
        fn strings(col: Option<&StrColumn>, ords: impl Iterator<Item = Option<u64>>) -> (Vec<String>, HashMap<u64, u32>) {
            let mut ords: Vec<u64> = ords.flatten().collect();
            ords.sort_unstable();
            ords.dedup();
            let at = ords.iter().enumerate().map(|(i, ord)| (*ord, i as u32)).collect();
            (col.map_or_else(Vec::new, |c| ords_to_strings(c, &ords)), at)
        }
        let (labels, label_at) = strings(self.label.as_ref(), self.rows.iter().map(|r| r.1));
        let (traces, trace_at) = strings(self.trace.as_ref(), self.rows.iter().map(|r| r.2));
        let place = |ord: Option<u64>, at: &HashMap<u64, u32>| ord.map_or(NONE, |o| at[&o]);
        let rows = self.rows.into_iter().map(|(r, label, trace)| Fact { label: place(label, &label_at), trace: place(trace, &trace_at), ..r }).collect();
        Ok(Facts { rows, labels, traces })
    }
}

/// How the summary of a trace gives the key of `TraceField`: a column, or the facts that start with a prefix
/// (trace.rs `fact`).
enum SummaryKey {
    Column(&'static str),
    Facts(&'static str),
}

impl TraceField {
    fn key(self) -> SummaryKey {
        match self {
            TraceField::UserId => SummaryKey::Column(f::TR_USER),
            TraceField::SessionId => SummaryKey::Column(f::TR_SESSION),
            TraceField::Name => SummaryKey::Column(f::TR_NAME),
            TraceField::Model => SummaryKey::Facts("m="),
            TraceField::Tag => SummaryKey::Facts("tag="),
            TraceField::Environment => SummaryKey::Facts("env="),
            TraceField::Service => SummaryKey::Facts("svc="),
        }
    }
}

/// What the join found for one trace.
struct TraceKeys {
    id: String,
    /// The values of the trace field. Empty: the trace has none.
    keys: Vec<GroupKey>,
    /// The trace's number and its root span, when the key is an attribute of the root.
    num: u64,
    root: String,
}

/// Over summaries: the id of each trace, and its key (`field`) or its number and root span (`root`).
struct SummaryKeys {
    field: Option<TraceField>,
    root: bool,
    tr_facts: Field,
}

struct SummaryKeysSeg {
    field: Option<TraceField>,
    root: bool,
    seg: SegmentReader,
    facts: Arc<InvertedIndexReader>,
    /// In rising order: a segment gives its documents in that order.
    docs: Vec<DocId>,
}

impl Collector for SummaryKeys {
    type Fruit = Vec<TraceKeys>;
    type Child = SummaryKeysSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<SummaryKeysSeg> {
        Ok(SummaryKeysSeg { field: self.field, root: self.root, seg: seg.clone(), facts: seg.inverted_index(self.tr_facts)?, docs: Vec::new() })
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<tantivy::Result<Vec<TraceKeys>>>) -> tantivy::Result<Vec<TraceKeys>> {
        let mut out = Vec::new();
        for part in fruits {
            out.extend(part?);
        }
        Ok(out)
    }
}

/// The text of each document in a column (None: it has none): each distinct string is read once.
fn column_texts(col: Option<StrColumn>, docs: &[DocId]) -> Vec<Option<String>> {
    let Some(col) = col else { return vec![None; docs.len()] };
    let ords: Vec<Option<u64>> = docs.iter().map(|d| col.term_ords(*d).next()).collect();
    let mut distinct: Vec<u64> = ords.iter().flatten().copied().collect();
    distinct.sort_unstable();
    distinct.dedup();
    let texts = ords_to_strings(&col, &distinct);
    ords.into_iter().map(|o| o.map(|o| texts[distinct.binary_search(&o).expect("the ordinal is in the list")].clone())).collect()
}

impl SegmentCollector for SummaryKeysSeg {
    type Fruit = tantivy::Result<Vec<TraceKeys>>;
    fn collect(&mut self, doc: DocId, _: tantivy::Score) {
        self.docs.push(doc);
    }
    fn harvest(self) -> tantivy::Result<Vec<TraceKeys>> {
        let ff = self.seg.fast_fields();
        let docs = &self.docs;
        let ids = column_texts(ff.str(f::TRACE_ID)?, docs);
        let mut out: Vec<TraceKeys> = ids.into_iter().map(|id| TraceKeys { id: id.unwrap_or_default(), keys: vec![], num: 0, root: String::new() }).collect();
        match self.field.map(TraceField::key) {
            None => {}
            Some(SummaryKey::Column(name)) => {
                for (t, key) in out.iter_mut().zip(column_texts(ff.str(name)?, docs)) {
                    t.keys.extend(key.map(GroupKey::Str));
                }
            }
            // The facts of the field are terms: `m=gpt-4o`. For each one, the list of the summaries that have it.
            Some(SummaryKey::Facts(prefix)) if !docs.is_empty() => {
                let mut end = prefix.as_bytes().to_vec();
                *end.last_mut().expect("a prefix is not empty") += 1;
                let mut terms = self.facts.terms().range().ge(prefix.as_bytes()).lt(&end).into_stream()?;
                while terms.advance() {
                    let value = String::from_utf8_lossy(&terms.key()[prefix.len()..]).into_owned();
                    let mut with = self.facts.read_postings_from_terminfo(terms.value(), IndexRecordOption::Basic)?;
                    // Jump to each wanted summary: the cost follows the scored traces, not every trace with the value.
                    for (t, doc) in out.iter_mut().zip(docs) {
                        if with.doc() < *doc && with.seek(*doc) == TERMINATED {
                            break;
                        }
                        if with.doc() == *doc {
                            t.keys.push(GroupKey::Str(value.clone()));
                        }
                    }
                }
            }
            Some(SummaryKey::Facts(_)) => {}
        }
        if self.root {
            let num = ff.u64(f::TRACE_NUM)?;
            for ((t, doc), root) in out.iter_mut().zip(docs).zip(column_texts(ff.str(f::TR_ROOT_SPAN_ID)?, docs)) {
                (t.num, t.root) = (num.first(*doc).unwrap_or(0), root.unwrap_or_default());
            }
        }
        Ok(out)
    }
}

/// Over spans that have the trace id and the span id of a wanted root: for each one that is the root of its trace
/// (`roots`: trace number -> root span id, place of the trace), the values at an attribute path.
struct RootValues {
    roots: Arc<HashMap<u64, (String, u32)>>,
    attributes: Field,
    /// What the terms of the path start with (`SegKey::Attr`).
    path: Vec<u8>,
}

struct RootValuesSeg {
    roots: Arc<HashMap<u64, (String, u32)>>,
    seg: SegmentReader,
    inv: Arc<InvertedIndexReader>,
    path: Vec<u8>,
    num: Column<u64>,
    docs: Vec<DocId>,
}

impl Collector for RootValues {
    /// (place of the trace, a value of its root span).
    type Fruit = Vec<(u32, GroupKey)>;
    type Child = RootValuesSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<RootValuesSeg> {
        Ok(RootValuesSeg {
            roots: self.roots.clone(),
            seg: seg.clone(),
            inv: seg.inverted_index(self.attributes)?,
            path: self.path.clone(),
            num: seg.fast_fields().u64(f::TRACE_NUM)?,
            docs: Vec::new(),
        })
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<tantivy::Result<Vec<(u32, GroupKey)>>>) -> tantivy::Result<Vec<(u32, GroupKey)>> {
        let mut out = Vec::new();
        for part in fruits {
            out.extend(part?);
        }
        Ok(out)
    }
}

impl SegmentCollector for RootValuesSeg {
    type Fruit = tantivy::Result<Vec<(u32, GroupKey)>>;
    fn collect(&mut self, doc: DocId, _: tantivy::Score) {
        if self.num.first(doc).is_some_and(|n| self.roots.contains_key(&n)) {
            self.docs.push(doc);
        }
    }
    fn harvest(self) -> tantivy::Result<Vec<(u32, GroupKey)>> {
        // The spans that are the root of their trace: the span id is the one that the summary names.
        let span_ids = column_texts(self.seg.fast_fields().str(f::SPAN_ID)?, &self.docs);
        let mut root_docs: Vec<(DocId, u32)> = Vec::new();
        for (doc, span_id) in self.docs.iter().zip(span_ids) {
            let (root, place) = &self.roots[&self.num.first(*doc).expect("checked in collect")];
            if span_id.as_ref() == Some(root) {
                root_docs.push((*doc, *place));
            }
        }
        let mut out = Vec::new();
        if root_docs.is_empty() {
            return Ok(out);
        }
        // The terms of the path, `[path]\0[type][value]`, as in a group by attribute (`GroupSumSeg::by_attribute`).
        let mut end = self.path.clone();
        *end.last_mut().expect("a path ends with a 0 byte") = 1;
        let mut terms = self.inv.terms().range().ge(&self.path).lt(&end).into_stream()?;
        while terms.advance() {
            let Some(key) = attr_key(&terms.key()[self.path.len()..]) else { continue };
            let mut spans = self.inv.read_postings_from_terminfo(terms.value(), IndexRecordOption::Basic)?;
            // root_docs is in rising order: jump to each root
            for (doc, place) in &root_docs {
                if spans.doc() < *doc && spans.seek(*doc) == TERMINATED {
                    break;
                }
                if spans.doc() == *doc {
                    out.push((*place, key.clone()));
                }
            }
        }
        Ok(out)
    }
}

/// The exact sum of numbers (Shewchuk's partials, as Python's `math.fsum`): the real sum, rounded once. So the
/// answer does not depend on the order of the numbers, or on how the segments split them.
#[derive(Clone, Default)]
struct ExactSum {
    /// Parts that do not overlap, smallest first: their real sum is the sum.
    parts: Vec<f64>,
    /// A part went past the largest number.
    overflow: bool,
}

impl ExactSum {
    fn add(&mut self, mut x: f64) {
        let mut kept = 0;
        for j in 0..self.parts.len() {
            let mut y = self.parts[j];
            if x.abs() < y.abs() {
                std::mem::swap(&mut x, &mut y);
            }
            let hi = x + y;
            let lo = y - (hi - x);
            if lo != 0.0 {
                self.parts[kept] = lo;
                kept += 1;
            }
            x = hi;
        }
        self.overflow |= !x.is_finite();
        self.parts.truncate(kept);
        self.parts.push(x);
    }

    fn merge(&mut self, o: &ExactSum) {
        self.overflow |= o.overflow;
        o.parts.iter().for_each(|x| self.add(*x));
    }

    /// None: the sum does not fit a number.
    fn value(&self) -> Option<f64> {
        if self.overflow {
            return None;
        }
        let mut n = self.parts.len();
        if n == 0 {
            return Some(0.0);
        }
        n -= 1;
        let (mut hi, mut lo) = (self.parts[n], 0.0);
        while n > 0 {
            let x = hi;
            n -= 1;
            let y = self.parts[n];
            hi = x + y;
            lo = y - (hi - x);
            if lo != 0.0 {
                break;
            }
        }
        // Half-way cases: the parts below say which way to round.
        if n > 0 && ((lo < 0.0 && self.parts[n - 1] < 0.0) || (lo > 0.0 && self.parts[n - 1] > 0.0)) {
            let y = lo * 2.0;
            let x = hi + y;
            if y == x - hi {
                hi = x;
            }
        }
        Some(hi)
    }
}

/// What a group collects.
#[derive(Default)]
struct Acc {
    count: u64,
    /// The scores that are not a category: how many, their sum, and their values when percentiles are asked for.
    valued: u64,
    sum: ExactSum,
    values: Vec<f64>,
    /// Label (its place in `Facts::labels`) -> scores.
    labels: HashMap<u32, u64>,
}

impl Acc {
    fn avg(&self) -> Option<Option<f64>> {
        if self.valued == 0 {
            return Some(None);
        }
        Some(Some(self.sum.value()? / self.valued as f64))
    }
}

/// A finished group.
struct Done {
    count: u64,
    avg: Option<f64>,
    percentiles: Vec<Option<f64>>,
    labels: BTreeMap<String, u64>,
}

/// Rows by key, then by `sort` (ties stay in key order; rows with no average last in both orders), cut to `limit`.
fn top<T>(mut rows: Vec<(GroupKey, T)>, value: impl Fn(&T) -> (u64, Option<f64>), sort: Option<ScoreSort>, limit: Option<usize>) -> Vec<(GroupKey, T)> {
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    if let Some(ScoreSort { by, order }) = sort {
        let way = |o: std::cmp::Ordering| if order == Order::Desc { o.reverse() } else { o };
        // stable: ties stay in key order
        rows.sort_by(|a, b| {
            let ((count_a, avg_a), (count_b, avg_b)) = (value(&a.1), value(&b.1));
            match by {
                ScoreSortBy::Count => way(count_a.cmp(&count_b)),
                ScoreSortBy::Avg => match (avg_a, avg_b) {
                    (Some(x), Some(y)) => way(x.total_cmp(&y)),
                    (x, y) => y.is_some().cmp(&x.is_some()), // no average last
                },
            }
        });
    }
    if let Some(n) = limit {
        rows.truncate(n);
    }
    rows
}

impl Store {
    /// Sums of the scores with one name: per group the count, the average, percentiles and the count per label.
    ///
    /// The groups: all, time buckets of the score's own time, the values of a field of the score's trace, or time
    /// buckets and such a field (`ScoreAggregateQuery::then_by`). Rows are sorted by key, or by `q.sort`, then cut to
    /// `q.limit`.
    ///
    /// It reads the columns of the matching scores. With `q.traces`, a trace field or a root attribute it is a join:
    /// also one summary per distinct trace of those scores, and for a root attribute one span per such trace.
    ///
    /// The trace is read as it is now. A score that came before its trace, or before a change of the trace, is in the
    /// group that the trace has at the commit the query reads.
    pub fn aggregate_scores(&self, q: &ScoreAggregateQuery) -> Result<Vec<ScoreRow>> {
        self.still_live()?;
        if let Some(tf) = &q.traces {
            tf.check_depth("")?;
        }
        let bad = |m: String| Err(Error::InvalidQuery(m));
        if q.score.name.is_empty() {
            return bad("aggregate_scores: score.name must be given".into());
        }
        if [Some(&q.group_by), q.then_by.as_ref()].into_iter().flatten().any(|g| matches!(g, ScoreGroupBy::Time { bucket_ms } if *bucket_ms <= 0)) {
            return bad("bucket_ms must be > 0".into());
        }
        // The time buckets, and the key that comes from the trace.
        let (time, by) = match (&q.group_by, &q.then_by) {
            (ScoreGroupBy::All, None) => (None, None),
            (ScoreGroupBy::Time { bucket_ms }, None) => (Some(*bucket_ms), None),
            (g, None) => (None, Some(g)),
            (ScoreGroupBy::Time { bucket_ms }, Some(t @ (ScoreGroupBy::TraceField(_) | ScoreGroupBy::RootAttribute(_)))) => (Some(*bucket_ms), Some(t)),
            (ScoreGroupBy::Time { .. }, Some(t)) => {
                return bad(format!("thenBy must be a trace field or a root attribute, got {}", serde_json::to_string(t).unwrap_or_default()))
            }
            (g, Some(_)) => {
                let g = serde_json::to_string(g).unwrap_or_default();
                return bad(format!("thenBy needs a time bucket in groupBy ({{\"time\": {{\"bucketMs\": ..}}}}), got groupBy {g}"));
            }
        };
        let ps = q.percentiles.iter().map(|p| Percentile { p: *p, ..Default::default() }.p_e4()).collect::<Result<Vec<u32>>>()?;
        let (spans, ts, packs) = self.all(); // scores, summaries, spans and packs of one commit
        let at = crate::packs::At::new(&spans, &packs);
        // Build every query before running any: an invalid trace filter is an error also when no score matches.
        let trace_plan = match &q.traces {
            None => None,
            Some(tf) => {
                let mut all = Vec::new();
                self.plan_filter(&at, tf, &mut all)?;
                Some(Plan::All(all))
            }
        };
        let join = by.is_some() || trace_plan.is_some();
        let facts_of = |scores: &dyn Query| -> Result<Facts> {
            let facts = self.run(&ts, scores, &ScoreFacts { ids: join }, true)?;
            testing::id_work(HELD, facts.rows.len());
            Ok(facts)
        };
        // With a filter that few traces meet: only the scores of those (`Store::few_traces`).
        let _after = After(self.terms());
        let few = match &trace_plan {
            Some(Plan::All(all)) => {
                let must = all.iter().filter_map(|p| if let Plan::Q(q) = p { Some(&**q) } else { None });
                self.few_traces(&ts, must, std::slice::from_ref(&q.score))?
            }
            _ => None,
        };
        let facts = match few {
            Some(ids) => {
                let facts = facts_of(&self.few_scores(ids, &q.score))?;
                // With no matching score of any trace in the store the joins of the filter do not run, and else they do,
                // and can be refused: then all scores say which it is.
                match facts.traces.is_empty() && trace_plan.as_ref().is_some_and(Plan::can_refuse) {
                    true => None,
                    false => Some(facts),
                }
            }
            None => None,
        };
        let facts = match facts {
            Some(facts) => facts,
            None => facts_of(&*self.score_query(&q.score))?,
        };
        // The traces of the scores: place in `facts.traces` -> the keys of the trace. A trace that is not in the
        // map has no summary, or does not meet the trace filter.
        let mut keys: HashMap<u32, Vec<GroupKey>> = HashMap::new();
        if join && !facts.traces.is_empty() {
            let (field, path) = match by {
                Some(ScoreGroupBy::TraceField(field)) => (Some(*field), None),
                Some(ScoreGroupBy::RootAttribute(path)) => (None, Some(path)),
                _ => (None, None),
            };
            let fs = &self.fields;
            let mut must: Vec<Box<dyn Query>> = vec![self.of_ids(fs.tr_id, facts.traces.iter().cloned())];
            let matches = match trace_plan {
                None => true,
                Some(plan) => match self.resolve(&spans, &ts, plan)? {
                    Some(filter) => {
                        must.push(filter);
                        true
                    }
                    None => false, // no trace meets the filter
                },
            };
            let found = match matches {
                true => self.run(&ts, &BooleanQuery::intersection(must), &SummaryKeys { field, root: path.is_some(), tr_facts: fs.tr_facts }, true)?,
                false => vec![],
            };
            let place: HashMap<&str, u32> = facts.traces.iter().enumerate().map(|(i, t)| (t.as_str(), i as u32)).collect();
            let mut roots: HashMap<u64, (String, u32)> = HashMap::new();
            for t in found {
                let i = place[t.id.as_str()];
                if path.is_some() {
                    roots.insert(t.num, (t.root, i));
                }
                keys.insert(i, t.keys);
            }
            if let (Some(path), false) = (path, roots.is_empty()) {
                let ids = self.of_ids(fs.trace_id, roots.values().map(|(_, i)| facts.traces[*i as usize].clone()));
                let span_ids = self.of_ids(fs.span_id, roots.values().map(|(root, _)| root.clone()));
                let path = Term::from_field_json_path(fs.attributes, path, true).serialized_value_bytes().to_vec();
                let root_spans = BooleanQuery::intersection(vec![ids, span_ids]);
                for (i, key) in self.run(&spans, &root_spans, &RootValues { roots: Arc::new(roots), attributes: fs.attributes, path }, true)? {
                    keys.get_mut(&i).expect("a root is of a found trace").push(key);
                }
            }
            for k in keys.values_mut() {
                // a value that a trace has twice (two tags that are equal, a root span stored twice) counts once
                k.sort_unstable();
                k.dedup();
            }
        }
        // The groups.
        let missing = [GroupKey::Missing];
        let filtered = q.traces.is_some();
        let mut groups: HashMap<(GroupKey, Option<GroupKey>), Acc> = HashMap::new();
        for r in &facts.rows {
            let of_trace: &[GroupKey] = match keys.get(&r.trace) {
                Some(k) if k.is_empty() => &missing,
                Some(k) => k,
                None if filtered => continue, // no trace, or a trace that the filter leaves out
                None => &missing,
            };
            // bucket start = index * width; in i128 because it can be below i64::MIN. Clamp: the first bucket.
            let bucket = time.map(|b| GroupKey::Time((r.at.div_euclid(b) as i128 * b as i128).max(i64::MIN as i128) as i64));
            let n = if by.is_some() { of_trace.len() } else { 1 };
            for k in &of_trace[..n] {
                let key = match (&bucket, by) {
                    (None, None) => (GroupKey::All, None),
                    (Some(b), None) => (b.clone(), None),
                    (None, Some(_)) => (k.clone(), None),
                    (Some(b), Some(_)) => (b.clone(), Some(k.clone())),
                };
                let acc = groups.entry(key).or_default();
                acc.count += 1;
                if r.counts {
                    acc.valued += 1;
                    acc.sum.add(r.value);
                    if !ps.is_empty() {
                        acc.values.push(r.value);
                    }
                }
                if r.label != NONE {
                    *acc.labels.entry(r.label).or_default() += 1;
                }
            }
        }
        let too_big = |key: &GroupKey, key2: &Option<GroupKey>| {
            let key2 = key2.as_ref().map_or(String::new(), |k| format!(", {k:?}"));
            Error::InvalidQuery(format!("the sum of the values in group {key:?}{key2} does not fit a number"))
        };
        let done = |key: &GroupKey, key2: &Option<GroupKey>, mut acc: Acc| -> Result<Done> {
            let avg = acc.avg().ok_or_else(|| too_big(key, key2))?;
            acc.values.sort_unstable_by(f64::total_cmp);
            let n = acc.values.len() as u64;
            let percentiles = ps.iter().map(|p| (n > 0).then(|| acc.values[rank(*p, n) as usize - 1])).collect();
            let labels = acc.labels.into_iter().map(|(i, n)| (facts.labels[i as usize].clone(), n)).collect();
            Ok(Done { count: acc.count, avg, percentiles, labels })
        };
        let row = |key: GroupKey, key2: Option<GroupKey>, d: Done| ScoreRow { key, key2, count: d.count, avg: d.avg, percentiles: d.percentiles, labels: d.labels };
        if q.then_by.is_none() {
            let rows = groups.into_iter().map(|((key, key2), acc)| Ok((key.clone(), done(&key, &key2, acc)?))).collect::<Result<Vec<_>>>()?;
            return Ok(top(rows, |d| (d.count, d.avg), q.sort, q.limit).into_iter().map(|(key, d)| row(key, None, d)).collect());
        }
        // Two keys. A series is one `then_by` value over all buckets: `sort` and `limit` are about the series.
        let mut series: HashMap<&GroupKey, (u64, u64, ExactSum)> = HashMap::new();
        for ((_, key2), acc) in &groups {
            let s = series.entry(key2.as_ref().unwrap_or(&GroupKey::All)).or_default();
            (s.0, s.1) = (s.0 + acc.count, s.1 + acc.valued);
            s.2.merge(&acc.sum);
        }
        let mut ranked = Vec::with_capacity(series.len());
        for (k, (count, valued, sum)) in series {
            let avg = match valued {
                0 => None,
                n => Some(sum.value().ok_or_else(|| too_big(k, &None))? / n as f64),
            };
            ranked.push((k.clone(), (count, avg)));
        }
        let place: HashMap<GroupKey, usize> = top(ranked, |v| *v, q.sort, q.limit).into_iter().enumerate().map(|(i, (k, _))| (k, i)).collect();
        let mut rows: Vec<(usize, ScoreRow)> = Vec::new();
        for ((key, key2), acc) in groups {
            let d = done(&key, &key2, acc)?; // a sum that does not fit is an error also in a row that `limit` cuts
            if let Some(&i) = key2.as_ref().and_then(|k| place.get(k)) {
                rows.push((i, row(key, key2, d)));
            }
        }
        rows.sort_by(|a, b| a.1.key.cmp(&b.1.key).then(a.0.cmp(&b.0)));
        Ok(rows.into_iter().map(|(_, r)| r).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sum(values: &[f64]) -> Option<f64> {
        let mut s = ExactSum::default();
        values.iter().for_each(|x| s.add(*x));
        s.value()
    }

    /// The sum is the real sum, rounded once: the same in every order, and with parts put together.
    #[test]
    fn exact_sum() {
        assert_eq!(sum(&[]), Some(0.0));
        assert_eq!(sum(&[0.1; 10]), Some(1.0)); // a plain sum gives 0.9999999999999999
        assert_eq!(sum(&[1e300, 0.5, -1e300]), Some(0.5)); // a plain sum gives 0
        assert_eq!(sum(&[1e-16, 1.0, 1e16]), Some(1.0000000000000002e16)); // the half-way case of `math.fsum`
        assert_eq!(sum(&[1e308, 1e308]), None);
        assert_eq!(sum(&[1e308, 1e308, -1e308]), None); // on the way: also refused
        let values = [1e300, -1e-300, 0.25, 3.0, -2.5, 0.1, 0.7, 1e-9, -1e300, 123456.789, 5e-324, -0.3];
        let want = sum(&values).unwrap();
        // every rotation, and every split in two parts that are merged
        for i in 0..values.len() {
            let mut v = values.to_vec();
            v.rotate_left(i);
            assert_eq!(sum(&v), Some(want), "rotation {i}");
            let (mut a, mut b) = (ExactSum::default(), ExactSum::default());
            v[..i].iter().for_each(|x| a.add(*x));
            v[i..].iter().for_each(|x| b.add(*x));
            a.merge(&b);
            assert_eq!(a.value(), Some(want), "split {i}");
        }
        // 2^53 + 1 is not a number: a plain sum loses both ones
        assert_eq!(sum(&[9007199254740992.0, 1.0, 1.0, -9007199254740992.0]), Some(2.0));
    }
}
