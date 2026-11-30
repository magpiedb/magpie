//! Usage through the server (ANU-43): OTLP spans with cached and reasoning tokens, a time to first token and a
//! cost; a price table from a file (`--prices`); then the JSON API. The prices are made up.

use std::sync::Arc;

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

const T0: u64 = 1_764_000_000_000_000_000; // ns

fn kv(k: &str, v: Value) -> KeyValue {
    let value = match v {
        Value::String(s) => Av::StringValue(s),
        Value::Number(n) if n.is_i64() => Av::IntValue(n.as_i64().unwrap()),
        Value::Number(n) => Av::DoubleValue(n.as_f64().unwrap()),
        other => panic!("test helper: {other}"),
    };
    KeyValue { key: k.into(), value: Some(AnyValue { value: Some(value) }), ..Default::default() }
}

/// Span `id` of trace 1, `at_ms` after T0, 2 s long.
fn span(id: u8, parent: Option<u8>, name: &str, at_ms: u64, attributes: &[(&str, Value)]) -> Span {
    Span {
        trace_id: vec![1; 16],
        span_id: vec![id; 8],
        parent_span_id: parent.map_or(vec![], |p| vec![p; 8]),
        name: name.into(),
        kind: 3,
        start_time_unix_nano: T0 + at_ms * 1_000_000,
        end_time_unix_nano: T0 + (at_ms + 2000) * 1_000_000,
        attributes: attributes.iter().map(|(k, v)| kv(k, v.clone())).collect(),
        ..Default::default()
    }
}

