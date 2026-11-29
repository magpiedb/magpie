//! Queries: search, count, get_trace, find_traces, aggregate. Each maps to benchmark queries (PRODUCT.md section 8).

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::ops::Bound;
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize};
use tantivy::collector::{Collector, Count, DocSetCollector, SegmentCollector};
use tantivy::columnar::{Column, NumericalValue, StrColumn, TermOrdHit};
use tantivy::query::{
    AllQuery, BitSetDocSet, BooleanQuery, ConstScorer, EmptyQuery, EnableScoring, Explanation, FastFieldRangeQuery, Occur, PhraseQuery, Query, RangeQuery, Scorer,
    TermQuery, TermSetQuery, Weight,
};
use tantivy::schema::{Field, IndexRecordOption, Value as _};
use tantivy::{BitSet, DocAddress, DocId, DocSet, Searcher, SegmentOrdinal, SegmentReader, TantivyDocument, Term, TERMINATED};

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

pub(crate) fn default_limit() -> usize {
    DEFAULT_LIMIT
}

pub(crate) fn limit_or_default<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<usize, D::Error> {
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
///
/// In `Words`, a space is what makes two words free of each other. Characters with no space between them are found
/// together, in their order: `e-mail` is `e` next to `mail`, `user@example.com` is that address, and a run of
/// Thai, Korean or Chinese characters is that run (their text is indexed as pairs of characters or one character
/// at a time: without this, a word would hit every text that has its pieces in other places).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Text {
    /// Every part between spaces must occur in the span (each in input or in output). A part of several words
    /// (`e-mail`, `内存不足`) is a phrase.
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
///
/// `and`, `or` and `not` hold filters of the same shape, so a filter is a tree. They are conditions like the
/// others: `{"kind": "tool_call", "or": [{"name": "a"}, {"name": "b"}], "not": {"hasError": true}}` is a tool call
/// named a or b that did not fail.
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
    /// Every one of these filters holds. For two conditions on one field: `{"and": [{"tag": "a"}, {"tag": "b"}]}`.
    #[serde(deserialize_with = "crate::null_default")]
    pub and: Vec<Filter>,
    /// At least one of these filters holds. An empty list matches no span. None: not set.
    pub or: Option<Vec<Filter>>,
    /// This filter does not hold. A span with no value for a field does not have that value: `{"not": {"model":
    /// "x"}}` matches the spans of other models and the spans with no model.
    pub not: Option<Box<Filter>>,
}

/// JSON: `"newest"` or `"oldest"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Sort {
    /// started_at descending. Ties: span id, then trace id ascending (spans); trace id ascending (traces).
    #[default]
    Newest,
    /// started_at ascending, same ties.
    Oldest,
}

/// The arguments of `Store::search_query`: the JSON shape of a search call.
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
    /// The `next_cursor` of the page before: this page starts right after it. None: the first page. The rule
    /// while writes go on: `TraceQuery::cursor`.
    pub cursor: Option<String>,
    /// Give each row the first `preview_chars` characters (Unicode scalar values) of the span's input and output,
    /// read from the stored span.
    pub preview_chars: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpanRef {
    pub trace_id: String,
    pub span_id: String,
    pub started_at: i64,
    /// Only when the query asks for previews (`preview_chars`); left out of the JSON otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_preview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_preview: Option<String>,
}

/// One page of `Store::search_query`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpanList {
    pub spans: Vec<SpanRef>,
    /// Give it back as `cursor` for the next page. None: no row after this page (at the time of the query).
    pub next_cursor: Option<String>,
}

/// A range of one total of a trace: `min <= value <= max`; each end may be left out. A trace with no value for the
/// total (a duration, while no span has ended) is in no range, not even `{}`. `min` above `max` matches no trace.
/// JSON: `{"min": 1000}`, `{"min": 1, "max": 5}`, `{}` (any value).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct NumRange {
    pub min: Option<u64>,
    pub max: Option<u64>,
}

/// Conditions on a whole trace. All set conditions must hold. The default matches every trace.
///
/// `and`, `or` and `not` hold filters of the same shape (a tree), as in `Filter`:
/// `{"or": [{"hasError": true}, {"costNanos": {"min": 1000000000}}]}` is the traces that failed or cost a dollar.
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
    /// Ranges of the totals of the trace: the fields of `TraceRef` with these names.
    pub span_count: Option<NumRange>,
    /// Failed spans.
    pub error_count: Option<NumRange>,
    pub input_tokens: Option<NumRange>,
    pub output_tokens: Option<NumRange>,
    /// Input plus output tokens.
    pub total_tokens: Option<NumRange>,
    /// Cost in nano-dollars: one dollar is `{"min": 1000000000}`.
    pub cost_nanos: Option<NumRange>,
    /// End of the latest span minus start of the earliest (ms). A trace with no ended span has no duration.
    pub duration_ms: Option<NumRange>,
    /// The root span of the trace (`TraceRef::root_span_id`) meets these conditions.
    pub root: Option<Filter>,
    /// For each entry, a span of the trace meets it. Different entries may be met by different spans.
    #[serde(deserialize_with = "crate::null_default")]
    pub any_span: Vec<Filter>,
    /// For each entry, a score of the trace meets it.
    #[serde(deserialize_with = "crate::null_default")]
    pub any_score: Vec<ScoreFilter>,
    /// Every one of these filters holds.
    #[serde(deserialize_with = "crate::null_default")]
    pub and: Vec<TraceFilter>,
    /// At least one of these filters holds. An empty list matches no trace. None: not set.
    pub or: Option<Vec<TraceFilter>>,
    /// This filter does not hold: `{"not": {"anySpan": [{"kind": "tool_call"}]}}` is the traces with no tool call.
    pub not: Option<Box<TraceFilter>>,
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

