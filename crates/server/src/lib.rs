//! magpie-server: one process that takes OpenTelemetry traces over OTLP (HTTP and gRPC), writes them to one
//! Magpie store, or to one store per tenant (`tenants.rs`), and serves a JSON query API. A store allows one writer;
//! this is that writer. API keys: `auth.rs`; TLS: `tls.rs`. See README.md.

mod api;
pub mod auth;
mod redact;
pub mod genai;
pub mod import;
pub mod tenants;
pub mod tls;
pub mod ui;

use std::borrow::Cow;
use std::io::Read;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use auth::Keys;
use magpiedb::{Error, Store};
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
/// `--max-spans-per-request` (D261).
pub const MAX_SPANS: u64 = 100_000;
/// `--max-mapped-bytes`, left out: this many times `--max-body-bytes` (D261).
pub const MAPPED_PER_BODY: u64 = 4;

/// The price table of `--prices <file>`: the JSON of `magpiedb::Prices` (dollars per million tokens, by model).
pub fn prices(path: &std::path::Path) -> Result<magpiedb::Prices, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("price table {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("price table {}: {e}", path.display()))
}

/// The mask policy of `--mask <file>`: the JSON of `magpiedb::MaskPolicy`. A wrong rule is an error here, when the
/// server starts: a tenant's store opens only at its first request.
pub fn mask(path: &std::path::Path) -> Result<magpiedb::MaskPolicy, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("mask policy {}: {e}", path.display()))?;
    let policy: magpiedb::MaskPolicy = serde_json::from_str(&text).map_err(|e| format!("mask policy {}: {e}", path.display()))?;
    magpiedb::Mask::new(&policy).map_err(|e| format!("mask policy {}: {e}", path.display()))?;
    Ok(policy)
}

/// The time span of a flag: a whole number above 0 and `s`, `m`, `h` or `d` (`90m`, `12h`, `30d`).
pub fn duration(s: &str) -> Result<std::time::Duration, String> {
    let bad = || format!("{s:?} is not a time span: a whole number above 0 and s, m, h or d (30d, 12h)");
    let unit: u64 = match s.chars().last() {
        Some('s') => 1,
        Some('m') => 60,
        Some('h') => 3600,
        Some('d') => 86_400,
        _ => return Err(bad()),
    };
    let n: u64 = s[..s.len() - 1].parse().map_err(|_| bad())?;
    n.checked_mul(unit).filter(|secs| *secs > 0).map(std::time::Duration::from_secs).ok_or_else(bad)
}

#[derive(Clone)]
enum Stores {
    One(Arc<Store>),
    Tenants(Arc<Tenants>),
}

/// Where the one store of the server is (`--s3`, README "S3").
#[derive(Clone)]
enum Storage {
    /// On local disk only.
    Local,
    /// On local disk, and uploaded to a bucket. Fenced: another writer took the store, so writes are refused.
    S3Writer(Arc<magpie_s3::Status>),
    /// In a bucket, read-only, through a block cache.
    S3Reader(Arc<magpie_s3::Reader>),
}

#[derive(Clone)]
pub struct Server {
    stores: Stores,
    max_body: usize,
    /// What one OTLP request may become (`genai::check`).
    caps: genai::Caps,
    slots: Arc<Semaphore>,
    /// API keys. None: no keys; with tenants, the `x-magpie-tenant` header is trusted.
    keys: Option<Arc<Keys>>,
    storage: Storage,
    /// Serve the web viewer at `/` and `/ui/*` (`ui.rs`).
    ui: bool,
}

