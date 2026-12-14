//! Prometheus metrics: `GET /metrics` (ANU-106, D398 to D402).
//!
//! The text format 0.0.4 of Prometheus, written here: no crate. Most values are read when Prometheus scrapes, from
//! what the server and its stores already keep (the counts of a store, the health, the write places, the threads,
//! the free space of the volume). Only the requests are counted as they come: one layer on the HTTP router
//! (`track`) and one on the gRPC router (`count_grpc`), by route pattern and status code.
//!
//! What never goes in: a tenant id, a key, a trace id, a raw path, a value of a span. A label holds a route pattern
//! of the router (a fixed set), a status code, a gRPC service of the server, or a fixed word. With tenants the
//! numbers are of the whole process: a label per tenant could have thousands of values.
//!
//! Who may read it (D399): on the HTTP port, with no keys, anyone (every route of that port is open then);
//! with keys, a key with the `read` right; with tenants, nobody: the totals are of every tenant, and a key is of one
//! tenant. `--metrics-addr` serves `/metrics` alone on its own address, with no key, for Prometheus: give it an
//! address that only Prometheus reaches.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::{MatchedPath, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;

use crate::{api::ApiError, local, threads, Server, Storage, Stores, TENANT_HEADER};

/// The content type of the text format 0.0.4, which every Prometheus reads.
pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// The upper bounds of the buckets of the request times, in seconds. A query of a large store can take seconds, and a
/// write that waits for its place up to `--body-timeout` (60 s).
const BUCKETS: [f64; 14] = [0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0];

/// The most route labels kept. The routes are the patterns of the router (about 40 with the viewer's files): this is
/// only a guard, a route past it counts as `other`.
const MAX_ROUTES: usize = 100;

/// How long a scrape waits for the stores (an open or a close of a store holds them): after it, the answer has no
/// store numbers, and the rest.
const STORE_WAIT: Duration = Duration::from_secs(5);

/// The answer of `/metrics` on the HTTP port of a server with tenants.
const TENANTS: &str = "METRICS_PORT: with tenants, the metrics are the totals of every tenant, and a key is of one tenant: the server serves them only on --metrics-addr";

/// What the binary tells at its start (`describe`): the data folder (its volume) and the limit of open tenant stores.
struct Setup {
    dir: PathBuf,
    max_open_tenants: Option<usize>,
    started: f64,
}

static SETUP: OnceLock<Setup> = OnceLock::new();

/// The binary calls this once at its start: `dir` is `--dir`, `--tenants-dir` or the cache of a reader (its volume is
/// in `magpie_volume_*`), and `max_open_tenants` is `--max-open-tenants` with tenants. Without it (a server made in a
/// test) those metrics and `process_start_time_seconds` are left out.
pub fn describe(dir: PathBuf, max_open_tenants: Option<usize>) {
    let started = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    let _ = SETUP.set(Setup { dir, max_open_tenants, started });
}

#[derive(Clone, Default)]
struct Histogram {
    /// Cumulative: `buckets[i]` counts the times up to `BUCKETS[i]`.
    buckets: [u64; BUCKETS.len()],
    count: u64,
    sum: f64,
}

impl Histogram {
    fn observe(&mut self, secs: f64) {
        for (n, bound) in self.buckets.iter_mut().zip(BUCKETS) {
            if secs <= bound {
                *n += 1;
            }
        }
        self.count += 1;
        self.sum += secs;
    }
}

/// The requests of this process, by route pattern (HTTP) or service (gRPC).
struct Requests {
    routes: BTreeSet<String>,
    http: BTreeMap<(String, u16), u64>,
    http_time: BTreeMap<(String, &'static str), Histogram>,
    grpc: BTreeMap<(&'static str, &'static str), u64>,
    grpc_time: BTreeMap<&'static str, Histogram>,
}

static REQUESTS: Mutex<Requests> =
    Mutex::new(Requests { routes: BTreeSet::new(), http: BTreeMap::new(), http_time: BTreeMap::new(), grpc: BTreeMap::new(), grpc_time: BTreeMap::new() });

/// HTTP requests that have come and have no answer yet.
static IN_FLIGHT: AtomicI64 = AtomicI64::new(0);

/// One request in flight; it leaves when it is dropped, also when the client goes away.
struct Flight;

impl Flight {
    fn enter() -> Flight {
        IN_FLIGHT.fetch_add(1, Relaxed);
        Flight
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Relaxed);
    }
}