/// Traces that match `filter`, whose root span matches `root`, and that have, for each entry of `any_span`, at
/// least one matching span, and for each entry of `any_score`, at least one matching score. Different entries may
/// match different spans: that is the cross-span query (Q7).
///
/// `root`, `any_span` and `any_score` mean the same as the fields of `TraceFilter` with these names; here they are
/// for the query with no `or` and no `not`. All of them must hold.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct TraceQuery {
    #[serde(deserialize_with = "crate::null_default")]
    pub filter: TraceFilter,
    /// The root span of the trace meets these conditions. The root is the span that the summary names
    /// (`TraceRef::root_span_id`): the earliest span with no parent, or the earliest span when all have one. So
    /// `root: {name}` is `filter.name`. (`root_only` in `any_span` is another question: some span with no parent.)
    pub root: Option<Filter>,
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
    /// The `next_cursor` of the page before: this page starts right after it, with no offset. None: the first page.
    ///
    /// A cursor is a position in the sort order (the sort key of the last row returned), not a saved result. Each
    /// page is read from the store as of its own call: it holds the rows that match then and sort after the
    /// position. So a row whose sort key does not change during the walk is returned exactly once, in order, also
    /// while writes go on; a new row that sorts before the position (with `Newest`: a trace newer than page 1) is
    /// not returned and does not shift later pages; a new row that sorts after it is returned on a later page. A
    /// row whose key changes during the walk (a trace whose start moves earlier because an earlier span arrives, a
    /// span written again with another start) can be returned twice or not at all. `count` is always of all
    /// matching traces. Given with another `sort`, or from the other list, a cursor is an error.
    pub cursor: Option<String>,
    /// Give each trace the first `preview_chars` characters (Unicode scalar values) of its input and output: those
    /// of its root span (`TraceRef::root_span_id`). If the root has no input, the input of the earliest span that
    /// has one (start, then span id); if it has no output, the output of the span that ended last among those
    /// that have one (ties: the earlier start, then the smaller span id). Read from the stored spans. Session rows
    /// use the same rule (session.rs).
    pub preview_chars: Option<usize>,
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
    /// Only when the query asks for previews (`TraceQuery::preview_chars`); left out of the JSON otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_preview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_preview: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceList {
    /// All matching traces, not only the returned ones (and not only those after the cursor).
    pub count: u64,
    pub traces: Vec<TraceRef>,
    /// Give it back as `cursor` for the next page. None: no trace after this page (at the time of the query).
    pub next_cursor: Option<String>,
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
    /// The first `limit` matching spans, sorted. Ids come from columns; no stored text is read.
    pub fn search(&self, filter: &Filter, sort: Sort, limit: usize) -> Result<Vec<SpanRef>> {
        Ok(self.search_query(&SearchQuery { filter: filter.clone(), sort, limit, ..Default::default() })?.spans)
    }

    /// One page of matching spans, sorted, from `q.cursor` on. Ids come from columns; stored text is read only for
    /// previews (one stored span per row).
    pub fn search_query(&self, q: &SearchQuery) -> Result<SpanList> {
        let after = q.cursor.as_deref().map(|c| Pos::decode(c, LIST_SPANS, q.sort)).transpose()?;
        let s = self.searcher();
        let query = self.build(&q.filter)?;
        let c = TopByTime::new(&s, f::STARTED_AT, f::SPAN_ID, Some(f::TRACE_ID), q.sort, q.limit, after);
        let hits = c.finish(&s, self.top_by_time(&s, &*query, &c, false)?.1)?;
        let (hits, next_cursor) = c.page(hits, LIST_SPANS, q.limit);
        let mut spans = Vec::with_capacity(hits.len());
        for h in hits {
            let mut r = SpanRef { trace_id: h.id2, span_id: h.id, started_at: h.time, input_preview: None, output_preview: None };
            if let Some(n) = q.preview_chars {
                let d: TantivyDocument = s.doc(h.addr)?;
                r.input_preview = Some(preview(text_of(&d, self.fields.input), n));
                r.output_preview = Some(preview(text_of(&d, self.fields.output), n));
            }
            spans.push(r);
        }
        Ok(SpanList { spans, next_cursor })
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
    /// What each condition costs (the conditions of `and`, `or` and `not` cost the same wherever they are):
    /// - One term lookup on the summaries: `trace_id`, `user_id`, `session_id`, `name`, `has_error`, `tag`,
    ///   `service`, `environment`, a time range, `root` with only a `name`, and a span condition (`any_span`) that
    ///   the summary can answer: `kind`, `model`, `name`, `tag`, `service` or `environment` alone, `has_error:
    ///   Some(true)` alone, `kind` with one of `model`, `name`, `has_error: Some(true)`, or an `or` of those with
    ///   nothing next to it.
    /// - One pass over a summary column: each range of a total, and `not` (it reads the summaries that it leaves
    ///   out). A segment whose values all lie outside the range is skipped.
    /// - A join: any other span condition (text, time, attributes, `and`, `not`, ...), every score condition, and
    ///   every other `root`. The matching spans or scores are found first, then their traces. A span join reads the
    ///   trace number of each matching span from a column and keeps a bit per trace; no id string is read. A `root`
    ///   join also reads the trace number of every span with no parent (`root_join`).
    ///
    /// The list reads the newest segments only (`top_by_time`) with every shape; the count of a query that is not
    /// one term visits every match.
    pub fn find_traces(&self, tq: &TraceQuery) -> Result<TraceList> {
        let after = tq.cursor.as_deref().map(|c| Pos::decode(c, LIST_TRACES, tq.sort)).transpose()?;
        let none = || TraceList { count: 0, traces: vec![], next_cursor: None };
        // Summaries and scores are in the traces index, spans in the span index; both at one commit.
        let (spans, s) = self.both();
        // Build every query before running any: an invalid filter is an error even when another matches nothing.
        let mut all = Vec::new();
        self.plan_filter(&tq.filter, &mut all)?;
        if let Some(root) = &tq.root {
            self.plan_root(root, &mut all)?;
        }
        self.plan_spans(&tq.any_span, &mut all)?;
        self.plan_scores(&tq.any_score, &mut all);
        let Some(q) = self.resolve(&spans, &s, Plan::All(all))? else { return Ok(none()) };
        let (count, top, next_cursor) = self.count_and_page(&s, &*q, f::TR_STARTED_AT, f::TRACE_ID, LIST_TRACES, tq.sort, tq.limit, after)?;
        let mut cols: HashMap<SegmentOrdinal, TraceColumns> = HashMap::new(); // opened once per segment
        let mut traces = top
            .into_iter()
            .map(|h| {
                let c = match cols.entry(h.addr.segment_ord) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => e.insert(TraceColumns::open(s.segment_reader(h.addr.segment_ord))?),
                };
                c.trace_ref(h.id, h.time, h.addr.doc_id)
            })
            .collect::<Result<Vec<_>>>()?;
        if let Some(n) = tq.preview_chars {
            let mut texts = self.trace_texts(&spans, &traces.iter().map(|t| t.trace_id.as_str()).collect::<Vec<_>>(), n)?;
            for t in &mut traces {
                let (input, output) = texts.remove(&t.trace_id).unwrap_or_default(); // never absent: summary and spans are of one commit
                (t.input_preview, t.output_preview) = (Some(input), Some(output));
            }
        }
        Ok(TraceList { count, traces, next_cursor })
    }

    /// The conditions of one trace filter and of its `and` filters: all of them must hold. Builds every query and
    /// runs none.
    fn plan_filter(&self, tf: &TraceFilter, out: &mut Vec<Plan>) -> Result<()> {
        let fs = &self.fields;
        let fact_term = |v: String| Plan::Q(term(fs.tr_facts, &v));
        for (field, v) in [(fs.tr_id, &tf.trace_id), (fs.tr_user, &tf.user_id), (fs.tr_session, &tf.session_id), (fs.tr_name, &tf.name)] {
            if let Some(v) = v {
                out.push(Plan::Q(term(field, v)));
            }
        }
        out.extend(tf.tag.as_deref().map(|t| fact_term(fact::tag(t))));
        out.extend(tf.service.as_deref().map(|t| fact_term(fact::service(t))));
        out.extend(tf.environment.as_deref().map(|t| fact_term(fact::environment(t))));
        out.extend(tf.has_error.map(|e| Plan::Q(self.trace_has_error(e))));
        out.extend(time_range(fs.tr_started_at, tf.from, tf.to).map(Plan::Q));
        for (field, range) in [
            (fs.tr_span_count, tf.span_count),
            (fs.tr_error_count, tf.error_count),
            (fs.tr_input_tokens, tf.input_tokens),
            (fs.tr_output_tokens, tf.output_tokens),
            (fs.tr_total_tokens, tf.total_tokens),
            (fs.tr_cost_nanos, tf.cost_nanos),
            (fs.tr_duration_ms, tf.duration_ms),
        ] {
            out.extend(range.map(|r| Plan::Q(total_range(field, r))));
        }
        if let Some(root) = &tf.root {
            self.plan_root(root, out)?;
        }
        self.plan_spans(&tf.any_span, out)?;
        self.plan_scores(&tf.any_score, out);
        for c in &tf.and {
            self.plan_filter(c, out)?;
        }
        let node = |c: &TraceFilter| -> Result<Plan> {
            let mut all = Vec::new();
            self.plan_filter(c, &mut all)?;
            Ok(Plan::All(all))
        };
        if let Some(any) = &tf.or {
            out.push(Plan::Any(any.iter().map(node).collect::<Result<_>>()?));
        }
        if let Some(not) = &tf.not {
            out.push(Plan::Not(Box::new(node(not)?)));
        }
        Ok(())
    }

    fn trace_has_error(&self, e: bool) -> Box<dyn Query> {
        Box::new(TermQuery::new(Term::from_field_bool(self.fields.tr_has_error, e), IndexRecordOption::Basic))
    }

    /// "The trace has a span that meets `cond`", for each condition: from the summary when it can say, else a join.
    fn plan_spans(&self, conds: &[Filter], out: &mut Vec<Plan>) -> Result<()> {
        for cond in conds {
            match summary_fact(cond) {
                Some(p) => out.extend(self.fact_query(p).map(Plan::Q)),
                None => out.push(Plan::Spans(self.build(cond)?)),
            }
        }
        Ok(())
    }

    /// The summaries of the traces that have such a span. None: every trace has one.
    fn fact_query(&self, p: Planned) -> Option<Box<dyn Query>> {
        match p {
            Planned::Always => None,
            Planned::HasError => Some(self.trace_has_error(true)),
            Planned::Fact(v) => Some(term(self.fields.tr_facts, &v)),
            Planned::AnyOf(ps) => {
                let mut qs = Vec::with_capacity(ps.len());
                for p in ps {
                    qs.push(self.fact_query(p)?); // a branch that every trace meets: so is the `or`
                }
                Some(any_of(qs))
            }
        }
    }

    /// "The root span of the trace meets `root`". The summary has the root's name; anything else is a join.
    fn plan_root(&self, root: &Filter, out: &mut Vec<Plan>) -> Result<()> {
        let rest = Filter { name: None, ..root.clone() };
        if matches!(summary_fact(&rest), Some(Planned::Always)) {
            out.extend(root.name.as_deref().map(|n| Plan::Q(term(self.fields.tr_name, n))));
        } else {
            out.push(Plan::Root(self.build(root)?));
        }
        Ok(())
    }

    /// "The trace has a score that meets `cond`", for each condition: always a join (scores are few).
    fn plan_scores(&self, conds: &[ScoreFilter], out: &mut Vec<Plan>) {
        let fs = &self.fields;
        for sc in conds {
            let mut c = vec![term(fs.sc_name, &sc.name)];
            c.extend(sc.label.as_deref().map(|v| term(fs.sc_label, v)));
            c.extend(sc.source.as_deref().map(|v| term(fs.sc_source, v)));
            if sc.min.is_some() || sc.max.is_some() {
                // + 0.0 turns -0.0 into 0.0, as the writer does
                let b = |v: Option<f64>| v.map_or(Bound::Unbounded, |v| Bound::Included(Term::from_field_f64(fs.sc_value, v + 0.0)));
                c.push(Box::new(RangeQuery::new(b(sc.min), b(sc.max))));
            }
            out.push(Plan::Scores(Box::new(BooleanQuery::intersection(c))));
        }
    }

    /// Runs the joins of a plan and gives the query on the traces index; it matches summaries only. None: no trace
    /// matches (so the joins that were not run yet are not needed).
    fn resolve(&self, spans: &Searcher, s: &Searcher, plan: Plan) -> Result<Option<Box<dyn Query>>> {
        Ok(match plan {
            Plan::Q(q) => Some(q),
            Plan::Spans(q) => {
                let set = self.run(spans, &*q, &DistinctNum, true)?;
                (set.len > 0).then(|| Box::new(InNumSet(Arc::new(set))) as Box<dyn Query>)
            }
            Plan::Root(q) => self.root_join(spans, &*q)?,
            Plan::Scores(q) => {
                let ids = self.run(s, &*q, &DistinctStr(f::TRACE_ID), true)?;
                (!ids.is_empty()).then(|| self.in_ids(ids))
            }
            Plan::Any(parts) => {
                let mut qs = Vec::with_capacity(parts.len());
                for p in parts {
                    qs.extend(self.resolve(spans, s, p)?);
                }
                (!qs.is_empty()).then(|| any_of(qs))
            }
            Plan::Not(_) => self.resolve(spans, s, Plan::All(vec![plan]))?,
            Plan::All(parts) => {
                let (mut must, mut not, mut score_joins, mut rest) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
                // Span joins: the numbers of the traces that have a matching span. One bit set per condition, intersected.
                let mut nums: Option<NumSet> = None;
                for p in parts {
                    match p {
                        Plan::Q(q) => must.push(q),
                        Plan::Spans(q) => {
                            let set = self.run(spans, &*q, &DistinctNum, true)?;
                            let set = match nums {
                                None => set,
                                Some(prev) => prev.and(&set),
                            };
                            if set.len == 0 {
                                return Ok(None);
                            }
                            nums = Some(set);
                        }
                        Plan::Scores(q) => score_joins.push(q),
                        other => rest.push(other),
                    }
                }
                if let Some(nums) = nums {
                    must.push(Box::new(InNumSet(Arc::new(nums))));
                }
                // Score joins: the ids of the traces that have a matching score (scores are few). Intersect, smallest first.
                let mut ids: Option<HashSet<String>> = None;
                for q in score_joins {
                    let set = self.run(s, &*q, &DistinctStr(f::TRACE_ID), true)?;
                    let set: HashSet<String> = match ids {
                        None => set,
                        Some(prev) => {
                            let (small, big) = if prev.len() <= set.len() { (prev, set) } else { (set, prev) };
                            small.into_iter().filter(|t| big.contains(t)).collect()
                        }
                    };
                    if set.is_empty() {
                        return Ok(None);
                    }
                    ids = Some(set);
                }
                must.extend(ids.map(|ids| self.in_ids(ids)));
                for p in rest {
                    match p {
                        // "not (no trace)" leaves every trace
                        Plan::Not(p) => not.extend(self.resolve(spans, s, *p)?),
                        p => match self.resolve(spans, s, p)? {
                            Some(q) => must.push(q),
                            None => return Ok(None),
                        },
                    }
                }
                // The traces index has other documents too: "not" takes from the summaries.
                Some(all_of(must, not, self.of_type(DOC_TRACE)))
            }
        })
    }

    /// The summaries of these traces.
    fn in_ids(&self, ids: HashSet<String>) -> Box<dyn Query> {
        Box::new(TermSetQuery::new(ids.into_iter().map(|t| Term::from_field_text(self.fields.tr_id, &t))))
    }

    /// The summaries of the traces whose root span matches `q` (a query on the span index). None: no trace.
    ///
    /// The root is the one of the summary (trace.rs `summarize`): the earliest span with no parent; in a trace where
    /// every span has a parent, the earliest span; ties: the smaller span id.
    /// - A matching span with no parent, in a trace that has no other span with no parent, is the root. Nearly
    ///   every trace is like that; it costs a bit per trace and no id string.
    /// - For the other traces (several spans with no parent, or none) the matching spans with the earliest start
    ///   are kept by span id, and the summary's root span id says whether one of them is the root: one id string per
    ///   such trace and segment, on both sides.
    ///
    /// Two passes over span columns: the trace number of every span with no parent (about one per trace), then the
    /// trace number and the no-parent flag of every matching span.
    // ponytail: the first pass does not depend on the query: keep its two bit sets per commit if `root` queries show
    // up in profiles. A "the root is the only span with no parent" fact on the summary would end it (writer change).
    fn root_join(&self, spans: &Searcher, q: &dyn Query) -> Result<Option<Box<dyn Query>>> {
        let no_parent = TermQuery::new(Term::from_field_bool(self.fields.is_root, true), IndexRecordOption::Basic);
        let counts = self.run(spans, &no_parent, &RootCounts, true)?;
        let (sure, by_id) = self.run(spans, q, &RootCands(Arc::new(counts)), true)?;
        Ok(if !by_id.is_empty() {
            Some(Box::new(RootIn(Arc::new((sure, by_id)))))
        } else if sure.len > 0 {
            Some(Box::new(InNumSet(Arc::new(sure))))
        } else {
            None
        })
    }

    /// The previews of traces: trace id -> the first `n` characters of its (input, output). One rule for trace lists
    /// (`TraceQuery::preview_chars`) and for session rows:
    /// - input: of the root span. If that is empty, of the earliest span that has one (start, then span id).
    /// - output: of the root span. If that is empty, of the span that ended last among those that have one (ties:
    ///   the earlier start, then the smaller span id).
    ///
    /// The root is the summary's (trace.rs `summarize`): the earliest span with no parent, else the earliest span;
    /// ties: the smaller span id. `s` is the span index. A trace with no span in it has no entry.
    ///
    /// The spans of each trace are picked from columns; the doc store is read for the root only when the root has
    /// both texts. Span id strings are read only to break ties: reading one costs about as much as the rest of a
    /// span's columns.
    // ponytail: when no span of a trace has an input (or an output), every span of it is read from the doc store to
    // learn that. A "has input / has output" column on spans if it shows.
    pub(crate) fn trace_texts(&self, s: &Searcher, ids: &[&str], n: usize) -> Result<HashMap<String, (String, String)>> {
        // (address, is root, start, end, span id ordinal in its segment)
        type Row = (DocAddress, bool, i64, Option<i64>, Option<u64>);
        /// The first text that is not empty, in the order of `spans`; rows that tie (`same`) go by span id.
        fn first_text(
            spans: &[Row],
            same: impl Fn(&Row, &Row) -> bool,
            by_id: impl Fn(&[&Row]) -> Result<Vec<DocAddress>>,
            mut text: impl FnMut(DocAddress) -> Result<Option<String>>,
        ) -> Result<String> {
            for run in spans.chunk_by(|a, b| same(a, b)) {
                let order = if run.len() == 1 { vec![run[0].0] } else { by_id(&run.iter().collect::<Vec<_>>())? };
                for a in order {
                    if let Some(t) = text(a)? {
                        return Ok(t);
                    }
                }
            }
            Ok(String::new())
        }
        let fs = &self.fields;
        let mut ids: Vec<&str> = ids.to_vec();
        ids.sort_unstable(); // the term dictionary is read front to back
        ids.dedup();
        let mut of: HashMap<&str, Vec<Row>> = HashMap::new();
        let mut span_ids: HashMap<SegmentOrdinal, StrColumn> = HashMap::new();
        for (ord, seg) in s.segment_readers().iter().enumerate() {
            let ord = ord as SegmentOrdinal;
            let inv = seg.inverted_index(fs.trace_id)?;
            let mut cols = None; // opened only if this segment has one of the traces
            for id in &ids {
                let Some(info) = inv.terms().get(str::as_bytes(id))? else { continue };
                let mut postings = inv.read_postings_from_terminfo(&info, IndexRecordOption::Basic)?;
                let mut doc = postings.doc();
                while doc != TERMINATED {
                    if !seg.is_deleted(doc) {
                        let (root, start, end) = match &cols {
                            Some(c) => c,
                            None => {
                                let ff = seg.fast_fields();
                                span_ids.insert(ord, ff.str(f::SPAN_ID)?.expect("span_id column"));
                                cols.insert((ff.bool(f::IS_ROOT)?, ff.i64(f::STARTED_AT)?, ff.i64(f::ENDED_AT)?))
                            }
                        };
                        let sid = span_ids[&ord].term_ords(doc).next();
                        let row = (DocAddress::new(ord, doc), root.first(doc).unwrap_or(false), start.first(doc).unwrap_or(0), end.first(doc), sid);
                        of.entry(*id).or_default().push(row);
                    }
                    doc = postings.advance();
                }
            }
        }
        // Rows that tie on everything else, by span id (then by address: copies of one span).
        let by_id = |rows: &[&Row]| -> Result<Vec<DocAddress>> {
            let mut named = rows
                .iter()
                .map(|x| {
                    let mut id = String::new();
                    if let Some(o) = x.4 {
                        span_ids[&x.0.segment_ord].ord_to_str(o, &mut id)?;
                    }
                    Ok((id, x.0))
                })
                .collect::<Result<Vec<_>>>()?;
            named.sort();
            Ok(named.into_iter().map(|x| x.1).collect())
        };
        let mut out = HashMap::with_capacity(of.len());
        for (id, mut spans) in of {
            let mut docs: HashMap<DocAddress, TantivyDocument> = HashMap::new();
            // The preview of a stored text; None if the text is empty.
            let mut text = |a: DocAddress, field: Field| -> Result<Option<String>> {
                let d = match docs.entry(a) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => e.insert(s.doc(a)?),
                };
                let t = text_of(d, field);
                Ok((!t.is_empty()).then(|| preview(t, n)))
            };
            let roots: Vec<&Row> = spans.iter().filter(|x| x.1).collect();
            let pool: Vec<&Row> = if roots.is_empty() { spans.iter().collect() } else { roots };
            let first = pool.iter().map(|x| x.2).min();
            let tied: Vec<&Row> = pool.into_iter().filter(|x| Some(x.2) == first).collect();
            let root = match tied.as_slice() {
                [one] => one.0,
                many => by_id(many)?[0], // not empty: a trace is in `of` only with a span
            };
            let input = match text(root, fs.input)? {
                Some(t) => t,
                None => {
                    spans.sort_by_key(|x| x.2);
                    first_text(&spans, |a, b| a.2 == b.2, &by_id, |a| text(a, fs.input))?
                }
            };
            let output = match text(root, fs.output)? {
                Some(t) => t,
                None => {
                    // Spans that ended, latest end first, then earlier start, then smaller span id.
                    spans.retain(|x| x.3.is_some());
                    spans.sort_by(|a, b| b.3.cmp(&a.3).then(a.2.cmp(&b.2)));
                    first_text(&spans, |a, b| (a.3, a.2) == (b.3, b.2), &by_id, |a| text(a, fs.output))?
                }
            };
            out.insert(id.to_string(), (input, output));
        }
        Ok(out)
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
    /// of the time range that are not whole hours. The filter may be a tree (`and`, `or`, `not`) when the filters
    /// in it have `kind` and `model` only. Anything else visits every matching span.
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
                let mut g = self.run(&ts, &*self.rollup_query(filter, plan.hours)?, &rows, true)?;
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
            // A phrase is one part. Words: each part between spaces is a phrase of its own (see `Text`).
            let (raw, parts): (&str, Vec<&str>) = match text {
                Text::Words(t) => (t, t.split_whitespace().collect()),
                Text::Phrase(t) => (t, vec![t]),
            };
            let before = must.len();
            for part in parts {
                let words = self.tokenize(part)?; // (position, word): dropped long words leave a gap in positions
                let in_either = |make: &dyn Fn(Field) -> Box<dyn Query>| -> Box<dyn Query> {
                    Box::new(BooleanQuery::union(vec![make(fs.input), make(fs.output)]))
                };
                match &words[..] {
                    [] => {}
                    [(_, w)] => must.push(in_either(&|fld| term(fld, w))),
                    [(first, _), ..] => must.push(in_either(&|fld| {
                        Box::new(PhraseQuery::new_with_offset(
                            words.iter().map(|(pos, w)| (pos - first, Term::from_field_text(fld, w))).collect(),
                        ))
                    })),
                }
            }
            if must.len() == before {
                return Err(Error::InvalidQuery(format!("text {raw:?} has no searchable words")));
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
        for c in &fl.and {
            must.push(self.build(c)?);
        }
        if let Some(any) = &fl.or {
            must.push(any_of(any.iter().map(|c| self.build(c)).collect::<Result<_>>()?));
        }
        let not = fl.not.as_deref().map(|n| self.build(n)).transpose()?;
        // The span index holds spans only: "not" takes from all of its documents.
        Ok(all_of(must, not.into_iter().collect(), Box::new(AllQuery)))
    }

    /// The saved-sum rows of whole hours `[lo, hi)` that match the kind and model conditions of `fl`
    /// (`sums_answer`). A row has the `kind` and `model` fields of its spans, and every span of a row has that kind
    /// and that model: the filter's own query (without its time range) picks the rows whose spans it matches.
    fn rollup_query(&self, fl: &Filter, (lo, hi): (i64, i64)) -> Result<Box<dyn Query>> {
        let fs = &self.fields;
        let mut must: Vec<Box<dyn Query>> = vec![self.of_type(DOC_ROLLUP)];
        must.extend(fl.kind.as_deref().map(|k| term(fs.kind, k)));
        must.extend(fl.model.as_deref().map(|m| term(fs.model, m)));
        if !fl.and.is_empty() || fl.or.is_some() || fl.not.is_some() {
            must.push(self.build(&Filter { and: fl.and.clone(), or: fl.or.clone(), not: fl.not.clone(), ..Default::default() })?);
        }
        must.push(Box::new(RangeQuery::new(
            Bound::Included(Term::from_field_i64(fs.ru_hour, lo)),
            Bound::Excluded(Term::from_field_i64(fs.ru_hour, hi)),
        )));
        Ok(Box::new(BooleanQuery::intersection(must)))
    }

    pub(crate) fn of_type(&self, doc_type: u64) -> Box<dyn Query> {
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

pub(crate) fn term(field: Field, v: &str) -> Box<dyn Query> {
    Box::new(TermQuery::new(Term::from_field_text(field, v), IndexRecordOption::Basic))
}

/// from <= value < to
pub(crate) fn time_range(field: Field, from: Option<i64>, to: Option<i64>) -> Option<Box<dyn Query>> {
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

/// The summaries whose total `field` is in the range. The field is a column with no terms: a pass over the column of
/// each segment (Tantivy skips a segment whose smallest and largest value are both outside the range). A summary
/// with no value is never matched: the lower end is always given, because Tantivy takes a range with no end at all
/// as "every document".
fn total_range(field: Field, r: NumRange) -> Box<dyn Query> {
    let hi = r.max.map_or(Bound::Unbounded, |m| Bound::Included(Term::from_field_u64(field, m)));
    Box::new(FastFieldRangeQuery::new(Bound::Included(Term::from_field_u64(field, r.min.unwrap_or(0))), hi))
}

/// The documents that match at least one of the queries. No query: no document.
fn any_of(mut qs: Vec<Box<dyn Query>>) -> Box<dyn Query> {
    match qs.len() {
        0 => Box::new(EmptyQuery),
        1 => qs.pop().unwrap(),
        _ => Box::new(BooleanQuery::union(qs)),
    }
}

/// The documents that match every query of `must` and no query of `not`. `all`: every document that may match; it
/// stands in for an empty `must` (Tantivy gives nothing for a query of only "not").
fn all_of(mut must: Vec<Box<dyn Query>>, not: Vec<Box<dyn Query>>, all: Box<dyn Query>) -> Box<dyn Query> {
    if must.is_empty() {
        must.push(all);
    }
    if must.len() == 1 && not.is_empty() {
        return must.pop().unwrap();
    }
    let must = must.into_iter().map(|q| (Occur::Must, q));
    Box::new(BooleanQuery::new(must.chain(not.into_iter().map(|q| (Occur::MustNot, q))).collect()))
}

/// An aggregate that saved sums can answer: whole hours `[lo, hi)` (hour numbers) from the rows, and the rest of
/// the time range (ms, at most two pieces shorter than an hour) from the spans.
struct RollupPlan {
    hours: (i64, i64),
    edges: Vec<(i64, i64)>,
}

/// The saved sums can answer the filter: it has conditions on `kind` and `model` only, also in its `and`, `or` and
/// `not`, and a time range at most at the top (the whole hours of that one range are read from the rows).
fn sums_answer(fl: &Filter, top: bool) -> bool {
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
        || !fl.attributes.is_empty()
        || !top && (fl.from.is_some() || fl.to.is_some());
    !other && fl.and.iter().chain(fl.or.iter().flatten()).chain(fl.not.as_deref()).all(|c| sums_answer(c, false))
}

fn rollup_plan(fl: &Filter, g: GroupBy) -> Option<RollupPlan> {
    let other = !sums_answer(fl, true);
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

/// One node of a trace query: what must hold, before the joins are run.
enum Plan {
    /// A query on the summaries. No join.
    Q(Box<dyn Query>),
    /// The traces with a span that matches this query on the span index.
    Spans(Box<dyn Query>),
    /// The traces whose root span matches this query on the span index.
    Root(Box<dyn Query>),
    /// The traces with a score that matches this query on the traces index.
    Scores(Box<dyn Query>),
    All(Vec<Plan>),
    Any(Vec<Plan>),
    Not(Box<Plan>),
}

/// How the summary answers "the trace has a span that meets this condition".
enum Planned {
    /// Every trace has such a span.
    Always,
    /// The trace summary's has-error flag.
    HasError,
    /// One fact term on the trace summary.
    Fact(String),
    /// One of these holds.
    AnyOf(Vec<Planned>),
}

/// A summary holds one fact per span and per supported combination of fields (trace.rs). A condition is answered
/// from the summary only when it is exactly one of those combinations: a fact per field would be wrong, because
/// `kind = tool AND model = x` must hold on ONE span. None: find the spans, then their traces (a join).
///
/// `or` alone is one answer per branch: "a span meets a or b" is "a span meets a, or a span meets b". That is not
/// so for `and` (both on one span) and for `not` ("a span that is not a tool call" is not "no tool call").
fn summary_fact(fl: &Filter) -> Option<Planned> {
    let on_span_only = fl.text.is_some()
        || fl.trace_id.is_some()
        || fl.user_id.is_some()
        || fl.session_id.is_some()
        || fl.from.is_some()
        || fl.to.is_some()
        || fl.root_only
        || !fl.attributes.is_empty()
        || !fl.and.is_empty()
        || fl.not.is_some();
    if on_span_only {
        return None;
    }
    fn s(v: &Option<String>) -> Option<&str> {
        v.as_deref()
    }
    let fields = (s(&fl.kind), s(&fl.model), s(&fl.name), fl.has_error, s(&fl.tag), s(&fl.service), s(&fl.environment));
    if let Some(any) = &fl.or {
        if fields != (None, None, None, None, None, None, None) {
            return None; // the other condition and a branch must hold on one span
        }
        return any.iter().map(summary_fact).collect::<Option<Vec<_>>>().map(Planned::AnyOf);
    }
    Some(match fields {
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
        _ => return None,
    })
}

/// The summary columns of one segment.
pub(crate) struct TraceColumns {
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
    pub(crate) fn open(seg: &SegmentReader) -> Result<TraceColumns> {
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

    pub(crate) fn trace_ref(&self, trace_id: String, started_at: i64, doc: DocId) -> Result<TraceRef> {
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
            input_preview: None,
            output_preview: None,
        })
    }
}

/// A row of a sorted list: its sort key (time, id, id2) and where it is.
pub(crate) struct Hit {
    pub time: i64,
    pub id: String,
    /// The second id of the key (spans: the trace id); "" when the first is unique (traces).
    pub id2: String,
    pub addr: DocAddress,
}

/// The `Pos::list` of each list: a cursor of one is refused by the others.
const LIST_SPANS: &str = "spans";
pub(crate) const LIST_TRACES: &str = "traces";
pub(crate) const LIST_SESSIONS: &str = "sessions";

/// What a cursor holds: a position in a sorted list, after the first `n` rows with the key (time, id, id2). Rows
/// with one key are copies of one span (`write` twice); `n` counts those already returned, so a page may end
/// between them. Encoded as base64url of JSON: callers must not read it.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pos {
    list: String,
    sort: Sort,
    time: i64,
    id: String,
    id2: String,
    n: u64,
}

impl Pos {
    fn encode(&self) -> String {
        use base64::Engine;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(self).expect("a cursor is plain JSON"))
    }

    pub(crate) fn decode(c: &str, list: &str, sort: Sort) -> Result<Pos> {
        use base64::Engine;
        let bad = || Error::InvalidQuery("cursor is not valid: give back the nextCursor of a page unchanged".into());
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(c).map_err(|_| bad())?;
        let p: Pos = serde_json::from_slice(&bytes).map_err(|_| bad())?;
        if p.list != list {
            return Err(Error::InvalidQuery(format!("cursor is from the list of {}, not of {list}", p.list)));
        }
        if p.sort != sort {
            let name = |s: Sort| if s == Sort::Newest { "newest" } else { "oldest" };
            return Err(Error::InvalidQuery(format!("cursor is for sort {}, the query has sort {}", name(p.sort), name(sort))));
        }
        Ok(p)
    }

    fn is(&self, h: &Hit) -> bool {
        (self.time, self.id.as_str(), self.id2.as_str()) == (h.time, h.id.as_str(), h.id2.as_str())
    }
}

