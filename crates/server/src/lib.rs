//! magpie-server: one process that takes OpenTelemetry traces over OTLP (HTTP and gRPC), writes them to one
//! Magpie store, or to one store per tenant (`tenants.rs`), and serves a JSON query API. A store allows one writer;
//! this is that writer. API keys: `auth.rs`; TLS: `tls.rs`. See README.md.

mod api;
pub mod cors;
mod input;
pub mod openapi;
pub mod pricing;
pub mod query_cli;
pub mod contract_cli;
pub mod auth;
pub mod backup;
pub mod upgrade;
pub mod upgrading;
mod mcp;
pub mod mcp_configure;
mod mcp_prompts;
pub mod oauth;
pub mod oauth_book;
pub mod oauth_cli;
mod oauth_caller;
mod oauth_page;
pub mod budget;
pub mod demo;
pub mod doctor;
mod redact;
pub mod say;
pub mod serve;
pub mod setup;
mod signals;
pub mod logs;
pub mod stats;
pub mod genai;
pub mod give_back;
pub mod otlp_json;
pub mod import;
pub mod local;
pub mod metrics;
pub mod tenant_settings;
pub mod tenants;
pub mod threads;
pub mod tls;
pub mod ui;
pub mod why;
pub mod write_door;

pub use auth::{route_access, Access};
pub use write_door::WriteDoor;

use std::io::Read;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, MethodFilter, MethodRouter};
use axum::Router;
use auth::Keys;
use magpiedb::{Error, Store};
use tenants::{Tenants, TENANT_HEADER};
use opentelemetry_proto::tonic::collector::trace::v1::trace_service_server::{TraceService, TraceServiceServer};
use opentelemetry_proto::tonic::collector::trace::v1::{ExportTracePartialSuccess, ExportTraceServiceRequest, ExportTraceServiceResponse};
use prost::Message;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tonic::codec::CompressionEncoding;

/// The options of a store that a server has open, where a flag says nothing else: no bulk loads
/// (`Options::load_memory_bytes`, D599). A server takes many small writes and answers while it does; a load would
/// hold its spans back for seconds and take its memory. `magpie-server import` turns them on. The reason of failed pack
/// work goes to the log (a tenant store: with its name, `tenants.rs`).
pub fn store_options() -> magpiedb::Options {
    magpiedb::Options { load_memory_bytes: Some(0), on_pack_error: Some(say::log_pack_errors(None)), ..magpiedb::Options::default() }
}

/// The value of `--pieces`: `on` or `off`, and `true` or `false` as every switch of the server takes after a `=`.
pub fn pieces(value: &str) -> Result<bool, &'static str> {
    match value {
        "on" | "true" => Ok(true),
        "off" | "false" => Ok(false),
        _ => Err("must be on or off"),
    }
}

/// The value of a `--pieces` with no `=`. It took no value until it was on by default, and scripts have it so: the next
/// word is its value only when it is `on` or `off`. (It can be another flag, or a file of an import.)
pub fn pieces_word(rest: &mut std::iter::Peekable<impl Iterator<Item = String>>) -> String {
    rest.next_if(|v| v == "on" || v == "off").unwrap_or_else(|| "on".into())
}

/// Writes (OTLP exports, scores) that read, decode and write at the same time (D263), if `with_ingest_places` does not
/// say it.
const INGEST_SLOTS: usize = 16;
/// Writes that wait for one of the `INGEST_SLOTS`, with their bodies not read yet. More: 429 / UNAVAILABLE at once.
const INGEST_QUEUE: usize = 64;
/// `--ingest-memory-mb`: what the decodes of the writes in flight may take at once (D269).
pub const INGEST_MEMORY: u64 = 512 << 20;
/// The places of a server whose writes wait for a bucket (`--s3-ack bucket`): the writes that run at one moment go to
/// the bucket in one request, 4 of them a second, so 16 places would give 64 writes a second.
const BUCKET_PLACES: (usize, usize) = (256, 1024);
/// At most `INGEST_SLOTS` of these hold a body larger than this, or a packed one larger than a 16th of it: the memory
/// that bodies can take stays near the one of 16 places.
const LARGE_BODY: usize = 1 << 20;
/// With `--s3-ack bucket`: how long a write waits for its place, for memory and for the bucket, before it gets a 503.
/// Shorter than the 10 s after which an OTLP client gives up by itself: the client then knows that it must send again.
const BUCKET_WAIT: std::time::Duration = std::time::Duration::from_secs(8);
/// With `--s3-ack bucket`: how long a delete or a purge waits for the manifest that holds it.
const BUCKET_WAIT_DELETE: std::time::Duration = std::time::Duration::from_secs(120);
/// At most this many reasons for refused spans in one partial-success message.
const MAX_REASONS: usize = 5;
// The answer shows reasons that `genai::Refused` kept as text.
const _: () = assert!(MAX_REASONS <= genai::Refused::KEEP);
/// `--max-spans-per-request` (D261).
pub const MAX_SPANS: u64 = 100_000;
/// `--max-list-items`: the most items of one list of a request (D271).
pub const MAX_LIST_ITEMS: u64 = 10_000;
/// `--max-body-bytes`: 64 MiB, the default limit that the OTLP spec recommends for a request, on both doors (D341).
/// An SDK's full batch (512 spans) of model calls of 50 KB each is about 26 MB; the old 16 MiB refused it, and the
/// client does not send a 413 again: the batch was lost.
pub const MAX_BODY: usize = 64 << 20;
/// `--max-mapped-bytes`, left out: this many times `--max-body-bytes` (D261, D341). An ordinary batch maps to about
/// its own size; twice leaves a whole body of room for the copies of resources. Not 4: 16 requests of 256 MiB each.
pub const MAPPED_PER_BODY: u64 = 2;
/// An HTTP body over the limit by at most this many bytes (or by `--max-body-bytes`, if larger) is still read and
/// dropped after its 413, within `--body-timeout` (`Drain`, D341): a client that sends its whole body before it reads
/// the answer then gets the 413. A larger body: the connection closes, and such a client may see no answer.
pub const DRAIN_BYTES: u64 = 64 << 20;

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

/// The build: what `GET /v1/version` answers. `--version` prints the same in one line.
pub fn version_json() -> serde_json::Value {
    serde_json::json!({"name": "magpie-server", "version": env!("CARGO_PKG_VERSION"), "storeFormat": magpiedb::internals::SCHEMA_VERSION, "genaiMapping": genai::MAPPING_VERSION})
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
    /// One store, as it was given: the server never opens it again (a test; a store with `--s3`).
    One(Arc<Store>),
    /// One store on local disk that the server opens again when its writer failed (`local.rs`).
    Local(Arc<local::Local>),
    Tenants(Arc<Tenants>),
}

/// Where the one store of the server is (`--s3`, README "S3").
#[derive(Clone)]
enum Storage {
    /// On local disk only.
    Local,
    /// On local disk, and uploaded to a bucket. Fenced: another writer took the store, so writes are refused.
    S3Writer(Arc<magpie_s3::Status>),
    /// In a bucket, read-only, through a block cache, or through a full copy on local disk (`--copy-dir`).
    S3Reader(Arc<magpie_s3::Reader>),
}

impl Storage {
    /// The store that answers: `store`, or the full local copy of a reader while it can.
    fn serving(&self, store: &Arc<Store>) -> Arc<Store> {
        match self {
            Storage::S3Reader(r) => r.serving(store),
            _ => store.clone(),
        }
    }
}

#[derive(Clone)]
pub struct Server {
    stores: Stores,
    max_body: usize,
    /// What one OTLP request may become (`genai::check`).
    caps: genai::Caps,
    admission: Admission,
    /// The most time a request body may take to arrive (`--body-timeout`, D264).
    body_timeout: std::time::Duration,
    /// The memory of one question of `POST /v1/traces/why` (`--why-memory-mb`, `why.rs`).
    why_memory: u64,
    /// The host names it answers to besides `localhost` and loopback addresses (`with_host_check`, D266). None: any.
    hosts: Option<Arc<Vec<String>>>,
    /// API keys. None: no keys; with tenants, the `x-magpie-tenant` header is trusted.
    keys: Option<Arc<Keys>>,
    storage: Storage,
    /// Serve the web viewer at `/` and `/ui/*` (`ui.rs`).
    ui: bool,
    /// Serve MCP at `POST /mcp` (`mcp.rs`).
    mcp: bool,
    /// `--cors-origin`: the origins of browser apps that may call the API (`cors.rs`). None: no CORS, as before.
    cors: Option<cors::Cors>,
    /// `--public-url` with `--auth keys`: the MCP browser login (`oauth.rs`). None: off, as before.
    oauth: Option<Arc<oauth::OAuth>>,
    /// The write door of the program that embeds the server (`with_write_door`). None: no door, as before.
    door: Option<Arc<WriteDoor>>,
    /// The routes of the program that embeds the server (`with_route`). Empty: none, as before.
    extra: Arc<Vec<Extra>>,
}

