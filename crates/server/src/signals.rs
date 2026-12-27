//! OTLP metrics and logs: `POST /v1/metrics`, `POST /v1/logs`, gRPC `MetricsService/Export` and `LogsService/Export`.
//! Magpie stores traces only. An app's SDK that also exports metrics or logs (OpenLIT sends metrics by default;
//! Claude Code sends its events as logs) got 404 / UNIMPLEMENTED, which the OpenTelemetry Python SDK logs as an error
//! at every export. The answer now is the partial success of the OTLP spec (1.12.0, "Partial Success"): 200 / OK, with
//! `rejected_data_points` or `rejected_log_records` = every item of the request and an `error_message` that says why.
//! A client does not send such a request again. Nothing is stored: a 200 here never means "stored".
//!
//! Nothing is decoded either: the items are counted from the bytes with no allocation (protobuf: `count`; OTLP/JSON:
//! `Counted`, serde with no copy of a value). The request passes the doors of `/v1/traces`: the host, a page of
//! another site, the key and its write right (`auth::ROUTES`), the tenant (checked, but no store opens), the body
//! limit and its timeout, gzip, and a place of the writes (`429 BUSY` / UNAVAILABLE). A store that takes no writes
//! (a full disk, a read-only server) does not refuse them: they would not be stored anyway. The server says it once
//! per signal on stderr.
//!
//! Logs, since ANU-97: the GenAI events of a logs request ARE stored (`logs.rs`): the text of a model call's events
//! as a record in its trace, and `gen_ai.evaluation.result` as a score. So a logs request is decoded now, under the
//! same budget as a trace export (`budget::protobuf_logs` or `budget::otlp_json`, the records under
//! `--max-spans-per-request`, the memory under `--ingest-memory-mb`), and a store is opened only when something is
//! written. Every other log record is answered as before: rejected, with the message, never stored.

use std::sync::atomic::{AtomicBool, Ordering};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use opentelemetry_proto::tonic::collector::logs::v1::logs_service_server::{LogsService, LogsServiceServer};
use opentelemetry_proto::tonic::collector::logs::v1::{ExportLogsPartialSuccess, ExportLogsServiceRequest, ExportLogsServiceResponse};
use opentelemetry_proto::tonic::collector::metrics::v1::metrics_service_server::{MetricsService, MetricsServiceServer};
use opentelemetry_proto::tonic::collector::metrics::v1::{ExportMetricsPartialSuccess, ExportMetricsServiceRequest, ExportMetricsServiceResponse};
use prost::Message;
use serde::de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};

use crate::tenants::TENANT_HEADER;
use crate::{budget, genai, gunzip, logs, otlp_content_type, otlp_error, otlp_json, redact, tenant_of, Failure, GrpcRequest, GrpcResponse, Place, Server};

/// A signal of OpenTelemetry that Magpie does not store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Metrics,
    Logs,
}

/// Each signal said once on stderr (`Signal::said`).
static SAID: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];