fn class(code: u16) -> &'static str {
    match code {
        100..=199 => "1xx",
        200..=299 => "2xx",
        300..=399 => "3xx",
        400..=499 => "4xx",
        _ => "5xx",
    }
}

fn record_http(route: Option<MatchedPath>, code: u16, took: Duration) {
    let mut r = REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    // The pattern of the route, never the path of the request (it holds ids); a request no route took is `other`.
    let mut route = route.map_or_else(|| "other".to_string(), |m| m.as_str().to_string());
    if !r.routes.contains(&route) {
        if r.routes.len() >= MAX_ROUTES {
            route = "other".into();
        } else {
            r.routes.insert(route.clone());
        }
    }
    *r.http.entry((route.clone(), code)).or_default() += 1;
    r.http_time.entry((route, class(code))).or_default().observe(took.as_secs_f64());
}

/// The layer of the HTTP router (`Server::http`): counts each request by its route pattern and status code, and its
/// time to the head of the answer (a streamed export goes on after it).
pub(crate) async fn track(req: Request, next: Next) -> Response {
    let route = req.extensions().get::<MatchedPath>().cloned();
    let (start, _flight) = (Instant::now(), Flight::enter());
    let resp = next.run(req).await;
    record_http(route, resp.status().as_u16(), start.elapsed());
    resp
}

/// The gRPC service of a route pattern of tonic (`/<service>/{*rest}`): one of the three OTLP services, or `other`.
fn service(route: Option<&MatchedPath>) -> &'static str {
    let name = route.and_then(|m| m.as_str().strip_prefix('/')).and_then(|p| p.split_once('/')).map_or("", |(s, _)| s);
    match name {
        "opentelemetry.proto.collector.trace.v1.TraceService" => "traces",
        "opentelemetry.proto.collector.metrics.v1.MetricsService" => "metrics",
        "opentelemetry.proto.collector.logs.v1.LogsService" => "logs",
        _ => "other",
    }
}

/// The name of a gRPC status code (the `grpc-status` header).
fn grpc_code(value: &[u8]) -> &'static str {
    const NAMES: [&str; 17] = [
        "OK",
        "CANCELLED",
        "UNKNOWN",
        "INVALID_ARGUMENT",
        "DEADLINE_EXCEEDED",
        "NOT_FOUND",
        "ALREADY_EXISTS",
        "PERMISSION_DENIED",
        "RESOURCE_EXHAUSTED",
        "FAILED_PRECONDITION",
        "ABORTED",
        "OUT_OF_RANGE",
        "UNIMPLEMENTED",
        "INTERNAL",
        "UNAVAILABLE",
        "DATA_LOSS",
        "UNAUTHENTICATED",
    ];
    std::str::from_utf8(value).ok().and_then(|v| v.trim().parse::<usize>().ok()).and_then(|i| NAMES.get(i).copied()).unwrap_or("UNKNOWN")
}

async fn track_grpc(req: Request, next: Next) -> Response {
    let service = service(req.extensions().get::<MatchedPath>());
    let start = Instant::now();
    let resp = next.run(req).await;
    // tonic answers an error with `grpc-status` in the head (trailers-only: `Status::into_http`, and its unary
    // path after the service), and an answer with its message only after the service ended, with the status in
    // the trailers: a head with no `grpc-status` and HTTP 200 is an OK.
    let code = match resp.headers().get("grpc-status") {
        Some(v) => grpc_code(v.as_bytes()),
        None if resp.status() == StatusCode::OK => "OK",
        None => "UNKNOWN",
    };
    let took = start.elapsed().as_secs_f64();
    let mut r = REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    *r.grpc.entry((service, code)).or_default() += 1;
    r.grpc_time.entry(service).or_default().observe(took);
    resp
}