fn caps(max_body: usize) -> genai::Caps {
    genai::Caps { spans: MAX_SPANS, bytes: (max_body as u64).saturating_mul(MAPPED_PER_BODY) }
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
        Server { stores: Stores::One(store), max_body, caps: caps(max_body), slots: Arc::new(Semaphore::new(INGEST_SLOTS)), keys: None, storage: Storage::Local, ui: false }
    }

    /// One store per tenant: every request must name its tenant (`x-magpie-tenant`), which is trusted unless the
    /// server has keys (`with_keys`).
    pub fn with_tenants(tenants: Arc<Tenants>, max_body: usize) -> Server {
        Server { stores: Stores::Tenants(tenants), max_body, caps: caps(max_body), slots: Arc::new(Semaphore::new(INGEST_SLOTS)), keys: None, storage: Storage::Local, ui: false }
    }

    /// At most `max_spans` spans in one OTLP request, and at most `max_mapped_bytes` bytes copied by its mapping
    /// (`genai::check`, D261). Left out: `MAX_SPANS` and `MAPPED_PER_BODY` times the body limit.
    pub fn with_request_caps(mut self, max_spans: u64, max_mapped_bytes: u64) -> Server {
        self.caps = genai::Caps { spans: max_spans, bytes: max_mapped_bytes };
        self
    }

    /// Every request (but `/healthz`) needs an API key from `keys`, and the key's tenant is the request's tenant.
    /// For a server with one store, open `keys` with `one_store`.
    pub fn with_keys(mut self, keys: Arc<Keys>) -> Server {
        self.keys = Some(keys);
        self
    }

    /// The one store is uploaded to a bucket by `uploader`. When it says "fenced", writes are refused.
    pub fn with_s3_writer(mut self, uploader: Arc<magpie_s3::Status>) -> Server {
        self.storage = Storage::S3Writer(uploader);
        self
    }

    /// The one store is `reader.store()`: read-only, in a bucket. Writes are refused, and a query that meets a
    /// deleted file runs once more on the newest manifest.
    pub fn with_s3_reader(mut self, reader: Arc<magpie_s3::Reader>) -> Server {
        self.storage = Storage::S3Reader(reader);
        self
    }

    /// Serve the web viewer at `/` and `/ui/*` (`ui.rs`). Its files are public, as `/healthz` is; the API it calls
    /// keeps its auth.
    pub fn with_ui(mut self) -> Server {
        self.ui = true;
        self
    }

    /// Why this server takes no writes now, if it does not.
    fn no_writes(&self) -> Result<(), Failure> {
        match &self.storage {
            Storage::Local => Ok(()),
            // 503: an OTLP client tries again, and a load balancer can send it to the new writer.
            Storage::S3Writer(up) => up.fenced().map_or(Ok(()), |m| Err((StatusCode::SERVICE_UNAVAILABLE, m))),
            Storage::S3Reader(_) => Err((StatusCode::METHOD_NOT_ALLOWED, "this server is read-only: it reads the store from a bucket. Send writes to the writer server.".into())),
        }
    }

    /// `GET /v1/storage`: where the store is, and what the uploader or the reader did so far.
    fn storage(&self) -> serde_json::Value {
        match &self.storage {
            Storage::Local => serde_json::json!({"mode": "local"}),
            Storage::S3Writer(up) => up.json(),
            Storage::S3Reader(r) => r.json(),
        }
    }

    /// OTLP/HTTP on `POST /v1/traces` and the JSON query API.
    pub fn http(&self) -> Router {
        let routes = Router::new().route("/v1/traces", post(otlp_http)).merge(api::routes());
        let routes = match self.keys {
            Some(_) => routes.route_layer(axum::middleware::from_fn_with_state(self.clone(), auth::http)),
            None => routes,
        };
        // Added after the auth layer: `/healthz` and the viewer's files are public.
        let routes = routes.route("/healthz", get(|| async { "ok\n" }));
        let routes = if self.ui { routes.merge(ui::routes()) } else { routes };
        routes.layer(DefaultBodyLimit::max(self.max_body)).layer(axum::middleware::from_fn(same_site)).with_state(self.clone())
    }

    /// The tenant of a request (None: the one store). With keys, the key's (`Keys::check`); without, the
    /// `x-magpie-tenant` header as sent. `write`: the request writes.
    fn tenant(&self, authorization: Option<&[u8]>, header: Option<&[u8]>, write: bool) -> Result<Option<String>, Failure> {
        let Some(keys) = &self.keys else { return tenant_of(header) };
        let t = keys.check(authorization, header, write)?;
        Ok(matches!(self.stores, Stores::Tenants(_)).then_some(t))
    }

    /// OTLP/gRPC: `opentelemetry.proto.collector.trace.v1.TraceService/Export`.
    pub fn grpc(&self) -> TraceServiceServer<Server> {
        TraceServiceServer::new(self.clone())
            .accept_compressed(CompressionEncoding::Gzip)
            .max_decoding_message_size(self.max_body)
    }

    /// Runs a query on the request's store (`blocking`). On a store in a bucket, a query that meets a file that the
    /// writer's cleanup deleted runs once more on the newest manifest (`magpie_s3::Reader::query`).
    async fn query<T: Send + 'static>(&self, tenant: Option<String>, f: impl Fn(&Store) -> Result<T, Error> + Send + 'static) -> Result<Result<T, Error>, Failure> {
        let reader = match &self.storage {
            Storage::S3Reader(r) => Some(r.clone()),
            _ => None,
        };
        self.blocking(tenant, false, move |store| match &reader {
            Some(r) => r.query(store, f),
            None => f(store),
        })
        .await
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

/// Refuses a request that a page of another site makes a browser send (D260): with no keys (or with a key the
/// browser keeps), such a page could delete traces. Only requests that may change something: a GET, a HEAD and an
/// OPTIONS pass, so a link from another site still opens the viewer, and a page of another site cannot read an
/// answer anyway (no CORS header). The rule of Go's `http.CrossOriginProtection`: `Sec-Fetch-Site` (every browser
/// since 2023) must be `same-origin` or `none`; without it, an `Origin` must name the host of the request. curl
/// and the SDKs send neither header, and pass.
async fn same_site(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    use axum::http::Method;
    if matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) || from_this_site(req.headers()) {
        return next.run(req).await;
    }
    let m = "CROSS_SITE: a page of another site cannot send this request (Sec-Fetch-Site or Origin is not this server)";
    api::ApiError(StatusCode::FORBIDDEN, m.into()).into_response()
}

