//! `GET /metrics` (ANU-106, `src/metrics.rs`), on the real binary: the text parses as the Prometheus text format
//! 0.0.4 and the names follow its rules; the numbers move after a write and a query (HTTP and gRPC); who may read it
//! (no keys, keys, tenants, `--metrics-addr`); and no tenant id, key, trace id, path or text of a span is ever in it.
//!
//! `PROMTOOL=<path of promtool>` also runs Prometheus's own check (`promtool check metrics`) on every answer.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use opentelemetry_proto::tonic::collector::trace::v1::trace_service_client::TraceServiceClient;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span};

/// A started server, stopped (SIGINT, then SIGKILL after 30 s) when it is dropped, also when the test fails.
struct Server {
    s: Option<common::Started>,
    http: u16,
    grpc: u16,
    /// `--metrics-addr` 127.0.0.1:0, from the start line.
    metrics: Option<u16>,
}

impl Server {
    fn start(args: &[&str]) -> Server {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
        cmd.args(["--durability", "none", "--no-ui"]).args(args);
        let s = common::start(cmd);
        let metrics = s.line.split_once(" Metrics (no key): http://").map(|(_, rest)| {
            let addr = rest.split_once("/metrics").expect("the metrics address").0;
            addr.parse::<std::net::SocketAddr>().expect("an address").port()
        });
        Server { http: s.http, grpc: s.grpc, metrics, s: Some(s) }
    }