/// The first `n` characters (Unicode scalar values) of `s`.
fn preview(s: &str, n: usize) -> String {
    s.char_indices().nth(n).map_or(s, |(i, _)| &s[..i]).to_string()
}

/// A stored text field of a span document ("" if absent).
fn text_of(d: &TantivyDocument, field: Field) -> &str {
    d.get_first(field).and_then(|v| v.as_str()).unwrap_or("")
}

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

    /// Count of all matches and one page of them by (time, id ascending), in one pass over the matches: the rows
    /// right after `after` (the decoded cursor; None: the first page) and the cursor of the next page of `list`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn count_and_page(
        &self,
        s: &Searcher,
        q: &dyn Query,
        time_field: &'static str,
        id_field: &'static str,
        list: &'static str,
        sort: Sort,
        limit: usize,
        after: Option<Pos>,
    ) -> Result<(u64, Vec<Hit>, Option<String>)> {
        let c = TopByTime::new(s, time_field, id_field, None, sort, limit, after);
        let (count, top) = self.top_by_time(s, q, &c, true)?;
        let (top, next) = c.page(c.finish(s, top)?, list, limit);
        Ok((count, top, next))
    }

    /// The candidates of a list sorted by time, and the count of all matches when `count` is set.
    ///
    /// The segments are visited from the one that can hold the best time for this sort (newest first: the segment
    /// with the newest document). The visit stops when `c.limit` candidates are kept and the worst of them is
    /// better than every time a segment left can hold; a segment's time range is in the header of its time column.
    /// With segments in time order (merge.rs) a list of the newest rows reads the newest segments only, however
    /// big the store is. A segment that lies wholly before the cursor is not visited either. For the count, the
    /// matches of the segments that were not visited are counted without their columns.
    ///
    /// Rounds: first the best segment with every segment that overlaps it in time (none of them can rule out
    /// another), then twice as many each time. When all segments overlap (data written in no time order), the
    /// first round is all of them, on all threads, as a plain search does.
    fn top_by_time(&self, s: &Searcher, q: &dyn Query, c: &TopByTime, count: bool) -> Result<(u64, Vec<Cand>)> {
        let weight = q.weight(EnableScoring::disabled_from_searcher(s))?;
        // (best rank, worst rank, segment): the ranks that a document of the segment can have (bigger is better).
        // A segment with no value in the time column has no document of this list (every span, summary and
        // session row has its time): it is only counted. In the traces index that is a commit of late scores.
        let mut order: Vec<(i64, i64, SegmentOrdinal)> = Vec::with_capacity(s.segment_readers().len());
        let mut no_rows: Vec<(i64, i64, SegmentOrdinal)> = vec![];
        for (ord, seg) in s.segment_readers().iter().enumerate() {
            let col = seg.fast_fields().i64(c.time_field)?;
            if col.values.num_vals() == 0 {
                no_rows.push((0, 0, ord as SegmentOrdinal));
            } else {
                let (lo, hi) = (col.min_value(), col.max_value());
                order.push(if c.newest { (hi, lo, ord as SegmentOrdinal) } else { (!lo, !hi, ord as SegmentOrdinal) });
            }
        }
        order.sort_unstable_by_key(|x| Reverse((x.0, x.2)));
        let cursor = c.after.as_ref().map(|p| if c.newest { p.time } else { !p.time });
        let parallel = s.segment_readers().len() >= 2 && s.num_docs() >= 50_000; // as `run`
        let each = |part: &[(i64, i64, SegmentOrdinal)], f: &(dyn Fn(&(i64, i64, SegmentOrdinal)) -> tantivy::Result<(u64, Vec<Cand>)> + Sync)| {
            if parallel && part.len() > 1 {
                self.executor.map(f, part.iter())
            } else {
                part.iter().map(f).collect()
            }
        };
        let visit = |&(_, worst, ord): &(i64, i64, SegmentOrdinal)| -> tantivy::Result<(u64, Vec<Cand>)> {
            let seg = s.segment_reader(ord);
            if cursor.is_some_and(|at| worst > at) {
                // every document of it is before the cursor
                return Ok((if count { weight.count(seg)? as u64 } else { 0 }, vec![]));
            }
            if count {
                let (n, cands) = (Count, c.clone()).collect_segment(weight.as_ref(), ord, seg)?;
                Ok((n as u64, cands))
            } else {
                Ok((0, c.collect_segment(weight.as_ref(), ord, seg)?))
            }
        };
        let (mut n, mut cands, mut kept): (u64, Vec<Cand>, Vec<i64>) = (0, vec![], vec![]);
        let (mut i, mut step) = (0, order.iter().take_while(|x| x.0 >= order[0].1).count().max(1));
        while c.limit > 0 && i < order.len() {
            // Strictly better: documents with the time of the worst one kept are ordered by their ids.
            if kept.len() >= c.limit && order[i].0 < kept[c.limit - 1] {
                break;
            }
            let part = &order[i..(i + step).min(order.len())];
            for (k, v) in each(part, &visit)? {
                n += k;
                kept.extend(v.iter().map(|x| x.0));
                cands.extend(v);
            }
            kept.sort_unstable_by(|a, b| b.cmp(a));
            kept.truncate(c.limit);
            (i, step) = (i + part.len(), step * 2);
        }
        if count {
            let only_count = |&(_, _, ord): &(i64, i64, SegmentOrdinal)| -> tantivy::Result<(u64, Vec<Cand>)> { Ok((weight.count(s.segment_reader(ord))? as u64, vec![])) };
            n += each(&order[i..], &only_count)?.iter().map(|x| x.0).sum::<u64>();
            n += each(&no_rows, &only_count)?.iter().map(|x| x.0).sum::<u64>();
        }
        Ok((n, cands))
    }
}