/// A route of the program that embeds the server (`Server::with_route`).
#[derive(Clone)]
pub(crate) struct Extra {
    /// The method, upper case (`GET`, `POST`, `PUT`, `DELETE`, `PATCH`).
    pub(crate) method: &'static str,
    filter: MethodFilter,
    pub(crate) path: &'static str,
    pub(crate) access: Access,
    handler: MethodRouter<()>,
}

/// The places of writes (D263): at most `running` run, at most `waiting` more wait, and the rest get 429
/// (gRPC UNAVAILABLE: OTLP clients send it again later) at once. A write takes its place before its body is read
/// (HTTP) or decoded (gRPC), so a waiting write holds no body: it waits in the socket. It keeps its place until its
/// work on the store ends, also when the client goes away (the place goes into the blocking task).
#[derive(Clone)]
struct Admission {
    running: usize,
    waiting: usize,
    slots: Arc<Semaphore>,
    places: Arc<Semaphore>,
    /// The memory of the decodes in flight, in KiB (D269).
    memory: Arc<Semaphore>,
    memory_kib: u32,
    /// The writes wait for a bucket (`for_a_bucket`): the permits for large bodies. None: every place may hold one.
    large: Option<Arc<Semaphore>>,
}

/// A place of a write, and the memory its decode takes: free again when it is dropped.
pub(crate) struct Place {
    _place: OwnedSemaphorePermit,
    _slot: OwnedSemaphorePermit,
    _memory: Option<OwnedSemaphorePermit>,
    /// The permits for large bodies, and the one of this write once its body is large.
    large: Option<Arc<Semaphore>>,
    _large: Option<OwnedSemaphorePermit>,
}

impl Place {
    /// The body of this write has `bytes` bytes so far (`packed`: before gzip). Waits for a permit when that is large.
    async fn holds(&mut self, bytes: usize, packed: bool) -> Result<(), Failure> {
        let large = bytes > if packed { LARGE_BODY / 16 } else { LARGE_BODY };
        if let (Some(all), true, None) = (&self.large, large, &self._large) {
            self._large = in_time(Some(BUCKET_WAIT), all.clone().acquire_owned()).await?.ok();
        }
        Ok(())
    }
}

/// Waits for `work` at most as long as a write may wait for a bucket.
async fn in_time<T>(limit: Option<std::time::Duration>, work: impl std::future::Future<Output = T>) -> Result<T, Failure> {
    let Some(limit) = limit else { return Ok(work.await) };
    tokio::time::timeout(limit, work).await.map_err(|_| {
        (StatusCode::SERVICE_UNAVAILABLE, format!("BUCKET_SLOW: the bucket did not take the write within {} s, so it is not answered as saved (--s3-ack bucket). Send it again", limit.as_secs()))
    })
}

impl Admission {
    fn new(memory: u64) -> Admission {
        Admission::with_places(INGEST_SLOTS, INGEST_QUEUE, memory)
    }

    fn with_places(running: usize, waiting: usize, memory: u64) -> Admission {
        let memory_kib = u32::try_from(memory.div_ceil(1024)).unwrap_or(u32::MAX).max(1);
        Admission {
            running,
            waiting,
            slots: Arc::new(Semaphore::new(running)),
            places: Arc::new(Semaphore::new(running.saturating_add(waiting))),
            memory: Arc::new(Semaphore::new(memory_kib as usize)),
            memory_kib,
            large: None,
        }
    }

    /// The places of writes that wait for a bucket.
    fn for_a_bucket(memory: u64) -> Admission {
        Admission { large: Some(Arc::new(Semaphore::new(INGEST_SLOTS))), ..Admission::with_places(BUCKET_PLACES.0, BUCKET_PLACES.1, memory) }
    }

    /// The longest wait of a write.
    fn limit(&self) -> Option<std::time::Duration> {
        self.large.as_ref().map(|_| BUCKET_WAIT)
    }

    async fn enter(&self) -> Result<Place, Failure> {
        let busy = || (StatusCode::TOO_MANY_REQUESTS, format!("BUSY: {} writes run and {} wait; send it again later", self.running, self.waiting));
        let place = self.places.clone().try_acquire_owned().map_err(|_| busy())?;
        let slot = in_time(self.limit(), self.slots.clone().acquire_owned()).await?.map_err(|_| (StatusCode::SERVICE_UNAVAILABLE, "server is shutting down".to_string()))?;
        Ok(Place { _place: place, _slot: slot, _memory: None, large: self.large.clone(), _large: None })
    }

    /// The memory of a decode of `cost` bytes, for `place` (D269): a decode that would take more than the whole budget
    /// is a 413 (it can never run); one that fits waits, with its place, until the decodes before it have ended.
    async fn memory(&self, mut place: Place, cost: u64) -> Result<Place, Failure> {
        let kib = cost.div_ceil(1024);
        if kib > u64::from(self.memory_kib) {
            let m = format!("DECODE_TOO_LARGE: decoding the request would take about {cost} bytes, more than {} KiB (--ingest-memory-mb). Send fewer spans or attributes in one request", self.memory_kib);
            return Err((StatusCode::PAYLOAD_TOO_LARGE, m));
        }
        let permit = in_time(self.limit(), self.memory.clone().acquire_many_owned(kib.max(1) as u32)).await?.map_err(|_| (StatusCode::SERVICE_UNAVAILABLE, "server is shutting down".to_string()))?;
        place._memory = Some(permit);
        Ok(place)
    }
}

/// The body of a request, read after the request has its place: at most `max` bytes, else 413. `drain`: what is read
/// and dropped of a body over the limit, so its client gets the 413 (`Drain`); None (gRPC: HTTP/2 ends one stream and
/// its answer arrives): nothing. `place`: the place of a write, which a large body needs a permit for (`Place::holds`).
pub(crate) async fn read_body(headers: &HeaderMap, body: axum::body::Body, max: usize, drain: Option<Drain>, mut place: Option<&mut Place>) -> Result<Bytes, Failure> {
    use tokio_stream::StreamExt;
    let too_large = || (StatusCode::PAYLOAD_TOO_LARGE, format!("body is larger than {max} bytes"));
    let length = content_length(headers);
    let mut stream = body.into_data_stream();
    if let Some(n) = length.filter(|n| *n > max as u64) {
        // Nothing is read yet: the whole body, if it is over the limit by at most `bytes`.
        if let Some(d) = drain.filter(|d| n - max as u64 <= d.bytes) {
            d.spawn(headers, stream, n);
        }
        return Err(too_large());
    }
    let packed = [header::CONTENT_ENCODING.as_str(), "grpc-encoding"].iter().any(|h| headers.get(*h).is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"gzip")));
    if let Some(p) = &mut place {
        p.holds(length.unwrap_or(0) as usize, packed).await?;
    }
    let mut buf = Vec::with_capacity(length.unwrap_or(0) as usize);
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| (StatusCode::BAD_REQUEST, "the body of the request could not be read".to_string()))?;
        if buf.len() + chunk.len() > max {
            if let Some(d) = drain {
                d.spawn(headers, stream, d.bytes);
            }
            return Err(too_large());
        }
        if let Some(p) = &mut place {
            p.holds(buf.len() + chunk.len(), packed).await?;
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(Bytes::from(buf))
}

fn content_length(headers: &HeaderMap) -> Option<u64> {
    headers.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok())
}

/// The rest of an HTTP/1 body over the limit, read and dropped after the 413 is sent (D341). hyper reads no more of a
/// body that nobody reads and closes the connection after the answer; the client, still sending, then gets a reset
/// (`EPIPE`, `ECONNRESET`), and a client that reads the answer only after it has sent its whole body may never see the
/// 413 (the launch proof's reqwest client: no answer in 3 of 13). So the rest is read in its own task, with no place and no
/// copy: a body over the limit by at most `bytes` (a body that says it is longer is not read at all; one with no length
/// is read for `bytes` more), within `time`. A request that asks `Expect: 100-continue` is not read: to read it would
/// ask its client to send the body. The body of a write refused with `429 BUSY` is read the same way
/// (`Server::drop_refused_body`).
#[derive(Clone, Copy)]
pub(crate) struct Drain {
    pub(crate) bytes: u64,
    pub(crate) time: std::time::Duration,
}

impl Drain {
    /// Reads at most `most` more bytes of `stream`, and drops them.
    fn spawn(self, headers: &HeaderMap, mut stream: axum::body::BodyDataStream, most: u64) {
        use tokio_stream::StreamExt;
        if headers.get(header::EXPECT).is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"100-continue")) {
            return;
        }
        tokio::spawn(tokio::time::timeout(self.time, async move {
            let mut read = 0u64;
            while let Some(Ok(chunk)) = stream.next().await {
                read += chunk.len() as u64;
                if read > most {
                    return;
                }
            }
        }));
    }
}

