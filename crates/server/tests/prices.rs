//! Cost that is right by default (ANU-101): the price table in the box, a model name with a date or a cloud prefix,
//! a tool's own cost in the sums of a trace and of a user, and a `--prices` file that is read again while the
//! server runs. Before ANU-101 each of these gave no cost.

mod common;

use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use magpiedb::{Durability, Options, Store};
use magpie_server::Server;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{any_value::Value as Av, AnyValue, KeyValue};
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span};
use prost::Message;
use serde_json::{json, Value};
use tower::ServiceExt;

const T0: u64 = 1_796_860_800_000_000_000; // 2026-12-10, ns

fn kv(k: &str, v: Value) -> KeyValue {
    let value = match v {
        Value::String(s) => Av::StringValue(s),
        Value::Number(n) if n.is_i64() => Av::IntValue(n.as_i64().unwrap()),
        Value::Number(n) => Av::DoubleValue(n.as_f64().unwrap()),
        other => panic!("test helper: {other}"),
    };
    KeyValue { key: k.into(), value: Some(AnyValue { value: Some(value) }), ..Default::default() }
}

fn span(trace: u8, id: u8, parent: Option<u8>, name: &str, attributes: &[(&str, Value)]) -> Span {
    Span {
        trace_id: vec![trace; 16],
        span_id: vec![id; 8],
        parent_span_id: parent.map_or(vec![], |p| vec![p; 8]),
        name: name.into(),
        kind: 3,
        start_time_unix_nano: T0 + u64::from(id) * 1_000_000,
        end_time_unix_nano: T0 + (u64::from(id) + 100) * 1_000_000,
        attributes: attributes.iter().map(|(k, v)| kv(k, v.clone())).collect(),
        ..Default::default()
    }
}

fn request(spans: Vec<Span>) -> Vec<u8> {
    ExportTraceServiceRequest { resource_spans: vec![ResourceSpans { scope_spans: vec![ScopeSpans { spans, ..Default::default() }], ..Default::default() }] }.encode_to_vec()
}

/// A model call of `model` with 1,000 input and 1,000 output tokens, for user `user`.
fn call(trace: u8, id: u8, model: &str, user: &str) -> Span {
    span(
        trace,
        id,
        Some(1),
        "chat",
        &[
            ("gen_ai.operation.name", json!("chat")),
            ("gen_ai.request.model", json!(model)),
            ("gen_ai.usage.input_tokens", json!(1000)),
            ("gen_ai.usage.output_tokens", json!(1000)),
            ("user.id", json!(user)),
        ],
    )
}