#[tokio::test]
async fn cost_from_a_price_file_and_usage_in_every_answer() {
    let dir = std::env::temp_dir().join(format!("magpie-server-test-usage-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // The file of `--prices`: dollars per million tokens. A bad file and a missing file are errors that name the file.
    let file = dir.join("prices.json");
    std::fs::write(&file, r#"{"perMillionTokens": {"made-up-large": {"input": 3, "output": 15, "cacheRead": 0.3, "cacheWrite": 3.75}}}"#).unwrap();
    let prices = magpie_server::prices(&file).unwrap();
    assert_eq!(prices.len(), 1);
    let bad = dir.join("bad.json");
    std::fs::write(&bad, r#"{"perMillionTokens": {"m": {"input": "cheap", "output": 1}}}"#).unwrap();
    assert!(magpie_server::prices(&bad).unwrap_err().contains("bad.json"));
    assert!(magpie_server::prices(&dir.join("none.json")).unwrap_err().contains("none.json"));

    let opts = Options { durability: Durability::None, commit_interval: None, prices: Some(prices), ..Options::default() };
    let store = Arc::new(Store::open(dir.join("store"), opts).unwrap());
    let app = Server::new(store.clone(), 1 << 20).http();
    let chat = |model: &str| vec![("gen_ai.operation.name", json!("chat")), ("gen_ai.request.model", json!(model))];
    let with = |mut base: Vec<(&'static str, Value)>, more: &[(&'static str, Value)]| {
        base.extend(more.iter().cloned());
        base
    };
    let spans = vec![
        // The agent span repeats the tokens of its calls: they are not taken, so it gets no cost.
        span(1, None, "invoke_agent support", 0, &[("gen_ai.operation.name", json!("invoke_agent")), ("gen_ai.request.model", json!("made-up-large")), ("gen_ai.usage.input_tokens", json!(2100))]),
        // In the table, no cost sent: computed. 1,000 input tokens of which 600 read from the cache and 100
        // written to it, 200 output tokens of which 64 reasoning; the first token 400 ms after its start.
        span(
            2,
            Some(1),
            "chat made-up-large",
            100,
            &with(
                chat("made-up-large"),
                &[
                    ("gen_ai.usage.input_tokens", json!(1000)),
                    ("gen_ai.usage.cache_read.input_tokens", json!(600)),
                    ("gen_ai.usage.cache_write.input_tokens", json!(100)),
                    ("gen_ai.usage.output_tokens", json!(200)),
                    ("gen_ai.usage.reasoning.output_tokens", json!(64)),
                    ("gen_ai.response.time_to_first_chunk", json!(0.4)),
                ],
            ),
        ),
        // In the table, but a cost was sent: it wins, nothing is computed.
        span(3, Some(1), "chat made-up-large", 600, &with(chat("made-up-large"), &[("gen_ai.usage.input_tokens", json!(1000)), ("gen_ai.usage.output_tokens", json!(100)), ("gen_ai.usage.cost", json!(0.5))])),
        // Not in the table: no cost. Never a guess.
        span(4, Some(1), "chat other-model", 900, &with(chat("other-model"), &[("gen_ai.usage.input_tokens", json!(100)), ("gen_ai.usage.output_tokens", json!(100)), ("gen_ai.response.time_to_first_chunk", json!(1.5))])),
    ];
    let req = ExportTraceServiceRequest { resource_spans: vec![ResourceSpans { scope_spans: vec![ScopeSpans { spans, ..Default::default() }], ..Default::default() }] };
    let post = Request::post("/v1/traces").header("content-type", "application/x-protobuf").body(Body::from(req.encode_to_vec())).unwrap();
    assert_eq!(app.clone().oneshot(post).await.unwrap().status(), StatusCode::OK);
    store.commit().unwrap();

    let call = |method: &str, path: String, body: Option<Value>| {
        let req = Request::builder().method(method).uri(path).header("content-type", "application/json");
        let req = req.body(body.map_or(Body::empty(), |b| Body::from(b.to_string()))).unwrap();
        let app = app.clone();
        async move {
            let resp = app.oneshot(req).await.unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            serde_json::from_slice::<Value>(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap()
        }
    };
    let trace = "01".repeat(16);
    let got = call("GET", format!("/v1/traces/{trace}"), None).await;
    let by_id = |id: u8| got["spans"].as_array().unwrap().iter().find(|s| s["spanId"] == format!("{id:02x}").repeat(8)).unwrap().clone();
    // Computed: input 300 x 3 + 600 x 0.3 + 100 x 3.75 = 1455 dollars per million tokens; output 200 x 15 = 3000.
    let computed = by_id(2);
    assert_eq!((&computed["inputCost"], &computed["outputCost"], &computed["cost"], &computed["costComputed"]), (&json!(0.001455), &json!(0.003), &json!(0.004455), &json!(true)));
    assert_eq!((&computed["cacheReadTokens"], &computed["cacheWriteTokens"], &computed["reasoningTokens"], &computed["timeToFirstTokenMs"]), (&json!(600), &json!(100), &json!(64), &json!(400)));
    // A cost that came with the span: kept, with no parts and no flag (fields that are not set are left out).
    let given = by_id(3);
    assert_eq!((&given["cost"], given.get("inputCost"), given.get("costComputed")), (&json!(0.5), None, None));
    for id in [1, 4] {
        assert_eq!((&by_id(id)["cost"], by_id(id).get("costComputed")), (&Value::Null, None), "span {id}");
    }
    assert_eq!(by_id(1)["inputTokens"], 0);

    // The trace: the parts are not added to the totals; the first token of the trace is that of span 2 (100 + 400 ms
    // after the start of the trace), not the later one of span 4.
    let found = call("POST", "/v1/traces/find".into(), Some(json!({}))).await;
    let t = &found["traces"][0];
    assert_eq!((&t["inputTokens"], &t["outputTokens"], &t["cacheReadTokens"], &t["cacheWriteTokens"], &t["reasoningTokens"]), (&json!(2100), &json!(400), &json!(600), &json!(100), &json!(64)));
    assert_eq!((&t["costNanos"], &t["inputCostNanos"], &t["outputCostNanos"], &t["timeToFirstTokenMs"]), (&json!(504_455_000), &json!(1_455_000), &json!(3_000_000), &json!(500)));

    // Sums and a percentile per model. The time to first token of a span that has none is not a 0 in the percentile.
    let agg = json!({
        "groupBy": {"field": "model"},
        "metrics": ["totalTokens", "cacheReadTokens", "cacheWriteTokens", "reasoningTokens", "inputCostNanos", "outputCostNanos", "costNanos", "timeToFirstTokenMs"],
        "percentiles": [{"p": 50, "of": "timeToFirstTokenMs"}, {"p": 100, "of": "cacheReadTokens"}]
    });
    let rows = call("POST", "/v1/aggregate".into(), Some(agg)).await;
    assert_eq!(
        rows["rows"],
        json!([
            {"key": "made-up-large", "count": 3, "sums": [2300, 600, 100, 64, 1_455_000, 3_000_000, 504_455_000, 400], "percentiles": [400, 600]},
            {"key": "other-model", "count": 1, "sums": [200, 0, 0, 0, 0, 0, 0, 1500], "percentiles": [1500, 0]}
        ])
    );
    // The light list of the trace has the usage fields too, and no text.
    let light = call("GET", format!("/v1/traces/{trace}/spans"), None).await;
    let row = light["spans"].as_array().unwrap().iter().find(|s| s["spanId"] == "02".repeat(8)).unwrap();
    assert_eq!((&row["cacheReadTokens"], &row["timeToFirstTokenMs"], &row["inputCost"], row.get("input")), (&json!(600), &json!(400), &json!(0.001455), None));

    drop(app);
    Arc::try_unwrap(store).ok().expect("no other store handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
