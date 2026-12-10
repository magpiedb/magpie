//! Queries: search, count, get_trace, find_traces, aggregate. Each maps to benchmark queries (`bench/SPEC.md`).

use std::borrow::Cow;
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
use tantivy::schema::{Field, IndexRecordOption, Type, Value as _, ValueBytes};
use tantivy::{BitSet, DocAddress, DocId, DocSet, Searcher, SegmentOrdinal, SegmentReader, TantivyDocument, Term, TERMINATED};

use crate::percentile::{nearest_rank, Sketch};
use crate::rollup::HOUR_MS;
use crate::span::{f, Fields, DOC_ROLLUP, DOC_SCORE, DOC_TRACE};
use crate::store::{column_text, testing};
use crate::export::{least_copy, order_copies, stored_fact};
use crate::owners::{Counts, Texts, CALL_CACHE};
use crate::trace::{fact, fact_cmp, kept_texts, preview, Tie, KEPT_PREVIEW_CHARS};
use crate::{Error, Result, Score, Span, Store};

/// Relevance score of a hit. Never used: results are sorted by time.
type Relevance = tantivy::Score;

// JSON: every query type and result below has one JSON shape, used by the Node package, the server and every later
// binding: camelCase field names, unknown fields refused, `null` the same as a missing field. Shared examples with
// their answers: testdata/query-examples.json.

/// `limit` of a search, trace or session query when the JSON leaves it out or sends `null`, and in the Rust
/// `Default` of these queries (ANU-93: it was 0 there, so `..Default::default()` gave the count and no rows).
pub const DEFAULT_LIMIT: usize = 50;

pub(crate) fn default_limit() -> usize {
    DEFAULT_LIMIT
}

/// Serde: a sum that is 0 is left out of the JSON (the sums that came with ANU-43, so that answers without them
/// keep their shape).
pub(crate) fn is_zero(n: &u64) -> bool {
    *n == 0
}

pub(crate) fn limit_or_default<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<usize, D::Error> {
    Ok(Option::<usize>::deserialize(d)?.unwrap_or(DEFAULT_LIMIT))
}

/// A filter that enters the engine, for the count of its levels (`check_levels`).
#[derive(Clone, Copy)]
pub(crate) enum Levels<'a> {
    Span(&'a Filter),
    Trace(&'a TraceFilter),
}

/// The depth rule of a filter (`json::MAX_FILTER_DEPTH`, D107), the SAME for a query and for a delete: each `and`,
/// `or`, `not` and each span condition of a trace filter (`root`, `any_span`) is one level deeper than the filter
/// it is in, and a list or an object in a value of `attributes` counts on from there. At most 32 levels.
///
/// `tops`: the filters of the call with the level of each (0: the filter of a query or a delete; 1: a span
/// condition of a trace query). `what`: the start of the error text.
///
/// Counted on the typed value with a work list, never by a call of itself and never on the JSON of the filter:
/// this runs BEFORE everything that calls itself for each level (a `clone`, a serializer, the build of the
/// query), so a filter of any depth gets this error and no stack overflow. Every public call that takes a filter
/// asks it first.
pub(crate) fn check_levels<'a>(tops: impl IntoIterator<Item = (Levels<'a>, usize)>, what: &str) -> Result<()> {
    let max = crate::json::MAX_FILTER_DEPTH;
    let mut todo: Vec<(Levels, usize)> = tops.into_iter().collect();
    while let Some((node, level)) = todo.pop() {
        let too_deep = match node {
            _ if level > max => true,
            Levels::Span(f) => {
                todo.extend(f.and.iter().chain(f.or.iter().flatten()).chain(f.not.as_deref()).map(|c| (Levels::Span(c), level + 1)));
                f.attributes.iter().any(|(_, v)| crate::json::deeper_than(v, max - level))
            }
            Levels::Trace(t) => {
                todo.extend(t.root.iter().chain(&t.any_span).map(|c| (Levels::Span(c), level + 1)));
                todo.extend(t.and.iter().chain(t.or.iter().flatten()).chain(t.not.as_deref()).map(|c| (Levels::Trace(c), level + 1)));
                false
            }
        };
        if too_deep {
            return Err(Error::InvalidQuery(format!(
                "{what}the filter is nested deeper than {max} levels (each `and`, `or`, `not` and each span condition of a trace filter is one level; a list or an object in a value of `attributes` counts on from there)"
            )));
        }
    }
    Ok(())
}

impl Filter {
    /// The depth rule (`check_levels`) for a filter on spans that is the filter of a call.
    pub(crate) fn check_depth(&self) -> Result<()> {
        check_levels([(Levels::Span(self), 0)], "")
    }
}

impl TraceFilter {
    /// The depth rule (`check_levels`) for a filter on traces that is the filter of a call.
    pub(crate) fn check_depth(&self, what: &str) -> Result<()> {
        check_levels([(Levels::Trace(self), 0)], what)
    }
}

/// `[["path", value], ...]` or `{"path": value, ...}`.
fn attributes<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Vec<(String, serde_json::Value)>, D::Error> {
    match crate::json::optional(d)? {
        None => Ok(vec![]),
        Some(serde_json::Value::Object(m)) => Ok(m.into_iter().collect()),
        // The pairs are taken apart by hand: `from_value` would read each value with the reader of `Value`, which
        // reads a reserved key in its own way in some builds (json.rs).
        Some(v) => {
            let bad = |what: String| serde::de::Error::custom(format!("attributes must be an object or an array of [path, value] pairs: {what}"));
            let serde_json::Value::Array(pairs) = v else { return Err(bad(format!("it is {v}"))) };
            pairs
                .into_iter()
                .map(|pair| match pair {
                    serde_json::Value::Array(mut p) if p.len() == 2 && p[0].is_string() => {
                        let value = p.pop().expect("two values");
                        match p.pop() {
                            Some(serde_json::Value::String(path)) => Ok((path, value)),
                            _ => unreachable!("checked above"),
                        }
                    }
                    other => Err(bad(format!("{other} is not a [path, value] pair"))),
                })
                .collect()
        }
    }
}

/// Text to find in span `input` or `output`. Text is split into words the same way it was indexed (lowercase).
/// JSON: `{"words": "refund policy"}`, `{"phrase": "refund policy"}`, `{"contains": "fund pol"}` or
/// `{"prefix": "refund pol"}`.
///
/// In `Words`, a space is what makes two words free of each other. Characters with no space between them are found
/// together, in their order: `e-mail` is `e` next to `mail`, `user@example.com` is that address, and a run of
/// Thai, Korean or Chinese characters is that run (their text is indexed as pairs of characters or one character
/// at a time: without this, a word would hit every text that has its pieces in other places).
///
/// `Contains` and `Prefix` also find a part of a word. They read the list of the different words of each segment
/// (contains.rs): the cost follows the number of different words, and a short piece matches many of them.
///
/// Two limits (`Error::InvalidQuery`). A phrase of 4,096 positions or more is refused. A position is a word, or a
/// word too long to index (256 bytes or more) between two words. And a phrase with 64 or more words too long to
/// index in a row between two of its words is refused (63 are answered). A `Phrase`, a `Contains` and a `Prefix`
/// text are one phrase; in `Words` each part between spaces is a phrase of its own, so `Words` takes any number of
/// words.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Text {
    /// Every part between spaces must occur in the span (each in input or in output). A part of several words
    /// (`e-mail`, `内存不足`) is a phrase.
    Words(String),
    /// The words must occur next to each other, in this order, in input or in output.
    Phrase(String),
    /// The string as a user of `LIKE '%...%'` types it. One piece is found anywhere inside a word: `und` finds
    /// `refund`, `funding` and `REFUNDED`. In a string of several pieces, the first piece is the end of a word,
    /// the last piece is the start of a word, the pieces between are whole words, and all are next to each other:
    /// `fund pol` finds `refund policy`. Signs and spaces are not in the index: `a-b`, `a b` and `a,b` are the
    /// same string, and signs and spaces at the two ends are left out. One character of Thai or Korean finds the
    /// runs that have it. Several pieces must not match more than 16,384 different words in one segment: the
    /// query fails with an error that says so.
    Contains(String),
    /// As `Phrase`, but the last word may be the start of a longer word: `refund` finds `refunded`, `refund pol`
    /// finds `refund policy`. The same limit as `Contains` for a text of several words.
    Prefix(String),
}

impl Text {
    pub fn words(s: impl Into<String>) -> Text {
        Text::Words(s.into())
    }
    pub fn phrase(s: impl Into<String>) -> Text {
        Text::Phrase(s.into())
    }
    pub fn contains(s: impl Into<String>) -> Text {
        Text::Contains(s.into())
    }
    pub fn prefix(s: impl Into<String>) -> Text {
        Text::Prefix(s.into())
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
    /// Text to find in the span's `error` message, by the rules of `text` (which looks in input and output only).
    /// JSON: `{"errorText": {"words": "timeout"}}`.
    pub error_text: Option<Text>,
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
#[derive(Clone, Debug, Serialize, Deserialize)]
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
    /// read from the stored span (one read per row, of any length).
    pub preview_chars: Option<usize>,
}

/// Every field empty, and `limit` `DEFAULT_LIMIT`, as the JSON `{}`.
impl Default for SearchQuery {
    fn default() -> SearchQuery {
        SearchQuery { filter: Filter::default(), sort: Sort::default(), limit: DEFAULT_LIMIT, cursor: None, preview_chars: None }
    }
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

/// Conditions on a score. All set conditions must hold. In a trace query (`any_score`): on the scores of a trace
/// (on the trace itself or on one of its spans). In `Store::aggregate_scores`: on the scores that are summed.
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
    /// `Score::author_id`.
    pub author_id: Option<String>,
    /// `Score::eval_id`.
    pub eval_id: Option<String>,
    /// at >= from (ms): the time of the score, not of its trace.
    pub from: Option<i64>,
    /// at < to (ms).
    pub to: Option<i64>,
}

/// Traces that match `filter`, whose root span matches `root`, and that have, for each entry of `any_span`, at
/// least one matching span, and for each entry of `any_score`, at least one matching score. Different entries may
/// match different spans: that is the cross-span query (Q7).
///
/// `root`, `any_span` and `any_score` mean the same as the fields of `TraceFilter` with these names; here they are
/// for the query with no `or` and no `not`. All of them must hold, and the `steps` too.
#[derive(Clone, Debug, Serialize, Deserialize)]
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
    /// Step search (ANU-109, steps.rs): spans of the trace that meet these steps, in their order, in the tree and in
    /// counts, and steps that must not happen. Each matching trace gives the spans of its steps
    /// (`TraceRef::step_spans`). Only here, not in `TraceFilter` (D-anu109-6): a delete and the sums of scores do
    /// not take it. Bounds: `StepLimits`; past one, an error that says how to narrow the query.
    #[serde(deserialize_with = "crate::null_default")]
    pub steps: Vec<crate::steps::Step>,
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
    /// that have one (ties: the earlier start, then the smaller span id). Session rows use the same rule
    /// (session.rs). The summary of a trace keeps the first `KEPT_PREVIEW_CHARS` (200) characters of both: up to that
    /// many, the list reads no stored span. With more, it reads the stored span of each text that is longer.
    pub preview_chars: Option<usize>,
}

