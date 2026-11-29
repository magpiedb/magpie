//! Queries: search, count, get_trace, find_traces, aggregate. Each maps to benchmark queries (PRODUCT.md section 8).

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::ops::Bound;
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize};
use tantivy::collector::{Collector, Count, DocSetCollector, SegmentCollector};
use tantivy::columnar::{Column, NumericalValue, StrColumn};
use tantivy::query::{
    AllQuery, BitSetDocSet, BooleanQuery, ConstScorer, EnableScoring, Explanation, PhraseQuery, Query, RangeQuery, Scorer, TermQuery, TermSetQuery,
    Weight,
};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::{BitSet, DocAddress, DocId, Searcher, SegmentOrdinal, SegmentReader, TantivyDocument, Term};

use crate::percentile::{nearest_rank, Sketch};
use crate::rollup::HOUR_MS;
use crate::span::{f, DOC_ROLLUP, DOC_SCORE, DOC_TRACE};
use crate::trace::fact;
use crate::{Error, Result, Score, Span, Store};

/// Relevance score of a hit. Never used: results are sorted by time.
type Relevance = tantivy::Score;

// JSON: every query type and result below has one JSON shape, used by the Node package, the server and every later
// binding: camelCase field names, unknown fields refused, `null` the same as a missing field. Shared examples with
// their answers: testdata/query-examples.json.

/// `limit` of a search or trace query when the JSON leaves it out or sends `null`. (The Rust `Default` is 0.)
pub const DEFAULT_LIMIT: usize = 50;

fn default_limit() -> usize {
    DEFAULT_LIMIT
}

fn limit_or_default<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<usize, D::Error> {
    Ok(Option::<usize>::deserialize(d)?.unwrap_or(DEFAULT_LIMIT))
}

/// `[["path", value], ...]` or `{"path": value, ...}`.
fn attributes<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Vec<(String, serde_json::Value)>, D::Error> {
    match Option::<serde_json::Value>::deserialize(d)? {
        None => Ok(vec![]),
        Some(serde_json::Value::Object(m)) => Ok(m.into_iter().collect()),
        Some(v) => serde_json::from_value(v)
            .map_err(|e| serde::de::Error::custom(format!("attributes must be an object or an array of [path, value] pairs: {e}"))),
    }
}

/// Text to find in span `input` or `output`. Text is split into words the same way it was indexed (lowercase).
/// JSON: `{"words": "refund policy"}` or `{"phrase": "refund policy"}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Text {
    /// Every word must occur in the span (each in input or in output).
    Words(String),
    /// The words must occur next to each other, in this order, in input or in output.
    Phrase(String),
}

impl Text {
    pub fn words(s: impl Into<String>) -> Text {
        Text::Words(s.into())
    }
    pub fn phrase(s: impl Into<String>) -> Text {
        Text::Phrase(s.into())
    }
}

/// Conditions on one span. All set conditions must hold. The default matches every span.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Filter {
    pub text: Option<Text>,
    pub trace_id: Option<String>,
    pub kind: Option<String>,
    pub model: Option<String>,
    pub user_id: Option<String>,
    pub session_id: Option<String>,
    pub name: Option<String>,
    pub service: Option<String>,
    pub environment: Option<String>,
    /// The span has this tag.
    pub tag: Option<String>,
    /// Failed spans (`status` is `Error` or `error` is set), or spans that did not fail.
    pub has_error: Option<bool>,
    /// started_at >= from (ms).
    pub from: Option<i64>,
    /// started_at < to (ms).
    pub to: Option<i64>,
    /// Only spans with no parent.
    #[serde(deserialize_with = "crate::null_default")]
    pub root_only: bool,
    /// Exact match on attribute values: (path, value). `("user.plan", "pro")` matches `{"user": {"plan": "pro"}}`.
    /// The value must be a string, a number or a boolean. JSON: `[["user.plan", "pro"]]` or `{"user.plan": "pro"}`.
    #[serde(deserialize_with = "attributes")]
    pub attributes: Vec<(String, serde_json::Value)>,
}

/// JSON: `"newest"` or `"oldest"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Sort {
    /// started_at descending. Ties: span id ascending (spans), trace id ascending (traces).
    #[default]
    Newest,
    /// started_at ascending, same ties.
    Oldest,
}

/// The arguments of `Store::search` in one value: the JSON shape of a search call.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct SearchQuery {
    #[serde(deserialize_with = "crate::null_default")]
    pub filter: Filter,
    #[serde(deserialize_with = "crate::null_default")]
    pub sort: Sort,
    /// JSON: `DEFAULT_LIMIT` when left out or `null`.
    #[serde(default = "default_limit", deserialize_with = "limit_or_default")]
    pub limit: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpanRef {
    pub trace_id: String,
    pub span_id: String,
    pub started_at: i64,
}

/// Conditions on a whole trace. All set conditions must hold. The default matches every trace.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct TraceFilter {
    pub trace_id: Option<String>,
    /// The user of the trace: the root span's user, or else the user of its earliest span that has one.
    pub user_id: Option<String>,
    pub session_id: Option<String>,
    /// The name of the root span.
    pub name: Option<String>,
    /// Traces with a failed span, or traces with none.
    pub has_error: Option<bool>,
    /// The trace started at or after this time (ms). A trace starts when its earliest span starts.
    pub from: Option<i64>,
    /// The trace started before this time (ms).
    pub to: Option<i64>,
    /// A span of the trace has this tag / service / environment.
    pub tag: Option<String>,
    pub service: Option<String>,
    pub environment: Option<String>,
}

/// A condition on the scores of a trace (on the trace itself or on one of its spans).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScoreFilter {
    pub name: String,
    /// value >= min
    pub min: Option<f64>,
    /// value <= max
    pub max: Option<f64>,
    pub label: Option<String>,
    pub source: Option<String>,
}

/// Traces that match `filter` and that have, for each entry of `any_span`, at least one matching span, and for
/// each entry of `any_score`, at least one matching score. Different entries may match different spans: that is
/// the cross-span query (Q7).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct TraceQuery {
    #[serde(deserialize_with = "crate::null_default")]
    pub filter: TraceFilter,
    #[serde(deserialize_with = "crate::null_default")]
    pub any_span: Vec<Filter>,
    #[serde(deserialize_with = "crate::null_default")]
    pub any_score: Vec<ScoreFilter>,
    /// By trace start; ties by trace id ascending.
    #[serde(deserialize_with = "crate::null_default")]
    pub sort: Sort,
    /// 0 = only the count. JSON: `DEFAULT_LIMIT` when left out or `null`.
    #[serde(default = "default_limit", deserialize_with = "limit_or_default")]
    pub limit: usize,
}

/// A trace and its summary.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceRef {
    pub trace_id: String,
    /// The span with no parent. If the trace has none, its earliest span.
    pub root_span_id: String,
    /// Start of the earliest span.
    pub started_at: i64,
    /// End of the latest span. None while no span has ended.
    pub ended_at: Option<i64>,
    pub name: Option<String>,
    pub user_id: Option<String>,
    pub session_id: Option<String>,
    pub span_count: u64,
    pub error_count: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_nanos: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TraceList {
    /// All matching traces, not only the returned ones.
    pub count: u64,
    pub traces: Vec<TraceRef>,
}