/// The best `limit` documents by time, ties by id ascending, then by id2 ascending; with `after`, only the
/// documents at or after that position.
///
/// Inside a segment, ids are compared by their ordinal in the id column (ordinals are in id order), so no id
/// string is read while collecting. Strings are read at the end, only for the documents that are returned and
/// for ties at the cut. Reading an id string costs a dictionary lookup; doing it per segment made a query cost
/// 0.2 ms for every segment in the store. The cursor is found in each segment's id dictionaries once.
#[derive(Clone)]
struct TopByTime {
    time_field: &'static str,
    id_field: &'static str,
    id2_field: Option<&'static str>,
    newest: bool,
    /// Rows to collect: the page, the rows with the cursor's key that were returned already, and one more (is
    /// there a next page?). At most the number of documents. 0: collect nothing.
    limit: usize,
    after: Option<Arc<Pos>>,
}

/// (rank key, !id ordinal, !id2 ordinal, doc): bigger is better. The rank key is the time, or !time for oldest-first.
type Cand = (i64, u64, u64, DocAddress);

/// A cursor in one segment: its rank key and where its ids sort among the segment's ids.
struct SegPos {
    rank: i64,
    id: (u64, bool),
    id2: (u64, bool),
}

/// Where `id` sorts among the terms of a column: (the ordinal of the first term >= id, whether that term is id).
fn position(col: &StrColumn, id: &str) -> std::io::Result<(u64, bool)> {
    Ok(match col.dictionary().term_ord_or_next(id)? {
        TermOrdHit::Exact(o) => (o, true),
        TermOrdHit::Next(o) => (o, false),
    })
}