/// Every field empty, and `limit` `DEFAULT_LIMIT`, as the JSON `{}`.
impl Default for TraceQuery {
    fn default() -> TraceQuery {
        TraceQuery {
            filter: TraceFilter::default(),
            root: None,
            any_span: Vec::new(),
            any_score: Vec::new(),
            steps: Vec::new(),
            sort: Sort::default(),
            limit: DEFAULT_LIMIT,
            cursor: None,
            preview_chars: None,
        }
    }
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
    /// Parts of `input_tokens`, of `output_tokens` and of `cost_nanos`, summed over the spans (`Span::cache_read_tokens`
    /// and the fields after it). Left out of the JSON when 0.
    #[serde(skip_serializing_if = "is_zero")]
    pub cache_read_tokens: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub cache_write_tokens: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub reasoning_tokens: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub input_cost_nanos: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub output_cost_nanos: u64,
    /// Time to first token of the trace: ms from its start to the earliest first token of any of its spans (the
    /// start of that span plus its `time_to_first_token_ms`). None (left out of the JSON) when no span has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_to_first_token_ms: Option<u64>,
    /// Only when the query asks for previews (`TraceQuery::preview_chars`); left out of the JSON otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_preview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_preview: Option<String>,
    /// Only when the query has `steps`: for each step, in its order, the spans of the match (span ids). A plain step
    /// gives one span; a step with `count` the spans it counted, by start; a step with `none` none. Left out of the
    /// JSON otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_spans: Option<Vec<Vec<String>>>,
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

/// JSON: `"traceId"`, `"kind"`, `"model"`, `"userId"`, `"sessionId"`, `"name"`, `"tag"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StrField {
    TraceId,
    Kind,
    Model,
    UserId,
    SessionId,
    Name,
    /// One group per tag. A span with two tags is in both groups, so the counts and sums of the groups add up to
    /// more than the spans. A tag given twice on one span counts once. A span with no tag is in `Missing`.
    Tag,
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
            StrField::Tag => f::TAGS,
        }
    }
}

/// JSON: `"all"`, `{"field": "model"}`, `{"attribute": "user.plan"}` or `{"time": {"bucketMs": 3600000}}`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum GroupBy {
    /// One group for all matching spans.
    #[default]
    All,
    Field(StrField),
    /// One group per value at this attribute path. The path is read as in `Filter::attributes`: `user.plan` is
    /// `{"user": {"plan": ..}}` or the flat key `user.plan`.
    ///
    /// A value is a string, a number or a boolean, and the key keeps its type: `"1"`, `1` and `true` are three
    /// groups (`1.0` is `1`). A span with a list at the path is in the group of each value of the list (once per
    /// value). A span with no value there (no attributes, no such path, `null`, an object) is in `Missing`.
    ///
    /// Attributes have no column. Each segment reads, for every value of the path, the list of the spans that
    /// have it, whatever the filter: a path with very many values is slow. A string of more than 65,530 bytes is
    /// not in the index: its span is in `Missing`.
    Attribute(String),
    /// Buckets of started_at, `bucket_ms` wide, aligned to the Unix epoch (so a bucket of a day is a UTC day).
    /// Only buckets with a span are returned: a chart fills the others with zero.
    Time { bucket_ms: i64 },
}

/// A sum per group. JSON: `"inputTokens"`, `"outputTokens"`, `"totalTokens"`, `"costNanos"`, `"durationMs"`,
/// `"errorCount"`, `"cacheReadTokens"`, `"cacheWriteTokens"`, `"reasoningTokens"`, `"inputCostNanos"`,
/// `"outputCostNanos"`, `"timeToFirstTokenMs"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Metric {
    /// Every input token, the cached ones too.
    InputTokens,
    /// Every output token, the reasoning ones too.
    OutputTokens,
    /// Input plus output tokens. Cached and reasoning tokens are parts of those two: they are in it once.
    TotalTokens,
    /// Sum of cost in nano-dollars (exact integer sum).
    CostNanos,
    /// Sum of durations; spans that have not ended count 0.
    DurationMs,
    /// Input tokens read from the provider's cache: a part of `InputTokens`.
    CacheReadTokens,
    /// Input tokens written to the provider's cache: a part of `InputTokens`.
    CacheWriteTokens,
    /// Output tokens used to reason: a part of `OutputTokens`.
    ReasoningTokens,
    /// The part of the cost for input tokens, nano-dollars: a part of `CostNanos`.
    InputCostNanos,
    /// The part of the cost for output tokens, nano-dollars: a part of `CostNanos`.
    OutputCostNanos,
    /// Sum of the times to first token (ms); spans with none count 0. The percentile is the useful one
    /// (`Percentile::of`).
    TimeToFirstTokenMs,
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
            Metric::CacheReadTokens => f::CACHE_READ_TOKENS,
            Metric::CacheWriteTokens => f::CACHE_WRITE_TOKENS,
            Metric::ReasoningTokens => f::REASONING_TOKENS,
            Metric::InputCostNanos => f::INPUT_COST_NANOS,
            Metric::OutputCostNanos => f::OUTPUT_COST_NANOS,
            Metric::TimeToFirstTokenMs => f::FIRST_TOKEN_MS,
            Metric::ErrorCount => f::HAS_ERROR,
        }
    }

    /// The saved sums (`rollup::values`, by index) that add up to this sum. `ErrorCount` has a column of its own.
    fn saved(self) -> &'static [usize] {
        match self {
            Metric::InputTokens => &[0],
            Metric::OutputTokens => &[1],
            Metric::TotalTokens => &[0, 1],
            Metric::CostNanos => &[2],
            Metric::DurationMs => &[3],
            Metric::CacheReadTokens => &[4],
            Metric::CacheWriteTokens => &[5],
            Metric::ReasoningTokens => &[6],
            Metric::InputCostNanos => &[7],
            Metric::OutputCostNanos => &[8],
            Metric::TimeToFirstTokenMs => &[9],
            Metric::ErrorCount => &[],
        }
    }

    /// A span with nothing in the column has the value 0 (a count of tokens), not "no value" (a cost, a time).
    /// The columns of cached and reasoning tokens hold only the counts above 0.
    fn none_is_zero(self) -> bool {
        matches!(self, Metric::CacheReadTokens | Metric::CacheWriteTokens | Metric::ReasoningTokens)
    }
}

/// A percentile of one value of the spans of a group: the duration (ms), or the value that `of` names. Spans with
/// no value do not count: for the duration, spans that have not ended; for the cost and its two parts, spans with
/// no such cost; for the time to first token, spans with none (it is never taken as 0). A span always has its token
/// counts (0 when not given), the cached and reasoning ones too.
///
/// Exact: the nearest-rank rule over every value of the group: the value at rank `ceil(p / 100 * n)` (at least 1)
/// of the `n` values in ascending order. So p 0 is the smallest, p 100 the largest, and the answer is always a
/// value that occurred. Memory: 8 bytes per matching span that has a value, more at the peak while the parts of the
/// segments are put together.
///
/// `approx`: from a sketch (percentile.rs): at most 1% off the exact answer (`|answer - exact| <= exact / 100`), and
/// at most about 4,500 buckets per group whatever the span count. p 0 and p 100 are exact.
///
/// JSON: `{"p": 95}`, `{"p": 99.9, "approx": true}`, `{"p": 95, "of": "costNanos"}`,
/// `{"p": 95, "of": "timeToFirstTokenMs"}`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Percentile {
    /// 0 to 100, at most 4 decimals.
    pub p: f64,
    #[serde(default, deserialize_with = "crate::null_default")]
    pub approx: bool,
    /// The value: `DurationMs` (also when None), or any other `Metric` but `ErrorCount`, which is an error: it is
    /// not a value of a span.
    #[serde(default)]
    pub of: Option<Metric>,
}

impl Percentile {
    /// p in ten-thousandths of a percent, so that ranks are exact integers (in floats, 99.9 * 1000 / 100 > 999).
    pub(crate) fn p_e4(&self) -> Result<u32> {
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
/// span has a value) come last in both orders. JSON: `{"by": {"sum": 0}, "order": "desc"}`; `order` defaults to
/// `"desc"`. With `then_by` the sort is of the series, not of the rows: see `AggregateQuery::then_by`.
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
    /// A second key, for a time series per value: with `group_by` a time bucket, one row per bucket and per value
    /// of this field or attribute (`key` is the bucket, `key2` the value). Cost per model per hour:
    /// `{"groupBy": {"time": {"bucketMs": 3600000}}, "thenBy": {"field": "model"}, "metrics": ["costNanos"]}`.
    ///
    /// It is an error without a time bucket in `group_by`, and it cannot be `All` or a time bucket.
    ///
    /// A series is one value of `then_by` over all buckets. `sort` and `limit` are about the series, not about
    /// single rows: the series are put in order by their count, sum or percentile over ALL matching spans (`sort`;
    /// None: by key), the first `limit` series are kept, and every bucket of a kept series is returned. So "top 10
    /// users by cost, per day" is `sort: {"by": {"sum": 0}}, limit: 10`: the 10 users with the highest cost in the
    /// whole time range, each with all its days. Rows come by bucket (oldest first), and inside a bucket in the
    /// order of the series.
    pub then_by: Option<GroupBy>,
    #[serde(deserialize_with = "crate::null_default")]
    pub metrics: Vec<Metric>,
    #[serde(deserialize_with = "crate::null_default")]
    pub percentiles: Vec<Percentile>,
    /// None: rows by key.
    pub sort: Option<GroupSort>,
    /// Keep the first `limit` rows (after `sort`): top-N. None: every row. With `then_by`: the first `limit` series.
    pub limit: Option<usize>,
}

/// A number that is an attribute value, as the index keeps it: a whole number is `Int` (`UInt` above the largest
/// i64), any other number is `Float`. So the value `1.0` comes back as `Int(1)`. Order and equality are by value.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(untagged)]
pub enum Num {
    Int(i64),
    UInt(u64),
    Float(f64),
}

impl Num {
    /// For order and equality: the value as a float, then the whole number (two large whole numbers can be one float).
    fn parts(self) -> (f64, i128) {
        match self {
            Num::Int(i) => (i as f64, i as i128),
            Num::UInt(u) => (u as f64, u as i128),
            Num::Float(x) => (x, x as i128),
        }
    }
}

impl Ord for Num {
    fn cmp(&self, o: &Num) -> std::cmp::Ordering {
        let (a, b) = (self.parts(), o.parts());
        a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))
    }
}

impl PartialOrd for Num {
    fn partial_cmp(&self, o: &Num) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}

impl PartialEq for Num {
    fn eq(&self, o: &Num) -> bool {
        self.cmp(o).is_eq()
    }
}

impl Eq for Num {}

impl std::hash::Hash for Num {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        let (x, whole) = self.parts();
        (x.to_bits(), whole).hash(h)
    }
}