/// JSON: `"traceId"`, `"kind"`, `"model"`, `"userId"`, `"sessionId"`, `"name"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StrField {
    TraceId,
    Kind,
    Model,
    UserId,
    SessionId,
    Name,
}

impl StrField {
    fn name(self) -> &'static str {
        match self {
            StrField::TraceId => f::TRACE_ID,
            StrField::Kind => f::KIND,
            StrField::Model => f::MODEL,
            StrField::UserId => f::USER_ID,
            StrField::SessionId => f::SESSION_ID,
            StrField::Name => f::NAME,
        }
    }
}

/// JSON: `"all"`, `{"field": "model"}` or `{"time": {"bucketMs": 3600000}}`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum GroupBy {
    /// One group for all matching spans.
    #[default]
    All,
    Field(StrField),
    /// Buckets of started_at, `bucket_ms` wide, aligned to the Unix epoch.
    Time { bucket_ms: i64 },
}

/// A sum per group. JSON: `"inputTokens"`, `"outputTokens"`, `"totalTokens"`, `"costNanos"`, `"durationMs"`,
/// `"errorCount"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Metric {
    InputTokens,
    OutputTokens,
    TotalTokens,
    /// Sum of cost in nano-dollars (exact integer sum).
    CostNanos,
    /// Sum of durations; spans that have not ended count 0.
    DurationMs,
    /// Failed spans: `status` is `Error` or `error` is set (`Span::has_error`).
    ErrorCount,
}

impl Metric {
    /// The span column.
    fn name(self) -> &'static str {
        match self {
            Metric::InputTokens => f::INPUT_TOKENS,
            Metric::OutputTokens => f::OUTPUT_TOKENS,
            Metric::TotalTokens => f::TOTAL_TOKENS,
            Metric::CostNanos => f::COST_NANOS,
            Metric::DurationMs => f::DURATION_MS,
            Metric::ErrorCount => f::HAS_ERROR,
        }
    }
}

/// A percentile of span duration (ms) per group. Spans that have not ended do not count.
///
/// Exact: the nearest-rank rule over every duration of the group: the value at rank `ceil(p / 100 * n)` (at least 1)
/// of the `n` durations in ascending order. So p 0 is the shortest, p 100 the longest, and the answer is always a
/// duration that occurred. Memory: 8 bytes per matching span that has ended, more at the peak while the parts of the
/// segments are put together.
///
/// `approx`: from a sketch (percentile.rs): at most 1% off the exact answer (`|answer - exact| <= exact / 100`), and
/// at most about 4,500 buckets per group whatever the span count. p 0 and p 100 are exact.
///
/// JSON: `{"p": 95}`, `{"p": 99.9, "approx": true}`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Percentile {
    /// 0 to 100, at most 4 decimals.
    pub p: f64,
    #[serde(default, deserialize_with = "crate::null_default")]
    pub approx: bool,
}

impl Percentile {
    /// p in ten-thousandths of a percent, so that ranks are exact integers (in floats, 99.9 * 1000 / 100 > 999).
    fn p_e4(&self) -> Result<u32> {
        let x = self.p * 10_000.0;
        let r = x.round();
        if !(0.0..=1_000_000.0).contains(&r) || (x - r).abs() > 1e-6 {
            return Err(Error::InvalidQuery(format!("percentile p must be from 0 to 100 with at most 4 decimals, got {}", self.p)));
        }
        Ok(r as u32)
    }
}

/// What rows are sorted by. JSON: `"count"`, `{"sum": i}` (the row's `sums[i]`), `{"percentile": i}` (its
/// `percentiles[i]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GroupSortBy {
    Count,
    Sum(usize),
    Percentile(usize),
}

/// JSON: `"desc"` or `"asc"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Order {
    #[default]
    Desc,
    Asc,
}

/// Rows by one value instead of by key. Ties: key ascending. Rows with no value (a percentile of a group where no
/// span has ended) come last in both orders. JSON: `{"by": {"sum": 0}, "order": "desc"}`; `order` defaults to `"desc"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GroupSort {
    pub by: GroupSortBy,
    #[serde(default, deserialize_with = "crate::null_default")]
    pub order: Order,
}

/// The arguments of `Store::aggregate_query`: the JSON shape of an aggregate call.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct AggregateQuery {
    #[serde(deserialize_with = "crate::null_default")]
    pub filter: Filter,
    #[serde(deserialize_with = "crate::null_default")]
    pub group_by: GroupBy,
    #[serde(deserialize_with = "crate::null_default")]
    pub metrics: Vec<Metric>,
    #[serde(deserialize_with = "crate::null_default")]
    pub percentiles: Vec<Percentile>,
    /// None: rows by key.
    pub sort: Option<GroupSort>,
    /// Keep the first `limit` rows (after `sort`): top-N. None: every row.
    pub limit: Option<usize>,
}

/// JSON: the value (`"gpt-4o"`), the bucket start (`1764000000000`), or `null` for `All` and `Missing`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(untagged)]
pub enum GroupKey {
    All,
    /// The span has no value for the grouped field.
    Missing,
    Str(String),
    /// Bucket start, ms.
    Time(i64),
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GroupRow {
    pub key: GroupKey,
    /// Number of spans in the group.
    pub count: u64,
    /// One sum per requested metric, in the requested order.
    pub sums: Vec<u64>,
    /// One duration (ms) per requested percentile, in the requested order. None when no span of the group has
    /// ended. Left out of the JSON when the query asks for none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub percentiles: Vec<Option<u64>>,
}

impl Store {
    /// Matching spans, sorted. Ids come from columns; no stored text is read.
    pub fn search(&self, filter: &Filter, sort: Sort, limit: usize) -> Result<Vec<SpanRef>> {
        let s = self.searcher();
        let q = self.build(filter)?;
        let hits = self.top_by_time(&s, &*q, f::STARTED_AT, f::SPAN_ID, sort, limit)?;
        hits.into_iter()
            .map(|(started_at, span_id, addr)| {
                Ok(SpanRef { trace_id: str_at(&s, addr, f::TRACE_ID)?.unwrap_or_default(), span_id, started_at })
            })
            .collect()
    }

    pub fn count(&self, filter: &Filter) -> Result<u64> {
        let s = self.searcher();
        Ok(s.search(&*self.build(filter)?, &Count)? as u64)
    }

    /// Every span of one trace with all fields, ordered by started_at, then span_id.
    pub fn get_trace(&self, trace_id: &str) -> Result<Vec<Span>> {
        let s = self.searcher();
        let q = term(self.fields.trace_id, trace_id);
        let mut addrs: Vec<DocAddress> = s.search(&*q, &DocSetCollector)?.into_iter().collect();
        addrs.sort(); // doc store order: neighbours share a compressed block
        let mut spans = addrs
            .into_iter()
            .map(|a| Ok(self.fields.from_doc(&s.doc::<TantivyDocument>(a)?)))
            .collect::<Result<Vec<_>>>()?;
        spans.sort_by(|a, b| (a.started_at, &a.span_id).cmp(&(b.started_at, &b.span_id)));
        Ok(spans)
    }