impl Signal {
    fn name(self) -> &'static str {
        match self {
            Signal::Metrics => "metrics",
            Signal::Logs => "logs",
        }
    }

    /// `n` items, in words: `1 log record`, `3 log records`.
    fn items(self, n: u64) -> String {
        let item = match self {
            Signal::Metrics => "metric data point",
            Signal::Logs => "log record",
        };
        format!("{n} {item}{}", if n == 1 { "" } else { "s" })
    }

    /// The SDK variable that turns the app's exporter of this signal off.
    fn exporter_variable(self) -> &'static str {
        match self {
            Signal::Metrics => "OTEL_METRICS_EXPORTER=none",
            Signal::Logs => "OTEL_LOGS_EXPORTER=none",
        }
    }

    /// The `error_message` of the answer: why nothing of the request is stored, and what to do. `n`: what the server
    /// counted, never a value of the request (D262).
    pub fn message(self, n: u64) -> String {
        format!(
            "Magpie stores traces only: the {} of this request {} not stored. Turn off the app's {} exporter ({}) or send {} to another backend.",
            self.items(n),
            if n == 1 { "is" } else { "are" },
            self.name(),
            self.exporter_variable(),
            self.name()
        )
    }

    /// Once per signal and process, on stderr: the first request of this signal and how it is answered.
    fn said(self, n: u64, door: &str) {
        if !SAID[self as usize].swap(true, Ordering::Relaxed) {
            eprintln!(
                "magpie-server: OTLP {} arrive ({door}; {} in the first request). Magpie stores traces only: they are answered as rejected (the OTLP partial success) and not stored. To stop them, turn off the app's {} exporter ({}). This line is printed once.",
                self.name(),
                self.items(n),
                self.name(),
                self.exporter_variable()
            );
        }
    }

    /// The protobuf fields from the request to its items, one list of field numbers per level.
    fn fields(self) -> &'static [&'static [u64]] {
        match self {
            // ExportMetricsServiceRequest.resource_metrics (1), ResourceMetrics.scope_metrics (2), ScopeMetrics.metrics
            // (2), Metric.gauge, sum, histogram, exponential_histogram, summary (5, 7, 9, 10, 11), their data_points (1).
            Signal::Metrics => &[&[1], &[2], &[2], &[5, 7, 9, 10, 11], &[1]],
            // ExportLogsServiceRequest.resource_logs (1), ResourceLogs.scope_logs (2), ScopeLogs.log_records (2).
            Signal::Logs => &[&[1], &[2], &[2]],
        }
    }

    /// The same path in OTLP/JSON: its keys are lowerCamelCase (OTLP spec, "JSON Protobuf Encoding").
    fn keys(self) -> &'static [&'static [&'static str]] {
        match self {
            Signal::Metrics => &[&["resourceMetrics"], &["scopeMetrics"], &["metrics"], &["gauge", "sum", "histogram", "exponentialHistogram", "summary"], &["dataPoints"]],
            Signal::Logs => &[&["resourceLogs"], &["scopeLogs"], &["logRecords"]],
        }
    }
}

/// The items of an OTLP/protobuf request of `signal`, counted from its bytes with no allocation. Every other field is
/// skipped by its wire type. Err: not a protobuf message (cut short, a wire type that OTLP does not use).
pub fn count(buf: &[u8], signal: Signal) -> Result<u64, &'static str> {
    walk(buf, signal.fields())
}

fn walk(mut buf: &[u8], path: &[&[u64]]) -> Result<u64, &'static str> {
    let mut n = 0u64;
    while !buf.is_empty() {
        let key = varint(&mut buf)?;
        let (field, wire) = (key >> 3, key & 7);
        match wire {
            0 => drop(varint(&mut buf)?),
            1 => buf = buf.get(8..).ok_or("cut short")?,
            5 => buf = buf.get(4..).ok_or("cut short")?,
            2 => {
                let len = usize::try_from(varint(&mut buf)?).map_err(|_| "cut short")?;
                let inner = buf.get(..len).ok_or("cut short")?;
                buf = &buf[len..];
                if let Some((_, rest)) = path.split_first().filter(|(here, _)| here.contains(&field)) {
                    n = n.saturating_add(if rest.is_empty() { 1 } else { walk(inner, rest)? });
                }
            }
            _ => return Err("a wire type that OTLP does not use"),
        }
    }
    Ok(n)
}

fn varint(buf: &mut &[u8]) -> Result<u64, &'static str> {
    let mut n = 0u64;
    for i in 0..10 {
        let (&b, rest) = buf.split_first().ok_or("cut short")?;
        *buf = rest;
        n |= u64::from(b & 0x7f) << (7 * i);
        if b < 0x80 {
            return Ok(n);
        }
    }
    Err("a number of more than 10 bytes")
}

/// The items of an OTLP/JSON request: `Counted::<false>` metrics, `Counted::<true>` logs. Read with
/// `magpiedb::internals::read_json` (the stack rule, D130); a key of the path is followed, every other value is
/// skipped (`IgnoredAny`), nothing is copied.
pub struct Counted<const LOGS: bool>(pub u64);

impl<'de, const LOGS: bool> serde::Deserialize<'de> for Counted<LOGS> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let signal = if LOGS { Signal::Logs } else { Signal::Metrics };
        Object(signal.keys()).deserialize(d).map(Counted)
    }
}

