//! The JSON query API. Requests and responses are the magpiedb types and their JSON shape (camelCase names,
//! `Filter::user_id` -> `userId`; `null` = not set), the same as in the Node package. Unknown fields are refused,
//! so a typo is a 400, not a filter that silently matches everything. Examples: testdata/query-examples.json.

use std::cell::RefCell;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::{Body, Bytes};
use axum::extract::{FromRequest, Path, RawQuery, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use magpiedb::{
    AggregateQuery, DeleteReport, DiffQuery, Error, ExportQuery, Filter, PurgeReport, Score, ScoreAggregateQuery, ScoreExportQuery, SearchQuery, SessionQuery, Span,
    TraceQuery, TraceSpansQuery, WhyQuery, DEFAULT_LIMIT,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

use crate::input::{self, ReadableSpan, Shape};
use crate::{tenant_of, write_failure, Failure, Server, TENANT_HEADER};

/// The most spans or traces one query returns. (Left out, `limit` is `magpiedb::DEFAULT_LIMIT`.)
const MAX_LIMIT: usize = 10_000;

pub(crate) fn routes() -> Router<Server> {
    Router::new()
        .route("/v1/search", post(search))
        .route("/v1/count", post(count))
        .route("/v1/traces/find", post(find_traces))
        .route("/v1/traces/stats", post(trace_stats))
        .route("/v1/traces/diff", post(diff_traces))
        .route("/v1/traces/why", post(why_traces))
        .route("/v1/contracts/check", post(check_contract))
        .route("/v1/contracts/verify", post(verify_contract))
        .route("/v1/aggregate", post(aggregate))
        .route("/v1/traces/{id}", get(get_trace))
        .route("/v1/traces/{id}/scores", get(get_scores))
        .route("/v1/traces/{id}/spans", get(trace_spans))
        .route("/v1/traces/{id}/spans/{span_id}", get(get_span))
        .route("/v1/export", post(export))
        .route("/v1/export/scores", post(export_scores))
        .route("/v1/scores", post(write_scores))
        .route("/v1/scores/aggregate", post(aggregate_scores))
        .route("/v1/sessions/find", post(find_sessions))
        .route("/v1/sessions/{id}", get(get_session))
        .route("/v1/sessions/{id}/scores", get(get_session_scores))
        .route("/v1/traces/delete", post(delete_traces))
        .route("/v1/purge", post(purge_deleted))
        .route("/v1/storage", get(storage))
        .route("/v1/mask", get(mask_counts))
        .route("/v1/version", get(version))
        .route(crate::openapi::PATH, get(crate::openapi::serve))
}

/// The JSON answer of this API, errors too: `axum::Json` and a newline at the end (D589), so that the prompt of a
/// terminal does not stand behind the answer of curl. White space after the value is JSON, so no client reads another
/// answer. Not for the answers of a protocol (OTLP, MCP, OAuth): those are for programs only.
struct Json<T>(T);

impl<T: Serialize> IntoResponse for Json<T> {
    fn into_response(self) -> Response {
        Written::of(&self.0).into_response()
    }
}

/// The body of a `Json` answer that is already written. A big answer is written in the closure of `Server::query`, on
/// a thread that may block: written in the handler, the JSON of a big trace holds a thread of the runtime, and
/// every other request on that thread waits, `/healthz` too (`tests/answers_off_the_runtime.rs`).
struct Written(serde_json::Result<Vec<u8>>);

impl Written {
    fn of(answer: &impl Serialize) -> Written {
        let mut body = Vec::with_capacity(128);
        Written(serde_json::to_writer(&mut body, answer).map(|()| {
            body.push(b'\n');
            body
        }))
    }
}

impl IntoResponse for Written {
    fn into_response(self) -> Response {
        match self.0 {
            Ok(body) => ([(header::CONTENT_TYPE, "application/json")], body).into_response(),
            Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        }
    }
}

pub(crate) struct ApiError(pub(crate) StatusCode, pub(crate) String);

impl IntoResponse for ApiError {
    /// A 4xx answer never quotes the request: its message comes from `redact` or is the server's own (D262, D267).
    fn into_response(self) -> Response {
        let upgrade = self.1.starts_with(crate::upgrading::WORD);
        let mut resp = (self.0, Json(serde_json::json!({ "error": self.1 }))).into_response();
        crate::retry_after(&mut resp, upgrade);
        resp
    }
}

impl From<Error> for ApiError {
    fn from(e: Error) -> ApiError {
        let code = match e {
            Error::InvalidQuery(_) | Error::InvalidSpan(_) => StatusCode::BAD_REQUEST,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        ApiError(code, crate::redact::error(&e))
    }
}

impl From<Failure> for ApiError {
    fn from((code, m): Failure) -> ApiError {
        ApiError(code, m)
    }
}

/// The body of a request, read with the body limit and the body timeout (`Server::body`, D264).
pub(crate) struct Text(pub(crate) Bytes);

impl FromRequest<Server> for Text {
    type Rejection = ApiError;

    async fn from_request(req: axum::extract::Request, srv: &Server) -> Result<Text, ApiError> {
        let (parts, body) = req.into_parts();
        let body = srv.body(&parts.headers, body).await?;
        // A long list costs memory once read: refused before (D271), as for OTLP.
        let items = crate::budget::json(&body, 0).items;
        if items > srv.caps.items {
            return Err(ApiError(StatusCode::PAYLOAD_TOO_LARGE, crate::genai::list_too_long(items, srv.caps.items)));
        }
        Ok(Text(body))
    }
}

fn tenant(h: &HeaderMap) -> Result<Option<String>, ApiError> {
    Ok(tenant_of(h.get(TENANT_HEADER).map(|v| v.as_bytes()))?)
}

fn bad(m: String) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, m)
}

/// JSON body -> request. An empty body is `{}`. Read with `internals::read_json`: a deep body needs no stack of
/// the tokio thread that has the request (F65).
fn parse<T: DeserializeOwned + Send>(body: &[u8]) -> Result<T, ApiError> {
    let body: &[u8] = if body.iter().all(u8::is_ascii_whitespace) { b"{}" } else { body };
    magpiedb::internals::read_json(body).map_err(|e| bad(format!("bad request body: {}", crate::redact::json(&e))))
}

/// A route that writes takes `Content-Type: application/json` only: a form of a page of another site can send only
/// `text/plain`, `application/x-www-form-urlencoded` and `multipart/form-data` without a CORS preflight (D260).
fn json_only(h: &HeaderMap) -> Result<(), ApiError> {
    let ct = h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    if ct.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("application/json") {
        return Ok(());
    }
    Err(ApiError(StatusCode::UNSUPPORTED_MEDIA_TYPE, "NOT_JSON: a write needs Content-Type: application/json".into()))
}

fn check_limit(l: usize) -> Result<(), ApiError> {
    if l > MAX_LIMIT {
        return Err(bad(format!("limit must be at most {MAX_LIMIT}")));
    }
    Ok(())
}

// ---- an example body of each route: the end of the message of a 400 (input.rs) ----

const EX_SEARCH: &str = r#"{"q": "refund model:gpt-6.2-sol", "from": "1h", "limit": 20}"#;
const EX_COUNT: &str = r#"{"q": "refund is:error", "from": "24h"}"#;
const EX_FIND: &str = r#"{"q": "refund is:error", "from": "24h", "limit": 20}"#;
const EX_AGGREGATE: &str = r#"{"q": "kind:model_generation", "from": "7d", "groupBy": {"field": "model"}, "metrics": ["costNanos"]}"#;
const EX_EXPORT: &str = r#"{"q": "user:ana", "from": "2026-12-01", "to": "2026-12-08"}"#;
const EX_WHY: &str = r#"{"a": {"hasError": true, "from": "24h"}}"#;
const EX_STATS: &str = r#"{"query": {"filter": {"from": "24h"}}}"#;
const EX_SESSIONS: &str = r#"{"userId": "ana", "from": "7d", "limit": 20}"#;
const EX_SCORES: &str = r#"{"score": {"name": "quality", "from": "7d"}, "groupBy": "all"}"#;
const EX_EXPORT_SCORES: &str = r#"{"from": "7d"}"#;
const EX_DIFF: &str = r#"{"a": "4bf92f3577b34da6a3ce929d0e0e4736", "b": "0af7651916cd43dd8448eb211c80319c"}"#;

/// A list answer with the fields a person reads next to the raw numbers (`input::readable`), written: for the closure
/// of `Server::query` (`Written`).
fn readable<T: Serialize>(answer: T) -> Result<Written, ApiError> {
    let mut v = serde_json::to_value(answer).map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    input::readable(&mut v);
    Ok(Written::of(&v))
}

/// `GET /v1/traces` (D405). `POST /v1/traces` is where OTLP exporters send spans; a list of traces is
/// `POST /v1/traces/find`, with filters and pages. A GET that listed traces here would be a read on the path of a
/// write (one right per path in `auth.rs`) and a second way to the same list: a 405 that says what to send. It names
/// the route and no address: the server does not know the one that the client asked (a port of its own, a proxy, TLS),
/// and an error never quotes the `Host` header (D262).
pub(crate) async fn traces_get() -> Response {
    let mut resp = ApiError(
        StatusCode::METHOD_NOT_ALLOWED,
        format!(
            "GET /v1/traces does not list traces: POST /v1/traces is where OTLP exporters send spans. List traces with POST /v1/traces/find on the same address, with the header content-type: application/json and, for example, the body {EX_FIND}. One trace: GET /v1/traces/<traceId>"
        ),
    )
    .into_response();
    resp.headers_mut().insert(header::ALLOW, axum::http::HeaderValue::from_static("POST"));
    resp
}

// ---- requests and responses: the magpiedb types (same JSON as the Node package), in an envelope ----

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
    #[serde(deserialize_with = "score_objects")]
    scores: Vec<serde_json::Map<String, Value>>,
}