/// A document's id ordinal against a cursor's id `(first ord >= id, exact)`.
fn cmp_pos(ord: u64, (lo, exact): (u64, bool)) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    if ord < lo {
        Less
    } else if ord == lo && exact {
        Equal
    } else {
        Greater
    }
}

impl SegPos {
    /// The document is at the cursor's key or after it in the order.
    fn keeps(&self, rank: i64, o1: u64, o2: u64) -> bool {
        use std::cmp::Ordering::*;
        match rank.cmp(&self.rank) {
            Greater => false,
            Less => true,
            Equal => match cmp_pos(o1, self.id) {
                Less => false,
                Greater => true,
                Equal => cmp_pos(o2, self.id2) != Less,
            },
        }
    }
}

struct TopByTimeSeg {
    seg: SegmentOrdinal,
    time: Column<i64>,
    ids: Column<u64>,
    ids2: Option<Column<u64>>,
    newest: bool,
    limit: usize,
    after: Option<SegPos>,
    heap: BinaryHeap<Reverse<(i64, u64, u64, DocId)>>,
}

impl Collector for TopByTime {
    type Fruit = Vec<Cand>;
    type Child = TopByTimeSeg;
    fn for_segment(&self, seg_ord: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<TopByTimeSeg> {
        let ff = seg.fast_fields();
        let col = |name: &str| ff.str(name).map(|c| c.unwrap_or_else(|| panic!("{name} has no fast column")));
        let ids = col(self.id_field)?;
        let ids2 = self.id2_field.map(col).transpose()?;
        let after = match &self.after {
            None => None,
            Some(p) => Some(SegPos {
                rank: if self.newest { p.time } else { !p.time },
                id: position(&ids, &p.id)?,
                id2: ids2.as_ref().map_or(Ok((0, true)), |c| position(c, &p.id2))?,
            }),
        };
        Ok(TopByTimeSeg {
            seg: seg_ord,
            time: ff.i64(self.time_field)?,
            ids: ids.ords().clone(),
            ids2: ids2.map(|c| c.ords().clone()),
            newest: self.newest,
            limit: self.limit,
            after,
            heap: BinaryHeap::new(),
        })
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
        let rank = if self.newest { t } else { !t };
        // Most documents lose on the time alone: once the heap is full, a time worse than its worst is out, and so
        // is a time before the cursor. Their id ordinals are not read. (Reading them for every match cost 20% of
        // the newest-spans list and 23% of the newest-traces list at 10 M spans, F27.)
        let full = self.heap.len() >= self.limit;
        if full && self.heap.peek().is_some_and(|worst| rank < worst.0 .0) || self.after.as_ref().is_some_and(|p| rank > p.rank) {
            return;
        }
        let o1 = self.ids.first(doc).unwrap_or(0);
        let o2 = self.ids2.as_ref().map_or(0, |c| c.first(doc).unwrap_or(0));
        if self.after.as_ref().is_some_and(|p| !p.keeps(rank, o1, o2)) {
            return;
        }
        let key = (rank, !o1, !o2, doc);
        if !full {
            self.heap.push(Reverse(key));
        } else if key > self.heap.peek().unwrap().0 {
            self.heap.pop();
            self.heap.push(Reverse(key));
        }
    }
    fn harvest(self) -> Vec<Cand> {
        self.heap.into_iter().map(|Reverse((k, o1, o2, doc))| (k, o1, o2, DocAddress::new(self.seg, doc))).collect()
    }
}

impl TopByTime {
    fn new(
        s: &Searcher,
        time_field: &'static str,
        id_field: &'static str,
        id2_field: Option<&'static str>,
        sort: Sort,
        page: usize,
        after: Option<Pos>,
    ) -> TopByTime {
        let skip = after.as_ref().map_or(0, |p| usize::try_from(p.n).unwrap_or(usize::MAX));
        let limit = if page == 0 { 0 } else { page.saturating_add(skip).saturating_add(1).min(s.num_docs() as usize) };
        TopByTime { time_field, id_field, id2_field, newest: sort == Sort::Newest, limit, after: after.map(Arc::new) }
    }