type Keys = &'static [&'static [&'static str]];

/// An object at a level of the path: the value of a key of `.0[0]` is `Items(.0[1..])`.
struct Object(Keys);

impl<'de> DeserializeSeed<'de> for Object {
    type Value = u64;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<u64, D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Object {
    type Value = u64;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("an OTLP/JSON object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<u64, A::Error> {
        let (here, rest) = self.0.split_first().map_or((&[][..], &[][..]), |(h, r)| (*h, r));
        let mut n = 0u64;
        while let Some(follow) = map.next_key_seed(Key(here))? {
            if follow {
                n = n.saturating_add(map.next_value_seed(Items(rest))?);
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(n)
    }
}

/// A key: whether it is one of `.0`.
struct Key(&'static [&'static str]);

impl<'de> DeserializeSeed<'de> for Key {
    type Value = bool;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<bool, D::Error> {
        d.deserialize_str(self)
    }
}

impl<'de> Visitor<'de> for Key {
    type Value = bool;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a key")
    }
    fn visit_str<E: serde::de::Error>(self, k: &str) -> Result<bool, E> {
        Ok(self.0.contains(&k))
    }
}

/// The value of a key of the path: a list (each item an `Object` of the next level, or, at the end of the path, one
/// item each), an object (the oneof of a metric: `"sum": {...}`), or null (none).
struct Items(Keys);

impl<'de> DeserializeSeed<'de> for Items {
    type Value = u64;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<u64, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Items {
    type Value = u64;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("an OTLP/JSON list or object")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<u64, A::Error> {
        let mut n = 0u64;
        if self.0.is_empty() {
            while seq.next_element::<IgnoredAny>()?.is_some() {
                n = n.saturating_add(1);
            }
        } else {
            while let Some(k) = seq.next_element_seed(Object(self.0))? {
                n = n.saturating_add(k);
            }
        }
        Ok(n)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<u64, A::Error> {
        if self.0.is_empty() {
            IgnoredAny.visit_map(map)?;
            return Ok(1);
        }
        Object(self.0).visit_map(map)
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<u64, E> {
        Ok(0)
    }
}

/// The items of a request body of `signal`: OTLP/JSON or protobuf. Err: a 400, as a bad body of `/v1/traces`.
fn count_body(body: &[u8], signal: Signal, json: bool) -> Result<u64, Failure> {
    let bad = |m: String| (StatusCode::BAD_REQUEST, m);
    match (json, signal) {
        (false, _) => count(body, signal).map_err(|m| bad(format!("bad OTLP/protobuf body: {m}"))),
        (true, Signal::Metrics) => magpiedb::internals::read_json::<Counted<false>>(body).map(|c| c.0).map_err(|e| bad(format!("bad OTLP/JSON body: {}", redact::json(&e)))),
        (true, Signal::Logs) => magpiedb::internals::read_json::<Counted<true>>(body).map(|c| c.0).map_err(|e| bad(format!("bad OTLP/JSON body: {}", redact::json(&e)))),
    }
}

/// The protobuf answer: the partial success with every item rejected.
fn answer(signal: Signal, n: u64) -> Vec<u8> {
    let rejected = i64::try_from(n).unwrap_or(i64::MAX);
    let error_message = signal.message(n);
    match signal {
        Signal::Metrics => ExportMetricsServiceResponse { partial_success: Some(ExportMetricsPartialSuccess { rejected_data_points: rejected, error_message }) }.encode_to_vec(),
        Signal::Logs => ExportLogsServiceResponse { partial_success: Some(ExportLogsPartialSuccess { rejected_log_records: rejected, error_message }) }.encode_to_vec(),
    }
}

/// The same in OTLP/JSON: a 64-bit integer is a string in proto3 JSON.
fn answer_json(signal: Signal, n: u64) -> Vec<u8> {
    let field = match signal {
        Signal::Metrics => "rejectedDataPoints",
        Signal::Logs => "rejectedLogRecords",
    };
    serde_json::json!({"partialSuccess": {field: n.to_string(), "errorMessage": signal.message(n)}}).to_string().into_bytes()
}

/// `POST /v1/metrics`.
pub(crate) async fn metrics_http(State(srv): State<Server>, req: axum::extract::Request) -> Response {
    export(srv, Signal::Metrics, req).await
}

/// `POST /v1/logs`.
pub(crate) async fn logs_http(State(srv): State<Server>, req: axum::extract::Request) -> Response {
    export(srv, Signal::Logs, req).await
}

/// An OTLP/HTTP export of metrics or logs, through the steps of `otlp_http` (the key was checked before, `auth::http`).
async fn export(srv: Server, signal: Signal, req: axum::extract::Request) -> Response {
    let (parts, body) = req.into_parts();
    let headers = parts.headers;
    let header = |h| headers.get(h).and_then(|v| v.to_str().ok()).unwrap_or("").trim().to_ascii_lowercase();
    let json = match header(header::CONTENT_TYPE).split(';').next().unwrap_or("").trim() {
        "application/x-protobuf" | "application/protobuf" => false,
        "application/json" => true,
        _ => return (StatusCode::UNSUPPORTED_MEDIA_TYPE, "content-type must be application/x-protobuf or application/json").into_response(),
    };
    let gzip = match header(header::CONTENT_ENCODING).as_str() {
        "" | "identity" => false,
        "gzip" => true,
        _ => return otlp_error(json, (StatusCode::UNSUPPORTED_MEDIA_TYPE, "this content-encoding is not supported; use gzip".into())),
    };
    // The tenant rules of a write, with no store opened.
    let tenant = match tenant_of(headers.get(TENANT_HEADER).map(|v| v.as_bytes())).and_then(|t| srv.tenant_allowed(t.as_deref()).map(|()| t)) {
        Ok(t) => t,
        Err(f) => return otlp_error(json, f),
    };
    // The place first, then the body (D263), as on /v1/traces.
    let mut place = match srv.admission.enter().await {
        Ok(p) => p,
        Err(f) => {
            srv.drop_refused_body(&headers, body);
            return otlp_error(json, f);
        }
    };
    let body = match srv.body_of_a_write(&headers, body, &mut place).await {
        Ok(b) => b,
        // As on /v1/traces: a body that did not arrive is not a bad batch; 503, and the connection closes.
        Err((StatusCode::REQUEST_TIMEOUT | StatusCode::BAD_REQUEST, m)) => {
            let mut resp = otlp_error(json, (StatusCode::SERVICE_UNAVAILABLE, m));
            resp.headers_mut().insert(header::RETRY_AFTER, header::HeaderValue::from_static("1"));
            resp.headers_mut().insert(header::CONNECTION, header::HeaderValue::from_static("close"));
            return resp;
        }
        Err(f) => return otlp_error(json, f),
    };
    if signal == Signal::Logs {
        // ANU-97: the GenAI events are stored; the answer counts the rest as rejected.
        return match store_logs(&srv, tenant, body, gzip, json, place, "OTLP/HTTP").await {
            Ok((rejected, message)) => {
                let body = if json { logs_answer_json(rejected, &message) } else { logs_answer(rejected, message) };
                ([(header::CONTENT_TYPE, otlp_content_type(json))], body).into_response()
            }
            Err(f) => otlp_error(json, f),
        };
    }
    let max = srv.max_body;
    // The place goes with the work: dropped with the handler's future, it would be free while the count still runs.
    let counted = tokio::task::spawn_blocking(move || -> Result<u64, Failure> {
        let body = if gzip { Bytes::from(gunzip(&body, max, &mut place)?) } else { body };
        count_body(&body, signal, json)
    });
    let n = match counted.await.expect("count") {
        Ok(n) => n,
        Err(f) => return otlp_error(json, f),
    };
    signal.said(n, "OTLP/HTTP");
    let body = if json { answer_json(signal, n) } else { answer(signal, n) };
    ([(header::CONTENT_TYPE, otlp_content_type(json))], body).into_response()
}

/// The answer of a logs export (ANU-97): the partial success when a record is refused or a warning is due, else an
/// empty answer (every record stored).
fn logs_answer(rejected: u64, error_message: String) -> Vec<u8> {
    let partial_success = (rejected > 0 || !error_message.is_empty()).then(|| ExportLogsPartialSuccess { rejected_log_records: i64::try_from(rejected).unwrap_or(i64::MAX), error_message });
    ExportLogsServiceResponse { partial_success }.encode_to_vec()
}

fn logs_answer_json(rejected: u64, message: &str) -> Vec<u8> {
    if rejected == 0 && message.is_empty() {
        return b"{}".to_vec();
    }
    serde_json::json!({"partialSuccess": {"rejectedLogRecords": rejected.to_string(), "errorMessage": message}}).to_string().into_bytes()
}

/// A logs request with more records than `--max-spans-per-request` (each record can become a span).
fn too_many_records(n: u64, max: u64) -> String {
    format!("TOO_MANY_RECORDS: the request has {n} log records, more than {max} (--max-spans-per-request). Send fewer in one request")
}

/// The work of a logs export after its body was read (ANU-97, `logs.rs`): the cost from the bytes and the memory for
/// it (D269), the decode, the GenAI events made into records and scores, and their write to the tenant's store,
/// which is opened only then. Returns the rejected count and the message of the partial success. `body`: the
/// request (gzip when `gzip`); `place` stays with the work until its write ends (D263).
async fn store_logs(srv: &Server, tenant: Option<String>, body: Bytes, gzip: bool, json: bool, mut place: Place, door: &str) -> Result<(u64, String), Failure> {
    let (max, caps) = (srv.max_body, srv.caps);
    let counted = tokio::task::spawn_blocking(move || -> Result<(Bytes, budget::Cost, Place), Failure> {
        let body = if gzip { Bytes::from(gunzip(&body, max, &mut place)?) } else { body };
        let cost = if json {
            budget::otlp_json_logs(&body).map_err(|m| (StatusCode::BAD_REQUEST, format!("bad OTLP/JSON body: {m}")))?
        } else {
            budget::protobuf_logs(&body).map_err(|m| (StatusCode::BAD_REQUEST, format!("bad OTLP/protobuf body: {m}")))?
        };
        Ok((body, cost, place))
    });
    let (body, cost, place) = counted.await.expect("count")?;
    if cost.spans > caps.spans {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, too_many_records(cost.spans, caps.spans)));
    }
    if cost.items > caps.items {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, genai::list_too_long(cost.items, caps.items)));
    }
    let place = srv.admission.memory(place, cost.bytes).await?;
    let mapped = tokio::task::spawn_blocking(move || {
        let read = if json {
            otlp_json::read_logs(&body).map_err(|e| (StatusCode::BAD_REQUEST, format!("bad OTLP/JSON body: {}", redact::json(&e))))?
        } else {
            let req = ExportLogsServiceRequest::decode(&body[..]).map_err(|e| (StatusCode::BAD_REQUEST, format!("bad OTLP/protobuf body: {e}")))?;
            otlp_json::LogsRead { req, ..Default::default() }
        };
        drop(body);
        let otlp_json::LogsRead { req, refused, reasons, replaced } = read;
        let mapped = logs::map(req);
        genai::check(&mapped.traces, caps).map_err(|m| (StatusCode::PAYLOAD_TOO_LARGE, m))?;
        Ok::<_, Failure>((place, mapped, refused, reasons, replaced))
    });
    let (place, mut mapped, refused_read, reasons, replaced) = mapped.await.expect("map")?;
    let not_genai = mapped.refused.remove(&logs::Why::NotGenAi).unwrap_or(0);
    let traces = std::mem::take(&mut mapped.traces);
    let scores = std::mem::take(&mut mapped.scores);
    let mut refused_map = 0u64;
    let mut map_reasons = Vec::new();
    if !traces.resource_spans.is_empty() || !scores.is_empty() {
        srv.no_writes()?;
        let (n, why) = srv
            .blocking(tenant, true, move |store| -> Result<(usize, Vec<String>), Failure> {
                let _place = place;
                let (spans, refused) = logs::spans(traces);
                // OTLP exporters send a batch again after a failure: the record's id is the hash of its events, so an
                // upsert replaces it (D386).
                store.upsert(spans).map_err(crate::write_failure)?;
                store.write_scores(scores).map_err(crate::write_failure)?;
                Ok((refused.count, refused.first))
            })
            .await??;
        refused_map = n as u64;
        map_reasons = why;
    } else {
        drop(place);
    }
    if not_genai > 0 {
        Signal::Logs.said(not_genai, door);
    }
    let rejected = not_genai + mapped.rejected() + refused_read + refused_map;
    let mut parts = Vec::new();
    if not_genai > 0 {
        parts.push(Signal::Logs.message(not_genai));
    }
    let other = mapped.message();
    if !other.is_empty() {
        parts.push(other);
    }
    if refused_read > 0 {
        parts.push(format!("{refused_read} log record(s) refused: {}", reasons.iter().take(crate::MAX_REASONS).cloned().collect::<Vec<_>>().join("; ")));
    }
    if refused_map > 0 {
        parts.push(format!("{refused_map} record(s) of GenAI events refused: {}", map_reasons.iter().take(crate::MAX_REASONS).cloned().collect::<Vec<_>>().join("; ")));
    }
    if replaced > 0 {
        parts.push(crate::replaced_warning(replaced));
    }
    // A request with no record at all stored nothing: it still says so (D368, a 200 never looks like "stored").
    if parts.is_empty() && mapped.accepted == 0 {
        parts.push(Signal::Logs.message(0));
    }
    Ok((rejected, parts.join("; ")))
}

/// The count of a gRPC export, from its door to the service (`export` of `MetricsService`, `LogsService`).
#[derive(Clone, Copy)]
struct Count(u64);

/// The gRPC service of metrics or logs behind the door of the trace service (`Server::grpc_body`): tonic never
/// decodes the request. The door counts its items and gives tonic an empty request with the count in its extensions.
#[derive(Clone)]
pub struct SignalGrpc<S> {
    srv: Server,
    signal: Signal,
    inner: S,
}

pub(crate) fn metrics_grpc(srv: Server) -> SignalGrpc<MetricsServiceServer<Server>> {
    SignalGrpc { inner: MetricsServiceServer::new(srv.clone()), srv, signal: Signal::Metrics }
}

pub(crate) fn logs_grpc(srv: Server) -> SignalGrpc<LogsServiceServer<Server>> {
    SignalGrpc { inner: LogsServiceServer::new(srv.clone()), srv, signal: Signal::Logs }
}

impl tonic::server::NamedService for SignalGrpc<MetricsServiceServer<Server>> {
    const NAME: &'static str = <MetricsServiceServer<Server> as tonic::server::NamedService>::NAME;
}

impl tonic::server::NamedService for SignalGrpc<LogsServiceServer<Server>> {
    const NAME: &'static str = <LogsServiceServer<Server> as tonic::server::NamedService>::NAME;
}

impl<S> tonic::codegen::Service<GrpcRequest> for SignalGrpc<S>
where
    S: tonic::codegen::Service<GrpcRequest, Response = GrpcResponse, Error = std::convert::Infallible> + Clone + Send + 'static,
    S::Future: Send + 'static,
{
    type Response = GrpcResponse;
    type Error = std::convert::Infallible;
    type Future = tonic::codegen::BoxFuture<Self::Response, Self::Error>;

    fn poll_ready(&mut self, _: &mut std::task::Context<'_>) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(())) // the generated server is always ready
    }

    /// The door, then the answer, within `--body-timeout`, as the trace service (`Grpc::call`).
    fn call(&mut self, req: GrpcRequest) -> Self::Future {
        let (srv, mut inner, signal) = (self.srv.clone(), self.inner.clone(), self.signal);
        Box::pin(async move {
            let t = srv.body_timeout;
            let work = async {
                match door(&srv, req, signal).await {
                    Ok(req) => inner.call(req).await,
                    Err(refused) => Ok(refused),
                }
            };
            match tokio::time::timeout(t, work).await {
                Ok(answer) => answer,
                Err(_) => Ok(tonic::Status::deadline_exceeded(format!("TIMEOUT: the export did not end within {t:?} (--body-timeout)")).into_http()),
            }
        })
    }
}

/// The checks and the body of a gRPC export (`Server::grpc_body`, with the tenant checked and no store opened), its
/// items counted from the bytes; then an empty message for tonic, with the count.
async fn door(srv: &Server, req: GrpcRequest, signal: Signal) -> Result<GrpcRequest, GrpcResponse> {
    let (mut parts, raw, gzip, mut place) = srv.grpc_body(req, false).await?;
    let max = srv.max_body;
    if signal == Signal::Logs {
        // ANU-97: decoded here, never by tonic; the GenAI events are stored, and the service gives the answer.
        let refuse = |f: Failure| crate::grpc_status(f).into_http();
        let h = &parts.headers;
        let tenant = srv.tenant(h.get("authorization").map(|v| v.as_bytes()), h.get(TENANT_HEADER).map(|v| v.as_bytes()), true, false).map_err(refuse)?;
        let unframed = tokio::task::spawn_blocking(move || crate::unframe(&raw, gzip, max, &mut place).map(|msg| (msg, place)));
        let (msg, place) = unframed.await.expect("unframe").map_err(refuse)?;
        let (rejected, message) = store_logs(srv, tenant, Bytes::from(msg), false, false, place, "OTLP/gRPC").await.map_err(refuse)?;
        parts.headers.remove("grpc-encoding");
        let mut req = GrpcRequest::from_parts(parts, tonic::body::Body::new(axum::body::Body::from(vec![0u8; 5])));
        req.extensions_mut().insert(LogsDone(rejected, message));
        return Ok(req);
    }
    let counted = tokio::task::spawn_blocking(move || -> Result<u64, Failure> {
        let msg = crate::unframe(&raw, gzip, max, &mut place)?;
        count(&msg, signal).map_err(|m| (StatusCode::BAD_REQUEST, format!("bad OTLP/protobuf body: {m}")))
    });
    let n = counted.await.expect("count").map_err(|f| crate::grpc_status(f).into_http())?;
    signal.said(n, "OTLP/gRPC");
    // One empty message in a frame with no compression: tonic decodes nothing of the client.
    parts.headers.remove("grpc-encoding");
    let mut req = GrpcRequest::from_parts(parts, tonic::body::Body::new(axum::body::Body::from(vec![0u8; 5])));
    req.extensions_mut().insert(Count(n));
    Ok(req)
}

/// What the door did with a logs export: the rejected records and the message (`store_logs`).
#[derive(Clone)]
struct LogsDone(u64, String);

/// The count that the door put in the request. None: the service was served without its door (a bug).
fn counted<T>(req: &tonic::Request<T>) -> Result<u64, tonic::Status> {
    req.extensions().get::<Count>().map(|c| c.0).ok_or_else(|| tonic::Status::internal("server bug: an export of metrics or logs came without its door"))
}

#[tonic::async_trait]
impl MetricsService for Server {
    async fn export(&self, req: tonic::Request<ExportMetricsServiceRequest>) -> Result<tonic::Response<ExportMetricsServiceResponse>, tonic::Status> {
        let n = counted(&req)?;
        let rejected_data_points = i64::try_from(n).unwrap_or(i64::MAX);
        Ok(tonic::Response::new(ExportMetricsServiceResponse { partial_success: Some(ExportMetricsPartialSuccess { rejected_data_points, error_message: Signal::Metrics.message(n) }) }))
    }
}

#[tonic::async_trait]
impl LogsService for Server {
    async fn export(&self, req: tonic::Request<ExportLogsServiceRequest>) -> Result<tonic::Response<ExportLogsServiceResponse>, tonic::Status> {
        let LogsDone(rejected, error_message) = req.extensions().get::<LogsDone>().cloned().ok_or_else(|| tonic::Status::internal("server bug: an export of logs came without its door"))?;
        let partial_success = (rejected > 0 || !error_message.is_empty()).then(|| ExportLogsPartialSuccess { rejected_log_records: i64::try_from(rejected).unwrap_or(i64::MAX), error_message });
        Ok(tonic::Response::new(ExportLogsServiceResponse { partial_success }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opentelemetry_proto::tonic::logs::v1::{LogRecord, ResourceLogs, ScopeLogs};
    use opentelemetry_proto::tonic::metrics::v1::{metric, Gauge, Metric, NumberDataPoint, ResourceMetrics, ScopeMetrics, Sum};

    /// The protobuf count is the count of the decoded request, also with fields the path does not follow (a metric
    /// with no data, an empty scope, attributes) and with unknown fields.
    #[test]
    fn the_count_of_the_bytes_is_the_count_of_the_request() {
        let points = |n: usize| vec![NumberDataPoint { time_unix_nano: 1, ..Default::default() }; n];
        let metric = |data: Option<metric::Data>| Metric { name: "m".into(), description: "d".into(), data, ..Default::default() };
        let req = ExportMetricsServiceRequest {
            resource_metrics: vec![
                ResourceMetrics {
                    scope_metrics: vec![
                        ScopeMetrics { metrics: vec![metric(Some(metric::Data::Gauge(Gauge { data_points: points(3) }))), metric(None)], ..Default::default() },
                        ScopeMetrics::default(),
                    ],
                    ..Default::default()
                },
                ResourceMetrics { scope_metrics: vec![ScopeMetrics { metrics: vec![metric(Some(metric::Data::Sum(Sum { data_points: points(4), ..Default::default() })))], ..Default::default() }], ..Default::default() },
            ],
        };
        let mut bytes = req.encode_to_vec();
        assert_eq!(count(&bytes, Signal::Metrics), Ok(7));
        // An unknown field of the request (field 9, a string): skipped.
        bytes.extend_from_slice(&[0x4a, 2, b'h', b'i']);
        assert_eq!(count(&bytes, Signal::Metrics), Ok(7));
        assert_eq!(count(&[], Signal::Metrics), Ok(0));
        assert_eq!(count(&[0x0a, 5, 1], Signal::Metrics), Err("cut short"));
        assert_eq!(count(&[0x0b], Signal::Metrics), Err("a wire type that OTLP does not use"));

        let logs = ExportLogsServiceRequest {
            resource_logs: vec![ResourceLogs { scope_logs: vec![ScopeLogs { log_records: vec![LogRecord::default(); 5], ..Default::default() }, ScopeLogs::default()], ..Default::default() }],
        };
        assert_eq!(count(&logs.encode_to_vec(), Signal::Logs), Ok(5));
    }

    /// OTLP/JSON: the keys of the path are followed, every other value is skipped; null is none; a value that is not
    /// a list or an object on the path is a bad body.
    #[test]
    fn the_json_count_follows_the_keys() {
        let metrics = |s: &str| magpiedb::internals::read_json::<Counted<false>>(s.as_bytes()).map(|c| c.0);
        let logs = |s: &str| magpiedb::internals::read_json::<Counted<true>>(s.as_bytes()).map(|c| c.0);
        assert_eq!(metrics("{}").unwrap(), 0);
        assert_eq!(metrics(r#"{"resourceMetrics":null}"#).unwrap(), 0);
        let m = r#"{"resourceMetrics":[{"resource":{"attributes":[{"key":"dataPoints","value":{"arrayValue":{"values":[{"intValue":"1"}]}}}]},
            "scopeMetrics":[{"scope":{"name":"s"},"metrics":[{"name":"a","gauge":{"dataPoints":[{"asDouble":1},{"asDouble":2}]}},
            {"name":"b","exponentialHistogram":{"dataPoints":[{}],"aggregationTemporality":1}},{"name":"c"},{"name":"d","summary":{"dataPoints":[]}}]},{}]}]}"#;
        assert_eq!(metrics(m).unwrap(), 3);
        assert_eq!(logs(r#"{"resourceLogs":[{"scopeLogs":[{"logRecords":[{"body":{"stringValue":"x"}},{}]},{"logRecords":[{}]}]}]}"#).unwrap(), 3);
        assert!(metrics(r#"{"resourceMetrics":5}"#).is_err());
        assert!(metrics(r#"[]"#).is_err());
        assert!(logs(r#"{"resourceLogs":[{"scopeLogs":[{"logRecords":[{}]}]"#).is_err(), "cut short");
    }

    #[test]
    fn the_message_says_what_happened_and_what_to_do() {
        let m = Signal::Logs.message(3);
        assert!(m.starts_with("Magpie stores traces only: the 3 log records of this request are not stored.") && m.contains("OTEL_LOGS_EXPORTER=none"), "{m}");
        let m = Signal::Metrics.message(1);
        assert!(m.starts_with("Magpie stores traces only: the 1 metric data point of this request is not stored.") && m.contains("OTEL_METRICS_EXPORTER=none"), "{m}");
    }
}