    /// Every score of one trace (on the trace and on its spans), ordered by time, then name.
    pub fn get_scores(&self, trace_id: &str) -> Result<Vec<Score>> {
        let s = self.tsearcher();
        let q = BooleanQuery::intersection(vec![term(self.fields.trace_id, trace_id), self.of_type(DOC_SCORE)]);
        let mut scores = s
            .search(&q, &DocSetCollector)?
            .into_iter()
            .map(|a| Ok(self.fields.score_from_doc(&s.doc::<TantivyDocument>(a)?)))
            .collect::<Result<Vec<_>>>()?;
        scores.sort_by(|a, b| (a.at, &a.name, &a.span_id, &a.source).cmp(&(b.at, &b.name, &b.span_id, &b.source)));
        Ok(scores)
    }

    /// Traces, with their summaries. Reads one summary document per trace.
    ///
    /// A span condition that the summary can answer costs one term lookup: a condition on `kind`, `model`, `name`,
    /// `tag`, `service` or `environment` alone, `has_error: Some(true)` alone, or `kind` with one of `model`,
    /// `name`, `has_error: Some(true)`. Any other span condition (text, time, attributes, ...) and every score
    /// condition is a join: the matching spans or scores are found first, then their traces. A span join reads the
    /// trace number of each matching span from a column and keeps a bit per trace; no id string is read.
    pub fn find_traces(&self, tq: &TraceQuery) -> Result<TraceList> {
        let fs = &self.fields;
        // Summaries and scores are in the traces index, spans in the span index; both at one commit.
        let (spans, s) = self.both();
        let tf = &tq.filter;
        let mut must: Vec<Box<dyn Query>> = Vec::new();
        let fact_term = |v: String| term(fs.tr_facts, &v);
        for (field, v) in [(fs.tr_id, &tf.trace_id), (fs.tr_user, &tf.user_id), (fs.tr_session, &tf.session_id), (fs.tr_name, &tf.name)] {
            if let Some(v) = v {
                must.push(term(field, v));
            }
        }
        must.extend(tf.tag.as_deref().map(|t| fact_term(fact::tag(t))));
        must.extend(tf.service.as_deref().map(|t| fact_term(fact::service(t))));
        must.extend(tf.environment.as_deref().map(|t| fact_term(fact::environment(t))));
        let has_error = |e: bool| -> Box<dyn Query> {
            Box::new(TermQuery::new(Term::from_field_bool(fs.tr_has_error, e), IndexRecordOption::Basic))
        };
        must.extend(tf.has_error.map(has_error));
        must.extend(time_range(fs.tr_started_at, tf.from, tf.to));

        // Build every query before running any: an invalid filter is an error even when another matches nothing.
        let mut span_joins: Vec<Box<dyn Query>> = Vec::new();
        for cond in &tq.any_span {
            match summary_fact(cond) {
                Planned::Always => {}
                Planned::HasError => must.push(has_error(true)),
                Planned::Fact(v) => must.push(fact_term(v)),
                Planned::Join => span_joins.push(self.build(cond)?),
            }
        }
        let mut score_joins: Vec<Box<dyn Query>> = Vec::new();
        for sc in &tq.any_score {
            let mut c = vec![term(fs.sc_name, &sc.name)];
            c.extend(sc.label.as_deref().map(|v| term(fs.sc_label, v)));
            c.extend(sc.source.as_deref().map(|v| term(fs.sc_source, v)));
            if sc.min.is_some() || sc.max.is_some() {
                // + 0.0 turns -0.0 into 0.0, as the writer does
                let b = |v: Option<f64>| v.map_or(Bound::Unbounded, |v| Bound::Included(Term::from_field_f64(fs.sc_value, v + 0.0)));
                c.push(Box::new(RangeQuery::new(b(sc.min), b(sc.max))));
            }
            score_joins.push(Box::new(BooleanQuery::intersection(c)));
        }
        // Span joins: the numbers of the traces that have a matching span. One bit set per condition, intersected.
        let mut nums: Option<NumSet> = None;
        for q in span_joins {
            let set = self.run(&spans, &*q, &DistinctNum, true)?;
            nums = Some(match nums {
                None => set,
                Some(prev) => prev.and(&set),
            });
            if nums.as_ref().is_some_and(|n| n.len == 0) {
                return Ok(TraceList { count: 0, traces: vec![] });
            }
        }
        if let Some(nums) = nums {
            must.push(Box::new(InNumSet(Arc::new(nums))));
        }
        // Score joins: the ids of the traces that have a matching score (scores are few). Intersect, smallest first.
        let mut ids: Option<HashSet<String>> = None;
        for q in score_joins {
            let set = self.run(&s, &*q, &DistinctStr(f::TRACE_ID), true)?;
            ids = Some(match ids {
                None => set,
                Some(prev) => {
                    let (small, big) = if prev.len() <= set.len() { (prev, set) } else { (set, prev) };
                    small.into_iter().filter(|t| big.contains(t)).collect()
                }
            });
            if ids.as_ref().is_some_and(HashSet::is_empty) {
                return Ok(TraceList { count: 0, traces: vec![] });
            }
        }
        if let Some(ids) = ids {
            must.push(Box::new(TermSetQuery::new(ids.into_iter().map(|t| Term::from_field_text(fs.tr_id, &t)))));
        }
        let q: Box<dyn Query> = match must.len() {
            0 => self.of_type(DOC_TRACE),
            1 => must.pop().unwrap(),
            _ => Box::new(BooleanQuery::intersection(must)),
        };
        let (count, top) = self.count_and_top(&s, &*q, f::TR_STARTED_AT, f::TRACE_ID, tq.sort, tq.limit)?;
        let mut cols: HashMap<SegmentOrdinal, TraceColumns> = HashMap::new(); // opened once per segment
        let traces = top
            .into_iter()
            .map(|(started_at, trace_id, addr)| {
                let c = match cols.entry(addr.segment_ord) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => e.insert(TraceColumns::open(s.segment_reader(addr.segment_ord))?),
                };
                c.trace_ref(trace_id, started_at, addr.doc_id)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(TraceList { count, traces })
    }

    /// Count and exact integer sums per group, over matching spans. Rows are sorted by key.
    /// The same as `aggregate_query` with no percentiles, sort or limit.
    pub fn aggregate(&self, filter: &Filter, group_by: GroupBy, metrics: &[Metric]) -> Result<Vec<GroupRow>> {
        self.aggregate_query(&AggregateQuery { filter: filter.clone(), group_by, metrics: metrics.to_vec(), ..Default::default() })
    }

    /// Count, exact integer sums and duration percentiles per group, over matching spans. Rows are sorted by key,
    /// or by `q.sort`, then cut to `q.limit`.
    ///
    /// Without percentiles, a filter on `kind`, `model` and time only, grouped by nothing, kind, model or whole
    /// hours, reads the saved sums (rollup.rs): one row per hour, kind and model, and the spans only for the parts
    /// of the time range that are not whole hours. Anything else visits every matching span.
    pub fn aggregate_query(&self, q: &AggregateQuery) -> Result<Vec<GroupRow>> {
        let (filter, group_by, metrics) = (&q.filter, q.group_by, &q.metrics);
        if let GroupBy::Time { bucket_ms } = group_by {
            if bucket_ms <= 0 {
                return Err(Error::InvalidQuery("bucket_ms must be > 0".into()));
            }
        }
        let ps = q.percentiles.iter().map(Percentile::p_e4).collect::<Result<Vec<u32>>>()?;
        if let Some(GroupSort { by, .. }) = q.sort {
            let (i, n) = match by {
                GroupSortBy::Count => (0, 1),
                GroupSortBy::Sum(i) => (i, metrics.len()),
                GroupSortBy::Percentile(i) => (i, ps.len()),
            };
            if i >= n {
                let by = serde_json::to_string(&by).unwrap_or_default();
                return Err(Error::InvalidQuery(format!("sort by {by}: the query has {} metrics and {} percentiles", metrics.len(), ps.len())));
            }
        }
        let (s, ts) = self.both(); // one commit for the rows and the spans of the edges
        let (exact, approx) = (q.percentiles.iter().any(|p| !p.approx), q.percentiles.iter().any(|p| p.approx));
        let sum = GroupSum { group_by, metrics: metrics.to_vec(), exact, approx };
        // The saved rows hold sums only: a percentile needs every span.
        let plan = if q.percentiles.is_empty() { rollup_plan(filter, group_by) } else { None };
        let groups = match plan {
            None => self.run(&s, &*self.build(filter)?, &sum, true)?,
            Some(plan) => {
                let rows = RollupSum { group_by, metrics: metrics.to_vec() };
                let mut g = self.run(&ts, &*self.rollup_query(filter, plan.hours), &rows, true)?;
                for (from, to) in plan.edges {
                    let edge = Filter { from: Some(from), to: Some(to), ..filter.clone() };
                    merge_groups(&mut g, self.run(&s, &*self.build(&edge)?, &sum, true)?);
                }
                g
            }
        };
        let mut rows: Vec<GroupRow> = groups
            .into_iter()
            .map(|(key, acc)| {
                let sums = acc.sums.into_iter().map(u64::try_from).collect::<Result<Vec<u64>, _>>().map_err(|_| {
                    Error::InvalidQuery(format!("a sum in group {key:?} does not fit in 64 bits"))
                })?;
                let mut ds = acc.durations.unwrap_or_default(); // none: no span of the group has ended
                let percentiles = q
                    .percentiles
                    .iter()
                    .zip(&ps)
                    .map(|(p, &e4)| if p.approx { ds.sketch.percentile(e4) } else { nearest_rank(&mut ds.all, e4) })
                    .collect();
                Ok(GroupRow { key, count: acc.count, sums, percentiles })
            })
            .collect::<Result<_>>()?;
        rows.sort_by(|a, b| a.key.cmp(&b.key));
        if let Some(GroupSort { by, order }) = q.sort {
            let v = |r: &GroupRow| match by {
                GroupSortBy::Count => Some(r.count),
                GroupSortBy::Sum(i) => Some(r.sums[i]),
                GroupSortBy::Percentile(i) => r.percentiles[i],
            };
            // stable: ties stay in key order
            rows.sort_by(|a, b| match (v(a), v(b)) {
                (Some(x), Some(y)) if order == Order::Desc => y.cmp(&x),
                (Some(x), Some(y)) => x.cmp(&y),
                (x, y) => y.is_some().cmp(&x.is_some()), // no value last
            });
        }
        if let Some(n) = q.limit {
            rows.truncate(n);
        }
        Ok(rows)
    }

    /// Filter -> index query.
    fn build(&self, fl: &Filter) -> Result<Box<dyn Query>> {
        let fs = &self.fields;
        let mut must: Vec<Box<dyn Query>> = Vec::new();
        if let Some(text) = &fl.text {
            let (raw, phrase) = match text {
                Text::Words(t) => (t, false),
                Text::Phrase(t) => (t, true),
            };
            let words = self.tokenize(raw)?; // (position, word): dropped long words leave a gap in positions
            if words.is_empty() {
                return Err(Error::InvalidQuery(format!("text {raw:?} has no searchable words")));
            }
            let in_either = |make: &dyn Fn(Field) -> Box<dyn Query>| -> Box<dyn Query> {
                Box::new(BooleanQuery::union(vec![make(fs.input), make(fs.output)]))
            };
            if phrase && words.len() > 1 {
                let first = words[0].0;
                must.push(in_either(&|fld| {
                    Box::new(PhraseQuery::new_with_offset(
                        words.iter().map(|(pos, w)| (pos - first, Term::from_field_text(fld, w))).collect(),
                    ))
                }));
            } else {
                for (_, w) in &words {
                    must.push(in_either(&|fld| term(fld, w)));
                }
            }
        }
        for (field, v) in [
            (fs.trace_id, &fl.trace_id),
            (fs.kind, &fl.kind),
            (fs.model, &fl.model),
            (fs.user_id, &fl.user_id),
            (fs.session_id, &fl.session_id),
            (fs.name, &fl.name),
            (fs.service, &fl.service),
            (fs.environment, &fl.environment),
            (fs.tags, &fl.tag),
        ] {
            if let Some(v) = v {
                must.push(term(field, v));
            }
        }
        for (path, v) in &fl.attributes {
            let mut t = Term::from_field_json_path(fs.attributes, path, true);
            match v {
                serde_json::Value::String(x) => t.append_type_and_str(x),
                serde_json::Value::Bool(x) => t.append_type_and_fast_value(*x),
                // The index stores every number in one canonical type (1.0 as the integer 1). Do the same here.
                serde_json::Value::Number(n) => {
                    let v = match (n.as_i64(), n.as_u64(), n.as_f64()) {
                        (Some(x), _, _) => NumericalValue::I64(x),
                        (_, Some(x), _) => NumericalValue::U64(x),
                        (_, _, Some(x)) => NumericalValue::F64(x),
                        _ => return Err(Error::InvalidQuery(format!("attribute {path:?}: unsupported number {n}"))),
                    };
                    match v.normalize() {
                        NumericalValue::I64(x) => t.append_type_and_fast_value(x),
                        NumericalValue::U64(x) => t.append_type_and_fast_value(x),
                        NumericalValue::F64(x) => t.append_type_and_fast_value(x),
                    }
                }
                other => return Err(Error::InvalidQuery(format!("attribute {path:?}: value must be a string, number or boolean, got {other}"))),
            }
            must.push(Box::new(TermQuery::new(t, IndexRecordOption::Basic)));
        }
        if let Some(e) = fl.has_error {
            must.push(Box::new(TermQuery::new(Term::from_field_bool(fs.has_error, e), IndexRecordOption::Basic)));
        }
        if fl.root_only {
            must.push(Box::new(TermQuery::new(Term::from_field_bool(fs.is_root, true), IndexRecordOption::Basic)));
        }
        must.extend(time_range(fs.started_at, fl.from, fl.to));
        // The span index holds spans only.
        Ok(match must.len() {
            0 => Box::new(AllQuery),
            1 => must.pop().unwrap(),
            _ => Box::new(BooleanQuery::intersection(must)),
        })
    }

    /// The saved-sum rows of whole hours `[lo, hi)` that match the kind and model of `fl`.
    fn rollup_query(&self, fl: &Filter, (lo, hi): (i64, i64)) -> Box<dyn Query> {
        let fs = &self.fields;
        let mut must: Vec<Box<dyn Query>> = vec![self.of_type(DOC_ROLLUP)];
        must.extend(fl.kind.as_deref().map(|k| term(fs.kind, k)));
        must.extend(fl.model.as_deref().map(|m| term(fs.model, m)));
        must.push(Box::new(RangeQuery::new(
            Bound::Included(Term::from_field_i64(fs.ru_hour, lo)),
            Bound::Excluded(Term::from_field_i64(fs.ru_hour, hi)),
        )));
        Box::new(BooleanQuery::intersection(must))
    }

    fn of_type(&self, doc_type: u64) -> Box<dyn Query> {
        Box::new(TermQuery::new(Term::from_field_u64(self.fields.doc_type, doc_type), IndexRecordOption::Basic))
    }

    fn tokenize(&self, text: &str) -> Result<Vec<(usize, String)>> {
        let mut a = self.index.tokenizer_for_field(self.fields.input)?;
        let mut out = Vec::new();
        let mut ts = a.token_stream(text);
        while ts.advance() {
            let t = ts.token();
            out.push((t.position, t.text.clone()));
        }
        Ok(out)
    }
}

fn term(field: Field, v: &str) -> Box<dyn Query> {
    Box::new(TermQuery::new(Term::from_field_text(field, v), IndexRecordOption::Basic))
}

/// from <= value < to
fn time_range(field: Field, from: Option<i64>, to: Option<i64>) -> Option<Box<dyn Query>> {
    if from.is_none() && to.is_none() {
        return None;
    }
    let b = |v: Option<i64>, incl: bool| match v {
        None => Bound::Unbounded,
        Some(v) if incl => Bound::Included(Term::from_field_i64(field, v)),
        Some(v) => Bound::Excluded(Term::from_field_i64(field, v)),
    };
    Some(Box::new(RangeQuery::new(b(from, true), b(to, false))))
}

/// An aggregate that saved sums can answer: whole hours `[lo, hi)` (hour numbers) from the rows, and the rest of
/// the time range (ms, at most two pieces shorter than an hour) from the spans.
struct RollupPlan {
    hours: (i64, i64),
    edges: Vec<(i64, i64)>,
}

fn rollup_plan(fl: &Filter, g: GroupBy) -> Option<RollupPlan> {
    let other = fl.text.is_some()
        || fl.trace_id.is_some()
        || fl.user_id.is_some()
        || fl.session_id.is_some()
        || fl.name.is_some()
        || fl.service.is_some()
        || fl.environment.is_some()
        || fl.tag.is_some()
        || fl.has_error.is_some()
        || fl.root_only
        || !fl.attributes.is_empty();
    let grouping = match g {
        GroupBy::All | GroupBy::Field(StrField::Kind) | GroupBy::Field(StrField::Model) => true,
        GroupBy::Time { bucket_ms } => bucket_ms > 0 && bucket_ms % HOUR_MS == 0, // every hour inside one bucket
        GroupBy::Field(_) => false,
    };
    if other || !grouping {
        return None;
    }
    // In i128: the first and the last hour of the i64 range start outside it.
    let h = HOUR_MS as i128;
    let lo = fl.from.map_or(i64::MIN.div_euclid(HOUR_MS) as i128, |f| (f as i128 + h - 1).div_euclid(h));
    let hi = fl.to.map_or(i64::MAX.div_euclid(HOUR_MS) as i128 + 1, |t| (t as i128).div_euclid(h));
    if lo >= hi {
        return None; // not one whole hour: the spans are few
    }
    let mut edges = Vec::new();
    if let Some(f) = fl.from {
        if (f as i128) < lo * h {
            edges.push((f, i64::try_from(lo * h).ok()?));
        }
    }
    if let Some(t) = fl.to {
        if hi * h < t as i128 {
            edges.push((i64::try_from(hi * h).ok()?, t));
        }
    }
    Some(RollupPlan { hours: (lo as i64, hi as i64), edges })
}

/// How a span condition of a trace query is answered.
enum Planned {
    /// Every trace has such a span.
    Always,
    /// The trace summary's has-error flag.
    HasError,
    /// One fact term on the trace summary.
    Fact(String),
    /// Find the spans, then their traces.
    Join,
}

/// A summary holds one fact per span and per supported combination of fields (trace.rs). A condition is answered
/// from the summary only when it is exactly one of those combinations: a fact per field would be wrong, because
/// `kind = tool AND model = x` must hold on ONE span.
fn summary_fact(fl: &Filter) -> Planned {
    let on_span_only = fl.text.is_some()
        || fl.trace_id.is_some()
        || fl.user_id.is_some()
        || fl.session_id.is_some()
        || fl.from.is_some()
        || fl.to.is_some()
        || fl.root_only
        || !fl.attributes.is_empty();
    if on_span_only {
        return Planned::Join;
    }
    fn s(v: &Option<String>) -> Option<&str> {
        v.as_deref()
    }
    match (s(&fl.kind), s(&fl.model), s(&fl.name), fl.has_error, s(&fl.tag), s(&fl.service), s(&fl.environment)) {
        (None, None, None, None, None, None, None) => Planned::Always,
        (Some(k), None, None, None, None, None, None) => Planned::Fact(fact::kind(k)),
        (None, Some(m), None, None, None, None, None) => Planned::Fact(fact::model(m)),
        (None, None, Some(n), None, None, None, None) => Planned::Fact(fact::name(n)),
        (None, None, None, Some(true), None, None, None) => Planned::HasError,
        (None, None, None, None, Some(t), None, None) => Planned::Fact(fact::tag(t)),
        (None, None, None, None, None, Some(v), None) => Planned::Fact(fact::service(v)),
        (None, None, None, None, None, None, Some(v)) => Planned::Fact(fact::environment(v)),
        (Some(k), Some(m), None, None, None, None, None) => Planned::Fact(fact::kind_model(k, m)),
        (Some(k), None, Some(n), None, None, None, None) => Planned::Fact(fact::kind_name(k, n)),
        (Some(k), None, None, Some(true), None, None, None) => Planned::Fact(fact::error_kind(k)),
        _ => Planned::Join,
    }
}

/// The summary columns of one segment.
struct TraceColumns {
    root_span_id: Option<StrColumn>,
    name: Option<StrColumn>,
    user: Option<StrColumn>,
    session: Option<StrColumn>,
    ended_at: Column<i64>,
    span_count: Column<u64>,
    error_count: Column<u64>,
    input_tokens: Column<u64>,
    output_tokens: Column<u64>,
    cost_nanos: Column<u64>,
}

impl TraceColumns {
    fn open(seg: &SegmentReader) -> Result<TraceColumns> {
        let ff = seg.fast_fields();
        Ok(TraceColumns {
            root_span_id: ff.str(f::TR_ROOT_SPAN_ID)?,
            name: ff.str(f::TR_NAME)?,
            user: ff.str(f::TR_USER)?,
            session: ff.str(f::TR_SESSION)?,
            ended_at: ff.i64(f::TR_ENDED_AT)?,
            span_count: ff.u64(f::TR_SPAN_COUNT)?,
            error_count: ff.u64(f::TR_ERROR_COUNT)?,
            input_tokens: ff.u64(f::TR_INPUT_TOKENS)?,
            output_tokens: ff.u64(f::TR_OUTPUT_TOKENS)?,
            cost_nanos: ff.u64(f::TR_COST_NANOS)?,
        })
    }