fn caps(max_body: usize) -> genai::Caps {
    genai::Caps { spans: MAX_SPANS, bytes: (max_body as u64).saturating_mul(MAPPED_PER_BODY), items: MAX_LIST_ITEMS }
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
        Server { stores: Stores::One(store), max_body, caps: caps(max_body), admission: Admission::new(INGEST_MEMORY), why_memory: why::memory_of(threads::memory()), body_timeout: serve::BODY_TIMEOUT, hosts: None, keys: None, storage: Storage::Local, ui: false, mcp: false, cors: None, oauth: None, door: None, extra: Arc::default() }
    }

    /// One store on local disk that the server can open again: a writer that failed (a full disk) is closed and
    /// opened by `Local::look`, and `/healthz` says when it takes no writes (`local.rs`).
    pub fn local(store: Arc<local::Local>, max_body: usize) -> Server {
        Server { stores: Stores::Local(store), max_body, caps: caps(max_body), admission: Admission::new(INGEST_MEMORY), why_memory: why::memory_of(threads::memory()), body_timeout: serve::BODY_TIMEOUT, hosts: None, keys: None, storage: Storage::Local, ui: false, mcp: false, cors: None, oauth: None, door: None, extra: Arc::default() }
    }

    /// One store per tenant: every request must name its tenant (`x-magpie-tenant`), which is trusted unless the
    /// server has keys (`with_keys`).
    pub fn with_tenants(tenants: Arc<Tenants>, max_body: usize) -> Server {
        Server { stores: Stores::Tenants(tenants), max_body, caps: caps(max_body), admission: Admission::new(INGEST_MEMORY), why_memory: why::memory_of(threads::memory()), body_timeout: serve::BODY_TIMEOUT, hosts: None, keys: None, storage: Storage::Local, ui: false, mcp: false, cors: None, oauth: None, door: None, extra: Arc::default() }
    }

    /// At most `max_spans` spans in one OTLP request, and at most `max_mapped_bytes` bytes copied by its mapping
    /// (`genai::check`, D261). Left out: `MAX_SPANS` and `MAPPED_PER_BODY` times the body limit.
    pub fn with_request_caps(mut self, max_spans: u64, max_mapped_bytes: u64) -> Server {
        self.caps = genai::Caps { spans: max_spans, bytes: max_mapped_bytes, items: self.caps.items };
        self
    }

    /// At most `items` items in one list of a request, counted before the decode (D271): OTLP attributes, events,
    /// links, values, resources, scopes; a JSON array of the query API; the words of a `words` text. Left out:
    /// `MAX_LIST_ITEMS`.
    pub fn with_list_cap(mut self, items: u64) -> Server {
        self.caps.items = items;
        self
    }

    /// Answer only requests sent to `localhost`, a loopback address or one of `extra` (`Host`; gRPC `:authority`), on
    /// every route (D266). For a server with no keys on a loopback address: a page of a host name that its attacker
    /// points at 127.0.0.1 is the same origin as the server for the browser, so the cross-site rule does not stop it.
    pub fn with_host_check(mut self, extra: Vec<String>) -> Server {
        self.hosts = Some(Arc::new(extra));
        self
    }

    /// Whether a request sent to `authority` may be answered (`with_host_check`): `localhost`, a name of `extra`, or
    /// any IP address (D274). A rebound page always sends its own host name; a page whose origin is an IP address and
    /// port is this server itself. So an IP passes: a Kubernetes probe (the pod's IP), a client that uses an address.
    fn host_allowed(&self, authority: Option<&[u8]>) -> bool {
        let Some(extra) = &self.hosts else { return true };
        authority
            .and_then(|a| std::str::from_utf8(a).ok())
            .and_then(host_of)
            .is_some_and(|h| h == "localhost" || h.parse::<std::net::IpAddr>().is_ok() || extra.iter().any(|e| e.eq_ignore_ascii_case(&h)))
    }

    /// The memory that one question of `POST /v1/traces/why` may take (`--why-memory-mb`). Left out: a quarter of what
    /// the container or the machine has, at most 960 MiB.
    pub fn with_why_memory(mut self, bytes: u64) -> Server {
        self.why_memory = bytes;
        self
    }

    /// The memory that the decodes of the writes in flight may take at once (`--ingest-memory-mb`, D269). Left
    /// out: `INGEST_MEMORY`.
    pub fn with_ingest_memory(mut self, bytes: u64) -> Server {
        self.admission = Admission { large: self.admission.large.clone(), ..Admission::with_places(self.admission.running, self.admission.waiting, bytes) };
        self
    }

    /// At most `running` writes (OTLP exports, scores) read, decode and write at once. `waiting` more wait, with their
    /// bodies not read yet. The next one gets `429` (gRPC `UNAVAILABLE`) at once, and an OTLP client sends it again.
    /// Left out: 16 and 64. The memory of the decodes keeps its own limit (`with_ingest_memory`).
    ///
    /// Take more places when a write waits for something slow while the CPU has nothing to do: a log sink
    /// (`magpiedb::LogSink`) that takes 250 ms for a call. The writes that run at the same moment share one call, so 16
    /// places give at most 64 writes a second, and 64 places 256. Writes that wait for the CPU or for the disk of the
    /// store gain nothing.
    ///
    /// A running write holds its body and its spans (up to the body limit and `with_request_caps`): the most memory
    /// that writes can take grows with `running`.
    ///
    /// While it works on the store or waits for the sink, it also holds one thread of the blocking pool of the tokio
    /// runtime (512 threads, if the program does not set `max_blocking_threads`). Queries use the same pool, so keep
    /// `running` well under its size. With more, nothing locks up: the writes take turns on the threads, and a query
    /// waits for its turn behind them. But a sink must then need no thread of this pool (a lookup of a host name by
    /// tokio or reqwest needs one): give it a runtime of its own, or it waits for writes that wait for it.
    ///
    /// # Panics
    ///
    /// When `running` is 0 (no write could ever run), or the two together are more than
    /// `tokio::sync::Semaphore::MAX_PERMITS`.
    pub fn with_ingest_places(mut self, running: usize, waiting: usize) -> Server {
        assert!(running > 0, "with_ingest_places(0, {waiting}): at least 1 write must be able to run. To stop the writes, use with_write_door");
        self.admission = Admission::with_places(running, waiting, u64::from(self.admission.memory_kib) * 1024);
        self
    }

    /// A request body that has not arrived in `t` after its headers is a 408, and its connection closes (D264).
    /// Left out: `serve::BODY_TIMEOUT`.
    pub fn with_body_timeout(mut self, t: std::time::Duration) -> Server {
        self.body_timeout = t;
        self
    }

    /// The body of a request: at most the body limit (else 413, and the rest is read and dropped: `Drain`), within the
    /// body timeout (else 408; D264).
    pub(crate) async fn body(&self, headers: &HeaderMap, body: axum::body::Body) -> Result<Bytes, Failure> {
        self.body_at_most(headers, body, self.max_body).await
    }

    /// `body`, of a write that has its place.
    pub(crate) async fn body_of_a_write(&self, headers: &HeaderMap, body: axum::body::Body, place: &mut Place) -> Result<Bytes, Failure> {
        self.body_with(headers, body, self.max_body, Some(place)).await
    }

    /// `body` with a smaller limit than the body limit (`max`, at most `--max-body-bytes`): MCP (`mcp.rs`).
    pub(crate) async fn body_at_most(&self, headers: &HeaderMap, body: axum::body::Body, max: usize) -> Result<Bytes, Failure> {
        self.body_with(headers, body, max, None).await
    }

    async fn body_with(&self, headers: &HeaderMap, body: axum::body::Body, max: usize, place: Option<&mut Place>) -> Result<Bytes, Failure> {
        let max = max.min(self.max_body);
        let t = self.body_timeout;
        let late = || (StatusCode::REQUEST_TIMEOUT, format!("BODY_TIMEOUT: the body did not arrive within {t:?} (--body-timeout)"));
        let drain = Drain { bytes: DRAIN_BYTES.max(self.max_body as u64), time: t };
        tokio::time::timeout(t, read_body(headers, body, max, Some(drain), place)).await.unwrap_or_else(|_| Err(late()))
    }

    /// The body of a write refused before its body was read (`429 BUSY`, D263): read and dropped after the answer, in
    /// its own task with no place (`Drain`; D367). hyper reads no more of a body that nobody reads and
    /// closes the connection after the answer, so a client still sending its body got a reset and often lost the 429
    /// (the launch proof, 128 clients: 2,585 answers 429 and 797 exports with no answer). The 429 still comes at once,
    /// and a refused body is never kept, decoded or written; what the server pays is the read of its bytes, bounded:
    /// at most `--max-body-bytes` (a body that says it is longer is not read, and its connection closes as before),
    /// within `--body-timeout`, on one of the `--max-connections` connections. A request with `Expect: 100-continue`
    /// is not read: its client sends no body.
    pub(crate) fn drop_refused_body(&self, headers: &HeaderMap, body: axum::body::Body) {
        let max = self.max_body as u64;
        if content_length(headers).is_some_and(|n| n > max) {
            return;
        }
        Drain { bytes: max, time: self.body_timeout }.spawn(headers, body.into_data_stream(), max);
    }

    /// Every request (but `/healthz`) needs an API key from `keys`, and the key's tenant is the request's tenant.
    /// For a server with one store, open `keys` with `one_store`.
    pub fn with_keys(mut self, keys: Arc<Keys>) -> Server {
        self.keys = Some(keys);
        self
    }

    /// The one store is uploaded to a bucket by `uploader`. When it says "fenced", writes are refused.
    ///
    /// When its writes are answered from the bucket (`magpie_s3::Ack::Bucket`): more places for writes, a limit for the
    /// time that a write waits (then 503), and a delete or a purge is answered when a manifest in the bucket holds it.
    pub fn with_s3_writer(mut self, uploader: Arc<magpie_s3::Status>) -> Server {
        if uploader.answers_from_the_bucket() {
            self.admission = Admission::for_a_bucket(u64::from(self.admission.memory_kib) * 1024);
        }
        self.storage = Storage::S3Writer(uploader);
        self
    }

    /// The one store is `reader.store()`: read-only, in a bucket. Writes are refused, and a query that meets a
    /// deleted file runs once more on the newest manifest.
    pub fn with_s3_reader(mut self, reader: Arc<magpie_s3::Reader>) -> Server {
        self.storage = Storage::S3Reader(reader);
        self
    }

    /// Serve MCP (the Model Context Protocol) at `POST /mcp` (`mcp.rs`): read-only tools over the query API for AI
    /// agents. Behind the same API keys (the `read` right) and tenant rules as the query API.
    pub fn with_mcp(mut self) -> Server {
        self.mcp = true;
        self
    }

    /// The MCP browser login (`oauth.rs`, ANU-116): an AI agent connects to `/mcp` by its URL, and a person approves
    /// it in the browser with a key or a login code. Needs keys (`with_keys`) and MCP (`with_mcp`); the binary allows
    /// it only with `--auth keys` and `--public-url`.
    pub fn with_oauth(mut self, oauth: Arc<oauth::OAuth>) -> Server {
        self.oauth = Some(oauth);
        self
    }

    /// The tenant of a request made with an MCP login of `tenant`: None on a server with one store (`tenant`
    /// is `default` there), as `tenant` gives for a key.
    fn login_tenant(&self, tenant: String) -> Option<String> {
        matches!(self.stores, Stores::Tenants(_)).then_some(tenant)
    }

    /// Serve the web viewer at `/` and `/ui/*` (`ui.rs`). Its files are public, as `/healthz` is; the API it calls
    /// keeps its auth.
    pub fn with_ui(mut self) -> Server {
        self.ui = true;
        self
    }

    /// Answer CORS for these origins (`cors.rs`, D420): a browser app on one of them may call the API. Left out:
    /// no CORS header on any answer, as before.
    pub fn with_cors(mut self, cors: cors::Cors) -> Server {
        self.cors = Some(cors);
        self
    }

    /// A write door (`write_door.rs`, ANU-129): while the program that embeds the server keeps it closed, every write
    /// gets `503` with its reason (gRPC `UNAVAILABLE`), after the key check and after the reasons of the storage; the
    /// queries go on. `GET /v1/storage` shows it (`writeDoor`); `/healthz` does not change. Left out: no door.
    pub fn with_write_door(mut self, door: Arc<WriteDoor>) -> Server {
        self.door = Some(door);
        self
    }

    /// A route of the program that embeds the server, served by `http()` behind the same layers as the open routes:
    /// the host check, the cross-site rule, the body limit (of axum's extractors, such as `Bytes` and `Json`, which have
    /// no deadline: a handler that reads a body that can be slow sets its own), CORS,
    /// the metrics (by its pattern), and with keys the key check of `access` (`Public`: no key; with tenants, the
    /// key's tenant is set in `x-magpie-tenant`, as for the open routes). Only `method` reaches `handler` (a `GET`
    /// route answers `HEAD` too); `path` is a pattern of axum 0.8 (`/cluster/status`, `/admin/{name}`). Such a route is
    /// not in `openapi.json`, and `route_access` does not name it.
    ///
    /// A route that changes something is a `POST`, `PUT`, `DELETE` or `PATCH` with `Access::Write`: a `GET` passes the
    /// cross-site rule (D260), so a page of another site could call it. Without keys nothing checks `access`, as for
    /// the open routes (CORS alone reads it: an allowed origin may then only read).
    ///
    /// # Panics
    ///
    /// A bug of the program, which its first test shows: a method other than `GET`, `POST`, `PUT`, `DELETE` and
    /// `PATCH`; a path of the server's own routes, with any method (`auth::ROUTES`, also those that this server does
    /// not serve, such as `/mcp` without `with_mcp`; `/healthz`; `/metrics`; a file of the viewer with `with_ui`); a
    /// path that would take requests from one of them (`/v1/traces/mine` from `/v1/traces/{id}`); a method and path
    /// given before; a path that the router cannot hold next to the others (the panic of axum).
    pub fn with_route(mut self, method: Method, path: &'static str, access: Access, handler: MethodRouter<()>) -> Server {
        let name = match method {
            Method::GET => "GET",
            Method::POST => "POST",
            Method::PUT => "PUT",
            Method::DELETE => "DELETE",
            Method::PATCH => "PATCH",
            other => panic!("with_route({other} {path}): give GET (it answers HEAD too), POST, PUT, DELETE or PATCH"),
        };
        let viewer = || ui::FILES.iter().map(|f| f.path).filter(|_| self.ui);
        let own = || auth::open_paths().chain(["/healthz", "/metrics"]).chain(viewer());
        assert!(!own().any(|p| p == path), "with_route({name} {path}): a path of the server's own routes; give the route another path");
        assert!(!auth::takes_an_open_path(path), "with_route({name} {path}): it would take requests from a route of the server (auth::ROUTES); give the route another path");
        assert!(!self.extra.iter().any(|e| e.method == name && e.path == path), "with_route({name} {path}): given before");
        // Every path of the router, each once, in a router of axum: a path it cannot hold panics here, not in `http()`.
        let paths: std::collections::BTreeSet<&str> = own().chain(self.extra.iter().map(|e| e.path)).chain([path]).collect();
        let _: Router = paths.into_iter().fold(Router::new(), |r, tried| r.route(tried, axum::routing::any(|| async {})));
        let filter = MethodFilter::try_from(method).expect("one of the five methods above");
        Arc::make_mut(&mut self.extra).push(Extra { method: name, filter, path, access, handler });
        self
    }

    /// Why this server takes no writes now, if it does not: the storage first, then the write door.
    fn no_writes(&self) -> Result<(), Failure> {
        match &self.storage {
            // A store that the server holds read-only until it opens for writing again (`local.rs`): the reason.
            Storage::Local => match &self.stores {
                Stores::Local(l) => l.no_writes(),
                _ => Ok(()),
            },
            // 503: an OTLP client tries again, and a load balancer can send it to the new writer.
            Storage::S3Writer(up) => up.fenced().map_or(Ok(()), |m| Err((StatusCode::SERVICE_UNAVAILABLE, m))),
            Storage::S3Reader(_) => Err((StatusCode::METHOD_NOT_ALLOWED, "this server is read-only: it reads the store from a bucket. Send writes to the writer server.".into())),
        }?;
        // The door of the program that embeds the server (`with_write_door`): 503, so the client sends it again.
        match self.door.as_ref().and_then(|d| d.closed()) {
            Some(reason) => Err((StatusCode::SERVICE_UNAVAILABLE, format!("{WRITES_CLOSED}: {reason}"))),
            None => Ok(()),
        }
    }

    /// `GET /v1/storage`: where the store is, and what the uploader or the reader did so far; with a write door, the
    /// door (`writeDoor`).
    fn storage(&self) -> serde_json::Value {
        let mut out = match &self.storage {
            Storage::Local => serde_json::json!({"mode": "local"}),
            Storage::S3Writer(up) => up.json(),
            Storage::S3Reader(r) => r.json(),
        };
        if let Some(door) = &self.door {
            let reason = door.closed();
            out["writeDoor"] = serde_json::json!({"open": reason.is_none(), "reason": reason});
        }
        out
    }

    /// OTLP/HTTP on `POST /v1/traces` and the JSON query API.
    pub fn http(&self) -> Router {
        // Metrics and logs: answered, never stored (`signals.rs`).
        let routes = Router::new().route("/v1/traces", post(otlp_http).get(api::traces_get)).route("/v1/metrics", post(signals::metrics_http)).route("/v1/logs", post(signals::logs_http)).merge(api::routes());
        // The Langfuse SDK's OTLP path (ANU-98): the same handler and rules as /v1/traces.
        let routes = routes.route(auth::LANGFUSE_TRACES, post(otlp_http));
        // Before the auth layer: `/mcp` needs a key with the `read` right, as the query API does (`auth::ROUTES`).
        let routes = if self.mcp { routes.merge(mcp::routes()) } else { routes };
        // The MCP login (`oauth.rs`): only with keys and MCP. Its routes are public in `auth::ROUTES`.
        let routes = if self.oauth.is_some() && self.keys.is_some() && self.mcp { routes.merge(oauth::routes()) } else { routes };
        // The routes of the program that embeds the server (`with_route`): before the key check, which reads their
        // access, and before every layer below. Only their method reaches their handler.
        let routes = self.extra.iter().fold(routes, |r, e| r.route(e.path, axum::routing::on_service(e.filter, e.handler.clone())));
        let routes = match self.keys {
            Some(_) => routes.route_layer(axum::middleware::from_fn_with_state(self.clone(), auth::http)),
            None => routes,
        };
        // Added after the auth layer: `/healthz` and the viewer's files are public. `/metrics` checks its own rule
        // (`metrics::http`: a read key, and never with tenants).
        let routes = routes.route("/healthz", get(healthz)).route("/metrics", get(metrics::http));
        let routes = if self.ui { routes.merge(ui::routes()) } else { routes };
        let routes = routes.layer(DefaultBodyLimit::max(self.max_body)).layer(axum::middleware::from_fn(same_site));
        // CORS (only with `--cors-origin`): a preflight is answered before the key check and `same_site`, and an
        // allowed origin is marked for `same_site` (D420).
        let routes = if self.cors.is_some() { routes.layer(axum::middleware::from_fn_with_state(self.clone(), cors::http)) } else { routes };
        // The host first, on every route: a rebound page may not read the viewer or `/healthz` either.
        // Outermost: each request is counted by its route pattern and status code (`metrics::track`).
        routes.layer(axum::middleware::from_fn_with_state(self.clone(), known_host)).layer(axum::middleware::from_fn(metrics::track)).with_state(self.clone())
    }

    /// For `/healthz`: `200 ok` while the server takes writes (or is read-only by its settings), else `503` with a
    /// fixed text: the disk is nearly full, or the store cannot write (D-FULL-d). The route is public: no path, no
    /// number and no tenant is in the answer.
    fn health(&self) -> (StatusCode, &'static str) {
        match &self.stores {
            Stores::One(s) => match s.health() {
                magpiedb::Health::Ok | magpiedb::Health::ReadOnly => (StatusCode::OK, local::HEALTHY),
                magpiedb::Health::LowSpace { .. } => (StatusCode::SERVICE_UNAVAILABLE, local::NEARLY_FULL),
                magpiedb::Health::Failed(_) => (StatusCode::SERVICE_UNAVAILABLE, local::CANNOT_WRITE),
            },
            Stores::Local(l) => l.health(),
            Stores::Tenants(t) => t.health(),
        }
    }

    /// The tenant of a request (None: the one store). With keys, the key's (`Keys::check`); without, the
    /// `x-magpie-tenant` header as sent. `write`: the request writes.
    /// `basic`: the route also takes the key as the password of `Authorization: Basic` (`auth.rs`).
    fn tenant(&self, authorization: Option<&[u8]>, header: Option<&[u8]>, write: bool, basic: bool) -> Result<Option<String>, Failure> {
        let Some(keys) = &self.keys else { return tenant_of(header) };
        let t = keys.check(authorization, header, write, basic)?;
        Ok(matches!(self.stores, Stores::Tenants(_)).then_some(t))
    }

    /// OTLP/gRPC: `opentelemetry.proto.collector.trace.v1.TraceService/Export`, behind its door (`Grpc`).
    pub fn grpc(&self) -> Grpc {
        let inner = TraceServiceServer::new(self.clone()).accept_compressed(CompressionEncoding::Gzip).max_decoding_message_size(self.max_body);
        Grpc { srv: self.clone(), inner }
    }

    /// Every OTLP/gRPC service of the server: traces (`grpc`), metrics (answered, never stored) and logs (GenAI events
    /// stored, the rest answered; `signals.rs`, `logs.rs`), behind the same door. The binary serves these.
    pub fn grpc_routes(&self) -> tonic::service::Routes {
        tonic::service::Routes::new(self.grpc()).add_service(signals::metrics_grpc(self.clone())).add_service(signals::logs_grpc(self.clone()))
    }

    /// Runs a query on the request's store (`blocking`). On a store in a bucket, a query that meets a file that the
    /// writer's cleanup deleted runs once more on the newest manifest (`magpie_s3::Reader::query`).
    async fn query<T: Send + 'static>(&self, tenant: Option<String>, f: impl Fn(&Store) -> Result<T, Error> + Send + 'static) -> Result<Result<T, Error>, Failure> {
        let bucket = match (&self.storage, &self.stores) {
            (Storage::S3Reader(r), Stores::One(s)) => Some((r.clone(), s.clone())),
            _ => None,
        };
        // (The reader chooses between its full copy and the bucket by itself.)
        self.blocking(tenant, false, move |store| match &bucket {
            Some((r, s)) => r.query(s, f),
            None => f(store),
        })
        .await
    }

    /// The tenant rules of `blocking`, with no store opened: for a request that stores nothing (metrics and logs,
    /// `signals.rs`), refused where a write would be.
    fn tenant_allowed(&self, tenant: Option<&str>) -> Result<(), Failure> {
        match (&self.stores, tenant) {
            (Stores::One(_) | Stores::Local(_), None) => Ok(()),
            (Stores::One(_) | Stores::Local(_), Some(_)) => Err(no_tenants()),
            (Stores::Tenants(_), None) => Err(tenant_required()),
            (Stores::Tenants(_), Some(id)) => tenants::check_header(id),
        }
    }

    /// Runs `f` on the request's store, on a thread that may block (store calls wait for the disk and for the
    /// writer thread; a tenant's store may have to open). `create`: a write, which makes a new tenant's store.
    async fn blocking<T: Send + 'static>(&self, tenant: Option<String>, create: bool, f: impl FnOnce(&Store) -> T + Send + 'static) -> Result<T, Failure> {
        // A write that is over its limit goes on in its thread, with its place: it can still get into the bucket.
        self.blocking_for(if create { self.admission.limit() } else { None }, tenant, create, f).await
    }

    /// `blocking` for a delete or a purge. With `--s3-ack bucket` it is answered only when a manifest in the bucket holds
    /// it: until then read-only servers show the old state, and a purge has no record in the log, so a server that starts
    /// from the bucket would have the bytes of the deleted data again.
    async fn blocking_delete<T: Send + 'static>(&self, tenant: Option<String>, f: impl FnOnce(&Store) -> Result<T, Error> + Send + 'static) -> Result<T, Failure> {
        let uploader = match &self.storage {
            Storage::S3Writer(up) if up.answers_from_the_bucket() => Some(up.clone()),
            _ => None,
        };
        let limit = uploader.as_ref().map(|_| BUCKET_WAIT_DELETE);
        let run = move |store: &Store| {
            let done = f(store).map_err(write_failure)?;
            match uploader.map(|up| up.wait_uploaded(BUCKET_WAIT_DELETE)) {
                Some(Err(why)) => Err((StatusCode::SERVICE_UNAVAILABLE, format!("BUCKET_SLOW: it is done in the store of this server, and not yet in the bucket. Send it again. {why}"))),
                _ => Ok(done),
            }
        };
        self.blocking_for(limit, tenant, false, run).await?
    }

    async fn blocking_for<T: Send + 'static>(&self, limit: Option<std::time::Duration>, tenant: Option<String>, create: bool, f: impl FnOnce(&Store) -> T + Send + 'static) -> Result<T, Failure> {
        let (stores, storage) = (self.stores.clone(), self.storage.clone());
        let run = move || {
            let store = match (&stores, tenant) {
                (Stores::One(s), None) => storage.serving(s),
                (Stores::Local(l), None) => l.get()?,
                (Stores::One(_) | Stores::Local(_), Some(_)) => return Err(no_tenants()),
                (Stores::Tenants(_), None) => return Err(tenant_required()),
                (Stores::Tenants(t), Some(id)) => t.get(&id, create)?,
            };
            Ok(f(&store))
        };
        match in_time(limit, tokio::task::spawn_blocking(run)).await? {
            Ok(v) => v,
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        }
    }
}

