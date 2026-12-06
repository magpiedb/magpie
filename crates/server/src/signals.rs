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
use crate::{gunzip, otlp_content_type, otlp_error, redact, tenant_of, Failure, GrpcRequest, GrpcResponse, Server};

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
    let tenant = tenant_of(headers.get(TENANT_HEADER).map(|v| v.as_bytes())).and_then(|t| srv.tenant_allowed(t.as_deref()));
    if let Err(f) = tenant {
        return otlp_error(json, f);
    }
    // The place first, then the body (D263), as on /v1/traces.
    let place = match srv.admission.enter().await {
        Ok(p) => p,
        Err(f) => {
            srv.drop_refused_body(&headers, body);
            return otlp_error(json, f);
        }
    };
    let body = match srv.body(&headers, body).await {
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
    let max = srv.max_body;
    // The place goes with the work: dropped with the handler's future, it would be free while the count still runs.
    let counted = tokio::task::spawn_blocking(move || -> Result<u64, Failure> {
        let _place = place;
        let body = if gzip { Bytes::from(gunzip(&body, max)?) } else { body };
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
    let (mut parts, raw, gzip, place) = srv.grpc_body(req, false).await?;
    let max = srv.max_body;
    let counted = tokio::task::spawn_blocking(move || -> Result<u64, Failure> {
        let _place = place;
        let msg = crate::unframe(&raw, gzip, max)?;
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
        let n = counted(&req)?;
        let rejected_log_records = i64::try_from(n).unwrap_or(i64::MAX);
        Ok(tonic::Response::new(ExportLogsServiceResponse { partial_success: Some(ExportLogsPartialSuccess { rejected_log_records, error_message: Signal::Logs.message(n) }) }))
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