/// JSON: the value (`"gpt-4o"`; for an attribute also `true` or `3`), the bucket start (`1764000000000`), or `null`
/// for `All` and `Missing`.
///
/// Order (rows by key): no value first, then text, then true and false, then numbers.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(untagged)]
pub enum GroupKey {
    All,
    /// The span has no value for the grouped field.
    Missing,
    Str(String),
    /// Bucket start, ms.
    Time(i64),
    /// An attribute value that is true or false.
    Bool(bool),
    /// An attribute value that is a number.
    Num(Num),
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GroupRow {
    pub key: GroupKey,
    /// The value of `then_by`; `key` is then the time bucket. Left out of the JSON when the query has no `thenBy`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key2: Option<GroupKey>,
    /// Number of spans in the group.
    pub count: u64,
    /// One sum per requested metric, in the requested order.
    pub sums: Vec<u64>,
    /// One value per requested percentile, in the requested order (ms for a duration). None when no span of the
    /// group has a value. Left out of the JSON when the query asks for none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub percentiles: Vec<Option<u64>>,
}

impl Store {
    /// The first `limit` matching spans, sorted. Ids come from columns; no stored text is read.
    pub fn search(&self, filter: &Filter, sort: Sort, limit: usize) -> Result<Vec<SpanRef>> {
        filter.check_depth()?; // before the clone, which calls itself for each level
        Ok(self.search_query(&SearchQuery { filter: filter.clone(), sort, limit, ..Default::default() })?.spans)
    }

    /// One page of matching spans, sorted, from `q.cursor` on. Ids come from columns; stored text is read only for
    /// previews (one stored span per row).
    pub fn search_query(&self, q: &SearchQuery) -> Result<SpanList> {
        q.filter.check_depth()?;
        let after = q.cursor.as_deref().map(|c| Pos::decode(c, LIST_SPANS, q.sort)).transpose()?;
        let s = self.searcher();
        let query = self.build(&q.filter)?;
        let c = TopByTime::new(&s, f::STARTED_AT, f::SPAN_ID, Some(f::TRACE_ID), q.sort, q.limit, after);
        let hits = c.finish(&s, &self.fields, &self.owner_counts, self.top_by_time(&s, &*query, &c, false)?.1)?;
        let (hits, next_cursor) = c.page(hits, LIST_SPANS, q.limit);
        // The stored spans of the page are read in the order of the doc store, not of the page: the rows of one
        // block one after the other, so each block is unpacked once. (A reader keeps few big blocks,
        // `doc_cache_blocks`: in page order, rows that take turns between blocks would unpack them again and again.)
        let mut by_addr: Vec<(DocAddress, usize)> = hits.iter().enumerate().map(|(i, h)| (h.addr, i)).collect();
        by_addr.sort_unstable();
        let mut spans: Vec<SpanRef> =
            hits.into_iter().map(|h| SpanRef { trace_id: h.id2, span_id: h.id, started_at: h.time, input_preview: None, output_preview: None }).collect();
        if let Some(n) = q.preview_chars {
            // Up to 200 characters: one stored document for each row, as before (a text with a pointer inside them
            // has its stored preview, 5.3). More: the owners of the pieces that hold them (owners.rs).
            let mut texts = Texts::new(self.fields, Cow::Borrowed(s.segment_readers()), CALL_CACHE, self.owner_counts.clone());
            for (addr, i) in by_addr {
                let d: TantivyDocument = s.doc(addr)?;
                testing::preview_read(0, 1);
                testing::doc_read(addr.segment_ord, addr.doc_id);
                let seg = s.segment_reader(addr.segment_ord);
                spans[i].input_preview = Some(texts.start(seg, addr.doc_id, &d, 0, n)?);
                spans[i].output_preview = Some(texts.start(seg, addr.doc_id, &d, 1, n)?);
            }
        }
        Ok(SpanList { spans, next_cursor })
    }

    pub fn count(&self, filter: &Filter) -> Result<u64> {
        filter.check_depth()?;
        let s = self.searcher();
        Ok(s.search(&*self.build(filter)?, &Count)? as u64)
    }

    /// Every span of one trace with all fields, ordered by started_at, then span_id. Copies of one span id with one
    /// start (`write` twice) by the copy order (D140: the fact part, the kept texts, the line of `export`).
    pub fn get_trace(&self, trace_id: &str) -> Result<Vec<Span>> {
        let s = self.searcher();
        let q = term(self.fields.trace_id, trace_id);
        let mut addrs: Vec<DocAddress> = s.search(&*q, &DocSetCollector)?.into_iter().collect();
        addrs.sort(); // doc store order: neighbours share a compressed block
        // In two steps when a text of the trace has a pointer (5.2): every document is read as before, and the own
        // pieces of each are kept; then the texts with a pointer are put together from them. Every owner is a
        // document of the trace (1.4): no other document is read.
        let mut texts = Texts::of_trace(self.fields, self.owner_counts.clone());
        let mut pointed = false;
        for a in &addrs {
            pointed |= texts.pointed(s.segment_reader(a.segment_ord), a.doc_id)?.contains(&true);
        }
        let mut later: Vec<(usize, TantivyDocument)> = Vec::new();
        let mut spans: Vec<(Span, DocAddress)> = Vec::with_capacity(addrs.len());
        for a in addrs {
            let d: TantivyDocument = s.doc(a)?;
            let seg = s.segment_reader(a.segment_ord);
            if pointed {
                texts.keep_own(seg, a.doc_id, &d)?;
                if texts.pointed(seg, a.doc_id)?.contains(&true) {
                    later.push((spans.len(), d));
                    spans.push((Span::new("", "", "", 0), a)); // put together below
                    continue;
                }
            }
            spans.push((self.fields.from_doc(&d)?, a));
        }
        for (i, d) in later {
            let a = spans[i].1;
            spans[i].0 = self.fields.from_doc(&texts.whole(s.segment_reader(a.segment_ord), a.doc_id, d)?)?;
        }
        // Copies are seen by the sort itself: a store with no copies does no other compare.
        let copies = std::cell::Cell::new(false);
        fn key(x: &(Span, DocAddress)) -> (i64, &str) {
            (x.0.started_at, x.0.span_id.as_str())
        }
        spans.sort_by(|a, b| key(a).cmp(&key(b)).then_with(|| {
            copies.set(true);
            std::cmp::Ordering::Equal
        }));
        if copies.get() {
            for run in spans.chunk_by_mut(|a, b| key(a) == key(b)).filter(|r| r.len() > 1) {
                let docs = run
                    .iter()
                    .map(|x| texts.whole(s.segment_reader(x.1.segment_ord), x.1.doc_id, s.doc::<TantivyDocument>(x.1)?))
                    .collect::<Result<Vec<_>>>()?;
                let mut by: Vec<usize> = (0..run.len()).collect();
                let mut ordered = Vec::with_capacity(run.len());
                while !by.is_empty() {
                    let some: Vec<TantivyDocument> = by.iter().map(|i| docs[*i].clone()).collect();
                    ordered.push(by.remove(least_copy(&self.fields, &some)?));
                }
                let was: Vec<(Span, DocAddress)> = run.to_vec();
                for (slot, i) in run.iter_mut().zip(ordered) {
                    *slot = was[i].clone();
                }
            }
        }
        Ok(spans.into_iter().map(|(span, _)| span).collect())
    }

    /// Every score of one trace (on the trace and on its spans), ordered by time, then name.
    pub fn get_scores(&self, trace_id: &str) -> Result<Vec<Score>> {
        self.scores_of(term(self.fields.trace_id, trace_id))
    }

    /// Every score on one session, ordered by time, then name. Only the scores on the session itself
    /// (`Score::session_id`): the scores of its traces are in `get_scores`. A session can have scores before it has
    /// a trace.
    pub fn get_session_scores(&self, session_id: &str) -> Result<Vec<Score>> {
        self.scores_of(term(self.fields.sc_session, session_id))
    }

    fn scores_of(&self, target: Box<dyn Query>) -> Result<Vec<Score>> {
        let s = self.tsearcher();
        let q = BooleanQuery::intersection(vec![target, self.of_type(DOC_SCORE)]);
        let mut scores = s
            .search(&q, &DocSetCollector)?
            .into_iter()
            .map(|a| Ok(self.fields.score_from_doc(&s.doc::<TantivyDocument>(a)?)))
            .collect::<Result<Vec<_>>>()?;
        let key = |s: &Score| (s.at, s.name.clone(), s.span_id.clone(), s.source.clone(), s.author_id.clone(), s.eval_id.clone());
        scores.sort_by_key(key);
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
        // The depth rule: the filter, and the span conditions of the query itself (each is one level).
        let conds = tq.root.iter().chain(&tq.any_span).chain(crate::steps::filters(&tq.steps));
        check_levels([(Levels::Trace(&tq.filter), 0)].into_iter().chain(conds.map(|c| (Levels::Span(c), 1))), "")?;
        let steps = (!tq.steps.is_empty()).then(|| crate::steps::Pattern::new(&tq.steps)).transpose()?;
        // One call: every span join it builds shares one search budget, direct budget and fuel (gate 4b, D191).
        let (_scope, _) = crate::fast::ask_scope(&self.scan.reader);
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
        if let Some(p) = &steps {
            self.plan_steps(p, &mut all)?;
        }
        let Some(mut q) = self.resolve(&spans, &s, Plan::All(all))? else { return Ok(none()) };
        // Steps: the traces that are left are checked one by one (steps.rs).
        let found = match &steps {
            Some(p) => {
                let found = self.check_steps(&spans, &s, &*q, p)?;
                if found.is_empty() {
                    return Ok(none());
                }
                q = Box::new(BooleanQuery::intersection(vec![q, found.query()]));
                Some(found)
            }
            None => None,
        };
        let (count, top, next_cursor) = self.count_and_page(&s, &*q, f::TR_STARTED_AT, f::TRACE_ID, LIST_TRACES, tq.sort, tq.limit, after)?;
        let mut cols: HashMap<SegmentOrdinal, TraceColumns> = HashMap::new(); // opened once per segment
        let addrs: Vec<DocAddress> = top.iter().map(|h| h.addr).collect();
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
            let rows: Vec<(&str, DocAddress)> = traces.iter().map(|t| t.trace_id.as_str()).zip(addrs.iter().copied()).collect();
            let texts = self.trace_texts(&spans, &s, &rows, n)?;
            for (t, (input, output)) in traces.iter_mut().zip(texts) {
                (t.input_preview, t.output_preview) = (Some(input), Some(output));
            }
        }
        if let Some(found) = &found {
            found.attach(&s, &addrs, &mut traces)?;
        }
        Ok(TraceList { count, traces, next_cursor })
    }