/// A tenant named to a server with one store.
fn no_tenants() -> Failure {
    (StatusCode::BAD_REQUEST, format!("this server has one store and no tenants: leave out {TENANT_HEADER}"))
}

/// No tenant named to a server with tenants.
fn tenant_required() -> Failure {
    (StatusCode::BAD_REQUEST, format!("{TENANT_HEADER} is required: the tenant of the request"))
}

/// `GET /healthz` (`Server::health`).
async fn healthz(State(srv): State<Server>) -> Response {
    srv.health().into_response()
}

/// Refuses a request that a page of another site makes a browser send (D260): with no keys (or with a key the
/// browser keeps), such a page could delete traces. Only requests that may change something: a GET, a HEAD and an
/// OPTIONS pass, so a link from another site still opens the viewer, and a page of another site cannot read an
/// answer anyway (no CORS header). The rule of Go's `http.CrossOriginProtection`: `Sec-Fetch-Site` (every browser
/// since 2023) must be `same-origin` or `none`; without it, an `Origin` must name the host of the request. curl
/// and the SDKs send neither header, and pass. An origin of `--cors-origin` passes too, when `cors::http` marked the
/// request (`cors::Allowed`, D420).
async fn same_site(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    use axum::http::Method;
    if matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) || req.extensions().get::<cors::Allowed>().is_some() || from_this_site(req.headers(), authority(&req)) {
        return next.run(req).await;
    }
    api::ApiError(StatusCode::FORBIDDEN, CROSS_SITE.into()).into_response()
}