    fn trace_ref(&self, trace_id: String, started_at: i64, doc: DocId) -> Result<TraceRef> {
        let text = |col: &Option<StrColumn>| -> Result<Option<String>> {
            let Some(col) = col else { return Ok(None) };
            let Some(ord) = col.term_ords(doc).next() else { return Ok(None) };
            let mut out = String::new();
            col.ord_to_str(ord, &mut out)?;
            Ok(Some(out))
        };
        Ok(TraceRef {
            trace_id,
            root_span_id: text(&self.root_span_id)?.unwrap_or_default(),
            started_at,
            ended_at: self.ended_at.first(doc),
            name: text(&self.name)?,
            user_id: text(&self.user)?,
            session_id: text(&self.session)?,
            span_count: self.span_count.first(doc).unwrap_or(0),
            error_count: self.error_count.first(doc).unwrap_or(0),
            input_tokens: self.input_tokens.first(doc).unwrap_or(0),
            output_tokens: self.output_tokens.first(doc).unwrap_or(0),
            cost_nanos: self.cost_nanos.first(doc).unwrap_or(0),
        })
    }
}

type Hit = (i64, String, DocAddress);

impl Store {
    /// Runs a query. `parallel`: spread the segments over the search threads. Worth it for queries that visit many
    /// documents, when the index has more than one segment and enough documents: handing work to threads costs
    /// about as much as a query over a few thousand documents. (The traces index has few, large segments.)
    fn run<C: Collector>(&self, s: &Searcher, q: &dyn Query, c: &C, parallel: bool) -> Result<C::Fruit> {
        if parallel && s.segment_readers().len() >= 2 && s.num_docs() >= 50_000 {
            Ok(s.search_with_executor(q, c, &self.executor, EnableScoring::disabled_from_searcher(s))?)
        } else {
            Ok(s.search(q, c)?)
        }
    }