/// The gRPC router of the binary (`Server::grpc_routes`), with its requests counted by service and status code.
pub fn count_grpc(router: Router) -> Router {
    router.layer(axum::middleware::from_fn(track_grpc))
}

/// `GET /metrics` on the HTTP port (`Server::http`): the rule of D399 (module docs). Errors as the query API
/// writes them; they never quote the request.
pub(crate) async fn http(State(srv): State<Server>, headers: HeaderMap) -> Response {
    if matches!(srv.stores, Stores::Tenants(_)) {
        return ApiError(StatusCode::FORBIDDEN, TENANTS.into()).into_response();
    }
    if let Some(keys) = &srv.keys {
        let (auth, tenant) = (headers.get(header::AUTHORIZATION).map(|v| v.as_bytes()), headers.get(TENANT_HEADER).map(|v| v.as_bytes()));
        if let Err((code, m)) = keys.check(auth, tenant, false, false) {
            return ApiError(code, m).into_response();
        }
    }
    answer(&srv).await
}

/// `--metrics-addr`: `GET /metrics` alone, with no key, and the host check of the server it is given.
pub fn router(srv: Server) -> Router {
    Router::new()
        .route("/metrics", get(|State(srv): State<Server>| async move { answer(&srv).await }))
        .layer(axum::middleware::from_fn_with_state(srv.clone(), crate::known_host))
        .with_state(srv)
}

async fn answer(srv: &Server) -> Response {
    ([(header::CONTENT_TYPE, CONTENT_TYPE), (header::CACHE_CONTROL, "no-store")], render(srv).await).into_response()
}

/// What a store says, read at the scrape.
struct StoreFacts {
    spans: u64,
    traces: u64,
    segments: usize,
    disk: Option<u64>,
    refused: u64,
}

/// What the stores and the system say, read at the scrape on a thread that may block.
struct Facts {
    health: &'static str,
    store: Option<StoreFacts>,
    tenants_open: Option<usize>,
    /// `--tenant-settings`: (tenants with a retention of their own, was the last read of the file good).
    tenant_settings: Option<(usize, bool)>,
    /// (free, size) of the volume of the data folder.
    volume: Option<(u64, u64)>,
    /// `--copy-dir`.
    copy: Option<magpie_s3::CopyStatus>,
}

impl Facts {
    fn read(srv: &Server) -> Facts {
        let health = match srv.health().1 {
            t if t == local::HEALTHY => "ok",
            t if t == local::NEARLY_FULL => "nearly_full",
            _ => "cannot_write",
        };
        let store = match &srv.stores {
            Stores::One(s) => Some(srv.storage.serving(s)),
            Stores::Local(l) => l.get().ok(),
            Stores::Tenants(_) => None,
        };
        let store = store.map(|s| StoreFacts { spans: s.span_count(), traces: s.trace_count(), segments: s.segment_count(), disk: s.disk_bytes().ok(), refused: s.refused_writes() });
        let tenants_open = match &srv.stores {
            Stores::Tenants(t) => Some(t.open_count()),
            _ => None,
        };
        let tenant_settings = match &srv.stores {
            Stores::Tenants(t) => t.settings().map(|s| (s.own(), s.good())),
            _ => None,
        };
        let copy = match &srv.storage {
            Storage::S3Reader(r) => r.copy(),
            _ => None,
        };
        Facts { health, store, tenants_open, tenant_settings, copy, volume: SETUP.get().and_then(|s| volume(&s.dir)) }
    }
}

/// (free bytes for a user that is not root, size) of the volume of `dir`, as the store's reserve reads them
/// (`statvfs`; magpiedb `space.rs`). None: not known.
#[cfg(unix)]
fn volume(dir: &std::path::Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: `path` is a C string that lives over the call, and `st` is a whole `statvfs` that the call fills.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut st) } != 0 || st.f_blocks == 0 {
        return None;
    }
    // The block counts are 32 bits on macOS and 64 on Linux.
    let block = st.f_frsize as u64;
    #[allow(clippy::unnecessary_cast)]
    Some(((st.f_bavail as u64).saturating_mul(block), (st.f_blocks as u64).saturating_mul(block)))
}

