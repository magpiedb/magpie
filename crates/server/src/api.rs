//! The JSON query API. Field names are the names of the magpie-core Rust types in camelCase
//! (`Filter::user_id` -> `userId`, `TraceQuery::any_span` -> `anySpan`). Unknown fields are refused, so a typo
//! is a 400, not a filter that silently matches everything.

use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use magpie_core::{
    Error, Filter, GroupBy, GroupKey, GroupRow, Metric, Score, ScoreFilter, Sort, Span, SpanRef, StrField, Text, TraceFilter, TraceList,
    TraceQuery, TraceRef,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Server;

const DEFAULT_LIMIT: usize = 50;
/// The most spans or traces one query returns.
const MAX_LIMIT: usize = 10_000;

pub(crate) fn routes() -> Router<Server> {
    Router::new()
        .route("/v1/search", post(search))
        .route("/v1/count", post(count))
        .route("/v1/traces/find", post(find_traces))
        .route("/v1/aggregate", post(aggregate))
        .route("/v1/traces/{id}", get(get_trace))
        .route("/v1/traces/{id}/scores", get(get_scores))
        .route("/v1/scores", post(write_scores))
}

pub(crate) struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(serde_json::json!({ "error": self.1 }))).into_response()
    }
}

impl From<Error> for ApiError {
    fn from(e: Error) -> ApiError {
        let code = match e {
            Error::InvalidQuery(_) | Error::InvalidSpan(_) => StatusCode::BAD_REQUEST,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        ApiError(code, e.to_string())
    }
}

fn bad(m: String) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, m)
}

/// JSON body -> request. An empty body is `{}`.
fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, ApiError> {
    let body: &[u8] = if body.iter().all(u8::is_ascii_whitespace) { b"{}" } else { body };
    serde_json::from_slice(body).map_err(|e| bad(format!("bad request body: {e}")))
}

fn limit(l: Option<usize>) -> Result<usize, ApiError> {
    match l.unwrap_or(DEFAULT_LIMIT) {
        l if l > MAX_LIMIT => Err(bad(format!("limit must be at most {MAX_LIMIT}"))),
        l => Ok(l),
    }
}

// ---- requests ----

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FilterIn {
    text: Option<TextIn>,
    trace_id: Option<String>,
    kind: Option<String>,
    model: Option<String>,
    user_id: Option<String>,
    session_id: Option<String>,
    name: Option<String>,
    service: Option<String>,
    environment: Option<String>,
    tag: Option<String>,
    has_error: Option<bool>,
    from: Option<i64>,
    to: Option<i64>,
    #[serde(default)]
    root_only: bool,
    attributes: Option<AttrsIn>,
}

/// `{"words": "refund policy"}` or `{"phrase": "refund policy"}`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
enum TextIn {
    Words(String),
    Phrase(String),
}

/// `{"path": value}` or `[["path", value], ...]`.
#[derive(Deserialize)]
#[serde(untagged)]
enum AttrsIn {
    Map(serde_json::Map<String, Value>),
    Pairs(Vec<(String, Value)>),
}

impl From<FilterIn> for Filter {
    fn from(f: FilterIn) -> Filter {
        Filter {
            text: f.text.map(|t| match t {
                TextIn::Words(s) => Text::Words(s),
                TextIn::Phrase(s) => Text::Phrase(s),
            }),
            trace_id: f.trace_id,
            kind: f.kind,
            model: f.model,
            user_id: f.user_id,
            session_id: f.session_id,
            name: f.name,
            service: f.service,
            environment: f.environment,
            tag: f.tag,
            has_error: f.has_error,
            from: f.from,
            to: f.to,
            root_only: f.root_only,
            attributes: match f.attributes {
                None => vec![],
                Some(AttrsIn::Map(m)) => m.into_iter().collect(),
                Some(AttrsIn::Pairs(p)) => p,
            },
        }
    }
}

#[derive(Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum SortIn {
    #[default]
    Newest,
    Oldest,
}