    /// The conditions of one trace filter and of its `and` filters: all of them must hold. Builds every query and
    /// runs none.
    pub(crate) fn plan_filter(&self, tf: &TraceFilter, out: &mut Vec<Plan>) -> Result<()> {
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
    pub(crate) fn plan_spans(&self, conds: &[Filter], out: &mut Vec<Plan>) -> Result<()> {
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

    /// "The trace has a score that meets `cond`", for each condition: always a join (scores are few). A score on a
    /// session has no trace: it meets no condition of a trace.
    fn plan_scores(&self, conds: &[ScoreFilter], out: &mut Vec<Plan>) {
        out.extend(conds.iter().map(|sc| Plan::Scores(self.score_query(sc))));
    }

    /// The scores that meet `sc`: a query on the traces index (only scores have a score name).
    pub(crate) fn score_query(&self, sc: &ScoreFilter) -> Box<dyn Query> {
        let fs = &self.fields;
        let mut c = vec![term(fs.sc_name, &sc.name)];
        for (field, v) in [(fs.sc_label, &sc.label), (fs.sc_source, &sc.source), (fs.sc_author, &sc.author_id), (fs.sc_eval, &sc.eval_id)] {
            c.extend(v.as_deref().map(|v| term(field, v)));
        }
        if sc.min.is_some() || sc.max.is_some() {
            // + 0.0 turns -0.0 into 0.0, as the writer does
            let b = |v: Option<f64>| v.map_or(Bound::Unbounded, |v| Bound::Included(Term::from_field_f64(fs.sc_value, v + 0.0)));
            c.push(Box::new(RangeQuery::new(b(sc.min), b(sc.max))));
        }
        c.extend(time_range(fs.sc_at, sc.from, sc.to));
        Box::new(BooleanQuery::intersection(c))
    }

    /// Runs the joins of a plan and gives the query on the traces index; it matches summaries only. None: no trace
    /// matches (so the joins that were not run yet are not needed).
    pub(crate) fn resolve(&self, spans: &Searcher, s: &Searcher, plan: Plan) -> Result<Option<Box<dyn Query>>> {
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
    /// The root is the one of the summary (trace.rs `Running`): the earliest span with no parent; in a trace where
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

    /// The previews of traces: for each (trace id, address of its summary in `ts`), the first `n` characters of its
    /// (input, output). For trace lists (`TraceQuery::preview_chars`) and for session rows.
    ///
    /// The rule (which span gives the text) is not here: the writer applies it when it makes the summary (trace.rs
    /// `Running`), and the summary keeps the first `KEPT_PREVIEW_CHARS` characters of each text and names the span it
    /// comes from. So this reads one summary per trace, from the traces index (small blocks, `TRACES_DOC_STORE`).
    /// It reads a stored span (`spans` is the span index) only for a text that is longer than the kept part, when
    /// more than `KEPT_PREVIEW_CHARS` characters are asked for.
    pub(crate) fn trace_texts(&self, spans: &Searcher, ts: &Searcher, rows: &[(&str, DocAddress)], n: usize) -> Result<Vec<(String, String)>> {
        let fs = &self.fields;
        let mut out: Vec<[String; 2]> = Vec::with_capacity(rows.len());
        // Texts to read from stored spans: (place in `rows`, 0 input or 1 output, span id). Until then `out` holds
        // the kept preview of each: the text read must start with it (`Of::Starts`, D140).
        let mut long: Vec<(usize, usize, String)> = Vec::new();
        for (i, (_, addr)) in rows.iter().enumerate() {
            let d: TantivyDocument = ts.doc(*addr)?;
            testing::preview_read(1, 1);
            let mut texts = [String::new(), String::new()];
            for (which, text) in texts.iter_mut().enumerate() {
                let kept = text_of(&d, fs.tr_texts[which]);
                // A kept text of fewer than `KEPT_PREVIEW_CHARS` characters is the whole text.
                if n <= KEPT_PREVIEW_CHARS || kept.chars().nth(KEPT_PREVIEW_CHARS - 1).is_none() {
                    *text = preview(kept, n).to_string();
                    continue;
                }
                *text = kept.to_string();
                let from = match text_of(&d, fs.tr_from[which]) {
                    // Not named: the root span.
                    "" => {
                        let col = ts.segment_reader(addr.segment_ord).fast_fields().str(f::TR_ROOT_SPAN_ID)?;
                        col.map(|c| column_text(&c, addr.doc_id)).transpose()?.flatten().unwrap_or_default()
                    }
                    id => id.to_string(),
                };
                long.push((i, which, from));
            }
            out.push(texts);
        }
        if !long.is_empty() {
            let wanted: Vec<Want> =
                long.iter().map(|(i, which, from)| Want { trace_id: rows[*i].0, span_id: from, which: *which, of: Of::Starts(&out[*i][*which]) }).collect();
            let (texts, read) = stored_texts(spans, fs, &self.owner_counts, &wanted, n)?;
            testing::preview_read(0, read);
            drop(wanted);
            for ((i, which, _), text) in long.iter().zip(texts) {
                out[*i][*which] = text;
            }
        }
        Ok(out.into_iter().map(|[input, output]| (input, output)).collect())
    }

    /// The addresses of the summaries of these traces in `ts` (the traces index). A trace with no summary is absent.
    pub(crate) fn summary_addrs(&self, ts: &Searcher, ids: &[&str]) -> Result<HashMap<String, DocAddress>> {
        let mut ids: Vec<&str> = ids.to_vec();
        ids.sort_unstable(); // the term dictionary is read front to back
        ids.dedup();
        let mut out = HashMap::with_capacity(ids.len());
        for (ord, seg) in ts.segment_readers().iter().enumerate() {
            let inv = seg.inverted_index(self.fields.tr_id)?;
            for id in &ids {
                let Some(info) = inv.terms().get(str::as_bytes(id))? else { continue };
                let mut postings = inv.read_postings_from_terminfo(&info, IndexRecordOption::Basic)?;
                let mut doc = postings.doc();
                while doc != TERMINATED {
                    if !seg.is_deleted(doc) {
                        out.insert(id.to_string(), DocAddress::new(ord as SegmentOrdinal, doc));
                    }
                    doc = postings.advance();
                }
            }
        }
        Ok(out)
    }

    /// Count and exact integer sums per group, over matching spans. Rows are sorted by key.
    /// The same as `aggregate_query` with no percentiles, sort or limit.
    pub fn aggregate(&self, filter: &Filter, group_by: GroupBy, metrics: &[Metric]) -> Result<Vec<GroupRow>> {
        filter.check_depth()?; // before the clone
        self.aggregate_query(&AggregateQuery { filter: filter.clone(), group_by, metrics: metrics.to_vec(), ..Default::default() })
    }

    /// Count, exact integer sums and percentiles per group, over matching spans. Rows are sorted by key, or by
    /// `q.sort`, then cut to `q.limit`. With `q.then_by`: one row per time bucket and value, and `sort` and `limit`
    /// are about the series (`AggregateQuery::then_by`).
    ///
    /// Without percentiles, a filter on `kind`, `model` and time only reads the saved sums (rollup.rs): one row
    /// per hour, kind and model, and the spans only for the parts of the time range that are not whole hours. The
    /// groups that the rows can give: nothing, kind, model, buckets of whole hours, and buckets of whole hours with
    /// `then_by` kind or model. The filter may be a tree (`and`, `or`, `not`) when the filters in it have `kind`
    /// and `model` only. Anything else visits every matching span: any other field, a tag, an attribute, a bucket
    /// that is not whole hours, any percentile.
    pub fn aggregate_query(&self, q: &AggregateQuery) -> Result<Vec<GroupRow>> {
        q.filter.check_depth()?;
        // One call: its queries (the filter and the edges of its hours) share one budget and fuel (gate 4b, D191).
        let (_scope, _) = crate::fast::ask_scope(&self.scan.reader);
        let (filter, metrics) = (&q.filter, &q.metrics);
        let bad = |m: String| Err(Error::InvalidQuery(m));
        if matches!(q.group_by, GroupBy::Time { bucket_ms } if bucket_ms <= 0) {
            return bad("bucket_ms must be > 0".into());
        }
        // The key of the groups, and the time buckets when there are two keys.
        let (time, by) = match (&q.group_by, &q.then_by) {
            (g, None) => (None, g),
            (GroupBy::Time { bucket_ms }, Some(t @ (GroupBy::Field(_) | GroupBy::Attribute(_)))) => (Some(*bucket_ms), t),
            (GroupBy::Time { .. }, Some(t)) => {
                return bad(format!("thenBy must be a field or an attribute, got {}", serde_json::to_string(t).unwrap_or_default()))
            }
            (g, Some(_)) => {
                let g = serde_json::to_string(g).unwrap_or_default();
                return bad(format!("thenBy needs a time bucket in groupBy ({{\"time\": {{\"bucketMs\": ..}}}}), got groupBy {g}"));
            }
        };
        let ps = q.percentiles.iter().map(Percentile::p_e4).collect::<Result<Vec<u32>>>()?;
        // The value columns that the percentiles read (one per `of`), and for each percentile its column.
        let mut vals: Vec<ValCol> = Vec::new();
        let mut val_of = Vec::with_capacity(ps.len());
        for p in &q.percentiles {
            let metric = p.of.unwrap_or(Metric::DurationMs);
            if metric == Metric::ErrorCount {
                return bad("percentile of errorCount: it is a count of spans, not a value of a span".into());
            }
            let i = vals.iter().position(|v| v.metric == metric).unwrap_or_else(|| {
                vals.push(ValCol { metric, exact: false, approx: false });
                vals.len() - 1
            });
            vals[i].exact |= !p.approx;
            vals[i].approx |= p.approx;
            val_of.push(i);
        }
        if let Some(GroupSort { by, .. }) = q.sort {
            let (i, n) = match by {
                GroupSortBy::Count => (0, 1),
                GroupSortBy::Sum(i) => (i, metrics.len()),
                GroupSortBy::Percentile(i) => (i, ps.len()),
            };
            if i >= n {
                let by = serde_json::to_string(&by).unwrap_or_default();
                return bad(format!("sort by {by}: the query has {} metrics and {} percentiles", metrics.len(), ps.len()));
            }
        }
        let (s, ts) = self.both(); // one commit for the rows and the spans of the edges
        let sum = GroupSum { time, by: by.clone(), metrics: metrics.to_vec(), vals, attributes: self.fields.attributes };
        // The saved rows hold sums only: a percentile needs every span.
        let plan = if q.percentiles.is_empty() { rollup_plan(filter, time, by) } else { None };
        let groups = match plan {
            None => self.run(&s, &*self.build(filter)?, &sum, true)?,
            Some(plan) => {
                let rows = RollupSum { time, by: by.clone(), metrics: metrics.to_vec() };
                let mut g = self.run(&ts, &*self.rollup_query(filter, plan.hours)?, &rows, true)?;
                for (from, to) in plan.edges {
                    let edge = Filter { from: Some(from), to: Some(to), ..filter.clone() };
                    merge_groups(&mut g, self.run(&s, &*self.build(&edge)?, &sum, true)?);
                }
                g
            }
        };
        let done = |acc: Acc| {
            let mut vs = acc.values.map_or_else(Vec::new, |b| *b); // none: no span of the group has a value
            let pct = |((p, &e4), &i): ((&Percentile, &u32), &usize)| {
                let v = vs.get_mut(i)?;
                if p.approx { v.sketch.percentile(e4) } else { nearest_rank(&mut v.all, e4) }
            };
            Done { count: acc.count, sums: acc.sums, percentiles: q.percentiles.iter().zip(&ps).zip(&val_of).map(pct).collect() }
        };
        // A sum that does not fit a row is an error, also in a row that `limit` cuts.
        if let Some(((key, key2), _)) = groups.iter().find(|(_, acc)| acc.sums.iter().any(|&x| x > u64::MAX as u128)) {
            let key2 = key2.as_ref().map_or(String::new(), |k| format!(", {k:?}"));
            return bad(format!("a sum in group {key:?}{key2} does not fit in 64 bits"));
        }
        let row = |key: GroupKey, key2: Option<GroupKey>, d: Done| {
            let sums = d.sums.into_iter().map(|x| x as u64).collect(); // they fit: checked above
            GroupRow { key, key2, count: d.count, sums, percentiles: d.percentiles }
        };
        if q.then_by.is_none() {
            let rows = groups.into_iter().map(|((key, _), acc)| (key, done(acc))).collect();
            return Ok(top(rows, q.sort, q.limit).into_iter().map(|(key, d)| row(key, None, d)).collect());
        }
        // Two keys. A series is one `then_by` value over all buckets: `sort` and `limit` are about the series.
        // ponytail: sort by an exact percentile copies every kept value once more. Take the rank from one merged list
        // (or from the sketch) if that memory shows up.
        let by_percentile = matches!(q.sort, Some(GroupSort { by: GroupSortBy::Percentile(_), .. }));
        let mut series: HashMap<&GroupKey, Acc> = HashMap::new();
        for ((_, key2), acc) in &groups {
            let part = Acc { count: acc.count, sums: acc.sums.clone(), values: if by_percentile { acc.values.clone() } else { None } };
            series.entry(key2.as_ref().unwrap_or(&GroupKey::All)).or_insert_with(|| Acc::with_sums(metrics.len())).merge(part);
        }
        let series = top(series.into_iter().map(|(k, acc)| (k.clone(), done(acc))).collect(), q.sort, q.limit);
        let place: HashMap<GroupKey, usize> = series.into_iter().enumerate().map(|(i, (k, _))| (k, i)).collect();
        let mut rows: Vec<(usize, GroupRow)> = Vec::new();
        for ((key, key2), acc) in groups {
            if let Some(&i) = key2.as_ref().and_then(|k| place.get(k)) {
                rows.push((i, row(key, key2, done(acc))));
            }
        }
        rows.sort_by(|a, b| a.1.key.cmp(&b.1.key).then(a.0.cmp(&b.0)));
        Ok(rows.into_iter().map(|(_, r)| r).collect())
    }

    /// Filter -> index query.
    pub(crate) fn build(&self, fl: &Filter) -> Result<Box<dyn Query>> {
        let fs = &self.fields;
        let scan = self.scan.on.load(std::sync::atomic::Ordering::Relaxed);
        // The call that builds this query (gate 4b, D191): one search budget, direct budget and fuel for all of it.
        let (_scope, ask) = crate::fast::ask_scope(&self.scan.reader);
        let mut must: Vec<Box<dyn Query>> = Vec::new();
        // The KEYS of the level (gate 4b, D188): its positive term conditions, the same `Term` as each `TermQuery`.
        let mut keys: Vec<Term> = Vec::new();
        // The text parts of `text` for the direct path: one word or a phrase each (None: a `contains` or `prefix`).
        let mut nparts: Option<Vec<std::sync::Arc<crate::fast::Part>>> = fl.text.as_ref().map(|_| Vec::new());
        // The text conditions go LAST in the AND (docs/DESIGN-PIECES.md 6.1): Tantivy does not ask a later query
        // for a segment where an earlier one has no document (F51), so a segment that the other conditions rule
        // out costs no text search, and no part of the reader state of the fast search.
        let mut texts: Vec<Box<dyn Query>> = Vec::new();
        for (text, fields) in [(&fl.text, &[fs.input, fs.output][..]), (&fl.error_text, &[fs.error][..])] {
            let Some(text) = text else { continue };
            // A phrase is one part. Words: each part between spaces is a phrase of its own (see `Text`).
            // `inside`: the first word may be the end of a longer word (Some(true)), the last word the start of one.
            let (raw, parts, inside): (&str, Vec<&str>, Option<bool>) = match text {
                Text::Words(t) => (t, t.split_whitespace().collect(), None),
                Text::Phrase(t) => (t, vec![t], None),
                Text::Contains(t) => (t, vec![t], Some(true)),
                Text::Prefix(t) => (t, vec![t], Some(false)),
            };
            let before = texts.len();
            for part in parts {
                let words = tokenize(part); // (position, word): dropped long words leave a gap in positions
                // The size limit: it bounds the work of one query.
                let positions = words.last().map_or(0, |last| last.0 - words[0].0 + 1);
                if positions >= MAX_PHRASE_POSITIONS {
                    return Err(Error::InvalidQuery(format!(
                        "text: a phrase of {MAX_PHRASE_POSITIONS} positions or more cannot be searched (this one has {positions}: its words, and the words too long to index between them). Search a part of it"
                    )));
                }
                // The guard. An empty value of a text field is a gap of `GAP` positions between two runs of pieces
                // of one text (`tokenizer::field_analyzer`). A phrase matches over a gap only when it leaves out
                // `GAP` positions or more between two words that follow each other: it would find text that is
                // not there. Words at one position (the two forms of a word after a JSON escape) are not two
                // neighbours, so the compare is "more than", never a difference minus 1.
                if words.windows(2).any(|w| w[1].0 > w[0].0 + crate::tokenizer::GAP) {
                    return Err(Error::InvalidQuery(format!(
                        "text: a phrase with {} or more words too long to index (256 bytes or more) in a row between two of its words cannot be searched. Search the part before them or the part after them",
                        crate::tokenizer::GAP
                    )));
                }
                if words.is_empty() {
                    continue;
                }
                // Today's query of this part on one field.
                let today = |fld: Field| -> Result<Box<dyn Query>> {
                    Ok(match (&words[..], inside) {
                        (_, Some(inside)) => crate::contains::query(fld, &words, inside)?,
                        ([(_, w)], None) => term(fld, w),
                        ([(first, _), ..], None) => Box::new(PhraseQuery::new_with_offset(words.iter().map(|(pos, w)| (pos - first, Term::from_field_text(fld, w))).collect())),
                        ([], None) => Box::new(EmptyQuery), // not reached: a part with no word is left out above
                    })
                };
                // The input and the output: the same query, and a span with a pointer in the field (with the test
                // switch of the scan: with a recipe) is answered by a scan of its whole text (scan.rs). A segment
                // with no such span: today's query alone. `error` is never cut.
                // The fast search of pieces (fast.rs, gate 4): the same part for both text fields.
                let fast = crate::fast::Part::new(&words, inside, ask.clone()).map(std::sync::Arc::new);
                // The same part for the streaming scan (scan_stream.rs, gate 6): what answers a text with a pointer
                // when the fast search does not.
                let needs = std::sync::Arc::new(crate::scan_stream::Needs::new(crate::scan_stream::needs_of(&words, inside)));
                // `text` (two fields): one word or a phrase can take the direct path; a `contains` or `prefix` cannot.
                if fields.len() == 2 {
                    match (&fast, inside) {
                        (Some(p), None) => nparts.iter_mut().for_each(|v| v.push(p.clone())),
                        _ => nparts = None,
                    }
                }
                let in_field = |fld: &Field| -> Result<Box<dyn Query>> {
                    let which = [fs.input, fs.output].iter().position(|cut| cut == fld);
                    Ok(match which {
                        Some(which) => {
                            let today = today(*fld)?;
                            // A `contains` or `prefix` of several pieces: its requirements, for the word limit and
                            // the kept words (gate 5, expand.rs).
                            let pattern = match (today.downcast_ref::<tantivy::query::RegexPhraseQuery>(), inside) {
                                (Some(q), Some(inside)) => Some(std::sync::Arc::new(crate::expand::Pattern::new(&words, inside, q).map_err(Error::Index)?)),
                                _ => None,
                            };
                            Box::new(crate::scan::Scan { today, which, fields: *fs, state: self.scan.clone(), every: scan, fast: fast.clone(), pattern, ask: ask.clone(), needs: needs.clone() })
                        }
                        None => today(*fld)?,
                    })
                };
                texts.push(any_of(fields.iter().map(in_field).collect::<Result<_>>()?));
            }
            if texts.len() == before {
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
                keys.push(Term::from_field_text(field, v));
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
            keys.push(t.clone());
            must.push(Box::new(TermQuery::new(t, IndexRecordOption::Basic)));
        }
        if let Some(e) = fl.has_error {
            keys.push(Term::from_field_bool(fs.has_error, e));
            must.push(Box::new(TermQuery::new(Term::from_field_bool(fs.has_error, e), IndexRecordOption::Basic)));
        }
        if fl.root_only {
            keys.push(Term::from_field_bool(fs.is_root, true));
            must.push(Box::new(TermQuery::new(Term::from_field_bool(fs.is_root, true), IndexRecordOption::Basic)));
        }
        must.extend(time_range(fs.started_at, fl.from, fl.to));
        for c in &fl.and {
            must.push(self.build(c)?);
        }
        if let Some(any) = &fl.or {
            must.push(any_of(any.iter().map(|c| self.build(c)).collect::<Result<_>>()?));
        }
        must.extend(texts);
        let not = fl.not.as_deref().map(|n| self.build(n)).transpose()?;
        // The span index holds spans only: "not" takes from all of its documents.
        let whole = all_of(must, not.into_iter().collect(), Box::new(AllQuery));
        // Gate 4b (D188): a FLAT level with a text of one word or a phrase and a key is narrowed; every other shape,
        // and the test switch of the scan (the reference), is today's query.
        let flat = fl.error_text.is_none() && fl.and.is_empty() && fl.or.is_none() && fl.not.is_none();
        match nparts {
            Some(parts) if flat && !scan && !keys.is_empty() && !parts.is_empty() => {
                Ok(Box::new(crate::narrow::Narrow { keys, range: (fl.from, fl.to), parts, whole, fields: *fs, state: self.scan.clone(), ask }))
            }
            _ => Ok(whole),
        }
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

}

/// A text query may hold fewer positions than this in one phrase (each part between spaces of `Text::Words` is a
/// phrase of its own; `contains` and `prefix` are phrases too). See `Store::build`. A number of its own (D82): it
/// bounds the work of one query, and it does not follow the gap (`tokenizer::GAP`, 64 since schema 11), which has
/// its own check there.
pub(crate) const MAX_PHRASE_POSITIONS: usize = 1 << 12;

/// The words of a query text with their positions, in the order of the positions. The plain analyzer, never the
/// analyzer of the field (`tokenizer::field_analyzer`): a query that ends with a word too long to index would get
/// the end mark as its last word, and find only texts that end with such a word too.
pub(crate) fn tokenize(text: &str) -> Vec<(usize, String)> {
    let mut a = crate::tokenizer::analyzer();
    let mut out = Vec::new();
    let mut ts = a.token_stream(text);
    while ts.advance() {
        let t = ts.token();
        out.push((t.position, t.text.clone()));
    }
    out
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
        || fl.error_text.is_some()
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

/// `time`: the buckets of a query with two keys. `by`: the key of the groups.
fn rollup_plan(fl: &Filter, time: Option<i64>, by: &GroupBy) -> Option<RollupPlan> {
    let other = !sums_answer(fl, true);
    let whole_hours = |bucket_ms: i64| bucket_ms > 0 && bucket_ms % HOUR_MS == 0; // every hour inside one bucket
    let grouping = time.is_none_or(whole_hours)
        && match by {
            GroupBy::All | GroupBy::Field(StrField::Kind) | GroupBy::Field(StrField::Model) => true,
            GroupBy::Time { bucket_ms } => whole_hours(*bucket_ms),
            GroupBy::Field(_) | GroupBy::Attribute(_) => false,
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
pub(crate) enum Plan {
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
        || fl.error_text.is_some()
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
    /// Cache read, cache write and reasoning tokens, input cost, output cost.
    more: Vec<Column<u64>>,
    first_token_ms: Column<u64>,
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
            more: [f::TR_CACHE_READ_TOKENS, f::TR_CACHE_WRITE_TOKENS, f::TR_REASONING_TOKENS, f::TR_INPUT_COST_NANOS, f::TR_OUTPUT_COST_NANOS]
                .iter()
                .map(|name| ff.u64(name))
                .collect::<tantivy::Result<_>>()?,
            first_token_ms: ff.u64(f::TR_FIRST_TOKEN_MS)?,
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
            cache_read_tokens: self.more[0].first(doc).unwrap_or(0),
            cache_write_tokens: self.more[1].first(doc).unwrap_or(0),
            reasoning_tokens: self.more[2].first(doc).unwrap_or(0),
            input_cost_nanos: self.more[3].first(doc).unwrap_or(0),
            output_cost_nanos: self.more[4].first(doc).unwrap_or(0),
            time_to_first_token_ms: self.first_token_ms.first(doc),
            input_preview: None,
            output_preview: None,
            step_spans: None,
        })
    }
}

/// A row of a sorted list: its sort key (time, id, id2) and where it is.
#[derive(Clone)]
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

/// A stored text field of a document ("" if absent).
fn text_of(d: &TantivyDocument, field: Field) -> &str {
    d.get_first(field).and_then(|v| v.as_str()).unwrap_or("")
}

/// One text to read from a stored span (`stored_texts`).
pub(crate) struct Want<'a> {
    pub trace_id: &'a str,
    pub span_id: &'a str,
    /// 0: its input. 1: its output.
    pub which: usize,
    /// Which copy of the span id (D140).
    pub of: Of<'a>,
}

/// Which copy of a span id a text is read from: a span id can have several (`write` twice).
pub(crate) enum Of<'a> {
    /// The long preview of a list: the copy whose text starts with this kept preview of the summary (exactly
    /// `KEPT_PREVIEW_CHARS` characters), at any start. The first live copy, when it does (a store with no copies:
    /// always). Else every live copy is looked at; of several that do, the least by the copy order (export.rs
    /// `least_copy`); none is an error.
    Starts(&'a str),
    /// The writer: the copy with this start, root flag and end. The summary's pick counted one span on its key, so one
    /// live copy has these and the text (trace.rs `Source::is_root`).
    One { started_at: i64, is_root: bool, ended_at: Option<i64> },
    /// The writer: the pick counted copies on its key (trace.rs `Tie`). Of the live copies with this start that are
    /// equal to `tie.fact` in the fact part, and `tie.best`: the least by the kept texts.
    Tied { started_at: i64, tie: &'a Tie },
}

/// For each of `wanted` with `look`: the live span documents of its trace with its span id that have its text and
/// fit its `Of` (all starts for `Starts`), in the order of the segments: the first one, or with `every` every one
/// (then every segment is looked at).
fn find_copies(s: &Searcher, fs: &Fields, wanted: &[Want], look: &[bool], every: bool) -> Result<Vec<Vec<DocAddress>>> {
    let mut found: Vec<Vec<DocAddress>> = vec![Vec::new(); wanted.len()];
    let mut order: Vec<usize> = (0..wanted.len()).filter(|i| look[*i]).collect();
    order.sort_by_key(|i| (wanted[*i].trace_id, wanted[*i].span_id)); // the trace id dictionary is read front to back
    let mut left = order.len();
    for (ord, seg) in s.segment_readers().iter().enumerate() {
        if left == 0 {
            break;
        }
        let (traces, spans) = (seg.inverted_index(fs.trace_id)?, seg.inverted_index(fs.span_id)?);
        // Opened only if this segment has one of the spans; the root flag and the end only for `Of::One`.
        let mut cols = None;
        let mut one_cols = None;
        for &i in &order {
            let w = &wanted[i];
            if !every && !found[i].is_empty() {
                continue;
            }
            let Some(t) = traces.terms().get(str::as_bytes(w.trace_id))? else { continue };
            let Some(sp) = spans.terms().get(str::as_bytes(w.span_id))? else { continue };
            let mut a = traces.read_postings_from_terminfo(&t, IndexRecordOption::Basic)?;
            let mut b = spans.read_postings_from_terminfo(&sp, IndexRecordOption::Basic)?;
            // The spans in both lists: of this trace, with this span id.
            let (mut x, mut y) = (a.doc(), b.doc());
            while x != TERMINATED && y != TERMINATED {
                if x < y {
                    x = a.seek(y);
                } else if y < x {
                    y = b.seek(x);
                } else {
                    let (has, start) = match &cols {
                        Some(c) => c,
                        None => {
                            let ff = seg.fast_fields();
                            cols.insert(([ff.bool(f::HAS_INPUT)?, ff.bool(f::HAS_OUTPUT)?], ff.i64(f::STARTED_AT)?))
                        }
                    };
                    let fits = !seg.is_deleted(x)
                        && has[w.which].first(x) == Some(true)
                        && match w.of {
                            Of::Starts(_) => true,
                            Of::Tied { started_at, .. } => start.first(x) == Some(started_at),
                            Of::One { started_at, is_root, ended_at } => {
                                let (root, end): &(Column<bool>, Column<i64>) = match &one_cols {
                                    Some(c) => c,
                                    None => {
                                        let ff = seg.fast_fields();
                                        one_cols.insert((ff.bool(f::IS_ROOT)?, ff.i64(f::ENDED_AT)?))
                                    }
                                };
                                start.first(x) == Some(started_at) && root.first(x) == Some(is_root) && end.first(x) == ended_at
                            }
                        };
                    if fits {
                        found[i].push(DocAddress::new(ord as SegmentOrdinal, x));
                        if !every {
                            left -= 1;
                            break;
                        }
                    }
                    x = a.advance();
                }
            }
        }
    }
    Ok(found)
}

/// The first `n` characters of texts of stored spans, in the order of `wanted`, and the number of stored spans read.
/// `s` is the span index. Each text is of a live span of that trace with that span id that has such a text
/// (`has_input`, `has_output`), the copy that `Want::of` says; "" if there is none, for the writer. A span id is
/// there more than once only when `write` gave it twice: an `upsert` leaves one.
///
/// Used where a summary names a span and does not have its text: by a list that asks for more characters than a
/// summary keeps (`Store::trace_texts`), and by the writer for an old span that starts to give a preview
/// (`Writer::commit_inner`). The rule that picks the span is in trace.rs (`Running`) only.
///
/// An error: a long preview of which no live copy starts with the kept preview of the summary. The summary is made
/// from the live spans at the same commit, so that is a fault (two indexes that are not at one commit, a document
/// written again with another text, a damaged file), never an answer.
// ponytail: two dictionary lookups per text per segment, until the span is found. Fine for a page of a list; a
// commit that needs very many of them (`repair` after a crash between the two commits of a big commit, a drop that
// cuts very many traces) pays one stored-span read per trace.
pub(crate) fn stored_texts(s: &Searcher, fs: &Fields, counts: &Counts, wanted: &[Want], n: usize) -> Result<(Vec<String>, u64)> {
    // A text with a pointer: up to 200 characters from the stored preview or the own values, more from the owners;
    // the copy order sees the whole texts (owners.rs).
    let mut owners = Texts::new(*fs, Cow::Borrowed(s.segment_readers()), CALL_CACHE, counts.clone());
    let tied: Vec<bool> = wanted.iter().map(|w| matches!(w.of, Of::Tied { .. })).collect();
    let first = find_copies(s, fs, wanted, &tied.iter().map(|t| !t).collect::<Vec<_>>(), false)?;
    let mut docs: HashMap<DocAddress, TantivyDocument> = HashMap::new();
    // Each stored span once (the root often gives both texts), in the order of the doc store.
    let read = |addrs: Vec<DocAddress>, docs: &mut HashMap<DocAddress, TantivyDocument>| -> Result<()> {
        let mut addrs: Vec<DocAddress> = addrs.into_iter().filter(|a| !docs.contains_key(a)).collect();
        addrs.sort_unstable();
        addrs.dedup();
        for a in addrs {
            docs.insert(a, s.doc::<TantivyDocument>(a)?);
        }
        Ok(())
    };
    read(first.iter().flatten().copied().collect(), &mut docs)?;
    let mut texts: Vec<String> = vec![String::new(); wanted.len()];
    let mut again = tied.clone(); // to look at every live copy
    for (i, (w, at)) in wanted.iter().zip(&first).enumerate() {
        let Some(a) = at.first() else {
            again[i] |= matches!(w.of, Of::Starts(_));
            continue;
        };
        let text = owners.start(s.segment_reader(a.segment_ord), a.doc_id, &docs[a], w.which, n)?;
        match w.of {
            Of::Starts(kept) if !text.starts_with(kept) => {
                testing::copy_tie(1);
                again[i] = true;
            }
            _ => texts[i] = text,
        }
    }
    if again.iter().any(|x| *x) {
        let every = find_copies(s, fs, wanted, &again, true)?;
        read(every.iter().flatten().copied().collect(), &mut docs)?;
        for (i, w) in wanted.iter().enumerate().filter(|(i, _)| again[*i]) {
            texts[i] = match w.of {
                Of::Starts(kept) => {
                    // The copies whose text starts with the kept preview, each whole: the copy order sees whole texts.
                    let mut fit: Vec<(TantivyDocument, DocAddress)> = Vec::new();
                    for a in &every[i] {
                        if owners.start(s.segment_reader(a.segment_ord), a.doc_id, &docs[a], w.which, n)?.starts_with(kept) {
                            fit.push((owners.whole(s.segment_reader(a.segment_ord), a.doc_id, docs[a].clone())?, *a));
                        }
                    }
                    if fit.is_empty() {
                        let what = format!("trace {:?}: no live copy of span {:?} has a text that starts with the preview that the summary keeps", w.trace_id, w.span_id);
                        return Err(Error::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, what)));
                    }
                    let whole: Vec<TantivyDocument> = fit.iter().map(|f| f.0.clone()).collect();
                    let best = fit[least_copy(fs, &whole)?].1;
                    owners.start(s.segment_reader(best.segment_ord), best.doc_id, &docs[&best], w.which, n)?
                }
                Of::Tied { tie, .. } => {
                    let mut best: Option<[String; 2]> = tie.best.clone();
                    for a in &every[i] {
                        let fact = stored_fact(fs, &owners.whole(s.segment_reader(a.segment_ord), a.doc_id, docs[a].clone())?)?;
                        if let (true, Some(k)) = (fact_cmp(&fact, &tie.fact).is_eq(), kept_texts(&fact)) {
                            if best.as_ref().is_none_or(|b| k < [b[0].as_str(), b[1].as_str()]) {
                                best = Some(k.map(str::to_string));
                            }
                        }
                    }
                    best.map(|b| preview(&b[w.which], n).to_string()).unwrap_or_default()
                }
                Of::One { .. } => unreachable!("read in the first pass"),
            };
        }
    }
    Ok((texts, docs.len() as u64))
}

impl Store {
    /// Runs a query. `parallel`: spread the segments over the search threads. Worth it for queries that visit many
    /// documents, when the index has more than one segment and enough documents: handing work to threads costs
    /// about as much as a query over a few thousand documents. (The traces index has few, large segments.)
    pub(crate) fn run<C: Collector>(&self, s: &Searcher, q: &dyn Query, c: &C, parallel: bool) -> Result<C::Fruit> {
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
        let (top, next) = c.page(c.finish(s, &self.fields, &self.owner_counts, top)?, list, limit);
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
    /// Documents with the same (rank, id, id2) as the worst one in the full heap: copies of one span (`write`
    /// twice). They stay candidates, all of them, so that `finish` orders the copies of a key by the copy order and
    /// never by their places in the index (D143). Empty in a store with no copies.
    ties: Vec<(i64, u64, u64, DocId)>,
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
            ties: Vec::new(),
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
            return;
        }
        let worst = self.heap.peek().unwrap().0;
        match (key.0, key.1, key.2).cmp(&(worst.0, worst.1, worst.2)) {
            std::cmp::Ordering::Less => {}
            std::cmp::Ordering::Equal => self.ties.push(key), // a copy of the worst row
            std::cmp::Ordering::Greater => {
                let Reverse(out) = self.heap.pop().unwrap();
                self.heap.push(Reverse(key));
                let now = self.heap.peek().unwrap().0;
                if (out.0, out.1, out.2) == (now.0, now.1, now.2) {
                    self.ties.push(out); // still a copy of the worst row
                }
            }
        }
    }
    fn harvest(self) -> Vec<Cand> {
        // The copies of the worst row kept; the ties of a worse row are out.
        let worst = self.heap.peek().map(|Reverse(w)| (w.0, w.1, w.2));
        let ties = self.ties.into_iter().filter(|t| Some((t.0, t.1, t.2)) == worst);
        self.heap.into_iter().map(|Reverse(k)| k).chain(ties).map(|(k, o1, o2, doc)| (k, o1, o2, DocAddress::new(self.seg, doc))).collect()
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

    /// Candidates of all segments -> the best `limit` hits, in order. Rows with one key are copies of one span
    /// (`write` twice): of a list of spans, they come by the copy order of their stored values (export.rs
    /// `order_copies`, D143), so that the `n` of a cursor skips the same copies on every page of one commit, also
    /// when a merge moved the documents between two pages. A key with one row does no such work.
    fn finish(&self, s: &Searcher, fs: &Fields, counts: &Counts, mut cands: Vec<Cand>) -> Result<Vec<Hit>> {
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
        // Copies are seen by the sort itself: a list with no copies does no other compare.
        let copies = std::cell::Cell::new(false);
        hits.sort_unstable_by(|a, b| {
            (if newest { b.time.cmp(&a.time) } else { a.time.cmp(&b.time) }).then_with(|| (&a.id, &a.id2).cmp(&(&b.id, &b.id2))).then_with(|| {
                copies.set(true);
                std::cmp::Ordering::Equal
            })
        });
        if copies.get() {
            for run in hits.chunk_by_mut(|a, b| (a.time, &a.id, &a.id2) == (b.time, &b.id, &b.id2)).filter(|r| r.len() > 1) {
                if self.time_field == f::STARTED_AT {
                    // The copy order sees the whole texts of the copies (owners.rs).
                    let mut texts = Texts::new(*fs, Cow::Borrowed(s.segment_readers()), CALL_CACHE, counts.clone());
                    let docs = run
                        .iter()
                        .map(|h| texts.whole(s.segment_reader(h.addr.segment_ord), h.addr.doc_id, s.doc::<TantivyDocument>(h.addr)?))
                        .collect::<Result<Vec<_>>>()?;
                    let was: Vec<Hit> = run.to_vec();
                    for (slot, i) in run.iter_mut().zip(order_copies(fs, &docs)?) {
                        *slot = was[i].clone();
                    }
                } else {
                    // A summary or a session row has one document per key; never two at one commit.
                    run.sort_unstable_by_key(|h| h.addr);
                }
            }
        }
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
pub(crate) struct DistinctStr(pub(crate) &'static str);
/// None: no document of the segment has a value (a segment of the traces index with no trace id: session scores).
pub(crate) struct DistinctStrSeg(Option<StrColumn>, Vec<u64>);

impl Collector for DistinctStr {
    type Fruit = HashSet<String>;
    type Child = DistinctStrSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<DistinctStrSeg> {
        Ok(DistinctStrSeg(seg.fast_fields().str(self.0)?, Vec::new()))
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
        if let Some(col) = &self.0 {
            self.1.extend(col.term_ords(doc));
        }
    }
    fn harvest(mut self) -> Vec<String> {
        // Ordinals are per segment: turn them into strings before segments are merged.
        self.1.sort_unstable();
        self.1.dedup();
        self.0.map_or_else(Vec::new, |col| ords_to_strings(&col, &self.1))
    }
}

pub(crate) fn ords_to_strings(col: &StrColumn, sorted_ords: &[u64]) -> Vec<String> {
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
pub(crate) struct NumSet {
    pub(crate) words: Vec<u64>,
    pub(crate) len: u64,
}

impl NumSet {
    pub(crate) fn contains(&self, n: u64) -> bool {
        self.words.get((n >> 6) as usize).is_some_and(|w| w >> (n & 63) & 1 == 1)
    }

    /// Adds `n`. False: it was in the set.
    pub(crate) fn insert(&mut self, n: u64) -> bool {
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
pub(crate) struct DistinctNum;
pub(crate) struct DistinctNumSeg(Column<u64>, Vec<u64>);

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
pub(crate) struct InNumSet(pub(crate) Arc<NumSet>);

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

/// A value column that percentiles read, and what to keep of it.
#[derive(Clone, Copy)]
struct ValCol {
    metric: Metric,
    /// Keep every value (exact percentiles).
    exact: bool,
    /// Keep a sketch of the values (approximate percentiles).
    approx: bool,
}

/// Count + exact sums per group, and the values for percentiles.
struct GroupSum {
    /// The width of the time buckets of a query with two keys. None: one key.
    time: Option<i64>,
    /// The key of the groups: `group_by`, or `then_by` when the query has one.
    by: GroupBy,
    metrics: Vec<Metric>,
    vals: Vec<ValCol>,
    attributes: Field,
}

/// What a group collects.
#[derive(Default)]
struct Acc {
    count: u64,
    sums: Vec<u128>,
    /// One entry per `GroupSum::vals`. Only when percentiles are asked for, and one pointer wide: a group of a
    /// sums-only query stays small (group by trace: many groups).
    #[allow(clippy::box_collection)]
    values: Option<Box<Vec<Values>>>,
}

/// The values of one column, of the spans of a group that have one.
#[derive(Clone, Default)]
struct Values {
    /// Every one, if `ValCol::exact`.
    all: Vec<u64>,
    /// A sketch, if `ValCol::approx`.
    sketch: Sketch,
}

impl Acc {
    fn with_sums(n: usize) -> Acc {
        Acc { sums: vec![0; n], ..Default::default() }
    }

    fn merge(&mut self, o: Acc) {
        self.count += o.count;
        self.sums.iter_mut().zip(o.sums).for_each(|(a, b)| *a += b);
        match (&mut self.values, o.values) {
            (Some(vs), Some(o)) => vs.iter_mut().zip(*o).for_each(|(v, o)| {
                v.all.extend(o.all);
                v.sketch.merge(o.sketch);
            }),
            (vs @ None, o) => *vs = o,
            (Some(_), None) => {}
        }
    }
}

/// A finished group: sums still in 128 bits (the sum of a whole series may not fit a row).
struct Done {
    count: u64,
    sums: Vec<u128>,
    percentiles: Vec<Option<u64>>,
}

/// Rows by key, then by `sort` (ties stay in key order; rows with no value last in both orders), cut to `limit`.
fn top(mut rows: Vec<(GroupKey, Done)>, sort: Option<GroupSort>, limit: Option<usize>) -> Vec<(GroupKey, Done)> {
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    if let Some(GroupSort { by, order }) = sort {
        let v = |d: &Done| match by {
            GroupSortBy::Count => Some(d.count as u128),
            GroupSortBy::Sum(i) => Some(d.sums[i]),
            GroupSortBy::Percentile(i) => d.percentiles[i].map(u128::from),
        };
        // stable: ties stay in key order
        rows.sort_by(|a, b| match (v(&a.1), v(&b.1)) {
            (Some(x), Some(y)) if order == Order::Desc => y.cmp(&x),
            (Some(x), Some(y)) => x.cmp(&y),
            (x, y) => y.is_some().cmp(&x.is_some()), // no value last
        });
    }
    if let Some(n) = limit {
        rows.truncate(n);
    }
    rows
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
    /// An attribute path. There is no column: the groups are made at the end of the segment, from the list of
    /// spans of each value of the path (`GroupSumSeg::by_attribute`). `path`: what the terms of those values start
    /// with (the path and a 0 byte).
    Attr { inv: Arc<tantivy::InvertedIndexReader>, path: Vec<u8> },
}

/// The group of a document in its segment: (time bucket, key). A term ordinal, a bucket index as bits, the index of
/// an attribute value, or None for "no value". With one key the time part is `Some(0)`.
type Local = (Option<u64>, Option<u64>);

impl SegKey {
    /// `attributes`: the attributes field of a segment of spans. None: the segment holds saved-sum rows.
    fn open(seg: &SegmentReader, g: &GroupBy, attributes: Option<Field>) -> tantivy::Result<SegKey> {
        let ff = seg.fast_fields();
        Ok(match (g, attributes) {
            (GroupBy::All, _) => SegKey::All,
            (GroupBy::Field(sf), _) => ff.str(sf.name())?.map_or(SegKey::Absent, SegKey::Str),
            (GroupBy::Attribute(path), Some(field)) => SegKey::Attr {
                inv: seg.inverted_index(field)?,
                path: Term::from_field_json_path(field, path, true).serialized_value_bytes().to_vec(),
            },
            (GroupBy::Attribute(_), None) => SegKey::Absent, // a saved-sum row has no attributes
            (GroupBy::Time { bucket_ms }, None) => SegKey::Hours(ff.i64(f::RU_HOUR)?, *bucket_ms),
            (GroupBy::Time { bucket_ms }, Some(_)) => SegKey::Time(ff.i64(f::STARTED_AT)?, *bucket_ms),
        })
    }

    /// The time buckets of a query with two keys.
    fn open_time(seg: &SegmentReader, time: Option<i64>, attributes: Option<Field>) -> tantivy::Result<Option<SegKey>> {
        time.map(|bucket_ms| SegKey::open(seg, &GroupBy::Time { bucket_ms }, attributes)).transpose()
    }

    /// The group of a document (the first one, for a field with many values).
    fn one(&self, doc: DocId) -> Option<u64> {
        match self {
            SegKey::All => Some(0),
            SegKey::Str(c) => c.term_ords(doc).next(),
            SegKey::Absent | SegKey::Attr { .. } => None,
            SegKey::Time(c, b) => c.first(doc).map(|t| t.div_euclid(*b) as u64),
            SegKey::Hours(c, b) => c.first(doc).map(|h| (h as i128 * HOUR_MS as i128).div_euclid(*b as i128) as i64 as u64),
        }
    }

    /// Calls `f` with every group of a document: one, or one per value of a field with many values (tags).
    fn each(&self, doc: DocId, mut f: impl FnMut(Option<u64>)) {
        let SegKey::Str(c) = self else { return f(self.one(doc)) };
        let mut ords = c.term_ords(doc);
        match (ords.next(), ords.next()) {
            (first, None) => f(first),
            (first, second) => {
                // A value given twice on one span counts once.
                let mut all: Vec<u64> = first.into_iter().chain(second).chain(ords).collect();
                all.sort_unstable();
                all.dedup();
                all.into_iter().for_each(|ord| f(Some(ord)));
            }
        }
    }

    /// The keys of these groups of the segment. `values`: the values of an attribute path, by their index.
    fn names(&self, mut locals: Vec<Option<u64>>, values: &[GroupKey]) -> HashMap<Option<u64>, GroupKey> {
        locals.sort_unstable();
        locals.dedup();
        let named = |name: &dyn Fn(u64) -> GroupKey| locals.iter().map(|k| (*k, k.map_or(GroupKey::Missing, name))).collect();
        match self {
            SegKey::All => named(&|_| GroupKey::All),
            SegKey::Absent => named(&|_| GroupKey::Missing),
            // bucket start = index * width; in i128 because it can be below i64::MIN. Clamp: the first bucket.
            SegKey::Time(_, b) | SegKey::Hours(_, b) => named(&|k| GroupKey::Time((k as i64 as i128 * *b as i128).max(i64::MIN as i128) as i64)),
            SegKey::Attr { .. } => named(&|k| values[k as usize].clone()),
            SegKey::Str(col) => {
                let ords: Vec<u64> = locals.iter().flatten().copied().collect(); // sorted: None comes first
                let names = ords_to_strings(col, &ords);
                let mut out: HashMap<Option<u64>, GroupKey> = ords.into_iter().map(Some).zip(names.into_iter().map(GroupKey::Str)).collect();
                if locals.first() == Some(&None) {
                    out.insert(None, GroupKey::Missing);
                }
                out
            }
        }
    }
}

/// The groups of a segment under their keys: `time` names the bucket (two keys), `key` the group.
fn name_groups(time: Option<&SegKey>, key: &SegKey, values: &[GroupKey], acc: HashMap<Local, Acc>) -> Groups {
    let times = time.map(|t| t.names(acc.keys().map(|k| k.0).collect(), &[]));
    let keys = key.names(acc.keys().map(|k| k.1).collect(), values);
    let mut out = Groups::with_capacity(acc.len());
    for ((t, k), a) in acc {
        let name = match &times {
            None => (keys[&k].clone(), None),
            Some(times) => (times[&t].clone(), Some(keys[&k].clone())),
        };
        // two local groups can be one key: never for one segment today, but merging is always right
        merge_groups(&mut out, [(name, a)]);
    }
    out
}

fn merge_groups(out: &mut Groups, more: impl IntoIterator<Item = ((GroupKey, Option<GroupKey>), Acc)>) {
    for (k, acc) in more {
        match out.entry(k) {
            std::collections::hash_map::Entry::Occupied(mut e) => e.get_mut().merge(acc),
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(acc);
            }
        }
    }
}

/// The key of an attribute term: its value bytes (`[type][value]`). None: not a string, a number or a boolean.
pub(crate) fn attr_key(value: &[u8]) -> Option<GroupKey> {
    let v = ValueBytes::wrap(value);
    Some(match Type::from_code(*value.first()?)? {
        Type::Str => GroupKey::Str(v.as_str()?.to_string()),
        Type::Bool => GroupKey::Bool(v.as_bool()?),
        Type::I64 => GroupKey::Num(Num::Int(v.as_i64()?)),
        Type::U64 => GroupKey::Num(Num::UInt(v.as_u64()?)),
        Type::F64 => GroupKey::Num(Num::Float(v.as_f64()?)),
        _ => return None,
    })
}

/// A span column that a metric sums.
enum SumCol {
    U64(Column<u64>),
    /// true counts 1
    Bool(Column<bool>),
}

/// The sums of the groups of one segment.
struct SegSums {
    cols: Vec<SumCol>,
    /// The value columns, when percentiles are asked for.
    vals: Vec<(Column<u64>, ValCol)>,
    acc: HashMap<Local, Acc>,
}

impl SegSums {
    /// Adds a span to a group.
    fn add(&mut self, doc: DocId, group: Local) {
        let (n, n_vals) = (self.cols.len(), self.vals.len());
        let e = self.acc.entry(group).or_insert_with(|| Acc::with_sums(n));
        e.count += 1;
        for (sum, col) in e.sums.iter_mut().zip(&self.cols) {
            *sum += match col {
                SumCol::U64(c) => c.first(doc).unwrap_or(0) as u128,
                SumCol::Bool(c) => c.first(doc).unwrap_or(false) as u128,
            };
        }
        for (i, (col, keep)) in self.vals.iter().enumerate() {
            if let Some(v) = col.first(doc).or(keep.metric.none_is_zero().then_some(0)) {
                let vs = &mut e.values.get_or_insert_with(|| Box::new(vec![Values::default(); n_vals]))[i];
                if keep.exact {
                    vs.all.push(v);
                }
                if keep.approx {
                    vs.sketch.add(v);
                }
            }
        }
    }
}

struct GroupSumSeg {
    time: Option<SegKey>,
    key: SegKey,
    /// The matching spans, when the key is an attribute: their groups are made in `harvest`.
    docs: Option<BitSet>,
    sums: SegSums,
}

/// (bucket, key) -> what the group collected. The key is None when the query has one key.
type Groups = HashMap<(GroupKey, Option<GroupKey>), Acc>;

impl Collector for GroupSum {
    type Fruit = Groups;
    type Child = GroupSumSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<GroupSumSeg> {
        let ff = seg.fast_fields();
        let key = SegKey::open(seg, &self.by, Some(self.attributes))?;
        let cols = self
            .metrics
            .iter()
            .map(|m| match m {
                Metric::ErrorCount => Ok(SumCol::Bool(ff.bool(m.name())?)),
                _ => Ok(SumCol::U64(ff.u64(m.name())?)),
            })
            .collect::<tantivy::Result<Vec<_>>>()?;
        let vals = self.vals.iter().map(|v| Ok((ff.u64(v.metric.name())?, *v))).collect::<tantivy::Result<Vec<_>>>()?;
        Ok(GroupSumSeg {
            time: SegKey::open_time(seg, self.time, Some(self.attributes))?,
            docs: matches!(key, SegKey::Attr { .. }).then(|| BitSet::with_max_value(seg.max_doc())),
            key,
            sums: SegSums { cols, vals, acc: HashMap::new() },
        })
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<tantivy::Result<Groups>>) -> tantivy::Result<Groups> {
        let mut out = Groups::new();
        for fr in fruits {
            merge_groups(&mut out, fr?);
        }
        Ok(out)
    }
}

/// Count and sums per group over saved-sum rows (rollup.rs): the same answer as `GroupSum` over their spans.
struct RollupSum {
    time: Option<i64>,
    by: GroupBy,
    metrics: Vec<Metric>,
}

struct RollupSumSeg {
    time: Option<SegKey>,
    key: SegKey,
    count: Column<u64>,
    errors: Column<u64>,
    /// (low, high) 64 bits of the saved sums (`rollup::values`).
    sums: Vec<(Column<u64>, Column<u64>)>,
    metrics: Vec<Metric>,
    acc: HashMap<Local, Acc>,
}

impl Collector for RollupSum {
    type Fruit = Groups;
    type Child = RollupSumSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<RollupSumSeg> {
        let ff = seg.fast_fields();
        let sums = crate::rollup::sum_cols(seg)?;
        Ok(RollupSumSeg {
            time: SegKey::open_time(seg, self.time, None)?,
            key: SegKey::open(seg, &self.by, None)?,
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
                Metric::ErrorCount => self.errors.first(doc).unwrap_or(0) as u128,
                m => m.saved().iter().map(|&i| sum(i)).sum(),
            })
            .collect();
        let count = self.count.first(doc).unwrap_or(0);
        let group = (self.time.as_ref().map_or(Some(0), |t| t.one(doc)), self.key.one(doc));
        let e = self.acc.entry(group).or_insert_with(|| Acc::with_sums(vals.len()));
        e.count += count;
        e.sums.iter_mut().zip(vals).for_each(|(a, b)| *a += b);
    }
    fn harvest(self) -> Groups {
        name_groups(self.time.as_ref(), &self.key, &[], self.acc)
    }
}

impl GroupSumSeg {
    /// The groups of the matching spans `docs` by the values of an attribute path. One term per value: its list
    /// of spans gives the group of each matching span in it. A span in no list has no value.
    fn by_attribute(&mut self, docs: BitSet) -> tantivy::Result<Vec<GroupKey>> {
        let SegKey::Attr { inv, path } = &self.key else { return Ok(vec![]) };
        let time = |doc: DocId| self.time.as_ref().map_or(Some(0), |t| t.one(doc));
        let mut values = Vec::new();
        let mut rest = docs.clone();
        if docs.len() > 0 {
            // The terms of the path: `[path]\0[type][value]`. A longer path goes on with the byte 1 in place of the 0.
            let mut end = path.clone();
            *end.last_mut().expect("a path ends with a 0 byte") = 1;
            let mut terms = inv.terms().range().ge(path).lt(&end).into_stream()?;
            while terms.advance() {
                let Some(key) = attr_key(&terms.key()[path.len()..]) else { continue };
                let mut spans = inv.read_postings_from_terminfo(terms.value(), IndexRecordOption::Basic)?;
                let mut doc = spans.doc();
                while doc != TERMINATED {
                    if docs.contains(doc) {
                        rest.remove(doc);
                        self.sums.add(doc, (time(doc), Some(values.len() as u64)));
                    }
                    doc = spans.advance();
                }
                values.push(key);
            }
        }
        let mut rest = BitSetDocSet::from(rest);
        while rest.doc() != TERMINATED {
            self.sums.add(rest.doc(), (time(rest.doc()), None));
            rest.advance();
        }
        Ok(values)
    }
}

impl SegmentCollector for GroupSumSeg {
    type Fruit = tantivy::Result<Groups>;
    fn collect(&mut self, doc: DocId, _: Relevance) {
        if let Some(docs) = &mut self.docs {
            docs.insert(doc);
            return;
        }
        let time = self.time.as_ref().map_or(Some(0), |t| t.one(doc));
        let sums = &mut self.sums;
        self.key.each(doc, |k| sums.add(doc, (time, k)));
    }
    fn harvest(mut self) -> tantivy::Result<Groups> {
        let values = match self.docs.take() {
            Some(docs) => self.by_attribute(docs)?,
            None => vec![],
        };
        Ok(name_groups(self.time.as_ref(), &self.key, &values, self.sums.acc))
    }
}