    /// Stops it: the exit code and all it wrote to stderr.
    fn stop(mut self) -> (bool, String) {
        let mut s = self.s.take().expect("running");
        let _ = Command::new("kill").args(["-INT", &s.child.id().to_string()]).status();
        let t = Instant::now();
        let status = loop {
            if let Ok(Some(st)) = s.child.try_wait() {
                break Some(st);
            }
            if t.elapsed() > Duration::from_secs(30) {
                break None;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let _ = s.child.kill();
        let _ = s.child.wait();
        (status.is_some_and(|st| st.success()), s.err.join().unwrap())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(s) = &mut self.s {
            let _ = s.child.kill();
            let _ = s.child.wait();
        }
    }
}

/// One HTTP/1.1 request with `connection: close`: the status, the head (lower case) and the body. `headers`: lines
/// that each end with `\r\n`; with no `host:` line, `host: 127.0.0.1` is sent.
fn request(port: u16, method: &str, path: &str, headers: &str, body: &str) -> (u16, String, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let host = if headers.to_ascii_lowercase().contains("host:") { "" } else { "host: 127.0.0.1\r\n" };
    let head = format!("{method} {path} HTTP/1.1\r\n{host}content-length: {}\r\nconnection: close\r\n{headers}\r\n", body.len());
    s.write_all(head.as_bytes()).unwrap();
    s.write_all(body.as_bytes()).unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).unwrap();
    let end = out.windows(4).position(|w| w == b"\r\n\r\n").expect("an answer");
    let head = String::from_utf8_lossy(&out[..end]).to_ascii_lowercase();
    let status = head.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap();
    (status, head, String::from_utf8_lossy(&out[end + 4..]).into_owned())
}

fn bearer(key: &str) -> String {
    format!("authorization: Bearer {key}\r\n")
}

/// `GET /metrics` that must answer 200 with the text format: the text, checked by `parse`.
fn scrape(port: u16, headers: &str) -> Exposition {
    let (status, head, body) = request(port, "GET", "/metrics", headers, "");
    assert_eq!(status, 200, "{head}\n{body}");
    assert!(head.contains("content-type: text/plain; version=0.0.4; charset=utf-8"), "{head}");
    promtool(&body);
    parse(&body)
}

/// `promtool check metrics` (Prometheus's parser and its lint) when `PROMTOOL` names it.
fn promtool(text: &str) {
    let Ok(bin) = std::env::var("PROMTOOL") else { return };
    let mut p = Command::new(bin).args(["check", "metrics"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("promtool");
    p.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    let out = p.wait_with_output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success() && said.trim().is_empty(), "promtool check metrics:\n{said}\n---\n{text}");
}

/// The text of one answer, read by the rules of the Prometheus text format 0.0.4 (each broken rule panics), and the
/// naming rules of Prometheus (`magpie_` prefix, base units at the end, `_total` for counters only).
struct Exposition {
    text: String,
    /// The type of each family.
    types: BTreeMap<String, String>,
    /// (name, labels) -> value.
    samples: BTreeMap<(String, BTreeMap<String, String>), f64>,
}

impl Exposition {
    /// The value of the sample `name` whose labels hold `labels`; the sum when more than one holds them.
    fn value(&self, name: &str, labels: &[(&str, &str)]) -> Option<f64> {
        let hits: Vec<f64> = self
            .samples
            .iter()
            .filter(|((n, l), _)| n == name && labels.iter().all(|(k, v)| l.get(*k).map(String::as_str) == Some(*v)))
            .map(|(_, v)| *v)
            .collect();
        (!hits.is_empty()).then(|| hits.iter().sum())
    }

    fn get(&self, name: &str, labels: &[(&str, &str)]) -> f64 {
        self.value(name, labels).unwrap_or_else(|| panic!("no {name} {labels:?} in:\n{}", self.text))
    }

    /// Every label value of every sample.
    fn label_values(&self) -> BTreeSet<String> {
        self.samples.keys().flat_map(|(_, l)| l.values().cloned()).collect()
    }
}

fn name_ok(n: &str) -> bool {
    n.starts_with(|c: char| c.is_ascii_lowercase() || c == '_') && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn parse(text: &str) -> Exposition {
    let mut e = Exposition { text: text.to_string(), types: BTreeMap::new(), samples: BTreeMap::new() };
    let mut helps = BTreeSet::new();
    let mut done = BTreeSet::new(); // families whose samples have ended: their lines must be one group
    let mut current = String::new();
    assert!(text.ends_with('\n'), "the text ends with a line feed");
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("# HELP ") {
            let (name, help) = rest.split_once(' ').expect("HELP name text");
            assert!(name_ok(name) && !help.is_empty() && helps.insert(name.to_string()), "HELP: {line}");
            continue;
        }
        if let Some(rest) = line.strip_prefix("# TYPE ") {
            let (name, kind) = rest.split_once(' ').expect("TYPE name type");
            assert!(helps.contains(name), "HELP before TYPE: {line}");
            assert!(["counter", "gauge", "histogram"].contains(&kind), "{line}");
            assert!(e.types.insert(name.into(), kind.into()).is_none(), "TYPE twice: {line}");
            if !current.is_empty() {
                done.insert(std::mem::take(&mut current));
            }
            continue;
        }
        assert!(!line.starts_with('#') && !line.is_empty(), "a line that is no sample: {line:?}");
        // name{labels} value
        let (name, rest) = match line.find(['{', ' ']) {
            Some(i) => line.split_at(i),
            None => panic!("{line}"),
        };
        assert!(name_ok(name), "name: {line}");
        let mut labels = BTreeMap::new();
        let mut rest = rest;
        if let Some(r) = rest.strip_prefix('{') {
            let mut chars = r.char_indices().peekable();
            let end = loop {
                // a label name, `=`, a quoted value; then `,` or `}`
                let start = chars.peek().map(|(i, _)| *i).expect("a label");
                let mut eq = None;
                for (i, c) in chars.by_ref() {
                    if c == '=' {
                        eq = Some(i);
                        break;
                    }
                }
                let eq = eq.expect("=");
                let lname = &r[start..eq];
                assert!(name_ok(lname) && !lname.starts_with("__"), "label name: {line}");
                assert_eq!(chars.next().map(|(_, c)| c), Some('"'), "{line}");
                let mut value = String::new();
                loop {
                    match chars.next().expect("a closed value").1 {
                        '\\' => match chars.next().expect("an escape").1 {
                            '\\' => value.push('\\'),
                            '"' => value.push('"'),
                            'n' => value.push('\n'),
                            c => panic!("escape \\{c}: {line}"),
                        },
                        '"' => break,
                        '\n' => panic!("{line}"),
                        c => value.push(c),
                    }
                }
                assert!(labels.insert(lname.to_string(), value).is_none(), "label twice: {line}");
                match chars.next().expect(", or }") {
                    (_, ',') => continue,
                    (i, '}') => break i,
                    (_, c) => panic!("{c}: {line}"),
                }
            };
            rest = &r[end + 1..];
        }
        let value = rest.strip_prefix(' ').expect("one space before the value");
        let v: f64 = match value {
            "+Inf" => f64::INFINITY,
            "-Inf" => f64::NEG_INFINITY,
            v => v.parse().unwrap_or_else(|_| panic!("value: {line}")),
        };
        assert!(!value.contains(' '), "no time stamps: {line}");
        // The family of the sample: its own name, or a histogram's name with `_bucket`, `_sum`, `_count`.
        let family = ["_bucket", "_sum", "_count"]
            .iter()
            .find_map(|s| name.strip_suffix(s).filter(|f| e.types.get(*f).map(String::as_str) == Some("histogram")))
            .unwrap_or(name);
        assert!(e.types.contains_key(family), "a sample before its TYPE: {line}");
        assert!(!done.contains(family), "the samples of a family are one group: {line}");
        current = family.to_string();
        if name.ends_with("_bucket") {
            assert!(labels.contains_key("le"), "{line}");
        }
        assert!(e.samples.insert((name.to_string(), labels), v).is_none(), "the same sample twice: {line}");
    }
    // Naming (https://prometheus.io/docs/practices/naming/).
    for (name, kind) in &e.types {
        assert!(name.starts_with("magpie_") || name == "process_start_time_seconds", "prefix: {name}");
        assert_eq!(kind == "counter", name.ends_with("_total"), "_total is for counters, and every counter has it: {name}");
        let base = name.strip_suffix("_total").unwrap_or(name);
        for unit in ["seconds", "bytes"] {
            if base.contains(unit) {
                assert!(base.ends_with(&format!("_{unit}")), "the unit comes last: {name}");
            }
        }
        for not_base in ["milliseconds", "_ms", "kilobytes", "_kb", "_mb", "minutes"] {
            assert!(!name.contains(not_base), "base units only: {name}");
        }
        if name.ends_with("_info") {
            assert_eq!(kind, "gauge", "{name}");
        }
    }
    // Histograms: per label set, the buckets go up, end at +Inf, and +Inf is the count.
    let mut series: BTreeMap<(String, BTreeMap<String, String>), Vec<(f64, f64)>> = BTreeMap::new();
    for ((name, labels), v) in &e.samples {
        if let Some(family) = name.strip_suffix("_bucket") {
            let mut l = labels.clone();
            let le = l.remove("le").unwrap();
            let le = if le == "+Inf" { f64::INFINITY } else { le.parse().unwrap() };
            series.entry((family.to_string(), l)).or_default().push((le, *v));
        }
    }
    for ((family, labels), mut buckets) in series {
        buckets.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        assert!(buckets.windows(2).all(|w| w[0].1 <= w[1].1), "{family} {labels:?}: the buckets go up");
        assert_eq!(buckets.last().unwrap().0, f64::INFINITY, "{family} {labels:?}");
        let count = e.samples.get(&(format!("{family}_count"), labels.clone())).copied();
        assert_eq!(count, Some(buckets.last().unwrap().1), "{family} {labels:?}: +Inf is the count");
        assert!(e.samples.contains_key(&(format!("{family}_sum"), labels)), "{family}: a sum");
    }
    e
}

const JSON: &str = "content-type: application/json\r\n";
/// A trace id and a word of a span that must never come out in the metrics.
const TRACE: &str = "5ec2e75ec2e75ec2e75ec2e75ec2e7aa";
const WORD: &str = "quokkawhisper";

fn otlp_json(trace: &str, word: &str) -> String {
    format!(
        r#"{{"resourceSpans":[{{"resource":{{"attributes":[{{"key":"service.name","value":{{"stringValue":"svc-{word}"}}}}]}},"scopeSpans":[{{"scope":{{"name":"t"}},"spans":[{{"traceId":"{trace}","spanId":"0102030405060708","name":"chat {word}","kind":3,"startTimeUnixNano":"1764000000000000000","endTimeUnixNano":"1764000001000000000","attributes":[{{"key":"input.value","value":{{"stringValue":"tell me about {word}"}}}}]}}]}}]}}]}}"#
    )
}

fn grpc_request() -> ExportTraceServiceRequest {
    let span = Span {
        trace_id: vec![0x7e; 16],
        span_id: vec![2; 8],
        name: format!("grpc {WORD}"),
        kind: 3,
        start_time_unix_nano: 1_764_000_000_000_000_000,
        end_time_unix_nano: 1_764_000_001_000_000_000,
        ..Default::default()
    };
    ExportTraceServiceRequest { resource_spans: vec![ResourceSpans { scope_spans: vec![ScopeSpans { spans: vec![span], ..Default::default() }], ..Default::default() }] }
}

/// What a store id, a key, a trace id, a raw path or a text of a span would look like: none may be in `text`.
fn holds_none_of(text: &str, secrets: &[&str]) {
    for s in secrets {
        assert!(!text.contains(s), "{s:?} is in the metrics:\n{text}");
    }
}

/// Waits until the scrape shows `want` for `name`.
fn wait_for(port: u16, headers: &str, name: &str, labels: &[(&str, &str)], want: f64) -> Exposition {
    let t = Instant::now();
    loop {
        let e = scrape(port, headers);
        if e.value(name, labels) == Some(want) {
            return e;
        }
        assert!(t.elapsed() < Duration::from_secs(30), "{name} {labels:?} is not {want}:\n{}", e.text);
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// One store, no keys: `/metrics` on the HTTP port is open (as every route of that port), and the same on
/// `--metrics-addr`. The text parses, the names follow the rules, and the numbers move: an OTLP/HTTP export, a gRPC
/// export, a query, a trace by id and a path no route takes are each counted by their route pattern and code, the
/// store counts its spans and traces, and the server stops clean with the metrics port open.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_store_counts_writes_and_queries_by_route() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store").display().to_string();
    let s = tokio::task::spawn_blocking(move || Server::start(&["--dir", &store, "--metrics-addr", "127.0.0.1:0"])).await.unwrap();
    let (http, grpc, mport) = (s.http, s.grpc, s.metrics.expect("the start line names the metrics address"));

    let first = tokio::task::spawn_blocking(move || scrape(http, "")).await.unwrap();
    assert_eq!(first.get("magpie_build_info", &[("version", env!("CARGO_PKG_VERSION"))]), 1.0);
    assert_eq!(first.get("magpie_health", &[("state", "ok")]), 1.0);
    assert_eq!(first.get("magpie_health", &[("state", "nearly_full")]), 0.0);
    assert_eq!(first.get("magpie_store_spans", &[]), 0.0);
    assert!(first.get("magpie_volume_size_bytes", &[]) > 0.0 && first.get("magpie_volume_free_bytes", &[]) > 0.0);
    assert!(first.get("process_start_time_seconds", &[]) > 1.7e9);
    assert_eq!(first.get("magpie_ingest_writes_running_limit", &[]), 16.0);
    assert_eq!(first.get("magpie_ingest_writes_waiting_limit", &[]), 64.0);
    assert_eq!(first.get("magpie_ingest_memory_limit_bytes", &[]), 512.0 * 1024.0 * 1024.0);
    assert!(first.get("magpie_threads", &[]) >= 1.0 && first.get("magpie_threads_per_store", &[]) == 8.0, "a tenant store holds 8 threads (ANU-51)");
    assert!(first.get("magpie_thread_limit", &[]) >= first.get("magpie_thread_limit_used", &[]));
    assert_eq!(first.value("magpie_tenant_stores_open", &[]), None, "one store: no tenant numbers");

    let body = otlp_json(TRACE, WORD);
    let (st, _, b) = tokio::task::spawn_blocking(move || request(http, "POST", "/v1/traces", JSON, &body)).await.unwrap();
    assert_eq!(st, 200, "{b}");
    let mut c = TraceServiceClient::connect(format!("http://127.0.0.1:{grpc}")).await.unwrap();
    c.export(grpc_request()).await.expect("a gRPC export");
    let e = tokio::task::spawn_blocking(move || {
        wait_for(mport, "", "magpie_store_spans", &[], 2.0);
        let (st, _, b) = request(http, "POST", "/v1/count", JSON, "{}");
        assert_eq!(st, 200, "{b}");
        let (st, _, b) = request(http, "GET", &format!("/v1/traces/{TRACE}"), "", "");
        assert_eq!(st, 200, "{b}");
        let (st, _, _) = request(http, "GET", "/no-route-here-quokka", "", "");
        assert_eq!(st, 404);
        scrape(mport, "")
    })
    .await
    .unwrap();
    assert_eq!(e.get("magpie_store_traces", &[]), 2.0);
    assert!(e.get("magpie_store_disk_bytes", &[]) > 0.0 && e.get("magpie_store_segments", &[]) >= 1.0);
    assert_eq!(e.get("magpie_store_refused_writes_total", &[]), 0.0);
    // The scrapes of the HTTP port are counted too; those of the metrics port are not.
    assert_eq!(e.get("magpie_http_requests_total", &[("route", "/v1/traces"), ("code", "200")]), 1.0);
    assert_eq!(e.get("magpie_http_requests_total", &[("route", "/v1/count"), ("code", "200")]), 1.0);
    assert_eq!(e.get("magpie_http_requests_total", &[("route", "/v1/traces/{id}"), ("code", "200")]), 1.0);
    assert_eq!(e.get("magpie_http_requests_total", &[("route", "other"), ("code", "404")]), 1.0);
    assert_eq!(e.get("magpie_http_requests_total", &[("route", "/metrics"), ("code", "200")]), 1.0);
    assert_eq!(e.get("magpie_http_request_duration_seconds_count", &[("route", "/v1/count"), ("class", "2xx")]), 1.0);
    assert_eq!(e.get("magpie_grpc_requests_total", &[("service", "traces"), ("code", "OK")]), 1.0);
    assert_eq!(e.get("magpie_grpc_request_duration_seconds_count", &[("service", "traces")]), 1.0);
    assert_eq!(e.get("magpie_ingest_writes_running", &[]), 0.0);
    // The route is the pattern, never the path; no text of a span.
    holds_none_of(&e.text, &[TRACE, WORD, "7e7e7e7e", "no-route-here", &dir.path().display().to_string()]);
    let routes: BTreeSet<String> = e.samples.keys().filter_map(|(_, l)| l.get("route").cloned()).collect();
    assert!(routes.iter().all(|r| r == "other" || r.starts_with('/')), "{routes:?}");

    // A gRPC export that the service refuses after the door (its status comes in the head of the answer, with no
    // message): a tenant named to a server with one store.
    let mut r = tonic::Request::new(grpc_request());
    r.metadata_mut().insert("x-magpie-tenant", "acme".parse().unwrap());
    assert_eq!(c.export(r).await.unwrap_err().code(), tonic::Code::InvalidArgument);
    let e = tokio::task::spawn_blocking(move || scrape(mport, "")).await.unwrap();
    assert_eq!(e.get("magpie_grpc_requests_total", &[("service", "traces"), ("code", "INVALID_ARGUMENT")]), 1.0);
    assert_eq!(e.get("magpie_grpc_requests_total", &[("service", "traces"), ("code", "OK")]), 1.0);
    holds_none_of(&e.text, &["acme"]);

    let (clean, log) = tokio::task::spawn_blocking(move || s.stop()).await.unwrap();
    assert!(clean && log.contains("store closed"), "{log}");
}

/// With keys and one store: `/metrics` on the HTTP port needs a key with the `read` right (401 without, 403 for a
/// key that may only write); `--metrics-addr` needs none. A refused export is counted by its code.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_keys_the_http_port_needs_a_read_key() {
    let dir = tempfile::tempdir().unwrap();
    let (read, read_line) = magpie_server::auth::new_key("default", "read").unwrap();
    let (write, write_line) = magpie_server::auth::new_key("default", "write").unwrap();
    let keys = dir.path().join("keys.jsonl");
    std::fs::write(&keys, format!("{read_line}\n{write_line}\n")).unwrap();
    let (store, keys) = (dir.path().join("store").display().to_string(), keys.display().to_string());
    let s = tokio::task::spawn_blocking(move || Server::start(&["--dir", &store, "--auth", "keys", "--keys-file", &keys, "--metrics-addr", "127.0.0.1:0"])).await.unwrap();
    let (http, grpc, mport) = (s.http, s.grpc, s.metrics.unwrap());
    let (r, w) = (read.clone(), write.clone());
    let e = tokio::task::spawn_blocking(move || {
        let (st, _, b) = request(http, "GET", "/metrics", "", "");
        assert_eq!(st, 401, "{b}");
        assert!(b.contains("an API key is required"), "{b}");
        let (st, _, b) = request(http, "GET", "/metrics", &bearer(&w), "");
        assert_eq!(st, 403, "{b}");
        let (st, _, b) = request(http, "GET", "/metrics", &bearer("mgp_not_a_key"), "");
        assert_eq!(st, 401, "{b}");
        let (st, _, b) = request(http, "POST", "/v1/traces", JSON, &otlp_json(TRACE, WORD));
        assert_eq!(st, 401, "{b}");
        let (st, _, b) = request(http, "POST", "/v1/traces", &format!("{JSON}{}", bearer(&w)), &otlp_json(TRACE, WORD));
        assert_eq!(st, 200, "{b}");
        scrape(http, &bearer(&r))
    })
    .await
    .unwrap();
    assert_eq!(e.get("magpie_http_requests_total", &[("route", "/metrics"), ("code", "401")]), 2.0);
    assert_eq!(e.get("magpie_http_requests_total", &[("route", "/metrics"), ("code", "403")]), 1.0);
    assert_eq!(e.get("magpie_http_requests_total", &[("route", "/v1/traces"), ("code", "401")]), 1.0);
    assert_eq!(e.get("magpie_http_requests_total", &[("route", "/v1/traces"), ("code", "200")]), 1.0);
    // A gRPC export with no key.
    let mut c = TraceServiceClient::connect(format!("http://127.0.0.1:{grpc}")).await.unwrap();
    assert_eq!(c.export(grpc_request()).await.unwrap_err().code(), tonic::Code::Unauthenticated);
    let e = tokio::task::spawn_blocking(move || scrape(mport, "")).await.unwrap();
    assert_eq!(e.get("magpie_grpc_requests_total", &[("service", "traces"), ("code", "UNAUTHENTICATED")]), 1.0);
    // The keys, and the hash of the key file.
    let hash = |line: &str| serde_json::from_str::<serde_json::Value>(line).unwrap()["sha256"].as_str().unwrap().to_string();
    holds_none_of(&e.text, &[&read, &write, &read[4..20], &hash(&read_line), &hash(&write_line), TRACE, WORD]);
    let (clean, log) = tokio::task::spawn_blocking(move || s.stop()).await.unwrap();
    assert!(clean, "{log}");
}

/// Tenants: the totals of every tenant are never on the HTTP port (403 also for a key that may read), only on
/// `--metrics-addr`, with no label per tenant: the open stores and their limit move, and no tenant id is in the text.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_tenants_the_totals_are_on_the_metrics_port_only() {
    let dir = tempfile::tempdir().unwrap();
    let tenants = ["zebra-alpha-tenant", "zebra-beta-tenant"];
    let (a, a_line) = magpie_server::auth::new_key(tenants[0], "read,write").unwrap();
    let (b, b_line) = magpie_server::auth::new_key(tenants[1], "read,write").unwrap();
    let keys = dir.path().join("keys.jsonl");
    std::fs::write(&keys, format!("{a_line}\n{b_line}\n")).unwrap();
    let (root, keys) = (dir.path().join("tenants").display().to_string(), keys.display().to_string());
    let s = tokio::task::spawn_blocking(move || {
        Server::start(&["--tenants-dir", &root, "--auth", "keys", "--keys-file", &keys, "--max-open-tenants", "7", "--metrics-addr", "127.0.0.1:0"])
    })
    .await
    .unwrap();
    let (http, mport) = (s.http, s.metrics.unwrap());
    let (ka, kb) = (a.clone(), b.clone());
    let e = tokio::task::spawn_blocking(move || {
        let (st, _, body) = request(http, "GET", "/metrics", &bearer(&ka), "");
        assert_eq!(st, 403, "{body}");
        assert!(body.contains("--metrics-addr"), "{body}");
        let zero = scrape(mport, "");
        assert_eq!(zero.get("magpie_tenant_stores_open", &[]), 0.0);
        assert_eq!(zero.get("magpie_tenant_stores_open_limit", &[]), 7.0);
        for (k, trace) in [(&ka, TRACE), (&kb, "5ec2e75ec2e75ec2e75ec2e75ec2e7bb")] {
            let (st, _, body) = request(http, "POST", "/v1/traces", &format!("{JSON}{}", bearer(k)), &otlp_json(trace, WORD));
            assert_eq!(st, 200, "{body}");
        }
        scrape(mport, "")
    })
    .await
    .unwrap();
    assert_eq!(e.get("magpie_tenant_stores_open", &[]), 2.0);
    assert_eq!(e.value("magpie_store_spans", &[]), None, "no numbers of one tenant's store");
    assert_eq!(e.get("magpie_http_requests_total", &[("route", "/v1/traces"), ("code", "200")]), 2.0);
    assert_eq!(e.get("magpie_http_requests_total", &[("route", "/metrics"), ("code", "403")]), 1.0);
    assert_eq!(e.get("magpie_health", &[("state", "ok")]), 1.0);
    holds_none_of(&e.text, &[tenants[0], tenants[1], "zebra", &a, &b, TRACE, WORD]);
    let labels = e.label_values();
    assert!(labels.iter().all(|v| !v.contains("zebra")), "{labels:?}");
    let (clean, log) = tokio::task::spawn_blocking(move || s.stop()).await.unwrap();
    assert!(clean, "{log}");
}

/// The metrics port on a loopback address answers only to `localhost`, IP addresses and `--allowed-host` (as the
/// HTTP port with no keys, D266): a page of a name rebound to 127.0.0.1 cannot read it. It serves `/metrics` alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_metrics_port_has_the_host_check_and_one_route() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store").display().to_string();
    let s = tokio::task::spawn_blocking(move || Server::start(&["--dir", &store, "--metrics-addr", "127.0.0.1:0", "--allowed-host", "magpie.example"])).await.unwrap();
    let mport = s.metrics.unwrap();
    tokio::task::spawn_blocking(move || {
        let (st, _, body) = request(mport, "GET", "/metrics", "host: rebind.example\r\n", "");
        assert_eq!(st, 403, "{body}");
        assert!(body.contains("HOST_NOT_ALLOWED"), "{body}");
        for host in ["localhost", "127.0.0.1", "magpie.example:9464"] {
            let (st, _, body) = request(mport, "GET", "/metrics", &format!("host: {host}\r\n"), "");
            assert_eq!(st, 200, "{host}: {body}");
        }
        assert_eq!(request(mport, "GET", "/v1/version", "", "").0, 404, "only /metrics");
        // No body: the server answers 404 without reading one and closes, and a body that arrives after the close
        // makes the system answer with a reset, which the client could read before the 404 (4 of 8 runs failed).
        assert_eq!(request(mport, "POST", "/v1/traces", JSON, "").0, 404, "only /metrics");
        assert_eq!(request(mport, "POST", "/metrics", "", "").0, 405);
    })
    .await
    .unwrap();
    let (clean, log) = tokio::task::spawn_blocking(move || s.stop()).await.unwrap();
    assert!(clean, "{log}");
}

/// A wrong `--metrics-addr` stops the start with the reason, as `--http-addr` does.
#[test]
fn a_metrics_address_that_is_no_address_stops_the_start() {
    let out = Command::new(env!("CARGO_BIN_EXE_magpie-server")).args(["--dir", "/nonexistent-never-made", "--metrics-addr", "localhost:9464"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("--metrics-addr") && err.contains("must be an IP address and a port"), "{err}");
}