impl From<SortIn> for Sort {
    fn from(s: SortIn) -> Sort {
        match s {
            SortIn::Newest => Sort::Newest,
            SortIn::Oldest => Sort::Oldest,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SearchIn {
    #[serde(default)]
    filter: FilterIn,
    #[serde(default)]
    sort: SortIn,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CountIn {
    #[serde(default)]
    filter: FilterIn,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TraceFilterIn {
    trace_id: Option<String>,
    user_id: Option<String>,
    session_id: Option<String>,
    name: Option<String>,
    has_error: Option<bool>,
    from: Option<i64>,
    to: Option<i64>,
    tag: Option<String>,
    service: Option<String>,
    environment: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ScoreFilterIn {
    name: String,
    min: Option<f64>,
    max: Option<f64>,
    label: Option<String>,
    source: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FindIn {
    #[serde(default)]
    filter: TraceFilterIn,
    #[serde(default)]
    any_span: Vec<FilterIn>,
    #[serde(default)]
    any_score: Vec<ScoreFilterIn>,
    #[serde(default)]
    sort: SortIn,
    limit: Option<usize>,
}

/// `"all"`, `{"field": "model"}` or `{"time": {"bucketMs": 3600000}}`.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
enum GroupByIn {
    #[default]
    All,
    Field(StrFieldIn),
    Time {
        #[serde(rename = "bucketMs")]
        bucket_ms: i64,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum StrFieldIn {
    TraceId,
    Kind,
    Model,
    UserId,
    SessionId,
    Name,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum MetricIn {
    InputTokens,
    OutputTokens,
    TotalTokens,
    CostNanos,
    DurationMs,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AggregateIn {
    #[serde(default)]
    filter: FilterIn,
    #[serde(default)]
    group_by: GroupByIn,
    #[serde(default)]
    metrics: Vec<MetricIn>,
}

/// A `Score`; `at` may be left out and is then the time the server receives it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ScoreIn {
    trace_id: String,
    span_id: Option<String>,
    name: String,
    value: f64,
    label: Option<String>,
    source: Option<String>,
    comment: Option<String>,
    at: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ScoresIn {
    scores: Vec<ScoreIn>,
}

// ---- responses ----

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SpanRefOut {
    trace_id: String,
    span_id: String,
    started_at: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TraceRefOut {
    trace_id: String,
    root_span_id: String,
    started_at: i64,
    ended_at: Option<i64>,
    name: Option<String>,
    user_id: Option<String>,
    session_id: Option<String>,
    span_count: u64,
    error_count: u64,
    input_tokens: u64,
    output_tokens: u64,
    cost_nanos: u64,
}

#[derive(Serialize)]
struct TraceListOut {
    count: u64,
    traces: Vec<TraceRefOut>,
}

/// `"all"`, `"missing"`, `{"str": "gpt-4o"}` or `{"time": 1700000000000}`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum GroupKeyOut {
    All,
    Missing,
    Str(String),
    Time(i64),
}

#[derive(Serialize)]
struct GroupRowOut {
    key: GroupKeyOut,
    count: u64,
    sums: Vec<u64>,
}

impl From<SpanRef> for SpanRefOut {
    fn from(r: SpanRef) -> Self {
        SpanRefOut { trace_id: r.trace_id, span_id: r.span_id, started_at: r.started_at }
    }
}

impl From<TraceRef> for TraceRefOut {
    fn from(t: TraceRef) -> Self {
        TraceRefOut {
            trace_id: t.trace_id,
            root_span_id: t.root_span_id,
            started_at: t.started_at,
            ended_at: t.ended_at,
            name: t.name,
            user_id: t.user_id,
            session_id: t.session_id,
            span_count: t.span_count,
            error_count: t.error_count,
            input_tokens: t.input_tokens,
            output_tokens: t.output_tokens,
            cost_nanos: t.cost_nanos,
        }
    }
}

impl From<TraceList> for TraceListOut {
    fn from(l: TraceList) -> Self {
        TraceListOut { count: l.count, traces: l.traces.into_iter().map(Into::into).collect() }
    }
}

impl From<GroupRow> for GroupRowOut {
    fn from(r: GroupRow) -> Self {
        let key = match r.key {
            GroupKey::All => GroupKeyOut::All,
            GroupKey::Missing => GroupKeyOut::Missing,
            GroupKey::Str(s) => GroupKeyOut::Str(s),
            GroupKey::Time(t) => GroupKeyOut::Time(t),
        };
        GroupRowOut { key, count: r.count, sums: r.sums }
    }
}

#[derive(Serialize)]
struct Spans<T> {
    spans: Vec<T>,
}

// ---- handlers ----

type Reply<T> = Result<Json<T>, ApiError>;

async fn search(State(srv): State<Server>, body: Bytes) -> Reply<Spans<SpanRefOut>> {
    let q: SearchIn = parse(&body)?;
    let (filter, sort, limit) = (Filter::from(q.filter), Sort::from(q.sort), limit(q.limit)?);
    let hits = srv.blocking(move |s| s.search(&filter, sort, limit)).await?;
    Ok(Json(Spans { spans: hits.into_iter().map(Into::into).collect() }))
}

async fn count(State(srv): State<Server>, body: Bytes) -> Reply<Value> {
    let filter = Filter::from(parse::<CountIn>(&body)?.filter);
    let n = srv.blocking(move |s| s.count(&filter)).await?;
    Ok(Json(serde_json::json!({ "count": n })))
}

async fn find_traces(State(srv): State<Server>, body: Bytes) -> Reply<TraceListOut> {
    let q: FindIn = parse(&body)?;
    let f = q.filter;
    let tq = TraceQuery {
        filter: TraceFilter {
            trace_id: f.trace_id,
            user_id: f.user_id,
            session_id: f.session_id,
            name: f.name,
            has_error: f.has_error,
            from: f.from,
            to: f.to,
            tag: f.tag,
            service: f.service,
            environment: f.environment,
        },
        any_span: q.any_span.into_iter().map(Filter::from).collect(),
        any_score: q
            .any_score
            .into_iter()
            .map(|s| ScoreFilter { name: s.name, min: s.min, max: s.max, label: s.label, source: s.source })
            .collect(),
        sort: q.sort.into(),
        limit: limit(q.limit)?,
    };
    Ok(Json(srv.blocking(move |s| s.find_traces(&tq)).await?.into()))
}

async fn aggregate(State(srv): State<Server>, body: Bytes) -> Reply<Value> {
    let q: AggregateIn = parse(&body)?;
    let filter = Filter::from(q.filter);
    let group_by = match q.group_by {
        GroupByIn::All => GroupBy::All,
        GroupByIn::Time { bucket_ms } => GroupBy::Time { bucket_ms },
        GroupByIn::Field(f) => GroupBy::Field(match f {
            StrFieldIn::TraceId => StrField::TraceId,
            StrFieldIn::Kind => StrField::Kind,
            StrFieldIn::Model => StrField::Model,
            StrFieldIn::UserId => StrField::UserId,
            StrFieldIn::SessionId => StrField::SessionId,
            StrFieldIn::Name => StrField::Name,
        }),
    };
    let metrics: Vec<Metric> = q
        .metrics
        .into_iter()
        .map(|m| match m {
            MetricIn::InputTokens => Metric::InputTokens,
            MetricIn::OutputTokens => Metric::OutputTokens,
            MetricIn::TotalTokens => Metric::TotalTokens,
            MetricIn::CostNanos => Metric::CostNanos,
            MetricIn::DurationMs => Metric::DurationMs,
        })
        .collect();
    let rows = srv.blocking(move |s| s.aggregate(&filter, group_by, &metrics)).await?;
    let rows: Vec<GroupRowOut> = rows.into_iter().map(Into::into).collect();
    Ok(Json(serde_json::json!({ "rows": rows })))
}

async fn get_trace(State(srv): State<Server>, Path(id): Path<String>) -> Reply<Spans<Span>> {
    let spans = srv.blocking(move |s| s.get_trace(&id)).await?;
    if spans.is_empty() {
        return Err(ApiError(StatusCode::NOT_FOUND, "no spans with this trace id".into()));
    }
    Ok(Json(Spans { spans }))
}

async fn get_scores(State(srv): State<Server>, Path(id): Path<String>) -> Reply<Value> {
    let scores = srv.blocking(move |s| s.get_scores(&id)).await?;
    Ok(Json(serde_json::json!({ "scores": scores })))
}

async fn write_scores(State(srv): State<Server>, body: Bytes) -> Reply<Value> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let scores: Vec<Score> = parse::<ScoresIn>(&body)?
        .scores
        .into_iter()
        .map(|s| Score {
            trace_id: s.trace_id,
            span_id: s.span_id,
            name: s.name,
            value: s.value,
            label: s.label,
            source: s.source,
            comment: s.comment,
            at: s.at.unwrap_or(now),
        })
        .collect();
    let n = srv.blocking(move |s| s.write_scores(scores)).await?;
    Ok(Json(serde_json::json!({ "written": n })))
}