/// The host of an authority: `name`, `name:port`, `[v6]` or `[v6]:port`, in lower case and with no dot at its end.
/// None: none of these (no substring is ever matched).
fn host_of(a: &str) -> Option<String> {
    let (host, rest) = match a.strip_prefix('[') {
        Some(v6) => {
            let (h, rest) = v6.split_once(']')?;
            h.parse::<std::net::Ipv6Addr>().ok()?;
            (h, rest)
        }
        None => a.split_once(':').map_or((a, ""), |(h, _)| (h, &a[h.len()..])),
    };
    let port_ok = rest.is_empty() || rest.strip_prefix(':').is_some_and(|p| (1..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()));
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    (port_ok && !host.is_empty()).then_some(host)
}

/// Refuses a request sent to a host name this server does not answer to (`Server::with_host_check`, D266).
async fn known_host(State(srv): State<Server>, req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    if srv.host_allowed(authority(&req)) {
        return next.run(req).await;
    }
    api::ApiError(StatusCode::FORBIDDEN, HOST_NOT_ALLOWED.into()).into_response()
}

/// The start of the message of a write refused by a closed write door (`with_write_door`); the door's reason follows.
pub const WRITES_CLOSED: &str = "WRITES_CLOSED";

const HOST_NOT_ALLOWED: &str = "HOST_NOT_ALLOWED: with no API keys this server answers only to localhost, IP addresses and the names of --allowed-host";