    /// Top `limit` docs by (time, id asc). Returns (time, id, address).
    fn top_by_time(&self, s: &Searcher, q: &dyn Query, time_field: &'static str, id_field: &'static str, sort: Sort, limit: usize) -> Result<Vec<Hit>> {
        let limit = limit.min(s.num_docs() as usize);
        if limit == 0 {
            return Ok(vec![]);
        }
        let c = TopByTime { time_field, id_field, newest: sort == Sort::Newest, limit };
        c.finish(s, self.run(s, q, &c, true)?)
    }

    /// Count of all matches and the top `limit`, in one pass over the matches.
    fn count_and_top(&self, s: &Searcher, q: &dyn Query, time_field: &'static str, id_field: &'static str, sort: Sort, limit: usize) -> Result<(u64, Vec<Hit>)> {
        let limit = limit.min(s.num_docs() as usize);
        if limit == 0 {
            return Ok((self.run(s, q, &Count, true)? as u64, vec![]));
        }
        let c = TopByTime { time_field, id_field, newest: sort == Sort::Newest, limit };
        let (n, top) = self.run(s, q, &(Count, TopByTime { ..c }), true)?;
        Ok((n as u64, c.finish(s, top)?))
    }
}

/// The best `limit` documents by time, ties by id ascending.
///
/// Inside a segment, ids are compared by their ordinal in the id column (ordinals are in id order), so no id
/// string is read while collecting. Strings are read at the end, only for the documents that are returned and
/// for ties at the cut. Reading an id string costs a dictionary lookup; doing it per segment made a query cost
/// 0.2 ms for every segment in the store.
#[derive(Clone, Copy)]
struct TopByTime {
    time_field: &'static str,
    id_field: &'static str,
    newest: bool,
    limit: usize,
}

/// (rank key, !id ordinal, doc): bigger is better. The rank key is the time, or !time for oldest-first.
type Cand = (i64, u64, DocAddress);

struct TopByTimeSeg {
    seg: SegmentOrdinal,
    time: Column<i64>,
    ids: Column<u64>,
    newest: bool,
    limit: usize,
    heap: BinaryHeap<Reverse<(i64, u64, DocId)>>,
}

impl Collector for TopByTime {
    type Fruit = Vec<Cand>;
    type Child = TopByTimeSeg;
    fn for_segment(&self, seg_ord: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<TopByTimeSeg> {
        let ff = seg.fast_fields();
        let ids = ff.str(self.id_field)?.unwrap_or_else(|| panic!("{} has no fast column", self.id_field)).ords().clone();
        Ok(TopByTimeSeg { seg: seg_ord, time: ff.i64(self.time_field)?, ids, newest: self.newest, limit: self.limit, heap: BinaryHeap::new() })
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<Vec<Cand>>) -> tantivy::Result<Vec<Cand>> {
        Ok(fruits.into_iter().flatten().collect())
    }
}

impl SegmentCollector for TopByTimeSeg {
    type Fruit = Vec<Cand>;
    fn collect(&mut self, doc: DocId, _: Relevance) {
        let t = self.time.first(doc).unwrap_or(0);
        let key = (if self.newest { t } else { !t }, !self.ids.first(doc).unwrap_or(0), doc);
        if self.heap.len() < self.limit {
            self.heap.push(Reverse(key));
        } else if key > self.heap.peek().unwrap().0 {
            self.heap.pop();
            self.heap.push(Reverse(key));
        }
    }
    fn harvest(self) -> Vec<Cand> {
        self.heap.into_iter().map(|Reverse((k, o, doc))| (k, o, DocAddress::new(self.seg, doc))).collect()
    }
}

impl TopByTime {
    /// Candidates of all segments -> the final hits, in order.
    fn finish(&self, s: &Searcher, mut cands: Vec<Cand>) -> Result<Vec<Hit>> {
        // Everything strictly better than the time at the cut is in. Ties at the cut are decided by id.
        cands.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        if cands.len() > self.limit {
            let cut = cands[self.limit - 1].0;
            cands.retain(|c| c.0 >= cut);
        }
        let mut cols: HashMap<SegmentOrdinal, StrColumn> = HashMap::new();
        let mut hits = cands
            .into_iter()
            .map(|(k, inv_ord, addr)| {
                let col = match cols.entry(addr.segment_ord) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => e.insert(
                        s.segment_reader(addr.segment_ord).fast_fields().str(self.id_field)?.expect("id column was open while collecting"),
                    ),
                };
                let mut id = String::new();
                col.ord_to_str(!inv_ord, &mut id)?;
                Ok((if self.newest { k } else { !k }, id, addr))
            })
            .collect::<Result<Vec<Hit>>>()?;
        let newest = self.newest;
        hits.sort_unstable_by(|a, b| (if newest { b.0.cmp(&a.0) } else { a.0.cmp(&b.0) }).then_with(|| a.1.cmp(&b.1)));
        hits.truncate(self.limit);
        Ok(hits)
    }
}

/// First value of a string column for one doc.
fn str_at(s: &Searcher, a: DocAddress, field: &str) -> Result<Option<String>> {
    let Some(col) = s.segment_reader(a.segment_ord).fast_fields().str(field)? else { return Ok(None) };
    let Some(ord) = col.term_ords(a.doc_id).next() else { return Ok(None) };
    let mut out = String::new();
    col.ord_to_str(ord, &mut out)?;
    Ok(Some(out))
}

/// Distinct values of a string column over all matching docs (the cross-span "join" of find_traces).
struct DistinctStr(&'static str);
struct DistinctStrSeg(StrColumn, Vec<u64>);

impl Collector for DistinctStr {
    type Fruit = HashSet<String>;
    type Child = DistinctStrSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<DistinctStrSeg> {
        let col = seg.fast_fields().str(self.0)?.unwrap_or_else(|| panic!("{} has no fast column", self.0));
        Ok(DistinctStrSeg(col, Vec::new()))
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<Vec<String>>) -> tantivy::Result<HashSet<String>> {
        Ok(fruits.into_iter().flatten().collect())
    }
}

impl SegmentCollector for DistinctStrSeg {
    type Fruit = Vec<String>;
    fn collect(&mut self, doc: DocId, _: Relevance) {
        self.1.extend(self.0.term_ords(doc));
    }
    fn harvest(mut self) -> Vec<String> {
        // Ordinals are per segment: turn them into strings before segments are merged.
        self.1.sort_unstable();
        self.1.dedup();
        ords_to_strings(&self.0, &self.1)
    }
}

fn ords_to_strings(col: &StrColumn, sorted_ords: &[u64]) -> Vec<String> {
    let mut out = Vec::with_capacity(sorted_ords.len());
    let found = col
        .dictionary()
        .sorted_ords_to_term_cb(sorted_ords, |b| out.push(String::from_utf8_lossy(b).into_owned()))
        .expect("read term dictionary");
    assert!(found, "term ordinal missing from its own dictionary");
    out
}

/// A set of trace numbers: one bit per number. Numbers are dense: the writer counts up from 1.
// ponytail: one bit per number ever given, so 125 MB at a billion traces. A sparse set if stores get that big.
#[derive(Debug, Default)]
struct NumSet {
    words: Vec<u64>,
    len: u64,
}

impl NumSet {
    fn contains(&self, n: u64) -> bool {
        self.words.get((n >> 6) as usize).is_some_and(|w| w >> (n & 63) & 1 == 1)
    }

    fn and(mut self, other: &NumSet) -> NumSet {
        self.words.truncate(other.words.len());
        for (a, b) in self.words.iter_mut().zip(&other.words) {
            *a &= b;
        }
        self.len = self.words.iter().map(|w| w.count_ones() as u64).sum();
        self
    }
}

/// The trace numbers of all matching spans.
struct DistinctNum;
struct DistinctNumSeg(Column<u64>, Vec<u64>);

impl Collector for DistinctNum {
    type Fruit = NumSet;
    type Child = DistinctNumSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<DistinctNumSeg> {
        Ok(DistinctNumSeg(seg.fast_fields().u64(f::TRACE_NUM)?, Vec::new()))
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<Vec<u64>>) -> tantivy::Result<NumSet> {
        let max = fruits.iter().flatten().max().copied().unwrap_or(0);
        let mut set = NumSet { words: vec![0; (max >> 6) as usize + 1], len: 0 };
        for n in fruits.into_iter().flatten() {
            let (w, bit) = ((n >> 6) as usize, 1u64 << (n & 63));
            set.len += u64::from(set.words[w] & bit == 0);
            set.words[w] |= bit;
        }
        Ok(set)
    }
}

impl SegmentCollector for DistinctNumSeg {
    type Fruit = Vec<u64>;
    fn collect(&mut self, doc: DocId, _: Relevance) {
        if let Some(n) = self.0.first(doc) {
            // The spans of a trace are mostly next to each other: skip repeats before they reach the set.
            if self.1.last() != Some(&n) {
                self.1.push(n);
            }
        }
    }
    fn harvest(self) -> Vec<u64> {
        self.1
    }
}

/// Summaries whose trace number is in the set.
#[derive(Clone, Debug)]
struct InNumSet(Arc<NumSet>);

impl Query for InNumSet {
    fn weight(&self, _: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        Ok(Box::new(self.clone()))
    }
}

impl Weight for InNumSet {
    fn scorer(&self, seg: &SegmentReader, boost: Relevance) -> tantivy::Result<Box<dyn Scorer>> {
        let col = seg.fast_fields().u64(f::TRACE_NUM)?;
        let mut docs = BitSet::with_max_value(seg.max_doc());
        for doc in 0..seg.max_doc() {
            if col.first(doc).is_some_and(|n| self.0.contains(n)) {
                docs.insert(doc);
            }
        }
        Ok(Box::new(ConstScorer::new(BitSetDocSet::from(docs), boost)))
    }

    fn explain(&self, seg: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        let col = seg.fast_fields().u64(f::TRACE_NUM)?;
        match col.first(doc).is_some_and(|n| self.0.contains(n)) {
            true => Ok(Explanation::new("trace number in set", 1.0)),
            false => Err(tantivy::TantivyError::InvalidArgument(format!("doc {doc} does not match"))),
        }
    }
}

/// Count + exact u64 sums per group, and the durations for percentiles.
struct GroupSum {
    group_by: GroupBy,
    metrics: Vec<Metric>,
    /// Keep every duration (exact percentiles).
    exact: bool,
    /// Keep a sketch of the durations (approximate percentiles).
    approx: bool,
}

/// What a group collects.
#[derive(Default)]
struct Acc {
    count: u64,
    sums: Vec<u128>,
    /// Only when percentiles are asked for: a group of a sums-only query stays small (group by trace: many groups).
    durations: Option<Box<Durations>>,
}

/// The durations of the spans of a group that have ended.
#[derive(Default)]
struct Durations {
    /// Every one, if `GroupSum::exact`.
    all: Vec<u64>,
    /// A sketch, if `GroupSum::approx`.
    sketch: Sketch,
}

impl Acc {
    fn with_sums(n: usize) -> Acc {
        Acc { sums: vec![0; n], ..Default::default() }
    }

    fn merge(&mut self, o: Acc) {
        self.count += o.count;
        self.sums.iter_mut().zip(o.sums).for_each(|(a, b)| *a += b);
        match (&mut self.durations, o.durations) {
            (Some(d), Some(o)) => {
                d.all.extend(o.all);
                d.sketch.merge(o.sketch);
            }
            (d @ None, o) => *d = o,
            (Some(_), None) => {}
        }
    }
}

enum SegKey {
    All,
    Str(StrColumn),
    /// The segment has no value for the grouped field.
    Absent,
    /// started_at (ms) and the bucket width.
    Time(Column<i64>, i64),
    /// The hour number of a saved-sum row and the bucket width (a whole number of hours).
    Hours(Column<i64>, i64),
}

impl SegKey {
    fn open(ff: &tantivy::fastfield::FastFieldReaders, g: GroupBy, rows: bool) -> tantivy::Result<SegKey> {
        Ok(match g {
            GroupBy::All => SegKey::All,
            GroupBy::Field(sf) => ff.str(sf.name())?.map_or(SegKey::Absent, SegKey::Str),
            GroupBy::Time { bucket_ms } if rows => SegKey::Hours(ff.i64(f::RU_HOUR)?, bucket_ms),
            GroupBy::Time { bucket_ms } => SegKey::Time(ff.i64(f::STARTED_AT)?, bucket_ms),
        })
    }

    /// The group of a document: a term ordinal, a bucket index as bits, or None for "no value".
    fn of(&self, doc: DocId) -> Option<u64> {
        match self {
            SegKey::All => Some(0),
            SegKey::Str(c) => c.term_ords(doc).next(),
            SegKey::Absent => None,
            SegKey::Time(c, b) => c.first(doc).map(|t| t.div_euclid(*b) as u64),
            SegKey::Hours(c, b) => c.first(doc).map(|h| (h as i128 * HOUR_MS as i128).div_euclid(*b as i128) as i64 as u64),
        }
    }

    fn harvest(&self, acc: HashMap<Option<u64>, Acc>) -> Groups {
        let mut out = Groups::with_capacity(acc.len());
        match self {
            SegKey::All => out.extend(acc.into_iter().map(|(_, v)| (GroupKey::All, v))),
            SegKey::Absent => out.extend(acc.into_iter().map(|(_, v)| (GroupKey::Missing, v))),
            SegKey::Time(_, b) | SegKey::Hours(_, b) => out.extend(acc.into_iter().map(|(k, v)| {
                // bucket start = index * width; in i128 because it can be below i64::MIN. Clamp: the first bucket.
                let start = |k: u64| (k as i64 as i128 * *b as i128).max(i64::MIN as i128) as i64;
                (k.map_or(GroupKey::Missing, |k| GroupKey::Time(start(k))), v)
            })),
            SegKey::Str(col) => {
                let mut acc = acc;
                if let Some(v) = acc.remove(&None) {
                    out.insert(GroupKey::Missing, v);
                }
                let mut acc: Vec<(u64, Acc)> = acc.into_iter().map(|(k, v)| (k.unwrap(), v)).collect();
                acc.sort_unstable_by_key(|(k, _)| *k);
                let ords: Vec<u64> = acc.iter().map(|(k, _)| *k).collect();
                let names = ords_to_strings(col, &ords);
                out.extend(names.into_iter().zip(acc).map(|(name, (_, v))| (GroupKey::Str(name), v)));
            }
        }
        out
    }
}

fn merge_groups(out: &mut Groups, more: Groups) {
    for (k, acc) in more {
        match out.entry(k) {
            std::collections::hash_map::Entry::Occupied(mut e) => e.get_mut().merge(acc),
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(acc);
            }
        }
    }
}

/// A span column that a metric sums.
enum SumCol {
    U64(Column<u64>),
    /// true counts 1
    Bool(Column<bool>),
}

struct GroupSumSeg {
    key: SegKey,
    cols: Vec<SumCol>,
    /// Durations, when percentiles are asked for.
    duration: Option<Column<u64>>,
    exact: bool,
    approx: bool,
    // None = the doc has no value. Str: term ordinal. Time: bucket index as u64 bits.
    acc: HashMap<Option<u64>, Acc>,
}

type Groups = HashMap<GroupKey, Acc>;

impl Collector for GroupSum {
    type Fruit = Groups;
    type Child = GroupSumSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<GroupSumSeg> {
        let ff = seg.fast_fields();
        let key = SegKey::open(ff, self.group_by, false)?;
        let cols = self
            .metrics
            .iter()
            .map(|m| match m {
                Metric::ErrorCount => Ok(SumCol::Bool(ff.bool(m.name())?)),
                _ => Ok(SumCol::U64(ff.u64(m.name())?)),
            })
            .collect::<tantivy::Result<Vec<_>>>()?;
        let duration = if self.exact || self.approx { Some(ff.u64(f::DURATION_MS)?) } else { None };
        Ok(GroupSumSeg { key, cols, duration, exact: self.exact, approx: self.approx, acc: HashMap::new() })
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<Groups>) -> tantivy::Result<Groups> {
        let mut out = Groups::new();
        fruits.into_iter().for_each(|fr| merge_groups(&mut out, fr));
        Ok(out)
    }
}

/// Count and sums per group over saved-sum rows (rollup.rs): the same answer as `GroupSum` over their spans.
struct RollupSum {
    group_by: GroupBy,
    metrics: Vec<Metric>,
}

struct RollupSumSeg {
    key: SegKey,
    count: Column<u64>,
    errors: Column<u64>,
    /// (low, high) 64 bits of: input tokens, output tokens, cost, duration.
    sums: Vec<(Column<u64>, Column<u64>)>,
    metrics: Vec<Metric>,
    acc: HashMap<Option<u64>, Acc>,
}

impl Collector for RollupSum {
    type Fruit = Groups;
    type Child = RollupSumSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<RollupSumSeg> {
        let ff = seg.fast_fields();
        let pairs = [(f::RU_IN_LO, f::RU_IN_HI), (f::RU_OUT_LO, f::RU_OUT_HI), (f::RU_COST_LO, f::RU_COST_HI), (f::RU_DUR_LO, f::RU_DUR_HI)];
        let sums = pairs.iter().map(|(lo, hi)| Ok((ff.u64(lo)?, ff.u64(hi)?))).collect::<tantivy::Result<_>>()?;
        Ok(RollupSumSeg {
            key: SegKey::open(ff, self.group_by, true)?,
            count: ff.u64(f::RU_COUNT)?,
            errors: ff.u64(f::RU_ERRORS)?,
            sums,
            metrics: self.metrics.clone(),
            acc: HashMap::new(),
        })
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<Groups>) -> tantivy::Result<Groups> {
        let mut out = Groups::new();
        fruits.into_iter().for_each(|fr| merge_groups(&mut out, fr));
        Ok(out)
    }
}

impl SegmentCollector for RollupSumSeg {
    type Fruit = Groups;
    fn collect(&mut self, doc: DocId, _: Relevance) {
        let sum = |i: usize| -> u128 {
            let (lo, hi) = &self.sums[i];
            (hi.first(doc).unwrap_or(0) as u128) << 64 | lo.first(doc).unwrap_or(0) as u128
        };
        let vals: Vec<u128> = self
            .metrics
            .iter()
            .map(|m| match m {
                Metric::InputTokens => sum(0),
                Metric::OutputTokens => sum(1),
                Metric::TotalTokens => sum(0) + sum(1),
                Metric::CostNanos => sum(2),
                Metric::DurationMs => sum(3),
                Metric::ErrorCount => self.errors.first(doc).unwrap_or(0) as u128,
            })
            .collect();
        let count = self.count.first(doc).unwrap_or(0);
        let e = self.acc.entry(self.key.of(doc)).or_insert_with(|| Acc::with_sums(vals.len()));
        e.count += count;
        e.sums.iter_mut().zip(vals).for_each(|(a, b)| *a += b);
    }
    fn harvest(self) -> Groups {
        self.key.harvest(self.acc)
    }
}

impl SegmentCollector for GroupSumSeg {
    type Fruit = Groups;
    fn collect(&mut self, doc: DocId, _: Relevance) {
        let k = self.key.of(doc);
        let n = self.cols.len();
        let e = self.acc.entry(k).or_insert_with(|| Acc::with_sums(n));
        e.count += 1;
        for (sum, col) in e.sums.iter_mut().zip(&self.cols) {
            *sum += match col {
                SumCol::U64(c) => c.first(doc).unwrap_or(0) as u128,
                SumCol::Bool(c) => c.first(doc).unwrap_or(false) as u128,
            };
        }
        if let Some(d) = self.duration.as_ref().and_then(|c| c.first(doc)) {
            let ds = e.durations.get_or_insert_with(Default::default);
            if self.exact {
                ds.all.push(d);
            }
            if self.approx {
                ds.sketch.add(d);
            }
        }
    }
    fn harvest(self) -> Groups {
        self.key.harvest(self.acc)
    }
}