    /// Candidates of all segments -> the best `limit` hits, in order.
    fn finish(&self, s: &Searcher, mut cands: Vec<Cand>) -> Result<Vec<Hit>> {
        // Everything strictly better than the time at the cut is in. Ties at the cut are decided by the ids.
        cands.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        if cands.len() > self.limit {
            let cut = cands[self.limit - 1].0;
            cands.retain(|c| c.0 >= cut);
        }
        let mut cols: HashMap<SegmentOrdinal, (StrColumn, Option<StrColumn>)> = HashMap::new();
        let mut hits = cands
            .into_iter()
            .map(|(k, inv1, inv2, addr)| {
                let (c1, c2) = match cols.entry(addr.segment_ord) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        let ff = s.segment_reader(addr.segment_ord).fast_fields();
                        let c1 = ff.str(self.id_field)?.expect("id column was open while collecting");
                        let c2 = self.id2_field.map(|f| ff.str(f)).transpose()?.flatten();
                        e.insert((c1, c2))
                    }
                };
                let (mut id, mut id2) = (String::new(), String::new());
                c1.ord_to_str(!inv1, &mut id)?;
                if let Some(c2) = c2 {
                    c2.ord_to_str(!inv2, &mut id2)?;
                }
                Ok(Hit { time: if self.newest { k } else { !k }, id, id2, addr })
            })
            .collect::<Result<Vec<Hit>>>()?;
        let newest = self.newest;
        hits.sort_unstable_by(|a, b| {
            (if newest { b.time.cmp(&a.time) } else { a.time.cmp(&b.time) }).then_with(|| (&a.id, &a.id2).cmp(&(&b.id, &b.id2)))
        });
        hits.truncate(self.limit);
        Ok(hits)
    }

    /// The sorted hits from the cursor on -> the rows of the page (at most `page`) and the cursor of the next.
    fn page(&self, mut hits: Vec<Hit>, list: &str, page: usize) -> (Vec<Hit>, Option<String>) {
        if let Some(p) = &self.after {
            // the rows with the cursor's key that the pages before returned
            let skip = hits.iter().take(usize::try_from(p.n).unwrap_or(usize::MAX)).take_while(|h| p.is(h)).count();
            hits.drain(..skip);
        }
        let more = hits.len() > page;
        hits.truncate(page);
        let next = match hits.last() {
            Some(last) if more => {
                let same = hits.iter().rev().take_while(|h| (h.time, &h.id, &h.id2) == (last.time, &last.id, &last.id2)).count();
                let before = match &self.after {
                    Some(p) if same == hits.len() && p.is(last) => p.n, // the whole page is more copies of the cursor's row
                    _ => 0,
                };
                let sort = if self.newest { Sort::Newest } else { Sort::Oldest };
                let p = Pos { list: list.into(), sort, time: last.time, id: last.id.clone(), id2: last.id2.clone(), n: before + same as u64 };
                Some(p.encode())
            }
            _ => None,
        };
        (hits, next)
    }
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
#[derive(Clone, Debug, Default)]
struct NumSet {
    words: Vec<u64>,
    len: u64,
}