const CROSS_SITE: &str = "CROSS_SITE: a page of another site cannot send this request (Sec-Fetch-Site or Origin is not this server)";

/// The host and port a request was sent to: `Host` (HTTP/1.1), else the authority of the URI (HTTP/2 `:authority`).
fn authority<B>(req: &axum::http::Request<B>) -> Option<&[u8]> {
    req.headers().get(header::HOST).map(|h| h.as_bytes()).or_else(|| req.uri().authority().map(|a| a.as_str().as_bytes()))
}

fn from_this_site(h: &HeaderMap, authority: Option<&[u8]>) -> bool {
    if let Some(site) = h.get("sec-fetch-site") {
        return matches!(site.as_bytes(), b"same-origin" | b"none");
    }
    let Some(origin) = h.get(header::ORIGIN).map(|o| o.as_bytes()) else { return true };
    let origin = origin.strip_prefix(b"http://").or_else(|| origin.strip_prefix(b"https://"));
    match (origin, authority) {
        (Some(o), Some(a)) => o.eq_ignore_ascii_case(a),
        _ => false, // `Origin: null` (a sandboxed frame, a file), another scheme, no host
    }
}

/// `application/grpc`, `application/grpc+proto`, `application/grpc; ...`: what every gRPC client sends. A browser
/// can send `text/plain` with any bytes and no CORS preflight, so nothing else is read (D265).
fn grpc_type(h: &HeaderMap) -> bool {
    let ct = h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").trim().to_ascii_lowercase();
    ct == "application/grpc" || ct.starts_with("application/grpc+") || ct.starts_with("application/grpc;")
}

/// Maps and writes one export request. Returns the number of refused spans and why. A request over `caps` is a 413
/// before it is mapped (gRPC RESOURCE_EXHAUSTED; OTLP clients do not send it again).
fn ingest(store: &Store, read: otlp_json::Read, caps: genai::Caps) -> Result<(i64, String), Failure> {
    let otlp_json::Read { req, refused: refused_before, replaced } = read;
    genai::check(&req, caps).map_err(|m| (StatusCode::PAYLOAD_TOO_LARGE, m))?;
    let (mut spans, refused) = genai::spans_with(req, &refused_before);
    pricing::settle(&mut spans); // the server's price table, before the store (pricing.rs, ANU-101)
    // OTLP exporters retry, so the same batch can arrive twice: upsert replaces instead of storing a copy.
    store.upsert(spans).map_err(write_failure)?;
    let mut message = refused_message(&refused);
    let refused = refused.count as i64;
    if replaced > 0 {
        // A warning with every span accepted: the OTLP spec lets `partial_success` carry one (rejected 0, a message).
        let warning = replaced_warning(replaced);
        message = if message.is_empty() { warning } else { format!("{message}; {warning}") };
    }
    Ok((refused, message))
}

/// The text of `partialSuccess` for the refused spans of a request: their count and the first `MAX_REASONS` reasons.
/// Empty when none is refused.
pub fn refused_message(refused: &genai::Refused) -> String {
    match refused.count {
        0 => String::new(),
        n => format!("{n} span(s) refused. {}", refused.first[..refused.first.len().min(MAX_REASONS)].join("; ")),
    }
}

/// The warning of a request with lone halves of UTF-16 surrogate pairs (D-ur-1): they are stored as U+FFFD.
pub fn replaced_warning(n: u64) -> String {
    format!(
        "{n} character{} that {} not Unicode (half of a UTF-16 surrogate pair: a text cut inside an emoji) stored as U+FFFD",
        if n == 1 { "" } else { "s" },
        if n == 1 { "was" } else { "were" }
    )
}

pub(crate) type Failure = (StatusCode, String);

/// Store errors on the write path. Io and index errors may pass (disk full, writer restarting): the client
/// should retry, which OTLP clients do on 503 / UNAVAILABLE.
fn write_failure(e: Error) -> Failure {
    match e {
        Error::InvalidSpan(_) | Error::InvalidQuery(_) => (StatusCode::BAD_REQUEST, redact::error(&e)),
        _ => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()),
    }
}