#[cfg(not(unix))]
fn volume(_: &std::path::Path) -> Option<(u64, u64)> {
    None
}

/// The text of the answer.
#[derive(Default)]
struct Out(String);

impl Out {
    fn family(&mut self, name: &str, kind: &str, help: &str) {
        let help = help.replace('\\', "\\\\").replace('\n', "\\n");
        let _ = writeln!(self.0, "# HELP {name} {help}\n# TYPE {name} {kind}");
    }

    fn sample(&mut self, name: &str, labels: &[(&str, &str)], value: &str) {
        self.0.push_str(name);
        if !labels.is_empty() {
            self.0.push('{');
            for (i, (k, v)) in labels.iter().enumerate() {
                if i > 0 {
                    self.0.push(',');
                }
                let v = v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
                let _ = write!(self.0, "{k}=\"{v}\"");
            }
            self.0.push('}');
        }
        let _ = writeln!(self.0, " {value}");
    }

    /// One family with one sample and no labels.
    fn one(&mut self, name: &str, kind: &str, help: &str, value: impl std::fmt::Display) {
        self.family(name, kind, help);
        self.sample(name, &[], &value.to_string());
    }

    fn histogram(&mut self, name: &str, labels: &[(&str, &str)], h: &Histogram) {
        let bounds = BUCKETS.iter().map(|b| b.to_string()).chain(["+Inf".to_string()]);
        let counts = h.buckets.iter().copied().chain([h.count]);
        for (le, n) in bounds.zip(counts) {
            let mut l = labels.to_vec();
            l.push(("le", &le));
            self.sample(&format!("{name}_bucket"), &l, &n.to_string());
        }
        self.sample(&format!("{name}_sum"), labels, &h.sum.to_string());
        self.sample(&format!("{name}_count"), labels, &h.count.to_string());
    }
}