fn from_this_site(h: &HeaderMap) -> bool {
    if let Some(site) = h.get("sec-fetch-site") {
        return matches!(site.as_bytes(), b"same-origin" | b"none");
    }
    let Some(origin) = h.get(header::ORIGIN).map(|o| o.as_bytes()) else { return true };
    let authority = origin.strip_prefix(b"http://").or_else(|| origin.strip_prefix(b"https://"));
    match (authority, h.get(header::HOST)) {
        (Some(a), Some(host)) => a.eq_ignore_ascii_case(host.as_bytes()),
        _ => false, // `Origin: null` (a sandboxed frame, a file), another scheme, no Host
    }
}

/// Maps and writes one export request. Returns the number of refused spans and why. A request over `caps` is a 413
/// before it is mapped (gRPC RESOURCE_EXHAUSTED; OTLP clients do not send it again).
fn ingest(store: &Store, req: ExportTraceServiceRequest, caps: genai::Caps) -> Result<(i64, String), Failure> {
    genai::check(&req, caps).map_err(|m| (StatusCode::PAYLOAD_TOO_LARGE, m))?;
    let (spans, reasons) = genai::spans(req);
    // OTLP exporters retry, so the same batch can arrive twice: upsert replaces instead of storing a copy.
    store.upsert(spans).map_err(write_failure)?;
    let refused = reasons.len() as i64;
    let message = if refused > 0 { format!("{refused} span(s) refused. {}", reasons[..reasons.len().min(MAX_REASONS)].join("; ")) } else { String::new() };
    let message = redact::scrub(&message, false); // the reasons quote nothing; a new one that does is caught here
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
            let msg = "content-type must be application/x-protobuf or application/json";
            return (StatusCode::UNSUPPORTED_MEDIA_TYPE, msg).into_response();
        }
    };
    let gzip = match header(header::CONTENT_ENCODING).as_str() {
        "" | "identity" => false,
        "gzip" => true,
        _ => return otlp_error(json, (StatusCode::UNSUPPORTED_MEDIA_TYPE, "this content-encoding is not supported; use gzip".into())),
    };
    let tenant = match srv.no_writes().and_then(|()| tenant_of(headers.get(TENANT_HEADER).map(|v| v.as_bytes()))) {
        Ok(t) => t,
        Err(f) => return otlp_error(json, f),
    };
    let Ok(_slot) = srv.slots.clone().acquire_owned().await else {
        return otlp_error(json, (StatusCode::SERVICE_UNAVAILABLE, "server is shutting down".into()));
    };
    let (max, caps) = (srv.max_body, srv.caps);
    let res = srv
        .blocking(tenant, true, move |store| {
            let body = if gzip { Cow::Owned(gunzip(&body, max)?) } else { Cow::Borrowed(&body[..]) };
            let req = if json {
                magpiedb::internals::read_json(&body).map_err(|e| (StatusCode::BAD_REQUEST, format!("bad OTLP/JSON body: {}", redact::json(&e))))?
            } else {
                ExportTraceServiceRequest::decode(&body[..]).map_err(|e| (StatusCode::BAD_REQUEST, format!("bad OTLP/protobuf body: {e}")))?
            };
            ingest(store, req, caps)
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
    let message = if status.is_client_error() { redact::scrub(&message, false) } else { message };
    let code = match status {
        StatusCode::SERVICE_UNAVAILABLE => 14,          // UNAVAILABLE
        StatusCode::PAYLOAD_TOO_LARGE => 8,             // RESOURCE_EXHAUSTED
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
        let status = |(code, m): Failure| match (code, if code.is_client_error() { redact::scrub(&m, false) } else { m }) {
            (StatusCode::BAD_REQUEST, m) => tonic::Status::invalid_argument(m),
            (StatusCode::UNAUTHORIZED, m) => tonic::Status::unauthenticated(m),
            (StatusCode::FORBIDDEN, m) => tonic::Status::permission_denied(m),
            (StatusCode::METHOD_NOT_ALLOWED, m) => tonic::Status::failed_precondition(m), // read-only: do not try again
            (StatusCode::PAYLOAD_TOO_LARGE, m) => tonic::Status::resource_exhausted(m), // no RetryInfo: do not try again
            (_, m) => tonic::Status::unavailable(m),
        };
        let md = req.metadata();
        let tenant = self.tenant(md.get("authorization").map(|v| v.as_bytes()), md.get(TENANT_HEADER).map(|v| v.as_bytes()), true).map_err(status)?;
        self.no_writes().map_err(status)?; // after the key check: only a caller with a key learns why
        let _slot = self.slots.clone().acquire_owned().await.map_err(|_| tonic::Status::unavailable("server is shutting down"))?;
        let req = req.into_inner();
        let caps = self.caps;
        let (refused, message) = self.blocking(tenant, true, move |store| ingest(store, req, caps)).await.and_then(|r| r).map_err(status)?;
        let partial_success = (refused > 0).then_some(ExportTracePartialSuccess { rejected_spans: refused, error_message: message });
        Ok(tonic::Response::new(ExportTraceServiceResponse { partial_success }))
    }
}
