//! magpie-server: one process that takes OpenTelemetry traces over OTLP (HTTP and gRPC), writes them to one
//! Magpie store, or to one store per tenant (`tenants.rs`), and serves a JSON query API. A store allows one writer;
//! this is that writer. See README.md.

mod api;
pub mod genai;
pub mod tenants;

use std::borrow::Cow;
use std::io::Read;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use magpie_core::{Error, Store};
use tenants::{Tenants, TENANT_HEADER};
use opentelemetry_proto::tonic::collector::trace::v1::trace_service_server::{TraceService, TraceServiceServer};
use opentelemetry_proto::tonic::collector::trace::v1::{ExportTracePartialSuccess, ExportTraceServiceRequest, ExportTraceServiceResponse};
use prost::Message;
use tokio::sync::Semaphore;
use tonic::codec::CompressionEncoding;

/// Export requests decoded and written at the same time. Others wait. Bounds the memory of requests in flight
/// to about this many decoded bodies.
const INGEST_SLOTS: usize = 16;
/// At most this many reasons for refused spans in one partial-success message.
const MAX_REASONS: usize = 5;

#[derive(Clone)]
enum Stores {
    One(Arc<Store>),
    Tenants(Arc<Tenants>),
}

#[derive(Clone)]
pub struct Server {
    stores: Stores,
    max_body: usize,
    slots: Arc<Semaphore>,
}

/// The tenant a request names in the `x-magpie-tenant` header, if any.
fn tenant_of(value: Option<&[u8]>) -> Result<Option<String>, Failure> {
    value
        .map(|v| std::str::from_utf8(v).map(str::to_owned).map_err(|_| (StatusCode::BAD_REQUEST, format!("{TENANT_HEADER} is not UTF-8"))))
        .transpose()
}

impl Server {
    /// One store. `max_body`: the largest request body in bytes, before and after gzip decoding.
    pub fn new(store: Arc<Store>, max_body: usize) -> Server {
        Server { stores: Stores::One(store), max_body, slots: Arc::new(Semaphore::new(INGEST_SLOTS)) }
    }

    /// One store per tenant: every request must name its tenant (`x-magpie-tenant`).
    pub fn with_tenants(tenants: Arc<Tenants>, max_body: usize) -> Server {
        Server { stores: Stores::Tenants(tenants), max_body, slots: Arc::new(Semaphore::new(INGEST_SLOTS)) }
    }

    /// OTLP/HTTP on `POST /v1/traces` and the JSON query API.
    pub fn http(&self) -> Router {
        Router::new()
            .route("/v1/traces", post(otlp_http))
            .route("/healthz", get(|| async { "ok\n" }))
            .merge(api::routes())
            .layer(DefaultBodyLimit::max(self.max_body))
            .with_state(self.clone())
    }

    /// OTLP/gRPC: `opentelemetry.proto.collector.trace.v1.TraceService/Export`.
    pub fn grpc(&self) -> TraceServiceServer<Server> {
        TraceServiceServer::new(self.clone())
            .accept_compressed(CompressionEncoding::Gzip)
            .max_decoding_message_size(self.max_body)
    }

    /// Runs `f` on the request's store, on a thread that may block (store calls wait for the disk and for the
    /// writer thread; a tenant's store may have to open). `create`: a write, which makes a new tenant's store.
    async fn blocking<T: Send + 'static>(&self, tenant: Option<String>, create: bool, f: impl FnOnce(&Store) -> T + Send + 'static) -> Result<T, Failure> {
        let stores = self.stores.clone();
        let run = move || {
            let store = match (&stores, tenant) {
                (Stores::One(s), None) => s.clone(),
                (Stores::One(_), Some(_)) => {
                    return Err((StatusCode::BAD_REQUEST, format!("this server has one store and no tenants: leave out {TENANT_HEADER}")))
                }
                (Stores::Tenants(_), None) => return Err((StatusCode::BAD_REQUEST, format!("{TENANT_HEADER} is required: the tenant of the request"))),
                (Stores::Tenants(t), Some(id)) => t.get(&id, create)?,
            };
            Ok(f(&store))
        };
        match tokio::task::spawn_blocking(run).await {
            Ok(v) => v,
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        }
    }
}

/// Maps and writes one export request. Returns the number of refused spans and why.
fn ingest(store: &Store, req: ExportTraceServiceRequest) -> Result<(i64, String), Error> {
    let mut spans = Vec::new();
    let (mut refused, mut reasons) = (0i64, Vec::new());
    for rs in req.resource_spans {
        let origin = genai::Origin::new(rs.resource);
        for ss in rs.scope_spans {
            let origin = origin.with_scope(ss.scope.as_ref());
            for s in ss.spans {
                let name = s.name.clone();
                match genai::map(s, &origin) {
                    Ok(s) => spans.push(s),
                    Err(e) => {
                        refused += 1;
                        if reasons.len() < MAX_REASONS {
                            reasons.push(format!("span {name:?}: {e}"));
                        }
                    }
                }
            }
        }
    }
    // OTLP exporters retry, so the same batch can arrive twice: upsert replaces instead of storing a copy.
    store.upsert(spans)?;
    let message = if refused > 0 { format!("{refused} span(s) refused. {}", reasons.join("; ")) } else { String::new() };
    Ok((refused, message))
}

pub(crate) type Failure = (StatusCode, String);