/// Every metric, as text. The names and their meaning: `crates/server/docs/reference.md`, "Metrics".
pub(crate) async fn render(srv: &Server) -> String {
    let s = srv.clone();
    let facts = tokio::time::timeout(STORE_WAIT, tokio::task::spawn_blocking(move || Facts::read(&s))).await.ok().and_then(|r| r.ok());
    let mut o = Out::default();
    let v = crate::version_json();
    let (version, format, mapping) = (v["version"].as_str().unwrap_or("").to_string(), v["storeFormat"].to_string(), v["genaiMapping"].to_string());
    o.family("magpie_build_info", "gauge", "The build of this server: its version, the store format it reads and writes, and its GenAI mapping. Always 1.");
    o.sample("magpie_build_info", &[("version", &version), ("store_format", &format), ("genai_mapping", &mapping)], "1");
    if let Some(s) = SETUP.get() {
        o.one("process_start_time_seconds", "gauge", "When the server started, in seconds since the Unix epoch.", s.started);
    }

    if let Some(f) = &facts {
        o.family("magpie_health", "gauge", "What GET /healthz says: 1 for the state it is in, 0 for the others. ok: writes are taken; nearly_full: the volume is under the reserve of free space (--min-free-mb); cannot_write: a store cannot write.");
        for state in ["ok", "nearly_full", "cannot_write"] {
            o.sample("magpie_health", &[("state", state)], if f.health == state { "1" } else { "0" });
        }
        if let Some(st) = &f.store {
            o.one("magpie_store_spans", "gauge", "Spans in the store that queries see (at its last commit). Deletes and --retention lower it.", st.spans);
            o.one("magpie_store_traces", "gauge", "Traces in the store that queries see.", st.traces);
            o.one("magpie_store_segments", "gauge", "Segments of the span index.", st.segments);
            if let Some(d) = st.disk {
                o.one("magpie_store_disk_bytes", "gauge", "Bytes of all files of the store, the write log too.", d);
            }
            o.one("magpie_store_refused_writes_total", "counter", "Writes the reserve of free space refused (503 DISK_FULL) since the store opened. It starts at 0 again when the store opens again.", st.refused);
        }
        if let Some((free, size)) = f.volume {
            o.one("magpie_volume_free_bytes", "gauge", "Free bytes of the volume of the data folder, for a user that is not root.", free);
            o.one("magpie_volume_size_bytes", "gauge", "Size of the volume of the data folder, in bytes.", size);
        }
        if let Some(n) = f.tenants_open {
            o.one("magpie_tenant_stores_open", "gauge", "Tenant stores open now.", n);
            if let Some(max) = SETUP.get().and_then(|s| s.max_open_tenants) {
                o.one("magpie_tenant_stores_open_limit", "gauge", "The most tenant stores open at once (--max-open-tenants).", max);
            }
        }
    }

    if let Some(c) = facts.as_ref().and_then(|f| f.copy.as_ref()) {
        o.one("magpie_s3_copy_answers", "gauge", "--copy-dir: 1: questions run on the full copy on local disk. 0: on the bucket (the copy is not whole yet, or it cannot follow).", u8::from(c.answers));
        o.one("magpie_s3_copy_bytes", "gauge", "Bytes of the files of the copy's manifest that are on local disk.", c.bytes);
        o.one("magpie_s3_copy_target_bytes", "gauge", "Bytes of all files of the manifest that the copy goes to, or holds.", c.target_bytes);
        if let Some(n) = c.manifest {
            o.one("magpie_s3_copy_manifest", "gauge", "The number of the manifest that the copy holds whole.", n);
        }
        if let Some(ms) = c.age_ms {
            o.one("magpie_s3_copy_age_seconds", "gauge", "Seconds since a look at the bucket last found that the copy holds the newest state. It stays under --s3-refresh while the copy follows.", ms as f64 / 1000.0);
        }
        o.one("magpie_s3_copy_fetched_bytes_total", "counter", "Bytes that the copy downloaded since the start.", c.fetched_bytes);
        o.one("magpie_s3_copy_errors_total", "counter", "Tries to follow the bucket that failed, and questions that met an error in the copy (GET /v1/storage has the last one).", c.errors);
    }

    if let Some((own, good)) = facts.as_ref().and_then(|f| f.tenant_settings) {
        o.one("magpie_tenant_settings_retention_overrides", "gauge", "Tenants with a retention of their own in the file of --tenant-settings, as the server uses it now.", own);
        o.one("magpie_tenant_settings_last_reload_ok", "gauge", "1: the last read of the file of --tenant-settings was good. 0: the file cannot be read or is wrong, and the settings from before stay in use (the log says why).", u8::from(good));
    }

    if let Some(n) = threads::now() {
        o.one("magpie_threads", "gauge", "Threads of this process.", n);
    }
    o.one("magpie_threads_per_store", "gauge", "Threads that one open tenant store holds; the search pool of the process is not in it (it counts once).", threads::store_threads());
    if let Some(l) = threads::tightest() {
        o.one("magpie_thread_limit", "gauge", "The limit of threads of the system with the least room (macOS kern.num_taskthreads; Linux pids.max of the cgroup, ulimit -u, threads-max).", l.max);
        o.one("magpie_thread_limit_used", "gauge", "Threads that count against that limit now (a pids limit counts every process of the container).", l.used);
        o.one("magpie_thread_limit_reserve", "gauge", "Threads of that limit the server keeps free for requests and commits: no store opens into them.", l.reserve());
    }

    let a = &srv.admission;
    let running = a.running.saturating_sub(a.slots.available_permits());
    let admitted = (a.running + a.waiting).saturating_sub(a.places.available_permits());
    o.one("magpie_ingest_writes_running", "gauge", "Writes (OTLP exports, scores) that read, decode and write now.", running);
    o.one("magpie_ingest_writes_running_limit", "gauge", "The most writes that run at once.", a.running);
    o.one("magpie_ingest_writes_waiting", "gauge", "Writes that wait for a place to run. When the waiting places are full, a write gets 429 BUSY.", admitted.saturating_sub(running));
    o.one("magpie_ingest_writes_waiting_limit", "gauge", "The most writes that wait.", a.waiting);
    let kib = u64::from(a.memory_kib);
    o.one("magpie_ingest_memory_bytes", "gauge", "Memory that the decodes of the writes in flight hold now (--ingest-memory-mb).", kib.saturating_sub(a.memory.available_permits() as u64) * 1024);
    o.one("magpie_ingest_memory_limit_bytes", "gauge", "The memory that the decodes of the writes in flight may hold at once (--ingest-memory-mb).", kib * 1024);

    let r = {
        let r = REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
        (r.http.clone(), r.http_time.clone(), r.grpc.clone(), r.grpc_time.clone())
    };
    o.one("magpie_http_requests_in_flight", "gauge", "HTTP requests that have no answer yet.", IN_FLIGHT.load(Relaxed).max(0));
    o.family("magpie_http_requests_total", "counter", "HTTP requests, by route pattern and status code. other: a path that no route takes.");
    for ((route, code), n) in &r.0 {
        o.sample("magpie_http_requests_total", &[("route", route), ("code", &code.to_string())], &n.to_string());
    }
    o.family("magpie_http_request_duration_seconds", "histogram", "Time from the request to the head of its answer, by route pattern and status class.");
    for ((route, class), h) in &r.1 {
        o.histogram("magpie_http_request_duration_seconds", &[("route", route), ("class", class)], h);
    }
    o.family("magpie_grpc_requests_total", "counter", "OTLP/gRPC requests, by service (traces, metrics, logs, other) and gRPC status code.");
    for ((service, code), n) in &r.2 {
        o.sample("magpie_grpc_requests_total", &[("service", service), ("code", code)], &n.to_string());
    }
    o.family("magpie_grpc_request_duration_seconds", "histogram", "Time of an OTLP/gRPC request to the head of its answer, by service.");
    for (service, h) in &r.3 {
        o.histogram("magpie_grpc_request_duration_seconds", &[("service", service)], h);
    }
    o.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_value_and_a_help_text_are_escaped() {
        let mut o = Out::default();
        o.family("magpie_x", "gauge", "a \\ b\nc");
        o.sample("magpie_x", &[("route", "a\"b\\c\nd")], "1");
        assert_eq!(o.0, "# HELP magpie_x a \\\\ b\\nc\n# TYPE magpie_x gauge\nmagpie_x{route=\"a\\\"b\\\\c\\nd\"} 1\n");
    }

    #[test]
    fn a_histogram_is_cumulative_and_ends_with_its_count() {
        let mut h = Histogram::default();
        for s in [0.0005, 0.02, 0.02, 7.0, 1000.0] {
            h.observe(s);
        }
        let mut o = Out::default();
        o.histogram("magpie_t_seconds", &[("route", "/r")], &h);
        let lines: Vec<&str> = o.0.lines().collect();
        assert_eq!(lines[0], "magpie_t_seconds_bucket{route=\"/r\",le=\"0.001\"} 1");
        assert_eq!(lines[3], "magpie_t_seconds_bucket{route=\"/r\",le=\"0.025\"} 3");
        assert_eq!(lines[11], "magpie_t_seconds_bucket{route=\"/r\",le=\"10\"} 4");
        assert_eq!(lines[14], "magpie_t_seconds_bucket{route=\"/r\",le=\"+Inf\"} 5");
        assert_eq!(lines[16], "magpie_t_seconds_count{route=\"/r\"} 5");
    }

    /// The services of real requests: `tests/metrics.rs`.
    #[test]
    fn the_grpc_service_and_code_have_few_values() {
        assert_eq!(grpc_code(b"0"), "OK");
        assert_eq!(grpc_code(b"14"), "UNAVAILABLE");
        assert_eq!(grpc_code(b"16"), "UNAUTHENTICATED");
        assert_eq!(grpc_code(b"17"), "UNKNOWN");
        assert_eq!(grpc_code(b"x"), "UNKNOWN");
        assert_eq!(service(None), "other");
    }
}