/// The scores of a body as JSON objects, read with the plain reader of the engine. Not with the reader of
/// `serde_json::Value`: this build has the feature `raw_value` of `serde_json` on (axum), and that reader took the
/// object `{"$serde_json::private::RawValue": "0.5"}` as the number 0.5, so a score whose value was an object was
/// stored (test `a_score_whose_value_is_an_object_is_refused`).
fn score_objects<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<serde_json::Map<String, Value>>, D::Error> {
    use serde::de::Error;
    let Value::Array(items) = magpiedb::internals::plain_value(d)? else { return Err(D::Error::custom("scores must be an array of score objects")) };
    items
        .into_iter()
        .enumerate()
        .map(|(i, v)| match v {
            Value::Object(m) => Ok(m),
            _ => Err(D::Error::custom(format!("score {i}: expected an object"))),
        })
        .collect()
}

/// The answer of `GET /v1/traces/{id}`. Written once: each span is freed as soon as its JSON is there, so the spans and
/// the body of a big trace are not both whole in memory.
#[derive(Serialize)]
struct Spans {
    #[serde(serialize_with = "spans_once")]
    spans: RefCell<std::vec::IntoIter<Span>>,
}

fn spans_once<S: Serializer>(spans: &RefCell<std::vec::IntoIter<Span>>, s: S) -> Result<S::Ok, S::Error> {
    s.collect_seq(spans.borrow_mut().by_ref().map(ReadableSpan::from))
}

