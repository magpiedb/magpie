//! The JSON query API. Requests and responses are the magpie-core types and their JSON shape (camelCase names,
//! `Filter::user_id` -> `userId`; `null` = not set), the same as in the Node package. Unknown fields are refused,
//! so a typo is a 400, not a filter that silently matches everything. Examples: testdata/query-examples.json.

use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use magpie_core::{AggregateQuery, Error, Filter, Score, SearchQuery, SessionList, SessionQuery, SessionTraces, Span, SpanList, TraceList, TraceQuery};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{tenant_of, Failure, Server, TENANT_HEADER};

/// The most spans or traces one query returns. (Left out, `limit` is `magpie_core::DEFAULT_LIMIT`.)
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
        .route("/v1/sessions/find", post(find_sessions))
        .route("/v1/sessions/{id}", get(get_session))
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

impl From<Failure> for ApiError {
    fn from((code, m): Failure) -> ApiError {
        ApiError(code, m)
    }
}

fn tenant(h: &HeaderMap) -> Result<Option<String>, ApiError> {
    Ok(tenant_of(h.get(TENANT_HEADER).map(|v| v.as_bytes()))?)
}

fn bad(m: String) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, m)
}

/// JSON body -> request. An empty body is `{}`.
fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, ApiError> {
    let body: &[u8] = if body.iter().all(u8::is_ascii_whitespace) { b"{}" } else { body };
    serde_json::from_slice(body).map_err(|e| bad(format!("bad request body: {e}")))
}

fn check_limit(l: usize) -> Result<(), ApiError> {
    if l > MAX_LIMIT {
        return Err(bad(format!("limit must be at most {MAX_LIMIT}")));
    }
    Ok(())
}

// ---- requests and responses: the magpie-core types (same JSON as the Node package), in an envelope ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CountIn {
    #[serde(default)]
    filter: Option<Filter>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScoresIn {
    /// `Score` objects; `at` may be left out (or `null`): it is then the time the server receives the score.
    scores: Vec<serde_json::Map<String, Value>>,
}

#[derive(Serialize)]
struct Spans<T> {
    spans: Vec<T>,
}

// ---- handlers ----

type Reply<T> = Result<Json<T>, ApiError>;

async fn search(State(srv): State<Server>, h: HeaderMap, body: Bytes) -> Reply<SpanList> {
    let q: SearchQuery = parse(&body)?;
    check_limit(q.limit)?;
    Ok(Json(srv.blocking(tenant(&h)?, false, move |s| s.search_query(&q)).await??))
}

async fn count(State(srv): State<Server>, h: HeaderMap, body: Bytes) -> Reply<Value> {
    let filter = parse::<CountIn>(&body)?.filter.unwrap_or_default();
    let n = srv.blocking(tenant(&h)?, false, move |s| s.count(&filter)).await??;
    Ok(Json(serde_json::json!({ "count": n })))
}

async fn find_traces(State(srv): State<Server>, h: HeaderMap, body: Bytes) -> Reply<TraceList> {
    let q: TraceQuery = parse(&body)?;
    check_limit(q.limit)?;
    Ok(Json(srv.blocking(tenant(&h)?, false, move |s| s.find_traces(&q)).await??))
}

async fn find_sessions(State(srv): State<Server>, h: HeaderMap, body: Bytes) -> Reply<SessionList> {
    let q: SessionQuery = parse(&body)?;
    check_limit(q.limit)?;
    Ok(Json(srv.blocking(tenant(&h)?, false, move |s| s.find_sessions(&q)).await??))
}

async fn get_session(State(srv): State<Server>, h: HeaderMap, Path(id): Path<String>) -> Reply<SessionTraces> {
    let v = srv.blocking(tenant(&h)?, false, move |s| s.get_session(&id)).await??;
    v.map(Json).ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no trace has this session id".into()))
}

async fn aggregate(State(srv): State<Server>, h: HeaderMap, body: Bytes) -> Reply<Value> {
    let q: AggregateQuery = parse(&body)?;
    let rows = srv.blocking(tenant(&h)?, false, move |s| s.aggregate_query(&q)).await??;
    Ok(Json(serde_json::json!({ "rows": rows })))
}

async fn get_trace(State(srv): State<Server>, h: HeaderMap, Path(id): Path<String>) -> Reply<Spans<Span>> {
    let spans = srv.blocking(tenant(&h)?, false, move |s| s.get_trace(&id)).await??;
    if spans.is_empty() {
        return Err(ApiError(StatusCode::NOT_FOUND, "no spans with this trace id".into()));
    }
    Ok(Json(Spans { spans }))
}

async fn get_scores(State(srv): State<Server>, h: HeaderMap, Path(id): Path<String>) -> Reply<Value> {
    let scores = srv.blocking(tenant(&h)?, false, move |s| s.get_scores(&id)).await??;
    Ok(Json(serde_json::json!({ "scores": scores })))
}

async fn write_scores(State(srv): State<Server>, h: HeaderMap, body: Bytes) -> Reply<Value> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let scores = parse::<ScoresIn>(&body)?
        .scores
        .into_iter()
        .enumerate()
        .map(|(i, mut m)| {
            if m.get("at").is_none_or(Value::is_null) {
                m.insert("at".into(), now.into());
            }
            serde_json::from_value::<Score>(Value::Object(m)).map_err(|e| bad(format!("bad request body: score {i}: {e}")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let n = srv.blocking(tenant(&h)?, true, move |s| s.write_scores(scores)).await??;
    Ok(Json(serde_json::json!({ "written": n })))
}