/// Store errors on the write path. Io and index errors may pass (disk full, writer restarting): the client
/// should retry, which OTLP clients do on 503 / UNAVAILABLE.
fn write_failure(e: Error) -> Failure {
    match e {
        Error::InvalidSpan(_) | Error::InvalidQuery(_) => (StatusCode::BAD_REQUEST, e.to_string()),
        _ => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()),
    }
}

async fn otlp_http(State(srv): State<Server>, headers: HeaderMap, body: Bytes) -> Response {
    let header = |h| headers.get(h).and_then(|v| v.to_str().ok()).unwrap_or("").trim().to_ascii_lowercase();
    let content_type = header(header::CONTENT_TYPE);
    let json = match content_type.split(';').next().unwrap_or("").trim() {
        "application/x-protobuf" | "application/protobuf" => false,
        "application/json" => true,
        _ => {
            let msg = format!("content-type must be application/x-protobuf or application/json, got {content_type:?}");
            return (StatusCode::UNSUPPORTED_MEDIA_TYPE, msg).into_response();
        }
    };
    let gzip = match header(header::CONTENT_ENCODING).as_str() {
        "" | "identity" => false,
        "gzip" => true,
        other => return otlp_error(json, (StatusCode::UNSUPPORTED_MEDIA_TYPE, format!("content-encoding {other:?} is not supported; use gzip"))),
    };
    let tenant = match tenant_of(headers.get(TENANT_HEADER).map(|v| v.as_bytes())) {
        Ok(t) => t,
        Err(f) => return otlp_error(json, f),
    };
    let Ok(_slot) = srv.slots.clone().acquire_owned().await else {
        return otlp_error(json, (StatusCode::SERVICE_UNAVAILABLE, "server is shutting down".into()));
    };
    let max = srv.max_body;
    let res = srv
        .blocking(tenant, true, move |store| {
            let body = if gzip { Cow::Owned(gunzip(&body, max)?) } else { Cow::Borrowed(&body[..]) };
            let req = if json {
                serde_json::from_slice(&body).map_err(|e| (StatusCode::BAD_REQUEST, format!("bad OTLP/JSON body: {e}")))?
            } else {
                ExportTraceServiceRequest::decode(&body[..]).map_err(|e| (StatusCode::BAD_REQUEST, format!("bad OTLP/protobuf body: {e}")))?
            };
            ingest(store, req).map_err(write_failure)
        })
        .await
        .and_then(|r| r);
    match res {
        Err(f) => otlp_error(json, f),
        Ok((refused, message)) => {
            let partial = (refused > 0).then_some(ExportTracePartialSuccess { rejected_spans: refused, error_message: message });
            let body = match (json, partial) {
                (false, partial) => ExportTraceServiceResponse { partial_success: partial }.encode_to_vec(),
                (true, None) => b"{}".to_vec(),
                // proto3 JSON writes 64-bit integers as strings
                (true, Some(p)) => serde_json::json!({"partialSuccess": {"rejectedSpans": p.rejected_spans.to_string(), "errorMessage": p.error_message}})
                    .to_string()
                    .into_bytes(),
            };
            ([(header::CONTENT_TYPE, otlp_content_type(json))], body).into_response()
        }
    }
}

fn otlp_content_type(json: bool) -> &'static str {
    if json {
        "application/json"
    } else {
        "application/x-protobuf"
    }
}

/// `google.rpc.Status`, the body of an OTLP/HTTP error response.
#[derive(Clone, PartialEq, prost::Message)]
struct RpcStatus {
    #[prost(int32, tag = "1")]
    code: i32,
    #[prost(string, tag = "2")]
    message: String,
}

fn otlp_error(json: bool, (status, message): Failure) -> Response {
    let code = match status {
        StatusCode::SERVICE_UNAVAILABLE => 14,          // UNAVAILABLE
        s if s.is_client_error() => 3,                  // INVALID_ARGUMENT
        _ => 13,                                        // INTERNAL
    };
    let body = if json {
        serde_json::json!({"code": code, "message": message}).to_string().into_bytes()
    } else {
        RpcStatus { code, message }.encode_to_vec()
    };
    (status, [(header::CONTENT_TYPE, otlp_content_type(json))], body).into_response()
}

fn gunzip(b: &[u8], max: usize) -> Result<Vec<u8>, Failure> {
    let mut out = Vec::new();
    flate2::read::MultiGzDecoder::new(b)
        .take(max as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad gzip body: {e}")))?;
    if out.len() > max {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, format!("body is larger than {max} bytes after gzip decoding")));
    }
    Ok(out)
}

#[tonic::async_trait]
impl TraceService for Server {
    async fn export(&self, req: tonic::Request<ExportTraceServiceRequest>) -> Result<tonic::Response<ExportTraceServiceResponse>, tonic::Status> {
        let status = |(code, m): Failure| match code {
            StatusCode::BAD_REQUEST => tonic::Status::invalid_argument(m),
            _ => tonic::Status::unavailable(m),
        };
        let tenant = tenant_of(req.metadata().get(TENANT_HEADER).map(|v| v.as_bytes())).map_err(status)?;
        let _slot = self.slots.clone().acquire_owned().await.map_err(|_| tonic::Status::unavailable("server is shutting down"))?;
        let req = req.into_inner();
        let (refused, message) = self.blocking(tenant, true, move |store| ingest(store, req).map_err(write_failure)).await.and_then(|r| r).map_err(status)?;
        let partial_success = (refused > 0).then_some(ExportTracePartialSuccess { rejected_spans: refused, error_message: message });
        Ok(tonic::Response::new(ExportTraceServiceResponse { partial_success }))
    }
}
