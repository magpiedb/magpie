//! Queries: search, count, get_trace, find_traces, aggregate. Each maps to benchmark queries (`bench/SPEC.md`).

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::ops::Bound;
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Deserializer, Serialize};
use tantivy::collector::{Collector, Count, DocSetCollector, SegmentCollector};
use tantivy::columnar::{Column, NumericalValue, StrColumn, TermOrdHit};
use tantivy::index::InvertedIndexReader;
use tantivy::query::{
    AllQuery, BitSetDocSet, BooleanQuery, ConstScorer, EmptyQuery, EnableScoring, Explanation, FastFieldRangeQuery, Occur, PhraseQuery, Query, RangeQuery, Scorer,
    TermQuery, TermSetQuery, Weight,
};
use tantivy::schema::{Field, IndexRecordOption, Value as _};
use tantivy::{BitSet, DocAddress, DocId, DocSet, Searcher, SegmentOrdinal, SegmentReader, TantivyDocument, Term, TERMINATED};

use crate::rollup::HOUR_MS;
use crate::span::{f, Fields, DOC_ROLLUP, DOC_SCORE, DOC_TRACE};
use crate::idset::IdSet;
use crate::store::testing::{self, ScoreJoin, HELD};
use crate::store::column_text;
use crate::stored::{Parts, Stored};
use crate::termfile::{After, Terms};
use crate::export::{least_copy, order_copies};
use crate::owners::{read_trace, Counts, Owners, Texts, CALL_CACHE};
use crate::packs::{At, Frames, Set, CALL_FRAMES};
use crate::trace::{fact, fact_cmp, kept_texts, preview, SpanFact, Tie, KEPT_PREVIEW_CHARS};
use crate::{Error, Result, Score, Span, Store};

/// Relevance score of a hit. Never used: results are sorted by time.
type Relevance = tantivy::Score;

// JSON: every query type and result below has one JSON shape, used by the Node package, the server and every later
// binding: camelCase field names, unknown fields refused, `null` the same as a missing field. Shared examples with
// their answers: testdata/query-examples.json.

/// The `limit` of a search, trace or session query that gives none.
///
/// That is: when the JSON leaves it out or sends `null`, and in the Rust `Default` of these queries.
// ANU-93: it was 0 in the Rust `Default`, so `..Default::default()` gave the count and no rows.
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

/// How a text is searched, in the `input` or `output` of a span.
///
/// A text is split into words the same way it was indexed (lowercase). JSON: `{"words": "refund policy"}`,
/// `{"phrase": "refund policy"}`, `{"contains": "fund pol"}` or `{"prefix": "refund pol"}`.
///
/// In `Words`, a space is what makes two words free of each other. Characters with no space between them are found
/// together, in their order:
///
/// - `e-mail` is `e` next to `mail`
/// - `user@example.com` is that address
/// - a run of Thai, Korean or Chinese characters is that run
///
/// `Contains` and `Prefix` also find a part of a word. They read the list of the different words of each segment, and a
/// short piece matches many of them, so it is slower.
///
/// These are errors (`Error::InvalidQuery`):
///
/// - a phrase of 4,096 positions or more (a position is a word, or a word too long to index between two words)
/// - a phrase with 64 or more words too long to index in a row between two of its words (63 are answered)
/// - a `Contains` or `Prefix` of several pieces that match more than 16,384 different words in one segment
///
/// A word of 256 bytes or more is too long to index. `Phrase`, `Contains` and `Prefix` are one phrase each; in `Words`
/// each part between spaces is one, so `Words` takes any number of words.
// A text of Thai, Korean or Chinese is indexed as pairs of characters or one character at a time: if the parts were
// free of each other, a word would hit every text that has its pieces in other places. The cost of `Contains` and
// `Prefix` follows the number of different words (contains.rs).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Text {
    /// Every part between spaces must occur in the span (each in input or in output). A part of several words
    /// (`e-mail`, `内存不足`) is a phrase.
    Words(String),
    /// The words must occur next to each other, in this order, in input or in output.
    Phrase(String),
    /// The string as typed for `LIKE '%...%'`, also inside words.
    ///
    /// - One piece is found anywhere in a word: `und` finds `refund`, `funding` and `REFUNDED`.
    /// - Of several pieces, the first is the end of a word, the last is the start of a word, and the pieces between are
    ///   whole words, all next to each other: `fund pol` finds `refund policy`.
    /// - Signs and spaces are not in the index: `a-b`, `a b` and `a,b` are the same string. Signs and spaces at the two
    ///   ends are left out.
    /// - One character of Thai or Korean finds the runs that have it.
    ///
    /// Several pieces that match more than 16,384 different words in one segment are an error.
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
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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
    /// Text to find in the span's `input` alone, by the rules of `text`: every part of it must be in the input.
    /// JSON: `{"inputText": {"words": "refund policy"}}`.
    ///
    /// With `output_text` in the same filter, both must hold on one span. Not in a filter of `delete_traces`.
    // The two fields are the LAST ones and are left out of the JSON when not set (ANU-162): a filter is read from a
    // JSON list by place, and the JSON of a filter with neither field is the JSON of every build before. That JSON
    // is the record of a delete by filter in the write log, which a build of before must still read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_text: Option<Text>,
    /// Text to find in the span's `output` alone, by the rules of `text`: every part of it must be in the output.
    /// JSON: `{"outputText": {"phrase": "refund policy"}}`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_text: Option<Text>,
}

impl Filter {
    /// Has the filter a text on one side (`input_text`, `output_text`), at any level?
    pub(crate) fn has_side_text(&self) -> bool {
        self.input_text.is_some() || self.output_text.is_some() || self.and.iter().chain(self.or.iter().flatten()).chain(self.not.as_deref()).any(Filter::has_side_text)
    }
}

impl TraceFilter {
    /// Has a span condition of the filter a text on one side (`Filter::has_side_text`), at any level? Ask only
    /// after the depth rule (`check_depth`): it calls itself for each level.
    pub(crate) fn has_side_text(&self) -> bool {
        self.root.iter().chain(&self.any_span).any(Filter::has_side_text) || self.and.iter().chain(self.or.iter().flatten()).chain(self.not.as_deref()).any(TraceFilter::has_side_text)
    }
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

/// The query of a filter (`Store::build_parts`).
pub(crate) enum Built {
    /// One query answers for every document: no pack, or no text.
    Plain(Box<dyn Query>),
    /// Two answers that add up (docs/pack-design.md 8.1): the documents that are not packed, and the packed ones.
    Packs(crate::packs::Joined),
}

/// A range of one total of a trace: `min <= value <= max`.
///
/// Each end may be left out. A trace with no value for the total (a duration, while no span has ended) is in no range,
/// not even `{}`. `min` above `max` matches no trace.
///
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
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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

/// Conditions on a score. All set conditions must hold.
///
/// In a trace query (`any_score`): on the scores of a trace (on the trace itself or on one of its spans). In
/// `Store::aggregate_scores`: on the scores that are summed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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

/// Finds traces: a trace must meet every condition that is given.
///
/// The conditions are `filter`, `root`, each entry of `any_span` (at least one span of the trace matches it) and of
/// `any_score` (at least one score matches it), and `steps`. Different entries of `any_span` may match different spans.
///
/// `root`, `any_span` and `any_score` mean the same as the fields of `TraceFilter` with these names; here they are for
/// the query with no `or` and no `not`.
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
    /// Step search: spans of the trace that meet these steps, in order, in the tree, in counts, and steps that must not
    /// happen.
    ///
    /// At most `MAX_STEPS` steps. Each matching trace gives the spans of its steps (`TraceRef::step_spans`). Only here,
    /// not in `TraceFilter`: a delete and the sums of scores do not take it.
    ///
    /// A query that is too big is an error that says how to narrow it: more than 50,000 traces to check, 200,000 spans
    /// of the steps or 200,000 parents to read, or 20,000,000 steps of work.
    // ANU-109, steps.rs (`StepLimits`); not in `TraceFilter`: D382.
    #[serde(deserialize_with = "crate::null_default")]
    pub steps: Vec<crate::steps::Step>,
    /// By trace start; ties by trace id ascending.
    #[serde(deserialize_with = "crate::null_default")]
    pub sort: Sort,
    /// 0 = only the count. JSON: `DEFAULT_LIMIT` when left out or `null`.
    #[serde(default = "default_limit", deserialize_with = "limit_or_default")]
    pub limit: usize,
    /// The `next_cursor` of the page before: this page starts right after it, with no offset. None: the first page. A
    /// cursor of another `sort`, or of the other list, is an error.
    ///
    /// A cursor is a position in the sort order, not a saved result: each page is read as of its own call. While writes
    /// go on:
    ///
    /// - a row whose sort key (its start) does not change is returned exactly once, in order
    /// - a new row that sorts before the position (with `Newest`: newer than page 1) is not returned, and does not
    ///   shift later pages
    /// - a new row that sorts after the position is returned on a later page
    /// - a row whose start changes during the walk (an earlier span of the trace arrives, a span is written again) can
    ///   come twice or not at all
    ///
    /// `count` is always of all matching traces.
    pub cursor: Option<String>,
    /// Give each trace the first `preview_chars` characters (Unicode scalar values) of its root span's input and
    /// output.
    ///
    /// - No input on the root: the input of the earliest span that has one (start, then span id).
    /// - No output on the root: the output of the span that ended last among those that have one (ties: the earlier
    ///   start, then the smaller span id).
    ///
    /// Session rows use the same rule. The root is `TraceRef::root_span_id`.
    ///
    /// Up to 200 characters (`KEPT_PREVIEW_CHARS`) come from the trace's summary, and no stored span is read. With
    /// more, the stored span of each longer text is read.
    pub preview_chars: Option<usize>,
    /// Branches of steps: the trace matches the steps of one branch at least (each as `steps`). The answer is the
    /// first branch, in list order, that holds (`TraceRef::step_branch`), with the spans of its steps.
    ///
    /// 1 to 8 branches, each of 1 to 16 steps, at most 64 steps in all. Not with `steps`. A relation names a step of
    /// its own branch. The bounds of `steps` are for all branches together.
    pub any_of: Option<Vec<Vec<crate::steps::Step>>>,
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
            any_of: None,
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
    /// Only when the query has `any_of`: the branch that matched (from 0), whose steps `step_spans` follows. Left out
    /// of the JSON otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_branch: Option<usize>,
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

/// One page of `Store::find_trace_ids`: a `TraceList` with the ids only.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceIdList {
    /// All matching traces, not only the returned ones (and not only those after the cursor).
    pub count: u64,
    pub trace_ids: Vec<String>,
    /// Give it back as `cursor` for the next page, here or to `find_traces`. None: no trace after this page (at the
    /// time of the query).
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
    pub(crate) fn name(self) -> &'static str {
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

/// What makes a group of spans.
///
/// JSON: `"all"`, `{"field": "model"}`, `{"attribute": "user.plan"}` or `{"time": {"bucketMs": 3600000}}`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum GroupBy {
    /// One group for all matching spans.
    #[default]
    All,
    Field(StrField),
    /// One group per value at this attribute path.
    ///
    /// The path is read as in `Filter::attributes`: `user.plan` is `{"user": {"plan": ..}}` or the flat key
    /// `user.plan`. A value is a string, a number or a boolean, and the key keeps its type: `"1"`, `1` and `true` are
    /// three groups (`1.0` is `1`).
    ///
    /// - A span with a list at the path is in the group of each value of the list (once per value).
    /// - A span with no value there (no attributes, no such path, `null`, an object) is in `Missing`.
    /// - A string of more than 65,530 bytes is not in the index: its span is in `Missing`.
    ///
    /// Attributes have no column. Each segment reads, for every value of the path, the list of the spans that have it,
    /// whatever the filter: a path with very many values is slow.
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
    pub(crate) fn name(self) -> &'static str {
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
    pub(crate) fn saved(self) -> &'static [usize] {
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
    pub(crate) fn none_is_zero(self) -> bool {
        matches!(self, Metric::CacheReadTokens | Metric::CacheWriteTokens | Metric::ReasoningTokens)
    }
}