// ---- handlers ----

type Reply<T> = Result<Json<T>, ApiError>;

async fn search(State(srv): State<Server>, h: HeaderMap, Text(body): Text) -> Result<Written, ApiError> {
    let q: SearchQuery = input::read(&body, Shape::Spans, EX_SEARCH, srv.caps.items)?;
    check_limit(q.limit)?;
    srv.query(tenant(&h)?, move |s| Ok(readable(s.search_query(&q)?))).await??
}

async fn count(State(srv): State<Server>, h: HeaderMap, Text(body): Text) -> Reply<Value> {
    let filter = input::read::<CountIn>(&body, Shape::Spans, EX_COUNT, srv.caps.items)?.filter.unwrap_or_default();
    let n = srv.query(tenant(&h)?, move |s| s.count(&filter)).await??;
    Ok(Json(serde_json::json!({ "count": n })))
}

async fn find_traces(State(srv): State<Server>, h: HeaderMap, Text(body): Text) -> Result<Written, ApiError> {
    let q: TraceQuery = input::read(&body, Shape::Traces, EX_FIND, srv.caps.items)?;
    check_limit(q.limit)?;
    srv.query(tenant(&h)?, move |s| Ok(readable(s.find_traces(&q)?))).await??
}

/// The numbers of the viewer's summary strip for the traces of a query (`crate::stats`).
async fn trace_stats(State(srv): State<Server>, h: HeaderMap, Text(body): Text) -> Reply<crate::stats::Stats> {
    let crate::stats::StatsIn { query, bars } = input::read(&body, Shape::Plain, EX_STATS, srv.caps.items)?;
    let bars = bars.unwrap_or(crate::stats::DEFAULT_BARS);
    if !(crate::stats::MIN_BARS..=crate::stats::MAX_BARS).contains(&bars) {
        return Err(bad(format!("bars must be from {} to {}", crate::stats::MIN_BARS, crate::stats::MAX_BARS)));
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    Ok(Json(srv.query(tenant(&h)?, move |s| crate::stats::compute(s, &query, bars, now)).await??))
}

/// Run diff (ANU-110): two traces lined up step by step, and the first step where they differ
/// (`magpiedb::Store::diff_traces`). A trace with no span is a 404 that says which (`a` or `b`).
async fn diff_traces(State(srv): State<Server>, h: HeaderMap, Text(body): Text) -> Reply<magpiedb::TraceDiff> {
    let q: DiffQuery = input::read(&body, Shape::Plain, EX_DIFF, srv.caps.items)?;
    match srv.query(tenant(&h)?, move |s| s.diff_traces(&q)).await? {
        Ok(d) => Ok(Json(d)),
        Err(Error::InvalidQuery(m)) if m.starts_with("diff: trace ") && m.contains(" not found") => Err(ApiError(StatusCode::NOT_FOUND, crate::redact::error(&Error::InvalidQuery(m)))),
        Err(e) => Err(e.into()),
    }
}

/// A contract check (`magpiedb::Store::check_contract`). FAIL and UNKNOWN are answers, HTTP 200.
async fn check_contract(State(srv): State<Server>, h: HeaderMap, Text(body): Text) -> Reply<magpiedb::CheckReport> {
    let c = magpiedb::read_contract(&body).map_err(|e| bad(format!("bad request body: {}", crate::redact::json(&e))))?;
    Ok(Json(srv.query(tenant(&h)?, move |s| s.check_contract(&c)).await??))
}

/// A contract verify (`magpiedb::Store::verify_contract`).
async fn verify_contract(State(srv): State<Server>, h: HeaderMap, Text(body): Text) -> Reply<magpiedb::VerifyReport> {
    let q = magpiedb::read_verify(&body).map_err(|e| bad(format!("bad request body: {}", crate::redact::json(&e))))?;
    Ok(Json(srv.query(tenant(&h)?, move |s| s.verify_contract(&q)).await??))
}

/// "Why?" (ANU-135): what the runs of group A have and the runs of group B do not (`magpiedb::Store::why_traces`). In
/// its own places (`why.rs`): 429 when they are taken.
async fn why_traces(State(srv): State<Server>, h: HeaderMap, Text(body): Text) -> Reply<magpiedb::WhyAnswer> {
    let q: WhyQuery = input::read(&body, Shape::Groups, EX_WHY, srv.caps.items)?;
    Ok(Json(crate::why::ask(&srv, tenant(&h)?, q).await??))
}

async fn find_sessions(State(srv): State<Server>, h: HeaderMap, Text(body): Text) -> Result<Written, ApiError> {
    let q: SessionQuery = input::read(&body, Shape::Sessions, EX_SESSIONS, srv.caps.items)?;
    check_limit(q.limit)?;
    srv.query(tenant(&h)?, move |s| Ok(readable(s.find_sessions(&q)?))).await??
}

async fn get_session(State(srv): State<Server>, h: HeaderMap, Path(id): Path<String>) -> Result<Written, ApiError> {
    let written = srv.query(tenant(&h)?, move |s| Ok(s.get_session(&id)?.map(readable))).await??;
    written.ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no trace has this session id".into()))?
}

async fn aggregate(State(srv): State<Server>, h: HeaderMap, Text(body): Text) -> Reply<Value> {
    let q: AggregateQuery = input::read(&body, Shape::Spans, EX_AGGREGATE, srv.caps.items)?;
    let rows = srv.query(tenant(&h)?, move |s| s.aggregate_query(&q)).await??;
    Ok(Json(serde_json::json!({ "rows": rows })))
}

async fn get_trace(State(srv): State<Server>, h: HeaderMap, Path(id): Path<String>) -> Result<Written, ApiError> {
    let written = srv.query(tenant(&h)?, move |s| {
        let spans = s.get_trace(&id)?;
        Ok((!spans.is_empty()).then(|| Written::of(&Spans { spans: RefCell::new(spans.into_iter()) })))
    });
    written.await??.ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no spans with this trace id".into()))
}

async fn get_scores(State(srv): State<Server>, h: HeaderMap, Path(id): Path<String>) -> Reply<Value> {
    let scores = srv.query(tenant(&h)?, move |s| s.get_scores(&id)).await??;
    Ok(Json(serde_json::json!({ "scores": scores })))
}

/// The scores on a session itself (`Score::session_id`). No 404: a session can have scores and no trace.
async fn get_session_scores(State(srv): State<Server>, h: HeaderMap, Path(id): Path<String>) -> Reply<Value> {
    let scores = srv.query(tenant(&h)?, move |s| s.get_session_scores(&id)).await??;
    Ok(Json(serde_json::json!({ "scores": scores })))
}

/// Sums of the scores with one name: count, average, percentiles and counts per label, per group.
async fn aggregate_scores(State(srv): State<Server>, h: HeaderMap, Text(body): Text) -> Reply<Value> {
    let q: ScoreAggregateQuery = input::read(&body, Shape::Plain, EX_SCORES, srv.caps.items)?;
    let rows = srv.query(tenant(&h)?, move |s| s.aggregate_scores(&q)).await??;
    Ok(Json(serde_json::json!({ "rows": rows })))
}

/// The light list of the spans of a trace: `?limit=500&cursor=<nextCursor>`. A cursor needs no escaping.
async fn trace_spans(State(srv): State<Server>, h: HeaderMap, Path(id): Path<String>, RawQuery(query): RawQuery) -> Result<Written, ApiError> {
    let mut q = TraceSpansQuery { trace_id: id, limit: DEFAULT_LIMIT, cursor: None };
    for pair in query.as_deref().unwrap_or("").split('&').filter(|p| !p.is_empty()) {
        match pair.split_once('=') {
            Some(("limit", v)) => q.limit = v.parse().map_err(|_| bad("limit must be a whole number".into()))?,
            Some(("cursor", v)) => q.cursor = Some(v.to_string()),
            _ => return Err(bad("unknown query parameter: the parameters are limit and cursor".into())),
        }
    }
    check_limit(q.limit)?;
    srv.query(tenant(&h)?, move |s| Ok(readable(s.trace_spans(&q)?))).await??
}

async fn get_span(State(srv): State<Server>, h: HeaderMap, Path((id, span_id)): Path<(String, String)>) -> Reply<ReadableSpan> {
    let v = srv.query(tenant(&h)?, move |s| s.get_span(&id, &span_id)).await??;
    v.map(|s| Json(ReadableSpan::from(s))).ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no span with this trace id and span id".into()))
}

async fn export(State(srv): State<Server>, h: HeaderMap, Text(body): Text) -> Result<Response, ApiError> {
    let q: ExportQuery = input::read(&body, Shape::Spans, EX_EXPORT, srv.caps.items)?;
    Ok(json_lines(srv.query(tenant(&h)?, move |s| s.export(&q)).await??))
}

async fn export_scores(State(srv): State<Server>, h: HeaderMap, Text(body): Text) -> Result<Response, ApiError> {
    let q: ScoreExportQuery = input::read(&body, Shape::Plain, EX_EXPORT_SCORES, srv.caps.items)?;
    Ok(json_lines(srv.query(tenant(&h)?, move |s| s.export_scores(&q)).await??))
}

/// An export as a response body that is sent while it is made (chunked). The export runs on a thread that may
/// block, and makes its next chunk only when the one before is on its way to the client: the server holds about
/// three chunks (one being made, one waiting, one being sent), never the whole export. When the client goes away,
/// the export stops. An error after the first chunk cannot change the status any more: the connection then ends
/// without the end of the body, so a client that reads the whole body with no error has every line.
///
/// The export holds its own commit of the store (`magpiedb::Store::export`), not the store: a tenant's store may
/// close while its export runs.
fn json_lines(chunks: impl Iterator<Item = Result<String, Error>> + Send + 'static) -> Response {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<String, Error>>(1);
    tokio::task::spawn_blocking(move || {
        for chunk in chunks {
            let failed = chunk.is_err();
            if tx.blocking_send(chunk).is_err() || failed {
                break;
            }
        }
    });
    ([(header::CONTENT_TYPE, "application/x-ndjson")], Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(rx))).into_response()
}