impl NumSet {
    fn contains(&self, n: u64) -> bool {
        self.words.get((n >> 6) as usize).is_some_and(|w| w >> (n & 63) & 1 == 1)
    }

    /// Adds `n`. False: it was in the set.
    fn insert(&mut self, n: u64) -> bool {
        let (w, bit) = ((n >> 6) as usize, 1u64 << (n & 63));
        if w >= self.words.len() {
            self.words.resize(w + 1, 0);
        }
        let new = self.words[w] & bit == 0;
        self.words[w] |= bit;
        self.len += u64::from(new);
        new
    }

    fn or(mut self, other: &NumSet) -> NumSet {
        if self.words.len() < other.words.len() {
            self.words.resize(other.words.len(), 0);
        }
        for (a, b) in self.words.iter_mut().zip(&other.words) {
            *a |= b;
        }
        self.len = self.words.iter().map(|w| w.count_ones() as u64).sum();
        self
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

/// Over the spans with no parent: the numbers of the traces that have such a span, and of those that have two or
/// more (copies of one span count: `write` twice).
struct RootCounts;
struct RootCountsSeg(Column<u64>, NumSet, NumSet);

impl Collector for RootCounts {
    type Fruit = (NumSet, NumSet);
    type Child = RootCountsSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<RootCountsSeg> {
        Ok(RootCountsSeg(seg.fast_fields().u64(f::TRACE_NUM)?, NumSet::default(), NumSet::default()))
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<(NumSet, NumSet)>) -> tantivy::Result<(NumSet, NumSet)> {
        let (mut one, mut two) = (NumSet::default(), NumSet::default());
        for (a, b) in fruits {
            two = two.or(&b).or(&a.clone().and(&one)); // one such span in this segment and one in another
            one = one.or(&a);
        }
        Ok((one, two))
    }
}

impl SegmentCollector for RootCountsSeg {
    type Fruit = (NumSet, NumSet);
    fn collect(&mut self, doc: DocId, _: Relevance) {
        if let Some(n) = self.0.first(doc) {
            if !self.1.insert(n) {
                self.2.insert(n);
            }
        }
    }
    fn harvest(self) -> (NumSet, NumSet) {
        (self.1, self.2)
    }
}

/// Of the matching spans, those that can be the root of their trace (`Store::root_join`), given `RootCounts`:
/// - `sure`, a set of trace numbers: the span has no parent and its trace has no other such span. It is the root.
/// - by id, trace number -> span ids: the trace has several spans with no parent (the earliest is the root), or
///   none (its earliest span is the root). Of the matching spans of such a trace that can be the root, those with
///   the earliest start; the summary's root span id says whether one of them is the root.
struct RootCands(Arc<(NumSet, NumSet)>);

struct RootCandsSeg {
    counts: Arc<(NumSet, NumSet)>,
    num: Column<u64>,
    no_parent: Column<bool>,
    start: Column<i64>,
    ids: StrColumn,
    sure: Vec<u64>,
    /// trace number -> (the earliest start, the span id ordinals of the spans with that start)
    first: HashMap<u64, (i64, Vec<u64>)>,
}

impl Collector for RootCands {
    type Fruit = (NumSet, HashMap<u64, Vec<String>>);
    type Child = RootCandsSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<RootCandsSeg> {
        let ff = seg.fast_fields();
        Ok(RootCandsSeg {
            counts: self.0.clone(),
            num: ff.u64(f::TRACE_NUM)?,
            no_parent: ff.bool(f::IS_ROOT)?,
            start: ff.i64(f::STARTED_AT)?,
            ids: ff.str(f::SPAN_ID)?.expect("span_id column"),
            sure: Vec::new(),
            first: HashMap::new(),
        })
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<(Vec<u64>, Vec<(u64, i64, Vec<String>)>)>) -> tantivy::Result<Self::Fruit> {
        let mut sure = NumSet::default();
        let mut first: HashMap<u64, (i64, Vec<String>)> = HashMap::new();
        for (nums, cands) in fruits {
            for n in nums {
                sure.insert(n);
            }
            // The earliest over all segments.
            for (n, t, ids) in cands {
                match first.entry(n) {
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert((t, ids));
                    }
                    std::collections::hash_map::Entry::Occupied(mut e) => {
                        let cur = e.get_mut();
                        match t.cmp(&cur.0) {
                            std::cmp::Ordering::Less => *cur = (t, ids),
                            std::cmp::Ordering::Equal => cur.1.extend(ids),
                            std::cmp::Ordering::Greater => {}
                        }
                    }
                }
            }
        }
        Ok((sure, first.into_iter().map(|(n, (_, ids))| (n, ids)).collect()))
    }
}

impl SegmentCollector for RootCandsSeg {
    type Fruit = (Vec<u64>, Vec<(u64, i64, Vec<String>)>);
    fn collect(&mut self, doc: DocId, _: Relevance) {
        let Some(n) = self.num.first(doc) else { return };
        let no_parent = self.no_parent.first(doc).unwrap_or(false);
        let (one, two) = &*self.counts;
        if no_parent && !two.contains(n) {
            if self.sure.last() != Some(&n) {
                self.sure.push(n);
            }
        } else if no_parent || !one.contains(n) {
            // One of several spans with no parent, or a span of a trace where every span has a parent.
            let (Some(t), Some(ord)) = (self.start.first(doc), self.ids.term_ords(doc).next()) else { return };
            let e = self.first.entry(n).or_insert((t, vec![]));
            match t.cmp(&e.0) {
                std::cmp::Ordering::Less => *e = (t, vec![ord]),
                std::cmp::Ordering::Equal => e.1.push(ord),
                std::cmp::Ordering::Greater => {}
            }
        }
    }
    fn harvest(self) -> Self::Fruit {
        // Ordinals are per segment: turn them into strings here, in one pass over the dictionary.
        let mut ords: Vec<u64> = self.first.values().flat_map(|(_, o)| o.iter().copied()).collect();
        ords.sort_unstable();
        ords.dedup();
        let names = ords_to_strings(&self.ids, &ords);
        let name = |o: &u64| names[ords.binary_search(o).expect("collected above")].clone();
        (self.sure, self.first.into_iter().map(|(n, (t, os))| (n, t, os.iter().map(name).collect())).collect())
    }
}

/// Summaries whose root span was found by `RootCands`: the trace number is in the set, or the root span id is one of
/// the ids kept for the trace number.
#[derive(Clone, Debug)]
struct RootIn(Arc<(NumSet, HashMap<u64, Vec<String>>)>);

impl Query for RootIn {
    fn weight(&self, _: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        Ok(Box::new(self.clone()))
    }
}

impl Weight for RootIn {
    fn scorer(&self, seg: &SegmentReader, boost: Relevance) -> tantivy::Result<Box<dyn Scorer>> {
        let ff = seg.fast_fields();
        let (nums, roots) = (ff.u64(f::TRACE_NUM)?, ff.str(f::TR_ROOT_SPAN_ID)?);
        let (sure, by_id) = &*self.0;
        let mut docs = BitSet::with_max_value(seg.max_doc());
        let mut id = String::new();
        for doc in 0..seg.max_doc() {
            let Some(n) = nums.first(doc) else { continue };
            let mut is_root = sure.contains(n);
            if let (false, Some(ids), Some(roots)) = (is_root, by_id.get(&n), &roots) {
                if let Some(ord) = roots.term_ords(doc).next() {
                    id.clear();
                    roots.ord_to_str(ord, &mut id)?;
                    is_root = ids.contains(&id);
                }
            }
            if is_root {
                docs.insert(doc);
            }
        }
        Ok(Box::new(ConstScorer::new(BitSetDocSet::from(docs), boost)))
    }

    fn explain(&self, seg: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        match self.scorer(seg, 1.0)?.seek(doc) == doc {
            true => Ok(Explanation::new("root span found", 1.0)),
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