/// A percentile of one value of the spans of a group: the duration (ms), or the value that `of` names.
///
/// Spans with no value do not count: spans that have not ended (duration), spans with no such cost, spans with no time
/// to first token (never taken as 0). A span always has its token counts, the cached and reasoning ones too: 0 when not
/// given.
///
/// - Exact: nearest rank, the value at rank `ceil(p / 100 * n)` (at least 1) of the `n` values in ascending order. So p
///   0 is the smallest, p 100 the largest, and the answer is always a value that occurred.
/// - `approx`: from a sketch, at most 1% off the exact answer (`|answer - exact| <= exact / 100`); p 0 and p 100 are
///   exact.
///
/// Memory: exact takes 8 bytes per matching span that has a value, and more at the peak. `approx` takes at most about
/// 4,500 buckets per group, whatever the span count.
///
/// JSON: `{"p": 95}`, `{"p": 99.9, "approx": true}`, `{"p": 95, "of": "costNanos"}`,
/// `{"p": 95, "of": "timeToFirstTokenMs"}`.
// The peak: while the parts of the segments are put together. The sketch: percentile.rs.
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

/// Rows by one value instead of by key.
///
/// Ties: key ascending. Rows with no value (a percentile of a group where no span has a value) come last in both
/// orders. With `then_by` the sort is of the series, not of the rows: see `AggregateQuery::then_by`.
///
/// JSON: `{"by": {"sum": 0}, "order": "desc"}`; `order` defaults to `"desc"`.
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
    /// A second key, for a time series per value: a field or an attribute.
    ///
    /// `group_by` must be a time bucket, else it is an error; this key cannot be `All` or a time bucket. One row per
    /// bucket and value: `key` is the bucket, `key2` the value.
    ///
    /// Cost per model per hour: `{"groupBy": {"time": {"bucketMs": 3600000}}, "thenBy": {"field": "model"}, "metrics":
    /// ["costNanos"]}`
    ///
    /// A series is one value over all buckets, and `sort` and `limit` are about the series, not single rows:
    ///
    /// - the series are put in order by their count, sum or percentile over ALL matching spans (`sort`; None: by key)
    /// - the first `limit` series are kept, and every bucket of a kept series is returned
    ///
    /// So "top 10 users by cost, per day" is `sort: {"by": {"sum": 0}}, limit: 10`: the 10 users with the highest cost
    /// in the whole time range, each with all its days.
    ///
    /// Rows come by bucket (oldest first), and inside a bucket in the order of the series.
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