/// Where the store is. With `--s3`: the newest manifest, what was uploaded or fetched, and "fenced" (README "S3").
/// And the size of the request's store: `spans`, `traces`, `diskBytes` (D231; the viewer shows them), and its packs
/// (`--pack-after`, `packs`: all 0 in a store that never made one).
async fn storage(State(srv): State<Server>, h: HeaderMap) -> Reply<Value> {
    let (spans, traces, disk, packs) = srv.blocking(tenant(&h)?, false, |s| (s.span_count(), s.trace_count(), s.disk_bytes(), s.pack_status())).await?;
    let mut out = srv.storage();
    out["spans"] = spans.into();
    out["traces"] = traces.into();
    out["diskBytes"] = disk?.into();
    out["packs"] = packs_json(&packs?);
    Ok(Json(out))
}

/// The packs of a store in `GET /v1/storage`. `lastError` can name a trace: this
/// answer is for the key of that store alone.
fn packs_json(p: &magpiedb::PackStatus) -> Value {
    serde_json::json!({
        "count": p.packs, "bytes": p.bytes, "rows": p.rows, "rowsLive": p.rows_live, "rowsDead": p.rows_dead, "rowsEmptied": p.rows_emptied,
        "jobsDone": p.jobs_done, "jobsCancelled": p.jobs_cancelled, "jobsFailed": p.jobs_failed, "tracesOverLimit": p.traces_over_limit,
        "lastPackMs": p.last_pack_ms, "lastError": p.last_error,
    })
}