async fn otlp_http(State(srv): State<Server>, req: axum::extract::Request) -> Response {
    let (parts, body) = req.into_parts();
    let headers = parts.headers;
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
    // The place first, then the body (D263). With keys, the key was checked before this handler (`auth::http`).
    let mut place = match srv.admission.enter().await {
        Ok(p) => p,
        Err(f) => {
            // BUSY: the 429 now, and the body is read and dropped, so its client gets the 429 and not a reset.
            srv.drop_refused_body(&headers, body);
            return otlp_error(json, f);
        }
    };
    let (max, caps) = (srv.max_body, srv.caps);
    let body = match srv.body_of_a_write(&headers, body, &mut place).await {
        Ok(b) => b,
        // The body did not arrive in time, or the connection broke off: the batch is not bad. The OTLP spec drops a
        // 408 or a 400 and sends a 503 again; the rest of the body may still come, so the connection closes.
        Err((StatusCode::REQUEST_TIMEOUT | StatusCode::BAD_REQUEST, m)) => {
            let mut resp = otlp_error(json, (StatusCode::SERVICE_UNAVAILABLE, m));
            resp.headers_mut().insert(header::RETRY_AFTER, header::HeaderValue::from_static("1"));
            resp.headers_mut().insert(header::CONNECTION, header::HeaderValue::from_static("close"));
            return resp;
        }
        Err(f) => return otlp_error(json, f),
    };
    // What the decode would cost, from the bytes, before the decode; then the memory for it (D269).
    let counted = tokio::task::spawn_blocking(move || -> Result<(Bytes, budget::Cost, Place), Failure> {
        let body = if gzip { Bytes::from(gunzip(&body, max, &mut place)?) } else { body };
        let cost = if json { budget::otlp_json(&body).map_err(|m| (StatusCode::BAD_REQUEST, format!("bad OTLP/JSON body: {m}")))? } else { budget::protobuf(&body).map_err(|m| (StatusCode::BAD_REQUEST, format!("bad OTLP/protobuf body: {m}")))? };
        Ok((body, cost, place))
    });
    let (body, cost, place) = match counted.await.expect("count") {
        Ok(c) => c,
        Err(f) => return otlp_error(json, f),
    };
    if cost.spans > caps.spans {
        return otlp_error(json, (StatusCode::PAYLOAD_TOO_LARGE, genai::too_many_spans(cost.spans, caps.spans)));
    }
    if cost.items > caps.items {
        return otlp_error(json, (StatusCode::PAYLOAD_TOO_LARGE, genai::list_too_long(cost.items, caps.items)));
    }
    let place = match srv.admission.memory(place, cost.bytes).await {
        Ok(p) => p,
        Err(f) => return otlp_error(json, f),
    };
    let res = srv
        .blocking(tenant, true, move |store| {
            let _place = place;
            let read = if json {
                // A value that is wrong for its field refuses its span only (D-ur-2, `otlp_json`).
                otlp_json::read(&body).map_err(|e| (StatusCode::BAD_REQUEST, format!("bad OTLP/JSON body: {}", redact::json(&e))))?
            } else {
                let req = ExportTraceServiceRequest::decode(&body[..]).map_err(|e| (StatusCode::BAD_REQUEST, format!("bad OTLP/protobuf body: {e}")))?;
                otlp_json::Read { req, ..Default::default() }
            };
            // The texts are copied out: the body is not needed for the mapping and the write (D341; gRPC drops
            // its message in tonic before `export`).
            drop(body);
            ingest(store, read, caps)
        })
        .await
        .and_then(|r| r);
    match res {
        Err(f) => otlp_error(json, f),
        Ok((refused, message)) => {
            let partial = (refused > 0 || !message.is_empty()).then_some(ExportTracePartialSuccess { rejected_spans: refused, error_message: message });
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

/// `google.rpc.Status`, the body of an OTLP/HTTP error response (`doctor.rs` reads it).
#[derive(Clone, PartialEq, prost::Message)]
pub(crate) struct RpcStatus {
    #[prost(int32, tag = "1")]
    pub(crate) code: i32,
    #[prost(string, tag = "2")]
    pub(crate) message: String,
}

fn otlp_error(json: bool, (status, message): Failure) -> Response {
    let upgrade = message.starts_with(upgrading::WORD);
    let code = match status {
        StatusCode::SERVICE_UNAVAILABLE | StatusCode::TOO_MANY_REQUESTS => 14, // UNAVAILABLE
        StatusCode::PAYLOAD_TOO_LARGE => 8,             // RESOURCE_EXHAUSTED
        s if s.is_client_error() => 3,                  // INVALID_ARGUMENT
        _ => 13,                                        // INTERNAL
    };
    let body = if json {
        serde_json::json!({"code": code, "message": message}).to_string().into_bytes()
    } else {
        RpcStatus { code, message }.encode_to_vec()
    };
    let mut resp = (status, [(header::CONTENT_TYPE, otlp_content_type(json))], body).into_response();
    retry_after(&mut resp, upgrade);
    resp
}

/// A 429 and a 503 say when to send again: in 1 s (the OTLP spec: a client honours `Retry-After`); in 5 s while the
/// store is upgraded (`upgrade`), which takes longer than a moment. (An SDK of OpenTelemetry gives up after 10 s by
/// default: with 5 s it tries twice.) A 408 closes its
/// connection: the rest of the body may still come.
pub(crate) fn retry_after(resp: &mut Response, upgrade: bool) {
    match resp.status() {
        // A 503 too (ANU-88): the store cannot take the request now (the limit of open stores, of threads, a full
        // disk), and the same request passes later.
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => drop(resp.headers_mut().insert(header::RETRY_AFTER, header::HeaderValue::from_static(if upgrade { "5" } else { "1" }))),
        StatusCode::REQUEST_TIMEOUT => drop(resp.headers_mut().insert(header::CONNECTION, header::HeaderValue::from_static("close"))),
        _ => {}
    }
}

/// A failure as a gRPC status.
fn grpc_status((code, m): Failure) -> tonic::Status {
    match code {
        StatusCode::BAD_REQUEST => tonic::Status::invalid_argument(m),
        StatusCode::UNAUTHORIZED => tonic::Status::unauthenticated(m),
        StatusCode::FORBIDDEN => tonic::Status::permission_denied(m),
        StatusCode::METHOD_NOT_ALLOWED => tonic::Status::failed_precondition(m), // read-only: do not try again
        StatusCode::PAYLOAD_TOO_LARGE => tonic::Status::resource_exhausted(m),   // no RetryInfo: do not try again
        _ => tonic::Status::unavailable(m),                                       // 429 and 503: try again (OTLP spec)
    }
}

/// The OTLP/gRPC service behind its door (D263). The generated `TraceServiceServer` reads and decodes the whole
/// message before it calls `export`; this checks the key and its right, and takes a place, before that. The place
/// goes to `export` in the request's extensions.
#[derive(Clone)]
pub struct Grpc {
    srv: Server,
    inner: TraceServiceServer<Server>,
}

/// A place taken by `Grpc`, for `export`.
#[derive(Clone)]
struct Admitted(Arc<std::sync::Mutex<Option<Place>>>);

impl tonic::server::NamedService for Grpc {
    const NAME: &'static str = <TraceServiceServer<Server> as tonic::server::NamedService>::NAME;
}

impl tonic::codegen::Service<tonic::codegen::http::Request<tonic::body::Body>> for Grpc {
    type Response = tonic::codegen::http::Response<tonic::body::Body>;
    type Error = std::convert::Infallible;
    type Future = tonic::codegen::BoxFuture<Self::Response, Self::Error>;

    fn poll_ready(&mut self, _: &mut std::task::Context<'_>) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(())) // the generated server is always ready
    }

    /// The door, then the export, within `--body-timeout` (D270): else DEADLINE_EXCEEDED, which OTLP clients send
    /// again. A write that has begun still runs to its end (its place is in its task).
    fn call(&mut self, req: tonic::codegen::http::Request<tonic::body::Body>) -> Self::Future {
        let (srv, mut inner) = (self.srv.clone(), self.inner.clone());
        Box::pin(async move {
            let t = srv.body_timeout;
            let work = async {
                match srv.grpc_door(req).await {
                    Ok(req) => tonic::codegen::Service::call(&mut inner, req).await,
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

type GrpcRequest = tonic::codegen::http::Request<tonic::body::Body>;
type GrpcResponse = tonic::codegen::http::Response<tonic::body::Body>;

impl Server {
    /// The checks of a gRPC export before tonic sees it (D263, D265 to D268), in this order: the host, the content
    /// type, a page of another site, the key and its right, the encoding; then a place; then the body is read (at
    /// most `--max-body-bytes` and its frame), its one frame checked and decoded from gzip (at most `--max-body-bytes`
    /// again). Too large: RESOURCE_EXHAUSTED, which OTLP clients do not send again. tonic gets the message in a frame
    /// with no compression, and the place in the request's extensions.
    async fn grpc_door(&self, req: GrpcRequest) -> Result<GrpcRequest, GrpcResponse> {
        let refuse = |f: Failure| grpc_status(f).into_http();
        let (mut parts, raw, gzip, mut place) = self.grpc_body(req, true).await?;
        let max = self.max_body;
        // The message, and what its decode would cost, before tonic decodes it; then the memory for it (D269).
        let counted = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, budget::Cost, Place), Failure> {
            let msg = unframe(&raw, gzip, max, &mut place)?;
            let cost = budget::protobuf(&msg).map_err(|m| (StatusCode::BAD_REQUEST, format!("bad OTLP/protobuf body: {m}")))?;
            Ok((msg, cost, place))
        });
        let (msg, cost, place) = counted.await.expect("count").map_err(refuse)?;
        if cost.spans > self.caps.spans {
            return Err(refuse((StatusCode::PAYLOAD_TOO_LARGE, genai::too_many_spans(cost.spans, self.caps.spans))));
        }
        if cost.items > self.caps.items {
            return Err(refuse((StatusCode::PAYLOAD_TOO_LARGE, genai::list_too_long(cost.items, self.caps.items))));
        }
        let place = self.admission.memory(place, cost.bytes).await.map_err(refuse)?;
        let mut framed = Vec::with_capacity(msg.len() + 5);
        framed.push(0);
        framed.extend_from_slice(&(msg.len() as u32).to_be_bytes());
        framed.extend_from_slice(&msg);
        drop(msg);
        parts.headers.remove("grpc-encoding");
        let mut req = GrpcRequest::from_parts(parts, tonic::body::Body::new(axum::body::Body::from(framed)));
        req.extensions_mut().insert(Admitted(Arc::new(std::sync::Mutex::new(Some(place)))));
        Ok(req)
    }

    /// The door of every gRPC export up to its body: the checks in the order of `grpc_door`, then a place, then the
    /// body (framed; `unframe` reads it) and whether its frame may be gzip. `stores`: the export writes to the store
    /// (traces), so a server that takes no writes refuses it; else (metrics and logs, `signals.rs`) no store is
    /// opened, and only the tenant is checked.
    pub(crate) async fn grpc_body(&self, req: GrpcRequest, stores: bool) -> Result<(tonic::codegen::http::request::Parts, Bytes, bool, Place), GrpcResponse> {
        let refuse = |f: Failure| grpc_status(f).into_http();
        if !self.host_allowed(authority(&req)) {
            return Err(tonic::Status::permission_denied(HOST_NOT_ALLOWED).into_http());
        }
        // What a page of another site can send: refused before the key is looked at or the body read (D265).
        if !grpc_type(req.headers()) {
            let mut resp = tonic::Status::invalid_argument("NOT_GRPC: the content type must be application/grpc").into_http();
            *resp.status_mut() = StatusCode::UNSUPPORTED_MEDIA_TYPE;
            return Err(resp);
        }
        if !from_this_site(req.headers(), authority(&req)) {
            return Err(tonic::Status::permission_denied(CROSS_SITE).into_http());
        }
        let h = req.headers();
        let tenant = self.tenant(h.get("authorization").map(|v| v.as_bytes()), h.get(TENANT_HEADER).map(|v| v.as_bytes()), true, false);
        let checked = if stores { tenant.and_then(|_| self.no_writes()) } else { tenant.and_then(|t| self.tenant_allowed(t.as_deref())) };
        checked.map_err(refuse)?;
        // An encoding that is not known: refused here, with a message that does not quote the header (D267).
        let gzip = match h.get("grpc-encoding").map(|e| e.as_bytes()) {
            None | Some(b"identity") => false,
            Some(b"gzip") => true,
            Some(_) => {
                let mut resp = tonic::Status::unimplemented("UNKNOWN_ENCODING: grpc-encoding must be gzip or identity").into_http();
                resp.headers_mut().insert("grpc-accept-encoding", header::HeaderValue::from_static("gzip,identity"));
                return Err(resp);
            }
        };
        let mut place = self.admission.enter().await.map_err(refuse)?;
        let (parts, body) = req.into_parts();
        let max = self.max_body;
        let raw = match read_body(&parts.headers, axum::body::Body::new(body), max + 5, None, Some(&mut place)).await {
            Ok(raw) => raw,
            Err((StatusCode::PAYLOAD_TOO_LARGE, _)) => return Err(refuse((StatusCode::PAYLOAD_TOO_LARGE, too_large(max)))),
            Err((_, m)) => return Err(refuse((StatusCode::SERVICE_UNAVAILABLE, m))), // broken off: send it again
        };
        Ok((parts, raw, gzip, place))
    }
}

fn too_large(max: usize) -> String {
    format!("TOO_LARGE: the message is larger than {max} bytes (--max-body-bytes), on the wire or after gzip")
}

/// The one message of a gRPC body: a frame of 5 bytes (compressed or not, the length) and as many bytes; decoded
/// from gzip when the frame says so. At most `max` bytes, before and after gzip: else 413 (RESOURCE_EXHAUSTED).
fn unframe(raw: &[u8], gzip: bool, max: usize, place: &mut Place) -> Result<Vec<u8>, Failure> {
    let bad = |m: &str| (StatusCode::BAD_REQUEST, format!("BAD_FRAME: {m}"));
    let (head, msg) = raw.split_at_checked(5).ok_or_else(|| bad("a gRPC message starts with a frame of 5 bytes"))?;
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > max {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, too_large(max)));
    }
    if msg.len() != len {
        return Err(bad("the body is one message, as long as its frame says"));
    }
    match (head[0], gzip) {
        (0, _) => Ok(msg.to_vec()),
        (1, true) => gunzip(msg, max, place).map_err(|(code, m)| if code == StatusCode::PAYLOAD_TOO_LARGE { (code, too_large(max)) } else { (code, m) }),
        (1, false) => Err(bad("a compressed message needs grpc-encoding: gzip")),
        _ => Err(bad("the first byte of a frame is 0 or 1")),
    }
}

/// Blocks, and only on a thread that may (`spawn_blocking`): a small body that unpacks to a large one waits for its permit.
fn gunzip(b: &[u8], max: usize, place: &mut Place) -> Result<Vec<u8>, Failure> {
    let bad = |e: std::io::Error| (StatusCode::BAD_REQUEST, format!("bad gzip body: {e}"));
    let mut out = Vec::new();
    let mut unpacked = flate2::read::MultiGzDecoder::new(b);
    unpacked.by_ref().take(LARGE_BODY.min(max) as u64 + 1).read_to_end(&mut out).map_err(bad)?;
    if out.len() > LARGE_BODY.min(max) && place.large.is_some() {
        tokio::runtime::Handle::current().block_on(place.holds(out.len(), false))?;
    }
    unpacked.take((max as u64 + 1).saturating_sub(out.len() as u64)).read_to_end(&mut out).map_err(bad)?;
    if out.len() > max {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, format!("body is larger than {max} bytes after gzip decoding")));
    }
    give_back::moved(out.len()); // the connection counted only the packed bytes
    Ok(out)
}

#[tonic::async_trait]
impl TraceService for Server {
    async fn export(&self, req: tonic::Request<ExportTraceServiceRequest>) -> Result<tonic::Response<ExportTraceServiceResponse>, tonic::Status> {
        let status = grpc_status;
        let md = req.metadata();
        let tenant = self.tenant(md.get("authorization").map(|v| v.as_bytes()), md.get(TENANT_HEADER).map(|v| v.as_bytes()), true, false).map_err(status)?;
        self.no_writes().map_err(status)?; // after the key check: only a caller with a key learns why
        // The place that `Grpc` took before the body was decoded; a server without that door takes one now.
        let place = match req.extensions().get::<Admitted>().and_then(|a| a.0.lock().unwrap().take()) {
            Some(p) => p,
            None => self.admission.enter().await.map_err(status)?,
        };
        let req = req.into_inner();
        let caps = self.caps;
        let (refused, message) = self
            .blocking(tenant, true, move |store| {
                let _place = place;
                ingest(store, otlp_json::Read { req, ..Default::default() }, caps)
            })
            .await
            .and_then(|r| r)
            .map_err(status)?;
        let partial_success = (refused > 0 || !message.is_empty()).then_some(ExportTracePartialSuccess { rejected_spans: refused, error_message: message });
        Ok(tonic::Response::new(ExportTraceServiceResponse { partial_success }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The decodes in flight share the budget (D269): a second decode waits until the first has ended, and one that
    /// alone is more than the budget is refused at once.
    #[tokio::test]
    async fn decodes_share_the_ingest_memory() {
        let a = Admission::new(8 << 20);
        let first = a.memory(a.enter().await.unwrap(), 6 << 20).await.unwrap();
        let second = tokio::spawn({
            let a = a.clone();
            async move { a.memory(a.enter().await.unwrap(), 6 << 20).await.map(drop) }
        });
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(!second.is_finished(), "the second decode ran while the first held the memory");
        drop(first);
        tokio::time::timeout(std::time::Duration::from_secs(5), second).await.expect("the second decode got its memory").unwrap().unwrap();
        let e = a.memory(a.enter().await.unwrap(), (8 << 20) + 1).await.err().unwrap();
        assert_eq!(e.0, StatusCode::PAYLOAD_TOO_LARGE);
        eprintln!(
            "sizes: Span {} ResourceSpans {} ScopeSpans {} KeyValue {} AnyValue {} Event {} Link {} EntityRef {}",
            std::mem::size_of::<opentelemetry_proto::tonic::trace::v1::Span>(),
            std::mem::size_of::<opentelemetry_proto::tonic::trace::v1::ResourceSpans>(),
            std::mem::size_of::<opentelemetry_proto::tonic::trace::v1::ScopeSpans>(),
            std::mem::size_of::<opentelemetry_proto::tonic::common::v1::KeyValue>(),
            std::mem::size_of::<opentelemetry_proto::tonic::common::v1::AnyValue>(),
            std::mem::size_of::<opentelemetry_proto::tonic::trace::v1::span::Event>(),
            std::mem::size_of::<opentelemetry_proto::tonic::trace::v1::span::Link>(),
            std::mem::size_of::<opentelemetry_proto::tonic::common::v1::EntityRef>(),
        );
    }
}
