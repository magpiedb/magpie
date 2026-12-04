//! `POST /v1/traces/stats` (D-ui-4): the numbers of the viewer's summary strip. Each number is checked against a
//! count made here from `find_traces` over every trace, by the rule its doc names (nearest rank, buckets aligned to
//! the epoch with every empty bucket, the newest traces first when there are more than the cap).

use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use magpie_server::auth::{new_key, Keys};
use magpie_server::{stats, Server};
use magpiedb::{Durability, Options, Span, Store, TraceQuery};
use serde_json::{json, Value};
use tower::ServiceExt;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("magpie-server-stats-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 0 ms of the store's time: a round hour, so the buckets of the tests are easy to name.
const T0: i64 = 1_790_000_000_000 - 1_790_000_000_000 % 3_600_000;
const MIN: i64 = 60_000;

/// 40 traces, one every 7 minutes from T0; trace i lasts (i % 13 + 1) seconds (no span of trace 39 has ended), every fifth
/// failed in a child span, every third has the word "refund" in a child span, each with tokens and a cost.
fn store(dir: &PathBuf) -> Arc<Store> {
    let store = Store::open(dir.join("store"), Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap();
    let mut spans = Vec::new();
    for i in 0..40i64 {
        let start = T0 + i * 7 * MIN;
        let end = if i == 39 { Value::Null } else { json!(start + (i % 13 + 1) * 1000) };
        spans.push(json!({"traceId": format!("t{i:02}"), "spanId": "root", "kind": "agent_run", "name": "run", "startedAt": start, "endedAt": end,
            "input": "a question"}));
        spans.push(json!({"traceId": format!("t{i:02}"), "spanId": "child", "parentSpanId": "root", "kind": "model_generation", "startedAt": start + 10,
            "endedAt": if i == 39 { Value::Null } else { json!(start + 500) }, "inputTokens": 100 + i, "outputTokens": 10 + i, "cost": 0.001 * (i + 1) as f64,
            "input": if i % 3 == 0 { "where is my refund" } else { "hello" }, "status": if i % 5 == 0 { "error" } else { "ok" }}));
    }
    store.write(spans.into_iter().map(|v| serde_json::from_value::<Span>(v).unwrap())).unwrap();
    store.commit().unwrap();
    Arc::new(store)
}

async fn post(app: &Router, path: &str, body: &str, key: Option<&str>) -> (StatusCode, Value) {
    let mut req = Request::builder().method("POST").uri(path).header("content-type", "application/json");
    if let Some(k) = key {
        req = req.header("authorization", format!("Bearer {k}"));
    }
    let resp = app.clone().oneshot(req.body(Body::from(body.to_owned())).unwrap()).await.unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 24).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

/// The numbers, made here from every matching trace.
fn expected(store: &Store, q: &TraceQuery) -> (u64, u64, Option<u64>, Option<u64>, u64, u64, u64, Vec<i64>) {
    let all = store.find_traces(&TraceQuery { limit: 10_000, ..q.clone() }).unwrap().traces;
    let mut d: Vec<u64> = all.iter().filter_map(|t| t.ended_at.map(|e| (e - t.started_at) as u64)).collect();
    d.sort();
    let rank = |p: u64| (!d.is_empty()).then(|| d[(((p * d.len() as u64).div_ceil(100)).max(1) - 1) as usize]);
    (
        all.len() as u64,
        all.iter().filter(|t| t.error_count > 0).count() as u64,
        rank(50),
        rank(95),
        all.iter().map(|t| t.input_tokens).sum(),
        all.iter().map(|t| t.output_tokens).sum(),
        all.iter().map(|t| t.cost_nanos).sum(),
        all.iter().map(|t| t.started_at).collect(),
    )
}

#[tokio::test]
async fn the_numbers_are_those_of_the_matching_traces() {
    let dir = temp("numbers");
    let store = store(&dir);
    let app = Server::new(store.clone(), 1 << 20).http();

    // Every trace, any time: the window is from the oldest start to just after the newest.
    let (status, v) = post(&app, "/v1/traces/stats", "{}", None).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let (n, failed, p50, p95, input, output, cost, starts) = expected(&store, &TraceQuery::default());
    assert_eq!(n, 40);
    assert_eq!((v["count"].as_u64(), v["scanned"].as_u64(), v["complete"].as_bool()), (Some(40), Some(40), Some(true)), "{v}");
    assert_eq!(v["failed"].as_u64(), Some(failed));
    assert_eq!(failed, 8, "traces 0, 5, .. 35 failed in a child span");
    assert_eq!(v["ended"].as_u64(), Some(39), "trace 39 has not ended");
    assert_eq!((v["durationP50Ms"].as_u64(), v["durationP95Ms"].as_u64()), (p50, p95), "{v}");
    assert_eq!((v["inputTokens"].as_u64(), v["outputTokens"].as_u64(), v["costNanos"].as_u64()), (Some(input), Some(output), Some(cost)));
    let (from, to) = (*starts.iter().min().unwrap(), *starts.iter().max().unwrap() + 1);
    assert_eq!((v["from"].as_i64(), v["to"].as_i64()), (Some(from), Some(to)));
    // 273 minutes in at most 48 bars: the smallest round width is 10 minutes, so 28 buckets.
    let w = v["bucketMs"].as_i64().unwrap();
    assert_eq!(w, 10 * MIN);
    let buckets = v["buckets"].as_array().unwrap();
    assert_eq!(buckets.len() as i64, (to - 1) / w - from / w + 1);
    for (i, b) in buckets.iter().enumerate() {
        let at = b["at"].as_i64().unwrap();
        assert_eq!(at, from / w * w + i as i64 * w, "every bucket, in order, aligned to the epoch");
        assert_eq!(b["count"].as_u64().unwrap(), starts.iter().filter(|&&s| s >= at && s < at + w).count() as u64, "bucket {i}");
    }
    assert_eq!(buckets.iter().map(|b| b["count"].as_u64().unwrap()).sum::<u64>(), 40);
    assert_eq!(buckets.iter().map(|b| b["failed"].as_u64().unwrap()).sum::<u64>(), 8);

    // A search: the same traces as /v1/traces/find gives, and a window from the query's own from and to.
    let body = json!({"query": {"filter": {"from": T0 + 60 * MIN, "to": T0 + 240 * MIN}, "anySpan": [{"text": {"words": "refund"}}]}, "bars": 6});
    let (status, v) = post(&app, "/v1/traces/stats", &body.to_string(), None).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let q: TraceQuery = serde_json::from_value(body["query"].clone()).unwrap();
    let (status, found) = post(&app, "/v1/traces/find", &json!({"filter": body["query"]["filter"], "anySpan": body["query"]["anySpan"], "limit": 0}).to_string(), None).await;
    assert_eq!(status, StatusCode::OK);
    let (n, failed, p50, p95, input, ..) = expected(&store, &q);
    assert!(n > 3 && n < 20, "{n}");
    assert_eq!((v["count"].as_u64(), found["count"].as_u64()), (Some(n), Some(n)));
    assert_eq!((v["failed"].as_u64(), v["durationP50Ms"].as_u64(), v["durationP95Ms"].as_u64(), v["inputTokens"].as_u64()), (Some(failed), p50, p95, Some(input)));
    assert_eq!((v["from"].as_i64(), v["to"].as_i64(), v["bucketMs"].as_i64()), (Some(T0 + 60 * MIN), Some(T0 + 240 * MIN), Some(30 * MIN)));
    assert_eq!(v["buckets"].as_array().unwrap().len(), 6);

    // Nothing matches: zeros and no durations; the window of the query still has its (empty) buckets.
    let (status, v) = post(&app, "/v1/traces/stats", r#"{"query": {"anySpan": [{"text": {"words": "zebra"}}]}}"#, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!((v["count"].as_u64(), v["failed"].as_u64(), v["durationP50Ms"].clone(), v["buckets"].as_array().map(Vec::len)), (Some(0), Some(0), Value::Null, Some(0)), "{v}");
    let (_, v) = post(&app, "/v1/traces/stats", &json!({"query": {"filter": {"from": T0, "to": T0 + 48 * 30 * MIN}, "anySpan": [{"text": {"words": "zebra"}}]}}).to_string(), None).await;
    assert_eq!((v["bucketMs"].as_i64(), v["buckets"].as_array().map(Vec::len)), (Some(30 * MIN), Some(48)), "{v}");
    assert!(v["buckets"].as_array().unwrap().iter().all(|b| b["count"] == 0));
    // A window longer than the traces: the buckets after the last trace are there, empty.
    let (_, v) = post(&app, "/v1/traces/stats", &json!({"query": {"filter": {"from": T0, "to": T0 + 48 * 30 * MIN}}}).to_string(), None).await;
    let counts: Vec<u64> = v["buckets"].as_array().unwrap().iter().map(|b| b["count"].as_u64().unwrap()).collect();
    assert_eq!(counts.len(), 48);
    assert_eq!(counts.iter().sum::<u64>(), 40);
    assert_eq!(counts[..10], [5, 4, 4, 5, 4, 4, 4, 5, 4, 1], "a trace every 7 minutes, in buckets of 30");
    assert!(counts[10..].iter().all(|&c| c == 0), "{counts:?}");

    drop(app);
    Arc::try_unwrap(store).ok().unwrap().close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// More matching traces than the cap: the numbers are of the newest ones, and the answer says so.
#[test]
fn over_the_cap_the_newest_traces_count() {
    let dir = temp("cap");
    let store = store(&dir);
    let s = stats::compute_with(&store, &TraceQuery::default(), 48, 0, 15).unwrap();
    assert_eq!((s.count, s.scanned, s.complete), (40, 15, false));
    // The newest 15 are traces 25 to 39: 25, 30 and 35 failed; 39 has no end.
    assert_eq!((s.failed, s.ended), (3, 14));
    assert_eq!(s.from, Some(T0 + 25 * 7 * MIN));
    assert_eq!(s.input_tokens, (25..40).map(|i| 100 + i).sum::<u64>());
    assert_eq!(s.buckets.iter().map(|b| b.count).sum::<u64>(), 15);
    // Pages of the cap: a cap that is not a multiple of the page reads exactly the cap.
    let s = stats::compute_with(&store, &TraceQuery::default(), 48, 0, 39).unwrap();
    assert_eq!((s.scanned, s.complete), (39, false));
    let s = stats::compute_with(&store, &TraceQuery::default(), 48, 0, 1000).unwrap();
    assert_eq!((s.scanned, s.complete), (40, true));
    Arc::try_unwrap(store).ok().unwrap().close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// A query with a start and no end: the window ends now (the server's clock).
#[test]
fn a_window_with_a_start_ends_now() {
    let dir = temp("now");
    let store = store(&dir);
    let q: TraceQuery = serde_json::from_value(json!({"filter": {"from": T0}})).unwrap();
    let now = T0 + 24 * 60 * MIN;
    let s = stats::compute_with(&store, &q, 48, now, stats::MAX_TRACES).unwrap();
    assert_eq!((s.from, s.to, s.bucket_ms, s.buckets.len()), (Some(T0), Some(now), Some(30 * MIN), 48));
    // A start after now: no window.
    let s = stats::compute_with(&store, &q, 48, T0 - 1, stats::MAX_TRACES).unwrap();
    assert_eq!((s.bucket_ms, s.buckets.len(), s.count), (None, 0, 40));
    Arc::try_unwrap(store).ok().unwrap().close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// Bad requests are 400s that quote nothing of the request (D262, D267), and the route needs a key with the read
/// right when the server has keys (auth.rs ROUTES).
#[tokio::test]
async fn bad_requests_and_keys() {
    let dir = temp("bad");
    let store = store(&dir);
    let app = Server::new(store.clone(), 1 << 20).http();
    for body in [r#"{"bars": 0}"#, r#"{"bars": 201}"#, r#"{"secretvalue42": 1}"#, r#"{"query": {"secretvalue42": 1}}"#, r#"{"query": {"filter": {"from": "secretvalue42"}}}"#, "[1, 2"] {
        let (status, v) = post(&app, "/v1/traces/stats", body, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {v}");
        assert!(!v.to_string().contains("secretvalue42"), "{body}: {v}");
    }
    let (status, v) = post(&app, "/v1/traces/stats", r#"{"bars": 200, "query": {"limit": 1, "previewChars": 9, "sort": "oldest"}}"#, None).await;
    assert_eq!((status, v["count"].as_u64(), v["scanned"].as_u64()), (StatusCode::OK, Some(40), Some(40)), "list fields of the query are not used: {v}");

    drop(app);
    let (key, line) = new_key("default", "read").unwrap();
    std::fs::write(dir.join("keys.jsonl"), line).unwrap();
    let keys = Arc::new(Keys::open(dir.join("keys.jsonl"), true).unwrap());
    let app = Server::new(store.clone(), 1 << 20).with_keys(keys).http();
    assert_eq!(post(&app, "/v1/traces/stats", "{}", None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(post(&app, "/v1/traces/stats", "{}", Some("mgp_wrong")).await.0, StatusCode::UNAUTHORIZED);
    let (status, v) = post(&app, "/v1/traces/stats", "{}", Some(&key)).await;
    assert_eq!((status, v["count"].as_u64()), (StatusCode::OK, Some(40)));
    drop(app);
    Arc::try_unwrap(store).ok().unwrap().close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