/// What the mask policy (`--mask`) replaced in this store since the store opened: counts per rule, never a value.
/// `{"enabled": false, ..}`: the server has no policy. With tenants, the counts are of the tenant's store, and a
/// store that closed (idle, or `--max-open-tenants`) starts at 0 again.
async fn mask_counts(State(srv): State<Server>, h: HeaderMap) -> Reply<Value> {
    let counts = srv.blocking(tenant(&h)?, false, |s| s.mask_counts()).await?;
    let mut out = serde_json::to_value(counts.clone().unwrap_or_default()).map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    out["enabled"] = counts.is_some().into();
    Ok(Json(out))
}

/// `GET /v1/version`: the build of the server, as `--version` prints it. `magpie-server doctor` compares it with its
/// own. No store is opened: a tenant is not needed.
async fn version() -> Json<Value> {
    Json(crate::version_json())
}

/// Scores are writes: they take a place before their body is read, as OTLP exports do (D263).
async fn write_scores(State(srv): State<Server>, h: HeaderMap, body: Body) -> Reply<Value> {
    json_only(&h)?;
    srv.no_writes()?;
    let mut place = match srv.admission.enter().await {
        Ok(p) => p,
        Err(f) => {
            srv.drop_refused_body(&h, body); // BUSY: the client gets its 429, not a reset (`Server::drop_refused_body`)
            return Err(f.into());
        }
    };
    let body = srv.body_of_a_write(&h, body, &mut place).await?;
    // A score object costs about 1 KiB once read (a map with `at` put in it, then a `Score`): the memory first (D269).
    let cost = crate::budget::json(&body, 1024);
    if cost.items > srv.caps.items {
        return Err(ApiError(StatusCode::PAYLOAD_TOO_LARGE, crate::genai::list_too_long(cost.items, srv.caps.items)));
    }
    let place = srv.admission.memory(place, cost.bytes).await?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let scores = parse::<ScoresIn>(&body)?
        .scores
        .into_iter()
        .enumerate()
        .map(|(i, mut m)| {
            if m.get("at").is_none_or(Value::is_null) {
                m.insert("at".into(), now.into());
            }
            serde_json::from_value::<Score>(Value::Object(m)).map_err(|e| bad(format!("bad request body: score {i}: {}", crate::redact::json(&e))))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let n = srv
        .blocking(tenant(&h)?, true, move |s| {
            let _place = place;
            s.write_scores(scores)
        })
        .await?
        .map_err(write_failure)?; // a full disk or a writer that restarts: 503 with Retry-After, as a span write
    Ok(Json(serde_json::json!({ "written": n })))
}

/// Deletes whole traces for privacy (`Store::delete_traces`). The body is which traces: `{"userId": ..}`,
/// `{"sessionId": ..}`, `{"traceIds": [..]}` or `{"filter": traceFilter}`. The answer comes after the commit: from
/// then on no query gives the data. A tenant with no store has nothing to delete: `404`, and no folder is made.
async fn delete_traces(State(srv): State<Server>, h: HeaderMap, Text(body): Text) -> Reply<DeleteReport> {
    json_only(&h)?;
    srv.no_writes()?;
    let what = magpiedb::internals::read_delete(&body).map_err(|e| bad(format!("bad request body: {}", crate::redact::json(&e))))?;
    Ok(Json(srv.blocking_delete(tenant(&h)?, move |s| s.delete_traces(&what)).await?))
}

/// Takes the bytes of deleted data off the disk (`Store::purge_deleted`). Answers when it is done: on a large
/// store that can take minutes, so give the client a long timeout.
async fn purge_deleted(State(srv): State<Server>, h: HeaderMap) -> Reply<PurgeReport> {
    json_only(&h)?;
    srv.no_writes()?;
    Ok(Json(srv.blocking_delete(tenant(&h)?, |s| s.purge_deleted()).await?))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use std::sync::Arc;
    use std::time::Duration;

    use tokio_stream::StreamExt;

    use super::*;

    /// An export makes a chunk only when the client took the one before, and none after the client is gone.
    #[tokio::test]
    async fn an_export_runs_as_fast_as_its_client_reads() {
        let made = Arc::new(AtomicUsize::new(0));
        let count = made.clone();
        // An export with no end.
        let chunks = std::iter::repeat_with(move || {
            count.fetch_add(1, Relaxed);
            Ok("{}\n".to_string())
        });
        let mut body = json_lines(chunks).into_body().into_data_stream();
        let pause = || tokio::time::sleep(Duration::from_millis(200));
        // Nobody reads: one chunk waits, the next is made and held back.
        pause().await;
        assert_eq!(made.load(Relaxed), 2, "chunks made with no reader");
        for _ in 0..10 {
            assert_eq!(&body.next().await.unwrap().unwrap()[..], b"{}\n");
        }
        pause().await;
        assert_eq!(made.load(Relaxed), 12, "10 chunks read: 10 more made");
        // The client goes away: the chunk that was held back is dropped, and no other is made.
        drop(body);
        pause().await;
        assert_eq!(made.load(Relaxed), 12, "the export went on after its client left");
    }
}
