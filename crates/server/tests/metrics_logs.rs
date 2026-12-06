//! OTLP metrics and logs: `POST /v1/metrics`, `POST /v1/logs` and their gRPC services. Magpie stores traces only. An
//! app whose SDK also sends metrics or logs (OpenLIT sends metrics by default; Claude Code sends its events as logs)
//! got 404 / UNIMPLEMENTED, and the OpenTelemetry Python SDK logs "Failed to export metrics batch code: 404" at every
//! export (seen 2026-12-06). Now the server answers with the OTLP partial success: 200 / OK, every data point or log
//! record counted as rejected, and a message that says why. Nothing is stored. The keys, the tenants, the body limit
//! and the places of writes are those of `/v1/traces` (the places: `busy.rs`).

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::Command;
use std::time::{Duration, Instant};

use opentelemetry_proto::tonic::collector::logs::v1::logs_service_client::LogsServiceClient;
use opentelemetry_proto::tonic::collector::logs::v1::{ExportLogsServiceRequest, ExportLogsServiceResponse};
use opentelemetry_proto::tonic::collector::metrics::v1::metrics_service_client::MetricsServiceClient;
use opentelemetry_proto::tonic::collector::metrics::v1::{ExportMetricsServiceRequest, ExportMetricsServiceResponse};
use opentelemetry_proto::tonic::common::v1::{any_value, AnyValue, InstrumentationScope, KeyValue};
use opentelemetry_proto::tonic::logs::v1::{LogRecord, ResourceLogs, ScopeLogs};
use opentelemetry_proto::tonic::metrics::v1::{
    metric, number_data_point, ExponentialHistogram, ExponentialHistogramDataPoint, Gauge, Histogram, HistogramDataPoint, Metric, NumberDataPoint, ResourceMetrics, ScopeMetrics,
    Sum, Summary, SummaryDataPoint,
};
use opentelemetry_proto::tonic::resource::v1::Resource;
use prost::Message;
use serde_json::Value;

/// The data points of `metrics()`: 2 + 3 + 1 + 2 + 1, in two resources and three scopes, with one metric with no data.
const DATA_POINTS: i64 = 9;
/// The log records of `logs()`.
const LOG_RECORDS: i64 = 3;
const PROTOBUF: &str = "content-type: application/x-protobuf\r\n";
const JSON: &str = "content-type: application/json\r\n";

fn attrs() -> Vec<KeyValue> {
    vec![KeyValue { key: "service.name".into(), value: Some(AnyValue { value: Some(any_value::Value::StringValue("agent".into())) }), ..Default::default() }]
}