#[tokio::test]
async fn the_table_in_the_box_prices_dated_names_and_a_tool_adds_its_own_cost() {
    let dir = tempfile::tempdir().unwrap();
    // The store has no table: the server prices (pricing.rs). A server made in a test has the table in the box.
    let store = Arc::new(Store::open(dir.path().join("s"), Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap());
    let app = Server::new(store.clone(), 1 << 20).http();
    let spans = vec![
        // The agent reports the sum of its calls: not taken (it would count twice).
        span(1, 1, None, "invoke_agent", &[("gen_ai.operation.name", json!("invoke_agent")), ("gen_ai.usage.cost", json!(9.0)), ("user.id", json!("ana"))]),
        // claude-sonnet-4-5: $3 / $15 per million tokens (prices/default.json, read 2026-12-10).
        call(1, 2, "claude-sonnet-4-5-20250929", "ana"),
        call(1, 3, "us.anthropic.claude-sonnet-4-5-20250929-v1:0", "ana"),
        // A tool with its own cost, in the attribute of the GenAI convention; a paid service with Magpie's.
        span(1, 4, Some(1), "execute_tool search", &[("gen_ai.operation.name", json!("execute_tool")), ("gen_ai.usage.cost", json!(0.002)), ("user.id", json!("ana"))]),
        span(1, 5, Some(1), "GET maps", &[("magpie.cost", json!(0.25)), ("user.id", json!("ana"))]),
        // A model with no price: no cost, never a guess.
        call(2, 6, "made-up-model-9", "bo"),
    ];
    let post = Request::post("/v1/traces").header("content-type", "application/x-protobuf").body(Body::from(request(spans))).unwrap();
    assert_eq!(app.clone().oneshot(post).await.unwrap().status(), StatusCode::OK);
    store.commit().unwrap();
    let call_api = |path: String, body: Option<Value>| {
        let req = Request::builder().method(if body.is_some() { "POST" } else { "GET" }).uri(path).header("content-type", "application/json");
        let req = req.body(body.map_or(Body::empty(), |b| Body::from(b.to_string()))).unwrap();
        let app = app.clone();
        async move {
            let resp = app.oneshot(req).await.unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            serde_json::from_slice::<Value>(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap()
        }
    };
    let got = call_api(format!("/v1/traces/{}", "01".repeat(16)), None).await;
    let by = |id: u8| got["spans"].as_array().unwrap().iter().find(|s| s["spanId"] == format!("{id:02x}").repeat(8)).unwrap().clone();
    for id in [2, 3] {
        let s = by(id);
        assert_eq!((&s["inputCost"], &s["outputCost"], &s["cost"], &s["costComputed"]), (&json!(0.003), &json!(0.015), &json!(0.018), &json!(true)), "{s}");
        assert!(s["model"].as_str().unwrap().contains("20250929"), "the span keeps its own model name");
    }
    assert_eq!((&by(4)["cost"], by(4)["attributes"].get("gen_ai.usage.cost")), (&json!(0.002), None));
    assert_eq!((&by(5)["cost"], by(5)["attributes"].get("magpie.cost")), (&json!(0.25), None));
    assert_eq!((&by(1)["cost"], &by(1)["attributes"]["gen_ai.usage.cost"]), (&Value::Null, &json!(9.0)), "an agent span keeps no own cost");
    // The sums: per trace, and per user (0.018 + 0.018 + 0.002 + 0.25 = 0.288 dollars).
    let find = call_api("/v1/traces/find".into(), Some(json!({"filter": {"traceId": "01".repeat(16)}}))).await;
    assert_eq!((&find["traces"][0]["costNanos"], &find["traces"][0]["costUsd"]), (&json!(288_000_000), &json!(0.288)));
    let per_user = call_api("/v1/aggregate".into(), Some(json!({"groupBy": {"field": "userId"}, "metrics": ["costNanos"]}))).await;
    assert_eq!(per_user["rows"], json!([{"key": "ana", "count": 5, "sums": [288_000_000]}, {"key": "bo", "count": 1, "sums": [0]}]));
    let other = call_api(format!("/v1/traces/{}", "02".repeat(16)), None).await;
    assert_eq!(other["spans"][0]["cost"], Value::Null, "a model that no table has gets no cost");
    drop(app);
    Arc::try_unwrap(store).ok().unwrap().close().unwrap();
}

fn server() -> Command {
    Command::new(env!("CARGO_BIN_EXE_magpie-server"))
}

/// The cost of the model call of trace `n`, once the server has it (it commits about once a second).
async fn cost_of(client: &reqwest::Client, http: u16, n: u8) -> Value {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let r = client.get(format!("http://127.0.0.1:{http}/v1/traces/{}", format!("{n:02x}").repeat(16))).send().await.unwrap();
        if r.status() == 200 {
            let v: Value = serde_json::from_str(&r.text().await.unwrap()).unwrap();
            return v["spans"][0]["cost"].clone();
        }
        assert!(Instant::now() < deadline, "trace {n} not found");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn a_price_file_is_read_again_while_the_server_runs() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("prices.json");
    std::fs::write(&file, r#"{"perMillionTokens": {"my-model": {"input": 1, "output": 2}}}"#).unwrap();
    let mut cmd = server();
    cmd.args(["--dir", dir.path().join("s").to_str().unwrap(), "--durability", "none", "--no-ui", "--prices", file.to_str().unwrap()]);
    let started = common::start(cmd);
    let prices = common::row(&started.line, "Prices").unwrap_or_default();
    assert!(prices.contains(" models (the table in the box and ") && prices.ends_with("prices.json, read again when it changes)"), "{}", started.line);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let send = |n: u8| {
        let client = client.clone();
        let http = started.http;
        async move {
            let body = request(vec![{
                let mut s = call(n, 2, "my-model-2026-01-01", "ana");
                s.parent_span_id.clear();
                s.attributes.push(kv("gen_ai.prompt", json!("refund please")));
                s
            }]);
            let r = client.post(format!("http://127.0.0.1:{http}/v1/traces")).header("content-type", "application/x-protobuf").body(body).send().await.unwrap();
            assert_eq!(r.status(), 200);
        }
    };
    // $1 + $2 per million tokens, 1,000 of each: 0.003 dollars.
    send(1).await;
    assert_eq!(cost_of(&client, started.http, 1).await, json!(0.003));
    // A half-written file: logged, the prices from before stay.
    std::fs::write(&file, r#"{"perMillionTokens": {"my-model": {"inp"#).unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    send(2).await;
    assert_eq!(cost_of(&client, started.http, 2).await, json!(0.003));
    // New prices: within a few seconds, with no restart. Each try is a new trace.
    std::fs::write(&file, r#"{"perMillionTokens": {"my-model": {"input": 10, "output": 20}}}"#).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut n = 3;
    loop {
        send(n).await;
        if cost_of(&client, started.http, n).await == json!(0.03) {
            break;
        }
        assert!(Instant::now() < deadline, "the new prices were not taken");
        n += 1;
    }
    // `magpie-server query`: the search syntax of the viewer against the running server.
    let out = server().args(["query", "--url", &format!("http://127.0.0.1:{}", started.http), "--from", "2026-12-01", "refund"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text} {}", String::from_utf8_lossy(&out.stderr));
    assert!(text.contains("2026-12-10T00:00:00.002Z") && text.contains("$0.030000") && text.contains(&format!("of {n} matching traces")), "{text}");
    let out = server().args(["query", "--url", &format!("http://127.0.0.1:{}", started.http), "--from", "next week", "x"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", String::from_utf8_lossy(&out.stderr));
    let mut child = started.child;
    assert!(Command::new("kill").args(["-TERM", &child.id().to_string()]).status().unwrap().success());
    assert!(child.wait().unwrap().success());
    let err = started.err.join().unwrap();
    assert!(err.contains("prices.json") && err.contains("The prices from before stay in use") && err.contains("price file changed"), "{err}");
}

#[test]
fn the_start_message_names_the_prices_only_when_they_are_not_the_table_in_the_box() {
    let dir = tempfile::tempdir().unwrap();
    for (flag, want) in [(None, None), (Some("--no-builtin-prices"), Some("no price table: only the cost that a span brings"))] {
        let mut cmd = server();
        cmd.args(["--dir", dir.path().join(format!("s{}", flag.is_some())).to_str().unwrap(), "--durability", "none", "--no-ui"]);
        if let Some(f) = flag {
            cmd.arg(f);
        }
        let mut started = common::start(cmd);
        assert_eq!(common::row(&started.line, "Prices"), want, "{}", started.line);
        started.child.kill().unwrap();
        started.child.wait().unwrap();
    }
}

/// Old spans with tokens and no cost (a store from before, or a server with no table) get their cost when their
/// export is imported again: `import` prices as live ingest does (pricing.rs). The docs give this as the way to
/// price old spans (mapping-cost-masking.mdx, "Old spans").
#[test]
fn an_import_prices_old_spans_as_live_ingest_does() {
    let dir = tempfile::tempdir().unwrap();
    let line = |id: &str, model: &str| {
        json!({"traceId": "t1", "spanId": id, "kind": "model_generation", "startedAt": 1_796_860_800_000i64, "model": model, "inputTokens": 1000, "outputTokens": 1000}).to_string()
    };
    let file = dir.path().join("old.ndjson");
    std::fs::write(&file, format!("{}\n{}\n", line("a", "claude-sonnet-4-5-20250929"), line("b", "made-up-model-9"))).unwrap();
    for (flag, want) in [(None, Some(0.018)), (Some("--no-builtin-prices"), None)] {
        let store = dir.path().join(format!("s{}", flag.is_some()));
        let mut cmd = server();
        cmd.args(["import", "--dir", store.to_str().unwrap(), "--format", "magpie"]);
        if let Some(f) = flag {
            cmd.arg(f);
        }
        let out = cmd.arg(file.to_str().unwrap()).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let st = Store::open(&store, Options { read_only: true, ..Options::default() }).unwrap();
        let a = st.get_span("t1", "a").unwrap().unwrap();
        assert_eq!((a.cost, a.cost_computed), (want, want.is_some()), "{flag:?}");
        assert_eq!(st.get_span("t1", "b").unwrap().unwrap().cost, None);
    }
}