/// A number that is an attribute value, as the index keeps it.
///
/// A whole number is `Int` (`UInt` above the largest i64), any other number is `Float`. So the value `1.0` comes back
/// as `Int(1)`. Order and equality are by value.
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
        self.still_live()?;
        filter.check_depth()?; // before the clone, which calls itself for each level
        Ok(self.search_query(&SearchQuery { filter: filter.clone(), sort, limit, ..Default::default() })?.spans)
    }

    /// One page of matching spans, sorted, from `q.cursor` on. Ids come from columns; stored text is read only for
    /// previews (one stored span per row).
    pub fn search_query(&self, q: &SearchQuery) -> Result<SpanList> {
        self.still_live()?;
        q.filter.check_depth()?;
        let after = q.cursor.as_deref().map(|c| Pos::decode(c, LIST_SPANS, q.sort)).transpose()?;
        let (s, packs) = self.spans();
        let built = self.build_parts(&At::new(&s, &packs), &q.filter)?;
        let c = TopByTime::new(&s, f::STARTED_AT, f::SPAN_ID, Some(f::TRACE_ID), q.sort, q.limit, after, None);
        let mut frames = Frames::new(CALL_FRAMES); // kept from the copies of the list to the previews
        let cands = match built {
            Built::Plain(query) => self.top_by_time(&s, &*query, &c, false)?.1,
            // A store with packs and a text (docs/pack-design.md 8.3, 8.7; docs/agent-pack-lists.md): the packs give
            // the rows that can be on this page, from the best time on, and stop early. They are asked on a thread
            // of their own while this thread makes the list of the live part (change b). Each side is a list of its
            // own documents; the page is cut from both.
            Built::Packs(joined) => {
                let rows = joined.rows.top(c.newest, c.limit, c.after.as_ref().map(|p| p.time));
                let packed = || -> Result<Vec<Cand>> {
                    rows.ready()?;
                    Ok(self.top_by_time(&s, &rows, &c, false)?.1)
                };
                let (live, packed) = std::thread::scope(|scope| {
                    let side = std::thread::Builder::new().name("magpie-pack-ask".into()).spawn_scoped(scope, packed);
                    let live = self.top_by_time(&s, &joined.live, &c, false);
                    let packed = match side {
                        Ok(side) => side.join().unwrap_or_else(|_| Err(Error::Io(std::io::Error::other("the search of the packs stopped (a panic)")))),
                        // No thread to have: this thread asks the packs, after the live part.
                        Err(_) => packed(),
                    };
                    (live, packed)
                });
                // The refusal of the live part first, as a store with no pack gives it.
                let (mut cands, packed) = (live?.1, packed?);
                cands.extend(packed);
                cands
            }
        };
        let hits = c.finish(&s, &packs, &self.fields, &self.owner_counts, cands, &mut frames)?;
        let (hits, next_cursor) = c.page(hits, LIST_SPANS, q.limit);
        c.work.tell();
        // The stored spans of the page are read in the order of the doc store, not of the page: the rows of one
        // block one after the other, so each block is unpacked once. (A reader keeps few big blocks,
        // `UNPACKED_BYTES`: in page order, rows that take turns between blocks would unpack them again and again.)
        let mut by_addr: Vec<(DocAddress, usize)> = hits.iter().enumerate().map(|(i, h)| (h.addr, i)).collect();
        by_addr.sort_unstable();
        let mut spans: Vec<SpanRef> =
            hits.into_iter().map(|h| SpanRef { trace_id: h.id2, span_id: h.id, started_at: h.time, input_preview: None, output_preview: None }).collect();
        if let Some(n) = q.preview_chars {
            // Up to 200 characters: one stored document for each row, as before (a text with a pointer inside them
            // has its stored preview, 5.3). More: the owners of the pieces that hold them (owners.rs).
            //
            // A packed span gives both from its row (docs/agent-pack-pages.md): its stored document has no text and is not
            // read. Its row is read after the live ones, in the order of the packs: each frame is unpacked once.
            let mut texts = Texts::new(self.fields, Owners::Commit(&s), CALL_CACHE, self.owner_counts.clone(), packs).with_frames(frames);
            let mut packed: Vec<((u64, u64), usize)> = Vec::new();
            for (addr, i) in by_addr {
                let seg = s.segment_reader(addr.segment_ord);
                if let Some(at) = texts.packed(seg, addr.doc_id)? {
                    packed.push((at, i));
                    continue;
                }
                let store = s.store_reader(addr.segment_ord);
                let stored = Stored::read(store, addr.doc_id)?;
                let d = Parts::of(&self.fields, &stored)?;
                testing::preview_read(0, 1);
                testing::doc_read(addr.segment_ord, addr.doc_id);
                spans[i].input_preview = Some(texts.start(seg, addr.doc_id, &d, 0, n)?);
                spans[i].output_preview = Some(texts.start(seg, addr.doc_id, &d, 1, n)?);
            }
            packed.sort_unstable();
            for (at, i) in packed {
                let [input, output] = texts.row_texts(at, Some(n), &spans[i].trace_id, &spans[i].span_id)?;
                (spans[i].input_preview, spans[i].output_preview) = (Some(input), Some(output));
            }
        }
        Ok(SpanList { spans, next_cursor })
    }

    pub fn count(&self, filter: &Filter) -> Result<u64> {
        self.still_live()?;
        filter.check_depth()?;
        let (s, packs) = self.spans();
        let (_scope, ask) = crate::fast::ask_scope(&self.scan.reader);
        let only_text = filter.text.is_some() && *filter == Filter { text: filter.text.clone(), ..Default::default() };
        ask.every_text.store(only_text, std::sync::atomic::Ordering::Relaxed);
        Ok(s.search(&*self.build(&At::new(&s, &packs), filter)?, &Count)? as u64)
    }

    /// Every span of one trace with all fields, ordered by started_at, then span_id. Copies of one span id with one
    /// start (`write` twice) by the copy order (D140: the fact part, the kept texts, the line of `export`).
    pub fn get_trace(&self, trace_id: &str) -> Result<Vec<Span>> {
        self.still_live()?;
        let (s, packs) = self.spans();
        let q = term(self.fields.trace_id, trace_id);
        let mut addrs: Vec<DocAddress> = s.search(&*q, &DocSetCollector)?.into_iter().collect();
        addrs.sort(); // doc store order: neighbours share a compressed block
        // A packed span (docs/pack-design.md 7.2) gets its texts from its pack, after the live ones (`read_trace`).
        let spans = read_trace(&s, &self.fields, &self.owner_counts, &addrs, &packs)?;
        let mut spans: Vec<(Span, DocAddress)> = spans.into_iter().zip(addrs).collect();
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
                let exact = run
                    .iter()
                    .map(|(span, a)| Parts::of(&self.fields, &Stored::read(s.store_reader(a.segment_ord), a.doc_id)?)?.exact_span([Some(span.input.clone()), Some(span.output.clone())]))
                    .collect::<Result<Vec<_>>>()?;
                let was: Vec<(Span, DocAddress)> = run.to_vec();
                for (slot, i) in run.iter_mut().zip(order_copies(&exact)?) {
                    *slot = was[i].clone();
                }
            }
        }
        Ok(spans.into_iter().map(|(span, _)| span).collect())
    }

    /// Every score of one trace (on the trace and on its spans), ordered by time, then name.
    pub fn get_scores(&self, trace_id: &str) -> Result<Vec<Score>> {
        self.still_live()?;
        self.scores_of(term(self.fields.trace_id, trace_id))
    }

    /// Every score on one session, ordered by time, then name. Only the scores on the session itself
    /// (`Score::session_id`): the scores of its traces are in `get_scores`. A session can have scores before it has
    /// a trace.
    pub fn get_session_scores(&self, session_id: &str) -> Result<Vec<Score>> {
        self.still_live()?;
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
    ///
    /// **One term lookup on the summaries:**
    ///
    /// - `trace_id`, `user_id`, `session_id`, `name`, `has_error`, `tag`, `service`, `environment`
    /// - `root` with only a `name`
    /// - a span condition (`any_span`) with one of `kind`, `model`, `name`, `tag`, `service`, `environment` or
    ///   `has_error: Some(true)` alone
    /// - a span condition with `kind` and one of `model`, `name` or `has_error: Some(true)`
    /// - an `or` of such span conditions with nothing next to it
    ///
    /// **One pass over a summary column:** a time range, each range of a total, and `not` (it reads the summaries that
    /// it leaves out). A segment whose values all lie outside the range is skipped.
    ///
    /// **A join:** any other span condition (text, time, attributes, `and`, `not`, ...), every score condition, and
    /// every other `root`. The matching spans or scores are found first, then their traces.
    /// With a term next to it that few traces meet (one trace, one user), a score condition reads only their scores.
    ///
    /// With every condition, the list reads only the segments that can hold its rows: for the newest traces, the newest
    /// segments. The count of a query that is not one term visits every match.
    // A time range: `tr_started_at` is a column with no terms since schema 12. A span join reads the trace number of
    // each matching span from a column and keeps a bit per trace; no id string is read. A `root` join also reads the
    // trace number of every span with no parent (`root_join`). The list: `top_by_time`.
    pub fn find_traces(&self, tq: &TraceQuery) -> Result<TraceList> {
        let (_scope, _) = crate::fast::ask_scope(&self.scan.reader); // see `trace_page`
        let terms = self.terms();
        let _after = After(terms.clone());
        let Some(p) = self.trace_page(tq)? else { return Ok(TraceList { count: 0, traces: vec![], next_cursor: None }) };
        let mut cols: HashMap<SegmentOrdinal, TraceColumns> = HashMap::new(); // opened once per segment
        let addrs: Vec<DocAddress> = p.hits.iter().map(|h| h.addr).collect();
        let mut traces = p
            .hits
            .into_iter()
            .map(|h| {
                let c = match cols.entry(h.addr.segment_ord) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => e.insert(TraceColumns::open(p.s.segment_reader(h.addr.segment_ord), terms.as_ref())?),
                };
                c.trace_ref(h.id, h.time, h.addr.doc_id)
            })
            .collect::<Result<Vec<_>>>()?;
        if let Some(n) = tq.preview_chars {
            let rows: Vec<(&str, DocAddress)> = traces.iter().map(|t| t.trace_id.as_str()).zip(addrs.iter().copied()).collect();
            let texts = self.trace_texts(&p.spans, &p.packs, &p.s, &rows, n)?;
            for (t, (input, output)) in traces.iter_mut().zip(texts) {
                (t.input_preview, t.output_preview) = (Some(input), Some(output));
            }
        }
        if let Some(found) = &p.found {
            found.attach(&p.s, &addrs, &mut traces)?;
        }
        Ok(TraceList { count: p.count, traces, next_cursor: p.next_cursor })
    }

    /// The ids of the traces that `find_traces` gives for the same query: the cheapest way to list traces.
    ///
    /// The count, the order and the cursor are the same, and the two take each other's cursors. Every condition holds
    /// as in `find_traces`, `steps` too, but the spans of the steps are not given. `preview_chars` is not used: no
    /// preview is read.
    ///
    /// ```
    /// # fn main() -> magpiedb::Result<()> {
    /// # use magpiedb::*;
    /// # let dir = std::env::temp_dir().join(format!("magpie-doc-ids-{}", std::process::id()));
    /// # let store = Store::open(&dir, Options::default())?;
    /// # let mut span = Span::new("trace-1", "span-1", "agent_run", 1_000);
    /// # span.user_id = Some("user-7".into());
    /// # store.write(vec![span])?;
    /// # store.commit()?;
    /// let mut q = TraceQuery { filter: TraceFilter { user_id: Some("user-7".into()), ..Default::default() }, ..Default::default() };
    /// let page = store.find_trace_ids(&q)?; // the newest 50
    /// println!("{} of {} traces: {:?}", page.trace_ids.len(), page.count, page.trace_ids);
    /// q.cursor = page.next_cursor; // for the next page, when there is one
    /// # assert_eq!((page.count, page.trace_ids), (1, vec!["trace-1".to_string()]));
    /// # store.close()?;
    /// # let _ = std::fs::remove_dir_all(&dir);
    /// # Ok(())
    /// # }
    /// ```
    pub fn find_trace_ids(&self, tq: &TraceQuery) -> Result<TraceIdList> {
        let (_scope, _) = crate::fast::ask_scope(&self.scan.reader); // see `trace_page`
        let _after = After(self.terms());
        let Some(p) = self.trace_page(tq)? else { return Ok(TraceIdList { count: 0, trace_ids: vec![], next_cursor: None }) };
        Ok(TraceIdList { count: p.count, trace_ids: p.hits.into_iter().map(|h| h.id).collect(), next_cursor: p.next_cursor })
    }

    /// What `find_traces` and `find_trace_ids` share: the checks of the query, its plan, the count of its matches and
    /// the page (ids, starts and places of the traces). None: no trace matches.
    ///
    /// The caller opens an `ask_scope` first and holds it to its end: every span join of one call shares one search
    /// budget, direct budget and fuel (gate 4b, D191).
    fn trace_page(&self, tq: &TraceQuery) -> Result<Option<TracePage>> {
        self.still_live()?;
        // Summaries and scores are in the traces index, spans in the span index; both at one commit.
        let (spans, s, packs) = self.all();
        let Some((q, found, after)) = self.trace_match(tq, &At::new(&spans, &packs), &spans, &s)? else { return Ok(None) };
        let (count, hits, next_cursor) = self.count_and_page(&s, &*q, f::TR_STARTED_AT, f::TRACE_ID, LIST_TRACES, tq.sort, tq.limit, after, &Set::none())?;
        Ok(Some(TracePage { spans, packs, s, count, hits, next_cursor, found }))
    }

    /// The checks of a trace query, and the one query on the summaries that its conditions and joins come to, with the
    /// spans of its steps and its cursor. None: no trace matches. For `trace_page` and `TraceReader` (trace_numbers.rs),
    /// which hold the `ask_scope`.
    #[allow(clippy::type_complexity)]
    fn trace_match(&self, tq: &TraceQuery, at: &At, spans: &Searcher, s: &Searcher) -> Result<Option<(Box<dyn Query>, Option<crate::steps::Found>, Option<Pos>)>> {
        // The depth rule: the filter, and the span conditions of the query itself (each is one level).
        let branch_steps = tq.any_of.iter().flatten().flatten();
        let conds = tq.root.iter().chain(&tq.any_span).chain(crate::steps::filters(&tq.steps)).chain(branch_steps.map(|s| &s.span));
        check_levels([(Levels::Trace(&tq.filter), 0)].into_iter().chain(conds.map(|c| (Levels::Span(c), 1))), "")?;
        if tq.any_of.is_some() && !tq.steps.is_empty() {
            return Err(Error::InvalidQuery("steps: give `steps` or `anyOf`, not both".into()));
        }
        let steps = (!tq.steps.is_empty()).then(|| crate::steps::Pattern::new(&tq.steps)).transpose()?;
        let branches = tq.any_of.as_deref().map(crate::steps::branches).transpose()?;
        let after = tq.cursor.as_deref().map(|c| Pos::decode(c, LIST_TRACES, tq.sort)).transpose()?;
        // Build every query before running any: an invalid filter is an error even when another matches nothing.
        let mut all = Vec::new();
        self.plan_filter(at, &tq.filter, &mut all)?;
        if let Some(root) = &tq.root {
            self.plan_root(at, root, &mut all)?;
        }
        self.plan_spans(at, &tq.any_span, &mut all)?;
        self.plan_scores(&tq.any_score, &mut all);
        if let Some(p) = &steps {
            self.plan_steps(at, p, &mut all)?;
        }
        if let Some(ps) = &branches {
            self.plan_branches(at, ps, &mut all)?;
        }
        let Some(mut q) = self.resolve(spans, s, Plan::All(all))? else { return Ok(None) };
        // Steps: the traces that are left are checked one by one (steps.rs).
        let found = match (&steps, &branches) {
            (Some(p), _) => Some(self.check_steps(at, spans, s, &*q, p)?),
            (None, Some(ps)) => Some(self.check_branches(at, spans, s, &*q, ps)?),
            (None, None) => None,
        };
        if let Some(found) = &found {
            if found.is_empty() {
                return Ok(None);
            }
            q = Box::new(BooleanQuery::intersection(vec![q, found.query()]));
        }
        Ok(Some((q, found, after)))
    }

    /// The conditions of one trace filter and of its `and` filters: all of them must hold. Builds every query and
    /// runs none.
    pub(crate) fn plan_filter(&self, at: &At, tf: &TraceFilter, out: &mut Vec<Plan>) -> Result<()> {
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
            self.plan_root(at, root, out)?;
        }
        self.plan_spans(at, &tf.any_span, out)?;
        self.plan_scores(&tf.any_score, out);
        for c in &tf.and {
            self.plan_filter(at, c, out)?;
        }
        let node = |c: &TraceFilter| -> Result<Plan> {
            let mut all = Vec::new();
            self.plan_filter(at, c, &mut all)?;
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
    pub(crate) fn plan_spans(&self, at: &At, conds: &[Filter], out: &mut Vec<Plan>) -> Result<()> {
        for cond in conds {
            match summary_fact(cond) {
                Some(p) => out.extend(self.fact_query(p).map(Plan::Q)),
                None => out.push(Plan::Spans(self.build(at, cond)?)),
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
    pub(crate) fn plan_root(&self, at: &At, root: &Filter, out: &mut Vec<Plan>) -> Result<()> {
        let rest = Filter { name: None, ..root.clone() };
        if matches!(summary_fact(&rest), Some(Planned::Always)) {
            out.extend(root.name.as_deref().map(|n| Plan::Q(term(self.fields.tr_name, n))));
        } else {
            out.push(Plan::Root(self.build(at, root)?));
        }
        Ok(())
    }

    /// "The trace has a score that meets `cond`", for each condition: always a join. A score on a session has
    /// no trace: it meets no condition of a trace.
    pub(crate) fn plan_scores(&self, conds: &[ScoreFilter], out: &mut Vec<Plan>) {
        out.extend(conds.iter().cloned().map(Plan::Scores));
    }

    /// The scores that meet `sc`: a query on the traces index (only scores have a score name).
    pub(crate) fn score_query(&self, sc: &ScoreFilter) -> Box<dyn Query> {
        let fs = &self.fields;
        let mut c: Vec<Box<dyn Query>> = self.score_terms(sc).into_iter().map(|t| Box::new(TermQuery::new(t, IndexRecordOption::Basic)) as _).collect();
        if sc.min.is_some() || sc.max.is_some() {
            // + 0.0 turns -0.0 into 0.0, as the writer does
            let b = |v: Option<f64>| v.map_or(Bound::Unbounded, |v| Bound::Included(Term::from_field_f64(fs.sc_value, v + 0.0)));
            c.push(Box::new(RangeQuery::new(b(sc.min), b(sc.max))));
        }
        c.extend(time_range(fs.sc_at, sc.from, sc.to));
        Box::new(BooleanQuery::intersection(c))
    }

    /// The conditions of `sc` that are terms.
    fn score_terms(&self, sc: &ScoreFilter) -> Vec<Term> {
        let fs = &self.fields;
        let more = [(fs.sc_label, &sc.label), (fs.sc_source, &sc.source), (fs.sc_author, &sc.author_id), (fs.sc_eval, &sc.eval_id)];
        let more = more.into_iter().filter_map(|(field, v)| Some(Term::from_field_text(field, v.as_deref()?)));
        [Term::from_field_text(fs.sc_name, &sc.name)].into_iter().chain(more).collect()
    }

    /// The traces of the narrowest term of `must` (conditions on the summaries that all hold), when they are few next to
    /// the scores that meet `scores`: then the scores of those traces are looked up by trace id (`few_scores`), and the
    /// other scores of the store are not read. They can be more than the traces that meet `must`, never fewer.
    ///
    /// None: look at every matching score. So it is with no such term, with too many traces, and in a store on folders of
    /// the caller (a bucket): the trace ids of the scores are terms that no join read before, and there the open of a term
    /// dictionary fetches all of it.
    pub(crate) fn few_traces<'a>(&self, s: &Searcher, must: impl Iterator<Item = &'a dyn Query>, scores: &[ScoreFilter]) -> Result<Option<HashSet<String>>> {
        let way = testing::SCORE_JOIN.get();
        if scores.is_empty() || matches!(way, ScoreJoin::All | ScoreJoin::Before) {
            return Ok(None);
        }
        // `is_indexed`: see `short`.
        let terms: Vec<&Term> =
            must.filter_map(|q| q.downcast_ref::<TermQuery>()).map(TermQuery::term).filter(|t| s.schema().get_field_entry(t.field()).is_indexed()).collect();
        if terms.is_empty() || self.term_files.is_none() {
            return Ok(None);
        }
        let mut few: Option<(u64, &Term)> = None;
        for t in terms {
            let n = s.doc_freq(t)?;
            if few.is_none_or(|(least, _)| n < least) {
                few = Some((n, t));
            }
        }
        let Some((traces, narrow)) = few else { return Ok(None) };
        let mut most = 0;
        for sc in scores {
            let mut n = u64::MAX;
            for t in self.score_terms(sc) {
                n = n.min(s.doc_freq(&t)?);
            }
            most = most.max(n);
        }
        let segs = s.segment_readers();
        // Every segment is asked, also after a no: see `short`.
        let cold = self.terms().is_none_or(|files| segs.iter().filter(|seg| !files.there(seg)).count() > 0);
        if way != ScoreJoin::Few && traces.saturating_mul((segs.len() as u64 + 4) * if cold { FEW_COLD } else { FEW }) > most {
            return Ok(None);
        }
        let mut ids = HashSet::new();
        for seg in segs {
            let inv = seg.inverted_index(narrow.field())?;
            let (Some(mut docs), Some(col)) = (inv.read_postings(narrow, IndexRecordOption::Basic)?, seg.fast_fields().str(f::TRACE_ID)?) else { continue };
            // From the terms, also when their file is not in memory: each id is looked up there next.
            let (strings, work) = (Strings::new(seg, f::TRACE_ID, col, true)?, ListWork::default());
            while docs.doc() != TERMINATED {
                if let Some(ord) = strings.col.term_ords(docs.doc()).next().filter(|_| !seg.is_deleted(docs.doc())) {
                    ids.insert(strings.get(ord, &work)?);
                }
                docs.advance();
            }
        }
        testing::id_work(HELD, ids.len());
        Ok(Some(ids))
    }

    /// The scores of these traces that meet `sc` (`few_traces`).
    pub(crate) fn few_scores(&self, ids: HashSet<String>, sc: &ScoreFilter) -> IdSet {
        IdSet::new(self.fields.trace_id, ids).scores(sc)
    }

    /// Of the traces of `few`, those that have a score for each of `scores`.
    fn scored_few(&self, s: &Searcher, scores: &[ScoreFilter], mut few: HashSet<String>) -> Result<HashSet<String>> {
        for sc in scores {
            few = self.few_scores(few, sc).found(s)?;
            testing::id_work(HELD, few.len());
        }
        Ok(few)
    }

    /// The traces that have a score for each of `scores`: from all scores. Intersect, smallest first.
    fn scored(&self, s: &Searcher, scores: &[ScoreFilter]) -> Result<HashSet<String>> {
        let mut ids: Option<HashSet<String>> = None;
        for sc in scores {
            let set = self.run(s, &*self.score_query(sc), &DistinctStr(f::TRACE_ID), true)?;
            testing::id_work(HELD, set.len());
            let set: HashSet<String> = match ids {
                None => set,
                Some(prev) => {
                    let (small, big) = if prev.len() <= set.len() { (prev, set) } else { (set, prev) };
                    small.into_iter().filter(|t| big.contains(t)).collect()
                }
            };
            if set.is_empty() {
                return Ok(set);
            }
            ids = Some(set);
        }
        Ok(ids.unwrap_or_default())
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
            Plan::Scores(sc) => {
                let ids = self.scored(s, &[sc])?;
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
                let (mut must, mut not, mut scores, mut rest) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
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
                        Plan::Scores(sc) => scores.push(sc),
                        other => rest.push(other),
                    }
                }
                if let Some(nums) = nums {
                    must.push(Box::new(InNumSet(Arc::new(nums))));
                }
                // Score joins: the ids of the traces that have a matching score, of a few traces or of all.
                if !scores.is_empty() {
                    let few = self.few_traces(s, must.iter().map(|q| &**q), &scores)?;
                    // No score in the few traces: no trace. But with none in the whole store the joins that are left
                    // do not run, and else they do, and can be refused: then all scores say which it is.
                    let ids = match few {
                        Some(few) => match self.scored_few(s, &scores, few)? {
                            ids if ids.is_empty() && rest.iter().any(Plan::can_refuse) => self.scored(s, &scores)?,
                            ids => ids,
                        },
                        None => self.scored(s, &scores)?,
                    };
                    if ids.is_empty() {
                        return Ok(None);
                    }
                    must.push(self.in_ids(ids));
                }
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
    pub(crate) fn in_ids(&self, ids: HashSet<String>) -> Box<dyn Query> {
        self.of_ids(self.fields.tr_id, ids)
    }

    /// The documents that have one of these ids in `field`, one untokenized term.
    pub(crate) fn of_ids(&self, field: Field, ids: impl IntoIterator<Item = String>) -> Box<dyn Query> {
        match testing::SCORE_JOIN.get() {
            ScoreJoin::Before => Box::new(TermSetQuery::new(ids.into_iter().map(|t| Term::from_field_text(field, &t)))),
            _ => Box::new(IdSet::new(field, ids)),
        }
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
    pub(crate) fn trace_texts(&self, spans: &Searcher, packs: &Arc<Set>, ts: &Searcher, rows: &[(&str, DocAddress)], n: usize) -> Result<Vec<(String, String)>> {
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
            let (texts, read) = stored_texts(spans, packs, fs, &self.owner_counts, &wanted, n)?;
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
        self.still_live()?;
        filter.check_depth()?; // before the clone
        self.aggregate_query(&AggregateQuery { filter: filter.clone(), group_by, metrics: metrics.to_vec(), ..Default::default() })
    }

    /// Count, exact integer sums and percentiles per group, over matching spans.
    ///
    /// Rows are sorted by key, or by `q.sort`, then cut to `q.limit`. With `q.then_by`: one row per time bucket and
    /// value, and `sort` and `limit` are about the series (`AggregateQuery::then_by`).
    ///
    /// The fast way reads the saved sums: one row per hour, kind and model, and the spans only for the parts of the
    /// time range that are not whole hours. It needs all of these:
    ///
    /// - no percentiles
    /// - a filter on `kind`, `model` and time only; it may be a tree (`and`, `or`, `not`) when the filters in it have
    ///   `kind` and `model` only
    /// - one group for all, groups by kind or model, buckets of whole hours, or such buckets with `then_by` kind or
    ///   model
    ///
    /// Anything else visits every matching span: any other field, a tag, an attribute, a bucket that is not whole
    /// hours, any percentile.
    // The saved sums: rollup.rs.
    pub fn aggregate_query(&self, q: &AggregateQuery) -> Result<Vec<GroupRow>> {
        self.still_live()?;
        crate::group::aggregate(self, q) // group.rs (ANU-53)
    }

    /// Filter -> index query, for the snapshot `at`: its span index, and the packs of the same commit.
    ///
    /// With no pack, or with no condition on `text` in the filter: today's query (`build_live`). A packed document has
    /// every fact of its span, so a filter of facts alone finds it as before.
    ///
    /// With packs and a text (docs/pack-design.md 8.1, gate 6b): two answers that add up. Today's query answers for
    /// the documents that are not packed. The search inside packs (`pack/search.rs`) answers for the packed ones,
    /// for the WHOLE filter: its `and`, `or`, `not`, its time ranges and its facts. No document is in both.
    pub(crate) fn build(&self, at: &At, fl: &Filter) -> Result<Box<dyn Query>> {
        Ok(match self.build_parts(at, fl)? {
            Built::Plain(q) => q,
            Built::Packs(joined) => Box::new(joined),
        })
    }

    /// The same, with the two answers apart when the store has packs and the filter a text: a list by time asks
    /// each in its own way (`search_query`).
    pub(crate) fn build_parts(&self, at: &At, fl: &Filter) -> Result<Built> {
        // One call: one search budget for all of its parts (`fast::ask_scope`).
        let (_scope, _ask) = crate::fast::ask_scope(&self.scan.reader);
        let live = self.build_live(fl)?;
        if !at.has_packs() || !has_text(fl) {
            return Ok(Built::Plain(live));
        }
        let mut facts = HashMap::new();
        self.pack_facts(fl, &mut facts)?;
        Ok(Built::Packs(crate::packs::joined(live, crate::packs::PackRows::new(at, self.fields, fl, facts, self.pack_scan)?)))
    }

    /// The query of each condition on facts of a filter, for the search inside packs (`search::Rows::fact`). A
    /// condition on facts is one level with no `text`, no time range and no `and`, `or`, `not`, its `errorText` apart:
    /// the cut of the search itself (`facts_of_level`).
    fn pack_facts(&self, fl: &Filter, out: &mut HashMap<String, Box<dyn Query>>) -> Result<()> {
        for facts in crate::pack::search::facts_of_level(fl).into_iter().flatten() {
            out.insert(crate::packs::fact_key(&facts)?, self.build_live(&facts)?);
        }
        for c in fl.and.iter().chain(fl.or.iter().flatten()).chain(fl.not.as_deref()) {
            self.pack_facts(c, out)?;
        }
        Ok(())
    }

    /// Today's query of a filter: right for every document that is not packed. A packed document has no text and no
    /// word in a list (rule I4), so a text condition here never finds one.
    ///
    /// Called alone only where no pack can be: the conditions of the saved sums, the reference lists of the tests,
    /// and the test doors that walk the query (`testing::query`, `scan_stream::testing`).
    pub(crate) fn build_live(&self, fl: &Filter) -> Result<Box<dyn Query>> {
        let fs = &self.fields;
        let scan = self.scan.on.load(std::sync::atomic::Ordering::Relaxed);
        // The call that builds this query (gate 4b, D191): one search budget, direct budget and fuel for all of it.
        let (_scope, ask) = crate::fast::ask_scope(&self.scan.reader);
        let mut must: Vec<Box<dyn Query>> = Vec::new();
        // The KEYS of the level (gate 4b, D188): its positive term conditions, the same `Term` as each `TermQuery`.
        let mut keys: Vec<Term> = Vec::new();
        // The text parts of `text` for the direct path: one word or a phrase each (None: a `contains` or `prefix`).
        let mut nparts: Option<Vec<std::sync::Arc<crate::fast::Part>>> = fl.text.as_ref().map(|_| Vec::new());
        // Text, keys and a time range, and nothing else. A text on one side (`input_text`, `output_text`) is
        // something else: the pass over the word lists and the direct path answer "the input or the output".
        let flat = fl.error_text.is_none() && fl.input_text.is_none() && fl.output_text.is_none() && fl.and.is_empty() && fl.or.is_none() && fl.not.is_none();
        // The words of `text` when every part of it is one word and the level is FLAT: the level is one pass over word
        // lists (word.rs, D686), with its keys and its time range. None: a part is something else, or a condition is
        // nested. Such a level keeps its order (a key with no document, then an empty range, ends the work before a
        // nested condition is opened) and its tree of scores: only each word in it is a pass of its own.
        let mut ones: Option<Vec<String>> = (flat && fl.text.is_some() && crate::word::on(&self.scan)).then(Vec::new);
        // The text conditions go LAST in the AND (docs/DESIGN-PIECES.md 6.1): Tantivy does not ask a later query
        // for a segment where an earlier one has no document (F51), so a segment that the other conditions rule
        // out costs no text search, and no part of the reader state of the fast search.
        let mut texts: Vec<Box<dyn Query>> = Vec::new();
        let range = (fl.from, fl.to);
        let words_of = |words, keys, range| crate::word::Words::new(words, keys, range, *fs, self.scan.clone(), ask.clone());
        // `text` is the one condition with two fields: every `fields.len() == 2` below asks for it. A text on one
        // side goes through `text_part` with its field alone: today's query of that field behind its `Scan`.
        for (text, fields) in [(&fl.text, &[fs.input, fs.output][..]), (&fl.input_text, &[fs.input][..]), (&fl.output_text, &[fs.output][..]), (&fl.error_text, &[fs.error][..])] {
            let Some(text) = text else { continue };
            // A phrase is one part. Words: each part between spaces is a phrase of its own (see `Text`).
            // `inside`: the first word may be the end of a longer word (Some(true)), the last word the start of one.
            let (raw, between, inside): (&str, Vec<&str>, Option<bool>) = match text {
                Text::Words(t) => (t, t.split_whitespace().collect(), None),
                Text::Phrase(t) => (t, vec![t], None),
                Text::Contains(t) => (t, vec![t], Some(true)),
                Text::Prefix(t) => (t, vec![t], Some(false)),
            };
            let (mut parts, mut found): (Vec<Vec<(usize, String)>>, usize) = (Vec::with_capacity(between.len()), 0);
            for part in between {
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
                parts.push(words);
            }
            if fields.len() == 2 && ones.is_some() && inside.is_none() && parts.iter().all(|w| w.len() == 1) {
                ones.iter_mut().for_each(|o| o.extend(parts.drain(..).map(|mut w| w.remove(0).1)));
                found = ones.as_ref().map_or(0, Vec::len);
            } else if fields.len() == 2 {
                ones = None;
            }
            for words in parts {
                found += 1;
                let one = fields.len() == 2 && inside.is_none() && words.len() == 1 && crate::word::on(&self.scan);
                let (q, fast) = match one {
                    // One word next to a phrase or a nested condition: its lists in one pass; the keys and the range
                    // stay with the level.
                    true => (Box::new(words_of(vec![words[0].1.clone()], vec![], (None, None))) as Box<dyn Query>, crate::fast::Part::new(&words, inside, ask.clone()).map(Arc::new)),
                    false => text_part(fs, &self.scan, &ask, range, fields, &words, inside, scan, self.word_limit)?,
                };
                // `text` (two fields): one word or a phrase can take the direct path; a `contains` or `prefix` cannot.
                if fields.len() == 2 {
                    match (fast, inside) {
                        (Some(p), None) => nparts.iter_mut().for_each(|v| v.push(p.clone())),
                        _ => nparts = None,
                    }
                }
                texts.push(q);
            }
            if found == 0 {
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
            keys.push(t);
        }
        if let Some(e) = fl.has_error {
            keys.push(Term::from_field_bool(fs.has_error, e));
        }
        if fl.root_only {
            keys.push(Term::from_field_bool(fs.is_root, true));
        }
        match ones {
            // The whole level: it looks at its keys first.
            Some(words) => texts.push(Box::new(words_of(words, std::mem::take(&mut keys), range))),
            None => must.extend(terms_and_range(fs, &keys, range)),
        }
        for c in &fl.and {
            must.push(self.build_live(c)?);
        }
        if let Some(any) = &fl.or {
            must.push(any_of(any.iter().map(|c| self.build_live(c)).collect::<Result<_>>()?));
        }
        must.extend(texts);
        let not = fl.not.as_deref().map(|n| self.build_live(n)).transpose()?;
        // The span index holds spans only: "not" takes from all of its documents.
        let whole = all_of(must, not.into_iter().collect(), Box::new(AllQuery));
        // Gate 4b (D188): a FLAT level with a text of one word or a phrase and a key is narrowed; every other shape,
        // and the test switch of the scan (the reference), is today's query.
        match nparts {
            Some(parts) if flat && !scan && !keys.is_empty() && !parts.is_empty() => {
                Ok(Box::new(crate::narrow::Narrow { keys, range, parts, whole, fields: *fs, state: self.scan.clone(), ask }))
            }
            _ => Ok(whole),
        }
    }

    /// The saved-sum rows of whole hours `[lo, hi)` that match the kind and model conditions of `fl`
    /// (`sums_answer`). A row has the `kind` and `model` fields of its spans, and every span of a row has that kind
    /// and that model: the filter's own query (without its time range) picks the rows whose spans it matches.
    pub(crate) fn rollup_query(&self, fl: &Filter, (lo, hi): (i64, i64)) -> Result<Box<dyn Query>> {
        let fs = &self.fields;
        let mut must: Vec<Box<dyn Query>> = vec![self.of_type(DOC_ROLLUP)];
        must.extend(fl.kind.as_deref().map(|k| term(fs.kind, k)));
        must.extend(fl.model.as_deref().map(|m| term(fs.model, m)));
        if !fl.and.is_empty() || fl.or.is_some() || fl.not.is_some() {
            // Conditions on `kind` and `model` only (`sums_answer`): no text, so no pack is asked.
            must.push(self.build_live(&Filter { and: fl.and.clone(), or: fl.or.clone(), not: fl.not.clone(), ..Default::default() })?);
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

/// Has the filter a condition on the text of a span (`text`, `inputText`, `outputText`; `errorText` is a fact of
/// the document), at any level?
pub(crate) fn has_text(fl: &Filter) -> bool {
    fl.text.is_some() || fl.input_text.is_some() || fl.output_text.is_some() || fl.and.iter().chain(fl.or.iter().flatten()).chain(fl.not.as_deref()).any(has_text)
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

/// The query of one part of a text condition on `fields` (today's query of each field, behind a `Scan` for the input
/// and the output), and the part for the fast search. `every`: the test switch of the scan. `words`: not empty.
/// `limit`: the word limit of a `contains` or `prefix` of several pieces (`contains::query`).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn text_part(
    fs: &Fields,
    state: &Arc<crate::store::ScanState>,
    ask: &Arc<crate::fast::Ask>,
    range: (Option<i64>, Option<i64>),
    fields: &[Field],
    words: &[(usize, String)],
    inside: Option<bool>,
    every: bool,
    limit: u32,
) -> Result<(Box<dyn Query>, Option<Arc<crate::fast::Part>>)> {
    // The fast search of pieces (fast.rs, gate 4): the same part for both text fields.
    let fast = crate::fast::Part::new(words, inside, ask.clone()).map(Arc::new);
    // Today's query of this part on one field. One piece of a `contains` or `prefix`: with the automaton of the part
    // (D711), the one that `contains::query` would build again for each field.
    let today = |fld: Field| -> Result<Box<dyn Query>> {
        Ok(match (words, inside) {
            (_, Some(inside)) => match fast.as_ref().and_then(|p| p.pattern.clone()) {
                Some(automaton) => Box::new(tantivy::query::RegexQuery::from_regex(automaton, fld)),
                None => crate::contains::query(fld, words, inside, limit)?,
            },
            ([(_, w)], None) => term(fld, w),
            ([(first, _), ..], None) => Box::new(PhraseQuery::new_with_offset(words.iter().map(|(pos, w)| (pos - first, Term::from_field_text(fld, w))).collect())),
            ([], None) => Box::new(EmptyQuery), // not reached: a part with no word is left out before
        })
    };
    // The input and the output: the same query, and a span with a pointer in the field (with the test switch of the
    // scan: with a recipe) is answered by a scan of its whole text (scan.rs). A segment with no such span: today's
    // query alone. `error` is never cut.
    // The same part for the streaming scan (scan_stream.rs, gate 6): what answers a text with a pointer when the fast
    // search does not.
    let needs = Arc::new(crate::scan_stream::Needs::new(crate::scan_stream::needs_of(words, inside)));
    // The cells of a `contains` or `prefix` of several pieces: one set for the part, for both text fields.
    let cells = Arc::new(crate::pfast::Cells::default());
    let in_field = |fld: &Field| -> Result<Box<dyn Query>> {
        let which = [fs.input, fs.output].iter().position(|cut| cut == fld);
        Ok(match which {
            Some(which) => {
                let today = today(*fld)?;
                // A `contains` or `prefix` of several pieces: its requirements, for the word limit and the kept words
                // (gate 5, expand.rs).
                let pattern = match (today.downcast_ref::<tantivy::query::RegexPhraseQuery>(), inside) {
                    (Some(q), Some(inside)) => Some(Arc::new(crate::expand::Pattern::new(words, inside, q, limit).map_err(Error::Index)?)),
                    _ => None,
                };
                let cells = pattern.is_some().then(|| cells.clone());
                Box::new(crate::scan::Scan { today, which, fields: *fs, state: state.clone(), every, fast: fast.clone(), pattern, cells, range, ask: ask.clone(), needs: needs.clone() })
            }
            None => today(*fld)?,
        })
    };
    Ok((any_of(fields.iter().map(in_field).collect::<Result<_>>()?), fast))
}

/// The conditions of a level that are terms (its keys), and its time range.
pub(crate) fn terms_and_range(fs: &Fields, keys: &[Term], (from, to): (Option<i64>, Option<i64>)) -> Vec<Box<dyn Query>> {
    let keys = keys.iter().map(|k| Box::new(TermQuery::new(k.clone(), IndexRecordOption::Basic)) as Box<dyn Query>);
    keys.chain(time_range(fs.started_at, from, to)).collect()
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
/// stands in for an empty `must` (Tantivy gives nothing for a query of only "not"). A `not` of one term stays as it is:
/// Tantivy has its own fast path for it, and it never breaks the rule that `Excluded` keeps.
pub(crate) fn all_of(mut must: Vec<Box<dyn Query>>, not: Vec<Box<dyn Query>>, all: Box<dyn Query>) -> Box<dyn Query> {
    if must.is_empty() {
        must.push(all);
    }
    if must.len() == 1 && not.is_empty() {
        return must.pop().unwrap();
    }
    let must = must.into_iter().map(|q| (Occur::Must, q));
    Box::new(BooleanQuery::new(must.chain(not.into_iter().map(|q| (Occur::MustNot, excluded(q)))).collect()))
}

fn excluded(q: Box<dyn Query>) -> Box<dyn Query> {
    match q.is::<TermQuery>() {
        true => q,
        false => Box::new(crate::excluded::Excluded(q)),
    }
}

/// An aggregate that saved sums can answer: whole hours `[lo, hi)` (hour numbers) from the rows, and the rest of
/// the time range (ms, at most two pieces shorter than an hour) from the spans.
pub(crate) struct RollupPlan {
    pub(crate) hours: (i64, i64),
    pub(crate) edges: Vec<(i64, i64)>,
}

/// The saved sums can answer the filter: it has conditions on `kind` and `model` only, also in its `and`, `or` and
/// `not`, and a time range at most at the top (the whole hours of that one range are read from the rows).
fn sums_answer(fl: &Filter, top: bool) -> bool {
    let other = fl.text.is_some()
        || fl.input_text.is_some()
        || fl.output_text.is_some()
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
pub(crate) fn rollup_plan(fl: &Filter, time: Option<i64>, by: &GroupBy) -> Option<RollupPlan> {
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

/// The page of a trace query (`Store::trace_page`), and the searchers that it was read from.
struct TracePage {
    spans: Searcher,
    /// The packs of the commit of `spans` (packs.rs).
    packs: Arc<Set>,
    s: Searcher,
    count: u64,
    hits: Vec<Hit>,
    next_cursor: Option<String>,
    /// The spans of the steps of each trace (steps.rs), when the query has steps.
    found: Option<crate::steps::Found>,
}

/// One node of a trace query: what must hold, before the joins are run.
pub(crate) enum Plan {
    /// A query on the summaries. No join.
    Q(Box<dyn Query>),
    /// The traces with a span that matches this query on the span index.
    Spans(Box<dyn Query>),
    /// The traces whose root span matches this query on the span index.
    Root(Box<dyn Query>),
    /// The traces with a score that meets this.
    Scores(ScoreFilter),
    All(Vec<Plan>),
    Any(Vec<Plan>),
    Not(Box<Plan>),
}

impl Plan {
    /// Its joins can be refused while they run (a join of spans: the word limit, the budgets of a search).
    pub(crate) fn can_refuse(&self) -> bool {
        match self {
            Plan::Q(_) | Plan::Scores(_) => false,
            Plan::Spans(_) | Plan::Root(_) => true,
            Plan::All(ps) | Plan::Any(ps) => ps.iter().any(Plan::can_refuse),
            Plan::Not(p) => p.can_refuse(),
        }
    }
}

/// Traces are few when the look-ups of their scores (one in each segment, and about 4 more of the same price for the id
/// and the columns) are at most 1 of so many of the scores (`Store::few_traces`). A look-up is about 1,000 instructions,
/// so this way costs at most about 100 for each score of the store. The other way cost 520 when 1 score of 100 matched,
/// and 3,000 or more when all did (F195). It is cheaper only when Tantivy skips the segments: a value that none of them has.
const FEW: u64 = 10;
/// The same while a term file is not in memory: a look-up can then wait for the disk, and the pages that the other way
/// reads lie next to each other. One user of 800 traces in a cold store waited 402 times, not 218 (F195).
const FEW_COLD: u64 = 100;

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
        || fl.input_text.is_some()
        || fl.output_text.is_some()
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

/// The strings of a text column of one segment, by their ordinals (ANU-132, D552).
///
/// A column has a dictionary of its own: blocks of 4,000 bytes, compressed. To read one string, its block is unpacked and
/// walked from its start. A field that also has terms has the same strings in the term dictionary of the index (an
/// FST), and there one string is a walk of one path.
///
/// Both dictionaries are in byte order and hold a string once. So if they hold the same strings, an ordinal is the
/// same string in both. They hold the same strings when they hold the SAME NUMBER of strings, because each term is
/// also a string of the column:
/// - A document gives each value of such a field to both, whole (the analyzer `raw` on both sides, span.rs `schema`).
///   The index leaves out a value of more than 65,530 bytes (Tantivy's `MAX_TOKEN_LEN`); the column leaves out none.
/// - A merge keeps in both the strings that a document left in the new segment has (Tantivy 0.27
///   `write_postings_for_field`, `serialize_merged_dict`). Deleted documents that are not merged away keep theirs in
///   both.
///
/// With other numbers (a very long id in the segment) the column answers, as it always did.
///
/// Only while the term file of the segment is in memory (termfile.rs): from a disk a path of the FST costs more than the
/// block, and from a bucket the open alone reads the whole FST.
pub(crate) struct Strings {
    col: StrColumn,
    /// The index of the same field, when its dictionary has the strings of the column.
    terms: Option<Arc<InvertedIndexReader>>,
}

impl Strings {
    /// `name`: a field with a column AND terms (`raw`). `there`: `Terms::there` of the segment.
    pub(crate) fn new(seg: &SegmentReader, name: &str, col: StrColumn, there: bool) -> tantivy::Result<Strings> {
        if !there {
            return Ok(Strings { col, terms: None });
        }
        let terms = seg.inverted_index(seg.schema().get_field(name)?)?;
        let same = terms.terms().num_terms() == col.num_terms();
        Ok(Strings { col, terms: same.then_some(terms) })
    }

    /// The string with this ordinal. `work`: the list that asks.
    fn get(&self, ord: u64, work: &ListWork) -> tantivy::Result<String> {
        if let Some(terms) = &self.terms {
            let mut s = Vec::new();
            if terms.terms().ord_to_term(ord, &mut s)? {
                if let Ok(s) = String::from_utf8(s) {
                    work.add(TERM_STRINGS, 1);
                    return Ok(s);
                }
            }
        }
        work.add(COLUMN_STRINGS, 1);
        work.walk();
        let mut s = String::new();
        self.col.ord_to_str(ord, &mut s)?;
        Ok(s)
    }

    /// The strings of the rows of a page: `rows` is (ordinal, row), and `put` gets each row once with its string.
    ///
    /// The column's dictionary is walked once, front to back: a block with the strings of many rows is unpacked once,
    /// not once per row, and an ordinal of many rows (the trace id of a search in one trace) is read once. Nothing is
    /// kept but the strings that `put` gets. From the terms each string is a look-up, as in `get`.
    fn each(&self, mut rows: Vec<(u64, usize)>, work: &ListWork, mut put: impl FnMut(usize, String)) -> tantivy::Result<()> {
        if self.terms.is_some() {
            for (ord, row) in rows {
                put(row, self.get(ord, work)?);
            }
            return Ok(());
        }
        work.add(COLUMN_STRINGS, rows.len() as u64);
        work.walk();
        rows.sort_unstable();
        let ords: Vec<u64> = rows.iter().map(|r| r.0).collect();
        // One call per ordinal, in order, also for an ordinal that comes again.
        let (mut next, mut bad) = (rows.iter(), false);
        let all = self.col.dictionary().sorted_ords_to_term_cb(&ords, |s| {
            let row = next.next().expect("one call per ordinal").1;
            match std::str::from_utf8(s) {
                Ok(s) => put(row, s.to_owned()),
                Err(_) => bad = true,
            }
        })?;
        if bad {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "Not valid utf-8").into()); // as `ord_to_str`
        }
        if !all {
            next.for_each(|r| put(r.1, String::new())); // the dictionary ends before them: "", as `get` says
        }
        Ok(())
    }

    /// Where `s` sorts among the strings: (the ordinal of the first string >= `s`, whether that string is `s`).
    pub(crate) fn position(&self, s: &str, work: &ListWork) -> tantivy::Result<(u64, bool)> {
        if let Some(terms) = &self.terms {
            work.add(TERM_STRINGS, 1);
            let mut from = terms.terms().range().ge(s).into_stream()?;
            return Ok(if from.advance() { (from.term_ord(), from.key() == s.as_bytes()) } else { (terms.terms().num_terms() as u64, false) });
        }
        work.add(COLUMN_STRINGS, 1);
        work.walk();
        Ok(match self.col.dictionary().term_ord_or_next(s)? {
            TermOrdHit::Exact(o) => (o, true),
            TermOrdHit::Next(o) => (o, false),
        })
    }
}

/// The summary columns of one segment.
pub(crate) struct TraceColumns {
    /// No terms (schema 13): its strings come from the column.
    root_span_id: Option<StrColumn>,
    name: Option<Strings>,
    user: Option<Strings>,
    session: Option<Strings>,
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
    /// `terms`: `Store::terms`.
    pub(crate) fn open(seg: &SegmentReader, terms: Option<&Terms>) -> Result<TraceColumns> {
        let ff = seg.fast_fields();
        let there = terms.is_some_and(|t| t.there(seg));
        let strings = |name: &str| ff.str(name)?.map(|col| Strings::new(seg, name, col, there)).transpose();
        testing::list_work(OPENED, 16);
        Ok(TraceColumns {
            root_span_id: ff.str(f::TR_ROOT_SPAN_ID)?,
            name: strings(f::TR_NAME)?,
            user: strings(f::TR_USER)?,
            session: strings(f::TR_SESSION)?,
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
        let work = ListWork::default();
        let text = |col: &Option<Strings>| -> Result<Option<String>> {
            let Some((col, ord)) = col.as_ref().and_then(|c| Some((c, c.col.term_ords(doc).next()?))) else { return Ok(None) };
            Ok(Some(col.get(ord, &work)?))
        };
        let root_span_id = match &self.root_span_id {
            Some(col) => {
                work.add(COLUMN_STRINGS, 1);
                work.walk();
                column_text(col, doc)?
            }
            None => None,
        };
        let (name, user_id, session_id) = (text(&self.name)?, text(&self.user)?, text(&self.session)?);
        work.tell();
        Ok(TraceRef {
            trace_id,
            root_span_id: root_span_id.unwrap_or_default(),
            started_at,
            ended_at: self.ended_at.first(doc),
            name,
            user_id,
            session_id,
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
            step_branch: None,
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
pub(crate) fn stored_texts(s: &Searcher, packs: &Arc<Set>, fs: &Fields, counts: &Counts, wanted: &[Want], n: usize) -> Result<(Vec<String>, u64)> {
    // A text with a pointer: up to 200 characters from the stored preview or the own values, more from the owners;
    // the copy order sees the whole texts (owners.rs).
    // A text of a packed span comes from its row in a pack of the same commit (packs.rs).
    let mut owners = Texts::new(*fs, Owners::Commit(s), CALL_CACHE, counts.clone(), packs.clone());
    let tied: Vec<bool> = wanted.iter().map(|w| matches!(w.of, Of::Tied { .. })).collect();
    let first = find_copies(s, fs, wanted, &tied.iter().map(|t| !t).collect::<Vec<_>>(), false)?;
    // The first characters of texts, in the order of the doc store: a stored span that gives both texts is read once.
    // No document is kept: it keeps its block.
    let (mut read, mut tied_read) = (HashSet::<DocAddress>::new(), HashSet::<DocAddress>::new());
    // The live spans go first, then the packed ones by pack and row (`Texts::place`): each frame is unpacked once too.
    let mut starts = |owners: &mut Texts<'_>, of: Vec<(DocAddress, usize)>, see: &mut dyn FnMut(DocAddress, usize, String)| -> Result<()> {
        let mut of = of.into_iter().map(|(a, i)| Ok((owners.place(s.segment_reader(a.segment_ord), a.doc_id, a)?, i))).collect::<Result<Vec<_>>>()?;
        of.sort_unstable();
        for of in of.chunk_by(|a, b| a.0 == b.0) {
            let a = of[0].0 .1;
            let store = s.store_reader(a.segment_ord);
            let stored = Stored::read(store, a.doc_id)?;
            let d = Parts::of(fs, &stored)?;
            read.insert(a);
            for &(_, i) in of {
                see(a, i, owners.start(s.segment_reader(a.segment_ord), a.doc_id, &d, wanted[i].which, n)?);
            }
        }
        Ok(())
    };
    let mut texts: Vec<String> = vec![String::new(); wanted.len()];
    let mut again = tied.clone(); // to look at every live copy
    let mut at: Vec<(DocAddress, usize)> = Vec::with_capacity(wanted.len());
    for (i, (w, copies)) in wanted.iter().zip(&first).enumerate() {
        match copies.first() {
            Some(a) => at.push((*a, i)),
            None => again[i] |= matches!(w.of, Of::Starts(_)),
        }
    }
    starts(&mut owners, at, &mut |_, i, text| match wanted[i].of {
        Of::Starts(kept) if !text.starts_with(kept) => {
            testing::copy_tie(1);
            again[i] = true;
        }
        _ => texts[i] = text,
    })?;
    if again.iter().any(|x| *x) {
        let every = find_copies(s, fs, wanted, &again, true)?;
        // Of a summary that keeps the start of its text: the copies whose text starts so, with their first characters.
        let mut fit: HashMap<usize, Vec<(DocAddress, String)>> = HashMap::new();
        let of_kept = |i: &usize| matches!(wanted[*i].of, Of::Starts(_));
        let at = (0..wanted.len()).filter(|i| again[*i]).filter(of_kept).flat_map(|i| every[i].iter().map(move |a| (*a, i))).collect();
        starts(&mut owners, at, &mut |a, i, text| {
            if matches!(wanted[i].of, Of::Starts(kept) if text.starts_with(kept)) {
                fit.entry(i).or_default().push((a, text));
            }
        })?;
        for (i, w) in wanted.iter().enumerate().filter(|(i, _)| again[*i]) {
            texts[i] = match w.of {
                Of::Starts(_) => {
                    let Some(mut fit) = fit.remove(&i) else {
                        let what = format!("trace {:?}: no live copy of span {:?} has a text that starts with the preview that the summary keeps", w.trace_id, w.span_id);
                        return Err(Error::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, what)));
                    };
                    // The copy order sees whole texts.
                    let exact = fit.iter().map(|(a, _)| owners.exact(s, *a)).collect::<Result<Vec<_>>>()?;
                    fit.swap_remove(least_copy(&exact)?).1
                }
                Of::Tied { tie, .. } => {
                    let mut best: Option<[String; 2]> = tie.best.clone();
                    for a in &every[i] {
                        tied_read.insert(*a);
                        let fact = SpanFact::of(&owners.exact(s, *a)?);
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
    Ok((texts, read.union(&tied_read).count() as u64))
}

/// An index with fewer documents than this is searched on one thread.
pub(crate) const SPREAD_DOCS: u64 = 50_000;

/// Spread a search over the search threads: the index has more than one segment and enough documents.
fn spread(s: &Searcher) -> bool {
    s.segment_readers().len() >= 2 && s.num_docs() >= testing::SPREAD_DOCS.get()
}

/// What a short list is (`Store::short`, D553). Every bound is there for one thread that does all of the work.
#[derive(Clone, Copy, Debug)]
pub struct ShortList {
    /// The most documents of the term, deleted ones too. One thread reads the times of so many with much less CPU
    /// time than it takes to wake the search threads, also of four times as many (F142: counted on one machine).
    pub docs: u32,
    /// The most segments: as many as the search threads (up to 8). With more, the search threads read several at
    /// once, which is what a store that is not in memory needs.
    pub segments: usize,
    /// The most documents of the whole index: it bounds what one thread reads from a disk when nothing is in memory,
    /// whatever the term has: never more than the time column and the id column of so many documents.
    pub index: u64,
}

impl ShortList {
    pub(crate) const DEFAULT: ShortList = ShortList { docs: 4_096, segments: 8, index: 1_000_000 };
}

/// The places in `testing::LIST_WORK`.
const OPENED: usize = 0;
const COLUMN_STRINGS: usize = 1;
const TERM_STRINGS: usize = 2;
const POOLED: usize = 3;
const SIZED: usize = 4;

/// What one list did so far, on every thread. `count_and_page` and `search_query` add it to `testing::LIST_WORK`, and
/// the second number to `testing::COLUMN_WALKS`.
#[derive(Default)]
pub(crate) struct ListWork([std::sync::atomic::AtomicU64; 5], std::sync::atomic::AtomicU64);

impl ListWork {
    fn add(&self, i: usize, n: u64) {
        self.0[i].fetch_add(n, std::sync::atomic::Ordering::Relaxed);
    }
    /// One walk of the dictionary of a column, for one string or for many.
    fn walk(&self) {
        self.1.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    fn tell(&self) {
        testing::column_walks(self.1.swap(0, std::sync::atomic::Ordering::Relaxed));
        for (i, n) in self.0.iter().enumerate() {
            testing::list_work(i, n.swap(0, std::sync::atomic::Ordering::Relaxed));
        }
    }
}

impl Store {
    /// For a list of the traces index: may it read strings from the terms of a segment? None: never (a store on
    /// folders of the caller: a bucket, the standby of a cluster).
    pub(crate) fn terms(&self) -> Option<Terms> {
        self.term_files.as_ref().map(Terms::of)
    }

    /// Runs a query. `parallel`: spread the segments over the search threads. Worth it for queries that visit many
    /// documents, when the index has more than one segment and enough documents: handing work to threads costs
    /// about as much as a query over a few thousand documents. (The traces index has few, large segments.)
    pub(crate) fn run<C: Collector>(&self, s: &Searcher, q: &dyn Query, c: &C, parallel: bool) -> Result<C::Fruit> {
        if parallel && spread(s) {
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
        packs: &Arc<Set>,
    ) -> Result<(u64, Vec<Hit>, Option<String>)> {
        let c = TopByTime::new(s, time_field, id_field, None, sort, limit, after, self.terms());
        let (count, top) = self.top_by_time(s, q, &c, true)?;
        let (top, next) = c.page(c.finish(s, packs, &self.fields, &self.owner_counts, top, &mut Frames::new(CALL_FRAMES))?, list, limit);
        c.work.tell();
        Ok((count, top, next))
    }

    /// The segments that have the term of `q`, when `q` is one term with few documents in an index that is not
    /// large (`ShortList`; deleted documents that are still in the index count too). Such a list is short work: the
    /// thread that asks does it, and the other segments have no match (ANU-132, D553). None: not such a query,
    /// or a segment whose term file is not in memory (a cold disk, a bucket): one thread would wait for the segments one
    /// after another. Known after 8 look-ups of the term at most, and for a term with many documents at the segment
    /// where they pass the bound.
    ///
    /// Only for a list that counts its matches: the count looks the term up in every segment anyway.
    fn short(&self, s: &Searcher, q: &dyn Query, c: &TopByTime) -> Result<Option<Vec<SegmentOrdinal>>> {
        let segs = s.segment_readers();
        // `is_indexed`: a term query of a field with no terms finds its documents in the column (schema 12).
        let Some(term) = q.downcast_ref::<TermQuery>().map(TermQuery::term).filter(|t| s.schema().get_field_entry(t.field()).is_indexed()) else { return Ok(None) };
        let most = testing::SHORT_LIST.get();
        if segs.len() > most.segments || s.num_docs() > most.index {
            return Ok(None);
        }
        // Every segment is asked, also after a no: the files that are not in memory are read into it (termfile.rs).
        if (0..).zip(segs).filter(|(ord, seg)| !c.there(*ord, seg)).count() > 0 {
            return Ok(None);
        }
        let (mut docs, mut with) = (0, Vec::with_capacity(segs.len()));
        for (ord, seg) in segs.iter().enumerate() {
            c.work.add(SIZED, 1);
            let Some(info) = seg.inverted_index(term.field())?.get_term_info(term)? else { continue };
            docs += info.doc_freq;
            if docs > most.docs {
                return Ok(None);
            }
            with.push(ord as SegmentOrdinal);
        }
        Ok(Some(with))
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
    ///
    /// A short list (`short`) goes the same way, over the segments that have its term, and on this thread only.
    fn top_by_time(&self, s: &Searcher, q: &dyn Query, c: &TopByTime, count: bool) -> Result<(u64, Vec<Cand>)> {
        let every = || (0..s.segment_readers().len() as SegmentOrdinal).collect::<Vec<_>>();
        // A list of spans with words, in a small index in memory: the segments that can have a document (word.rs
        // `few`, D689). Few documents to start from: this thread makes the list, as for `short`.
        let words = q.downcast_ref::<crate::word::Words>().filter(|_| !count && c.limit > 0);
        let files = words.and(self.span_files.as_ref()).map(Terms::of);
        let _after = After(files.clone());
        let looked = words.map(|w| w.few(s, files.as_ref(), &testing::SHORT_LIST.get())).transpose()?.flatten();
        let (segs, parallel, weight) = match (words, looked) {
            (Some(w), Some(looked)) => {
                let cost: u64 = looked.iter().filter_map(|(ord, look)| look.cost(s.segment_reader(*ord))).sum();
                let parallel = cost > u64::from(testing::SHORT_LIST.get().docs) && spread(s);
                if !parallel {
                    self.scan.words.add(crate::word::SHORT, 1);
                }
                let segs = looked.iter().map(|(ord, _)| *ord).collect();
                let looked = looked.into_iter().map(|(ord, look)| (s.segment_reader(ord).segment_id(), look)).collect();
                (segs, parallel, Box::new(w.weight_with(s, looked)) as Box<dyn Weight>)
            }
            _ => {
                let short = if count { self.short(s, q, c)? } else { None };
                let parallel = short.is_none() && spread(s);
                (short.unwrap_or_else(every), parallel, q.weight(EnableScoring::disabled_from_searcher(s))?)
            }
        };
        // (best rank, worst rank, segment): the ranks that a document of the segment can have (bigger is better).
        // A segment with no value in the time column has no document of this list (every span, summary and
        // session row has its time): it is only counted. In the traces index that is a commit of late scores.
        let mut order: Vec<(i64, i64, SegmentOrdinal)> = Vec::with_capacity(segs.len());
        let mut no_rows: Vec<(i64, i64, SegmentOrdinal)> = vec![];
        for ord in segs {
            let col = c.time(ord, s.segment_reader(ord))?;
            if col.values.num_vals() == 0 {
                no_rows.push((0, 0, ord));
            } else {
                let (lo, hi) = (col.min_value(), col.max_value());
                order.push(if c.newest { (hi, lo, ord) } else { (!lo, !hi, ord) });
            }
        }
        order.sort_unstable_by_key(|x| Reverse((x.0, x.2)));
        let cursor = c.after.as_ref().map(|p| if c.newest { p.time } else { !p.time });
        let each = |part: &[(i64, i64, SegmentOrdinal)], f: &(dyn Fn(&(i64, i64, SegmentOrdinal)) -> tantivy::Result<(u64, Vec<Cand>)> + Sync)| {
            if parallel && part.len() > 1 {
                testing::list_work(POOLED, part.len() as u64);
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
    /// One per segment of the searcher of `new`.
    open: Arc<Vec<ListColumns>>,
    work: Arc<ListWork>,
    /// The strings of the ids can come from the terms (`Store::terms`). None: from the columns. The list of spans
    /// always has None: a path of an FST lies in more pages of the file than a block of the column does (the newest
    /// 50 spans of `small`: 251 pages of dictionaries for 89, F142), and next to its other work no gain was seen.
    terms: Option<Terms>,
}

/// The columns of one segment that a list reads. Each is opened when it is first needed, and once per call: to open
/// one is a look-up in the directory of the columns, which unpacks one of its blocks and walks it. The time is read
/// for the range of the segment and by the collector, the ids by the collector and for the rows of the page.
#[derive(Default)]
struct ListColumns {
    time: OnceLock<Column<i64>>,
    ids: OnceLock<(StrColumn, Option<StrColumn>)>,
    /// See `TopByTime::there`.
    there: OnceLock<bool>,
}

/// The value of `cell`; `make` gives it when there is none yet.
fn once<T>(cell: &OnceLock<T>, make: impl FnOnce() -> tantivy::Result<T>) -> tantivy::Result<&T> {
    if let Some(v) = cell.get() {
        return Ok(v);
    }
    let v = make()?;
    Ok(cell.get_or_init(|| v))
}

/// (rank key, !id ordinal, !id2 ordinal, doc): bigger is better. The rank key is the time, or !time for oldest-first.
type Cand = (i64, u64, u64, DocAddress);

/// A cursor in one segment: its rank key and where its ids sort among the segment's ids.
struct SegPos {
    rank: i64,
    id: (u64, bool),
    id2: (u64, bool),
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
        let (ids, ids2) = self.ids(seg_ord, seg)?;
        let after = match &self.after {
            None => None,
            Some(p) => {
                let at = |name: &str, col: &StrColumn, id: &str| self.strings(seg_ord, seg, name, col)?.position(id, &self.work);
                Some(SegPos {
                    rank: if self.newest { p.time } else { !p.time },
                    id: at(self.id_field, ids, &p.id)?,
                    id2: self.id2_field.zip(ids2.as_ref()).map_or(Ok((0, true)), |(name, c)| at(name, c, &p.id2))?,
                })
            }
        };
        Ok(TopByTimeSeg {
            seg: seg_ord,
            time: self.time(seg_ord, seg)?.clone(),
            ids: ids.ords().clone(),
            ids2: ids2.as_ref().map(|c| c.ords().clone()),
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
                // In its place: one walk down the heap, not one for `pop` and one for `push`.
                let Reverse(out) = std::mem::replace(&mut *self.heap.peek_mut().unwrap(), Reverse(key));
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
    #[allow(clippy::too_many_arguments)]
    fn new(
        s: &Searcher,
        time_field: &'static str,
        id_field: &'static str,
        id2_field: Option<&'static str>,
        sort: Sort,
        page: usize,
        after: Option<Pos>,
        terms: Option<Terms>,
    ) -> TopByTime {
        let skip = after.as_ref().map_or(0, |p| usize::try_from(p.n).unwrap_or(usize::MAX));
        let limit = if page == 0 { 0 } else { page.saturating_add(skip).saturating_add(1).min(s.num_docs() as usize) };
        let open = s.segment_readers().iter().map(|_| ListColumns::default()).collect();
        TopByTime { time_field, id_field, id2_field, newest: sort == Sort::Newest, limit, after: after.map(Arc::new), open: Arc::new(open), work: Default::default(), terms }
    }

    /// The time column of a segment.
    fn time(&self, ord: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<&Column<i64>> {
        once(&self.open[ord as usize].time, || {
            self.work.add(OPENED, 1);
            seg.fast_fields().i64(self.time_field)
        })
    }

    /// The id columns of a segment that has a row of the list.
    fn ids(&self, ord: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<&(StrColumn, Option<StrColumn>)> {
        let col = |name: &str| {
            self.work.add(OPENED, 1);
            seg.fast_fields().str(name).map(|c| c.unwrap_or_else(|| panic!("{name} has no fast column")))
        };
        once(&self.open[ord as usize].ids, || Ok((col(self.id_field)?, self.id2_field.map(col).transpose()?)))
    }

    /// The terms of a segment can be read in place of its columns: one answer for the whole list.
    fn there(&self, ord: SegmentOrdinal, seg: &SegmentReader) -> bool {
        *self.open[ord as usize].there.get_or_init(|| self.terms.as_ref().is_some_and(|t| t.there(seg)))
    }

    /// The strings of an id column of a segment.
    fn strings(&self, ord: SegmentOrdinal, seg: &SegmentReader, name: &str, col: &StrColumn) -> tantivy::Result<Strings> {
        Strings::new(seg, name, col.clone(), self.there(ord, seg))
    }

    /// Candidates of all segments -> the best `limit` hits, in order. Rows with one key are copies of one span
    /// (`write` twice): of a list of spans, they come by the copy order of their stored values (export.rs
    /// `order_copies`, D143), so that the `n` of a cursor skips the same copies on every page of one commit, also
    /// when a merge moved the documents between two pages. A key with one row does no such work.
    /// `packs`: of the commit of `s`, for a list of spans (`Store::spans`); `Set::none()` for a list of summaries or
    /// of session rows, which reads no text of a span. `frames`: those that the caller keeps for its next reads.
    fn finish(&self, s: &Searcher, packs: &Arc<Set>, fs: &Fields, counts: &Counts, mut cands: Vec<Cand>, frames: &mut Frames) -> Result<Vec<Hit>> {
        // Everything strictly better than the time at the cut is in. Ties at the cut are decided by the ids.
        cands.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        if cands.len() > self.limit {
            let cut = cands[self.limit - 1].0;
            cands.retain(|c| c.0 >= cut);
        }
        let time = |k: i64| if self.newest { k } else { !k };
        let mut hits: Vec<Hit> = cands.iter().map(|c| Hit { time: time(c.0), id: String::new(), id2: String::new(), addr: c.3 }).collect();
        // The rows of one segment together: its strings are read together (`Strings::each`).
        let mut rows: Vec<usize> = (0..cands.len()).collect();
        rows.sort_unstable_by_key(|&i| cands[i].3.segment_ord);
        for rows in rows.chunk_by(|&a, &b| cands[a].3.segment_ord == cands[b].3.segment_ord) {
            let ord = cands[rows[0]].3.segment_ord;
            let seg = s.segment_reader(ord);
            let (c1, c2) = self.ids(ord, seg)?; // open since the collector
            self.strings(ord, seg, self.id_field, c1)?.each(rows.iter().map(|&i| (!cands[i].1, i)).collect(), &self.work, |i, id| hits[i].id = id)?;
            if let Some((name, c2)) = self.id2_field.zip(c2.as_ref()) {
                self.strings(ord, seg, name, c2)?.each(rows.iter().map(|&i| (!cands[i].2, i)).collect(), &self.work, |i, id| hits[i].id2 = id)?;
            }
        }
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
                    let mut texts = Texts::new(*fs, Owners::Commit(s), CALL_CACHE, counts.clone(), packs.clone()).with_frames(std::mem::replace(frames, Frames::new(0)));
                    let exact = run.iter().map(|h| texts.exact(s, h.addr)).collect::<Result<Vec<_>>>()?;
                    *frames = texts.into_frames();
                    let was: Vec<Hit> = run.to_vec();
                    for (slot, i) in run.iter_mut().zip(order_copies(&exact)?) {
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

    pub(crate) fn and(mut self, other: &NumSet) -> NumSet {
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

pub(crate) mod trace_numbers;

#[cfg(test)]
mod list_reference;
#[cfg(test)]
mod list_tests;