fn metrics() -> ExportMetricsServiceRequest {
    let number = |v: f64| NumberDataPoint { attributes: attrs(), time_unix_nano: 1, value: Some(number_data_point::Value::AsDouble(v)), ..Default::default() };
    let metric = |name: &str, data: metric::Data| Metric { name: name.into(), data: Some(data), ..Default::default() };
    let histogram = HistogramDataPoint { attributes: attrs(), count: 2, bucket_counts: vec![1, 1], explicit_bounds: vec![0.5], ..Default::default() };
    ExportMetricsServiceRequest {
        resource_metrics: vec![
            ResourceMetrics {
                resource: Some(Resource { attributes: attrs(), ..Default::default() }),
                scope_metrics: vec![
                    ScopeMetrics {
                        scope: Some(InstrumentationScope { name: "openlit".into(), ..Default::default() }),
                        metrics: vec![
                            metric("gen_ai.client.token.usage", metric::Data::Gauge(Gauge { data_points: vec![number(1.0), number(2.0)] })),
                            metric("gen_ai.requests", metric::Data::Sum(Sum { data_points: vec![number(1.0), number(2.0), number(3.0)], aggregation_temporality: 2, is_monotonic: true })),
                        ],
                        ..Default::default()
                    },
                    ScopeMetrics {
                        metrics: vec![
                            metric("gen_ai.client.operation.duration", metric::Data::Histogram(Histogram { data_points: vec![histogram], aggregation_temporality: 2 })),
                            metric("size", metric::Data::ExponentialHistogram(ExponentialHistogram { data_points: vec![ExponentialHistogramDataPoint { count: 1, ..Default::default() }; 2], aggregation_temporality: 2 })),
                        ],
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
            ResourceMetrics {
                scope_metrics: vec![ScopeMetrics {
                    metrics: vec![metric("old", metric::Data::Summary(Summary { data_points: vec![SummaryDataPoint { count: 1, ..Default::default() }] })), Metric { name: "no data".into(), ..Default::default() }],
                    ..Default::default()
                }],
                ..Default::default()
            },
        ],
    }
}

fn logs() -> ExportLogsServiceRequest {
    let record = |body: &str| LogRecord { time_unix_nano: 1, severity_text: "INFO".into(), body: Some(AnyValue { value: Some(any_value::Value::StringValue(body.into())) }), attributes: attrs(), ..Default::default() };
    ExportLogsServiceRequest {
        resource_logs: vec![
            ResourceLogs {
                resource: Some(Resource { attributes: attrs(), ..Default::default() }),
                scope_logs: vec![ScopeLogs { log_records: vec![record("claude_code.user_prompt"), record("claude_code.api_request")], ..Default::default() }, ScopeLogs::default()],
                ..Default::default()
            },
            ResourceLogs { scope_logs: vec![ScopeLogs { log_records: vec![record("one more")], ..Default::default() }], ..Default::default() },
        ],
    }
}

fn gzip(b: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(b).unwrap();
    e.finish().unwrap()
}

/// One HTTP/1.1 POST; `headers`: lines that each end with `\r\n`. The status, the head (lower case) and the body.
fn post(port: u16, path: &str, headers: &str, body: &[u8]) -> (u16, String, Vec<u8>) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let head = format!("POST {path} HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-length: {}\r\nconnection: close\r\n{headers}\r\n", body.len());
    s.write_all(head.as_bytes()).unwrap();
    s.write_all(body).unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).unwrap();
    let end = out.windows(4).position(|w| w == b"\r\n\r\n").expect("an answer");
    let head = String::from_utf8_lossy(&out[..end]).to_ascii_lowercase();
    let status = head.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap();
    (status, head, out[end + 4..].to_vec())
}

/// The partial success of a 200 to an OTLP/HTTP export with protobuf: the rejected count and the message.
fn protobuf_answer(path: &str, (status, head, body): (u16, String, Vec<u8>)) -> (i64, String) {
    assert_eq!(status, 200, "{path}: {head} {}", String::from_utf8_lossy(&body));
    assert!(head.contains("content-type: application/x-protobuf"), "{head}");
    let p = if path == "/v1/metrics" {
        ExportMetricsServiceResponse::decode(&body[..]).unwrap().partial_success.map(|p| (p.rejected_data_points, p.error_message))
    } else {
        ExportLogsServiceResponse::decode(&body[..]).unwrap().partial_success.map(|p| (p.rejected_log_records, p.error_message))
    };
    p.expect("a partial success")
}

/// The same for OTLP/JSON: 64-bit integers are strings in proto3 JSON.
fn json_answer(path: &str, (status, head, body): (u16, String, Vec<u8>)) -> (i64, String) {
    assert_eq!(status, 200, "{path}: {head} {}", String::from_utf8_lossy(&body));
    assert!(head.contains("content-type: application/json"), "{head}");
    let v: Value = serde_json::from_slice(&body).unwrap();
    let field = if path == "/v1/metrics" { "rejectedDataPoints" } else { "rejectedLogRecords" };
    let n = v["partialSuccess"][field].as_str().unwrap_or_else(|| panic!("{v}")).parse().unwrap();
    (n, v["partialSuccess"]["errorMessage"].as_str().unwrap().to_owned())
}

fn says_traces_only(m: &str) {
    assert!(m.contains("Magpie stores traces only") && m.contains("not stored"), "{m}");
}

/// A gRPC export of metrics or logs, with `metadata` (`authorization`, `x-magpie-tenant`). Ok: the rejected count and
/// the message of its partial success.
async fn grpc(port: u16, which: &str, metadata: &[(&'static str, &str)], gzip: bool) -> Result<(i64, String), tonic::Status> {
    let url = format!("http://127.0.0.1:{port}");
    fn with<T>(mut r: tonic::Request<T>, metadata: &[(&'static str, &str)]) -> tonic::Request<T> {
        for (k, v) in metadata {
            r.metadata_mut().insert(*k, v.parse().unwrap());
        }
        r
    }
    if which == "metrics" {
        let mut c = MetricsServiceClient::connect(url).await.unwrap();
        if gzip {
            c = c.send_compressed(tonic::codec::CompressionEncoding::Gzip);
        }
        let p = c.export(with(tonic::Request::new(metrics()), metadata)).await?.into_inner().partial_success.expect("a partial success");
        Ok((p.rejected_data_points, p.error_message))
    } else {
        let mut c = LogsServiceClient::connect(url).await.unwrap();
        if gzip {
            c = c.send_compressed(tonic::codec::CompressionEncoding::Gzip);
        }
        let p = c.export(with(tonic::Request::new(logs()), metadata)).await?.into_inner().partial_success.expect("a partial success");
        Ok((p.rejected_log_records, p.error_message))
    }
}

fn server(extra: Vec<String>) -> common::Started {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
    cmd.args(["--durability", "none", "--no-ui"]).args(extra);
    common::start(cmd)
}

/// Stops the server (SIGINT) and returns all it wrote to stderr.
fn stop(mut s: common::Started) -> String {
    let _ = Command::new("kill").args(["-INT", &s.child.id().to_string()]).status();
    let t = Instant::now();
    while matches!(s.child.try_wait(), Ok(None)) && t.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = s.child.kill();
    let _ = s.child.wait();
    s.err.join().unwrap()
}

/// The traces of the store (the query API): none must come from metrics or logs.
fn traces(port: u16) -> u64 {
    let (status, _, body) = post(port, "/v1/traces/find", JSON, br#"{"limit": 5}"#);
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    serde_json::from_slice::<Value>(&body).unwrap()["count"].as_u64().unwrap()
}

/// Metrics and logs over OTLP/HTTP (protobuf, JSON, gzip) and OTLP/gRPC (also gzip): 200 / OK, each data point and
/// log record counted as rejected, a message that says Magpie stores traces only, and nothing in the store. A body
/// that is not a request is a 400, as on `/v1/traces`. The server says it once on its stderr, per signal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn metrics_and_logs_are_answered_as_rejected_and_never_stored() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    let s = tokio::task::spawn_blocking(move || server(vec!["--dir".into(), store.display().to_string()])).await.unwrap();
    let (http, grpc_port) = (s.http, s.grpc);

    tokio::task::spawn_blocking(move || {
        for (path, pb, json, n) in [
            ("/v1/metrics", metrics().encode_to_vec(), serde_json::to_vec(&metrics()).unwrap(), DATA_POINTS),
            ("/v1/logs", logs().encode_to_vec(), serde_json::to_vec(&logs()).unwrap(), LOG_RECORDS),
        ] {
            let (rejected, m) = protobuf_answer(path, post(http, path, PROTOBUF, &pb));
            assert_eq!(rejected, n, "{path} protobuf");
            says_traces_only(&m);
            let (rejected, m) = json_answer(path, post(http, path, JSON, &json));
            assert_eq!(rejected, n, "{path} JSON");
            says_traces_only(&m);
            let gz = format!("{PROTOBUF}content-encoding: gzip\r\n");
            assert_eq!(protobuf_answer(path, post(http, path, &gz, &gzip(&pb))).0, n, "{path} gzip");
            // An empty request: nothing to reject, and still the message.
            let (rejected, m) = protobuf_answer(path, post(http, path, PROTOBUF, b""));
            assert_eq!(rejected, 0);
            says_traces_only(&m);
            // Not a request: 400, as on /v1/traces; another content type: 415.
            assert_eq!(post(http, path, PROTOBUF, &[0x0a, 0xff, 0xff]).0, 400, "{path}: cut short");
            assert_eq!(post(http, path, JSON, b"{\"resource").0, 400, "{path}: bad JSON");
            assert_eq!(post(http, path, "content-type: text/plain\r\n", b"x").0, 415, "{path}");
        }
        // OTLP/JSON as the spec writes it, by hand: 64-bit integers as strings, the oneof by its name.
        let body = br#"{"resourceMetrics":[{"scopeMetrics":[{"metrics":[{"name":"m","unit":"1","sum":{"aggregationTemporality":2,"isMonotonic":true,"dataPoints":[{"asInt":"1","timeUnixNano":"1"},{"asInt":"2"}]}},{"name":"h","histogram":{"dataPoints":[{"count":"3","bucketCounts":["1","2"],"explicitBounds":[1.5]}]}}]}]}]}"#;
        assert_eq!(json_answer("/v1/metrics", post(http, "/v1/metrics", JSON, body)).0, 3);
        let body = br#"{"resourceLogs":[{"resource":{"attributes":[{"key":"service.name","value":{"stringValue":"claude-code"}}]},"scopeLogs":[{"scope":{"name":"com.anthropic.claude_code.events"},"logRecords":[{"timeUnixNano":"1","body":{"stringValue":"claude_code.tool_result"}},{"body":{"stringValue":"x"}}]}]}]}"#;
        assert_eq!(json_answer("/v1/logs", post(http, "/v1/logs", JSON, body)).0, 2);
    })
    .await
    .unwrap();

    for which in ["metrics", "logs"] {
        let n = if which == "metrics" { DATA_POINTS } else { LOG_RECORDS };
        for gz in [false, true] {
            let (rejected, m) = grpc(grpc_port, which, &[], gz).await.unwrap_or_else(|s| panic!("gRPC {which}: {:?} {}", s.code(), s.message()));
            assert_eq!(rejected, n, "gRPC {which}");
            says_traces_only(&m);
        }
    }

    let err = tokio::task::spawn_blocking(move || {
        assert_eq!(traces(http), 0, "metrics or logs became traces");
        stop(s)
    })
    .await
    .unwrap();
    let said = |what: &str| err.lines().filter(|l| l.contains("stores traces only") && l.contains(what)).count();
    assert_eq!((said("OTLP metrics"), said("OTLP logs")), (1, 1), "one line per signal:\n{err}");
}

/// A new API key with `rights`: the line of the key file and the key.
fn keygen(rights: &str) -> (String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_magpie-server")).args(["keygen", "--rights", rights]).output().unwrap();
    assert!(out.status.success());
    (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap().to_owned())
}

/// With keys, as on `/v1/traces`: no key is 401 (`WWW-Authenticate`; gRPC UNAUTHENTICATED), a key with only the read
/// right is 403 (PERMISSION_DENIED), a key with the write right gets the answer. A body over `--max-body-bytes` is 413
/// (RESOURCE_EXHAUSTED).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keys_and_the_body_limit_hold_for_metrics_and_logs() {
    let dir = tempfile::tempdir().unwrap();
    let (w_line, w) = keygen("write");
    let (r_line, r) = keygen("read");
    let keys = dir.path().join("keys.jsonl");
    std::fs::write(&keys, format!("{w_line}{r_line}")).unwrap();
    let store = dir.path().join("store");
    let args = ["--dir", store.to_str().unwrap(), "--auth", "keys", "--keys-file", keys.to_str().unwrap(), "--max-body-bytes", "100000"].map(str::to_owned).to_vec();
    let s = tokio::task::spawn_blocking(move || server(args)).await.unwrap();
    let (http, grpc_port) = (s.http, s.grpc);
    let (bearer_w, bearer_r) = (format!("Bearer {w}"), format!("Bearer {r}"));

    let (bw, br) = (bearer_w.clone(), bearer_r.clone());
    tokio::task::spawn_blocking(move || {
        for (path, pb, n) in [("/v1/metrics", metrics().encode_to_vec(), DATA_POINTS), ("/v1/logs", logs().encode_to_vec(), LOG_RECORDS)] {
            let (status, head, _) = post(http, path, PROTOBUF, &pb);
            assert_eq!(status, 401, "{path} with no key");
            assert!(head.contains("www-authenticate: bearer"), "{head}");
            assert_eq!(post(http, path, &format!("{PROTOBUF}authorization: {br}\r\n"), &pb).0, 403, "{path} with a read key");
            assert_eq!(protobuf_answer(path, post(http, path, &format!("{PROTOBUF}authorization: {bw}\r\n"), &pb)).0, n, "{path} with a write key");
            assert_eq!(post(http, path, &format!("{PROTOBUF}authorization: {bw}\r\n"), &vec![0u8; 200_000]).0, 413, "{path} over the body limit");
        }
    })
    .await
    .unwrap();

    for which in ["metrics", "logs"] {
        let code = |r: Result<(i64, String), tonic::Status>| r.map(|(n, _)| n).map_err(|s| s.code());
        assert_eq!(code(grpc(grpc_port, which, &[], false).await), Err(tonic::Code::Unauthenticated), "gRPC {which}, no key");
        assert_eq!(code(grpc(grpc_port, which, &[("authorization", &bearer_r)], false).await), Err(tonic::Code::PermissionDenied), "gRPC {which}, a read key");
        let n = if which == "metrics" { DATA_POINTS } else { LOG_RECORDS };
        assert_eq!(code(grpc(grpc_port, which, &[("authorization", &bearer_w)], false).await), Ok(n), "gRPC {which}, a write key");
    }
    // Over the body limit on gRPC: a message of 200,000 bytes.
    let big = ExportLogsServiceRequest { resource_logs: vec![ResourceLogs { scope_logs: vec![ScopeLogs { log_records: vec![LogRecord { body: Some(AnyValue { value: Some(any_value::Value::StringValue("x".repeat(200_000))) }), ..Default::default() }], ..Default::default() }], ..Default::default() }] };
    let mut c = LogsServiceClient::connect(format!("http://127.0.0.1:{grpc_port}")).await.unwrap();
    let mut req = tonic::Request::new(big);
    req.metadata_mut().insert("authorization", bearer_w.parse().unwrap());
    assert_eq!(c.export(req).await.unwrap_err().code(), tonic::Code::ResourceExhausted);
    tokio::task::spawn_blocking(move || drop(stop(s))).await.unwrap();
}

/// Tenants with a trusted header, as on `/v1/traces`: the header is required and must be a tenant id (400). A
/// tenant that sends only metrics or logs gets no store: nothing is written for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tenants_hold_for_metrics_and_logs_and_get_no_store() {
    let dir = tempfile::tempdir().unwrap();
    let tenants = dir.path().join("tenants");
    let args = vec!["--tenants-dir".into(), tenants.display().to_string(), "--auth".into(), "trusted-header".into()];
    let s = tokio::task::spawn_blocking(move || server(args)).await.unwrap();
    let (http, grpc_port) = (s.http, s.grpc);
    tokio::task::spawn_blocking(move || {
        for (path, pb, n) in [("/v1/metrics", metrics().encode_to_vec(), DATA_POINTS), ("/v1/logs", logs().encode_to_vec(), LOG_RECORDS)] {
            assert_eq!(post(http, path, PROTOBUF, &pb).0, 400, "{path} with no tenant");
            assert_eq!(post(http, path, &format!("{PROTOBUF}x-magpie-tenant: Acme\r\n"), &pb).0, 400, "{path} with a bad tenant id");
            assert_eq!(protobuf_answer(path, post(http, path, &format!("{PROTOBUF}x-magpie-tenant: acme\r\n"), &pb)).0, n, "{path}");
        }
    })
    .await
    .unwrap();
    for which in ["metrics", "logs"] {
        assert_eq!(grpc(grpc_port, which, &[], false).await.unwrap_err().code(), tonic::Code::InvalidArgument, "gRPC {which} with no tenant");
        assert_eq!(grpc(grpc_port, which, &[("x-magpie-tenant", "Acme")], false).await.unwrap_err().code(), tonic::Code::InvalidArgument, "gRPC {which}, bad id");
        assert!(grpc(grpc_port, which, &[("x-magpie-tenant", "acme")], false).await.is_ok(), "gRPC {which}");
    }
    tokio::task::spawn_blocking(move || drop(stop(s))).await.unwrap();
    assert!(!tenants.join("acme").exists(), "a store was made for a tenant that sent no trace");
}
