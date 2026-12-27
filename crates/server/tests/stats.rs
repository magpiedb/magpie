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

#[path = "stats/reference.rs"]
mod reference;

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

/// Every read trace is in exactly one bar, so the bars add up to the totals: traces, failed, tokens and cost. For
/// windows that start and end on a trace start and next to one, for 2 to 200 bars, and over the cap (the bars are of
/// the read traces, as every number). A Grafana tile sums the bars and draws them as its line (D507, D506).
#[tokio::test]
async fn the_bars_add_up_to_the_totals() {
    let dir = temp("sums");
    let store = store(&dir);
    let app = Server::new(store.clone(), 1 << 20).http();
    let sums = |v: &Value| -> [u64; 5] {
        let b = v["buckets"].as_array().unwrap();
        let s = |k: &str| b.iter().map(|x| x[k].as_u64().unwrap_or_else(|| panic!("a bucket with no {k}: {x}"))).sum::<u64>();
        [s("count"), s("failed"), s("inputTokens"), s("outputTokens"), s("costNanos")]
    };
    // Trace i starts at T0 + 7i minutes.
    let start = |i: i64| T0 + i * 7 * MIN;
    for from in [start(1) - 1, start(1), start(1) + 1] {
        for to in [start(30) - 1, start(30), start(30) + 1] {
            for bars in [2u32, 7, 48, 200] {
                let body = json!({"query": {"filter": {"from": from, "to": to}}, "bars": bars});
                let (status, v) = post(&app, "/v1/traces/stats", &body.to_string(), None).await;
                assert_eq!(status, StatusCode::OK, "{v}");
                let q: TraceQuery = serde_json::from_value(body["query"].clone()).unwrap();
                let (n, failed, _, _, input, output, cost, _) = expected(&store, &q);
                assert_eq!(n, (0..40).filter(|&i| start(i) >= from && start(i) < to).count() as u64, "the window is [from, to)");
                assert_eq!((v["scanned"].as_u64(), v["complete"].as_bool()), (Some(n), Some(true)));
                assert_eq!(sums(&v), [n, failed, input, output, cost], "from {from} to {to}, {bars} bars: {v}");
            }
        }
    }
    // Over the cap the numbers are of the newest read traces, and so are the bars: a window, and no window.
    let window: TraceQuery = serde_json::from_value(json!({"filter": {"from": T0, "to": start(40)}})).unwrap();
    for q in [&window, &TraceQuery::default()] {
        for max in [1, 15, 39] {
            let s = stats::compute_with(&store, q, 48, 0, max).unwrap();
            assert_eq!((s.scanned, s.complete), (max as u64, false));
            let v = serde_json::to_value(&s).unwrap();
            assert_eq!(sums(&v), [s.scanned, s.failed, s.input_tokens, s.output_tokens, s.cost_nanos], "cap {max}: {v}");
        }
    }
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
    assert_eq!((s.count, s.scanned, s.complete), (None, 15, false), "no count when the reading stopped at the cap");
    // The newest 15 are traces 25 to 39: 25, 30 and 35 failed; 39 has no end.
    assert_eq!((s.failed, s.ended), (3, 14));
    assert_eq!(s.from, Some(T0 + 25 * 7 * MIN));
    assert_eq!(s.input_tokens, (25..40).map(|i| 100 + i).sum::<u64>());
    assert_eq!(s.buckets.iter().map(|b| b.count).sum::<u64>(), 15);
    // Pages of the cap: a cap that is not a multiple of the page reads exactly the cap.
    let s = stats::compute_with(&store, &TraceQuery::default(), 48, 0, 39).unwrap();
    assert_eq!((s.scanned, s.complete), (39, false));
    let s = stats::compute_with(&store, &TraceQuery::default(), 48, 0, 1000).unwrap();
    assert_eq!((s.count, s.scanned, s.complete), (Some(40), 40, true));
    // Exactly the cap, and nothing older: complete.
    let s = stats::compute_with(&store, &TraceQuery::default(), 48, 0, 40).unwrap();
    assert_eq!((s.count, s.scanned, s.complete), (Some(40), 40, true));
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
    assert_eq!((s.bucket_ms, s.buckets.len(), s.count), (None, 0, Some(40)));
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
    for body in [r#"{"bars": 0}"#, r#"{"bars": 1}"#, r#"{"bars": 201}"#, r#"{"secretvalue42": 1}"#, r#"{"query": {"secretvalue42": 1}}"#, r#"{"query": {"filter": {"from": "secretvalue42"}}}"#, "[1, 2"] {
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

/// A store of `recent` matching traces (one a minute, ending at `end`) and `old` more matching traces a year before.
fn refund_store(dir: &PathBuf, recent: i64, old: i64, end: i64) -> Arc<Store> {
    let store = Store::open(dir.join("store"), Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap();
    let mut spans = Vec::new();
    let mut add = |id: String, start: i64| {
        spans.push(json!({"traceId": id, "spanId": "root", "kind": "agent_run", "startedAt": start, "endedAt": start + 1000, "input": "q"}));
        spans.push(json!({"traceId": id, "spanId": "child", "parentSpanId": "root", "kind": "model_generation", "startedAt": start + 10,
            "endedAt": start + 500, "input": "where is my refund", "inputTokens": 3}));
    };
    for i in 0..recent {
        add(format!("r{i:05}"), end - (i + 1) * MIN);
    }
    for i in 0..old {
        add(format!("o{i:05}"), end - 365 * 24 * 60 * MIN - i * MIN);
    }
    store.write(spans.into_iter().map(|v| serde_json::from_value::<Span>(v).unwrap())).unwrap();
    store.commit().unwrap();
    Arc::new(store)
}

/// The cap bounds the work, not only the answer (review of 4159e69, item 1): a store with 3,000 more matching traces
/// (a year older) costs the engine exactly as much as one without them, and the counted matches stay near the cap.
/// Before the fix, the first call counted every match (300 against 3,300).
#[test]
fn a_store_with_more_matches_does_no_more_work() {
    let end = T0 + 30 * 24 * 60 * MIN;
    let q: TraceQuery = serde_json::from_value(json!({"anySpan": [{"text": {"words": "refund"}}]})).unwrap();
    let mut seen = Vec::new();
    for (name, old) in [("work-a", 0), ("work-b", 3000)] {
        let dir = temp(name);
        let store = refund_store(&dir, 300, old, end);
        let (s, work) = stats::compute_counted(&store, &q, 48, end, 100).unwrap();
        assert_eq!((s.scanned, s.complete, s.count), (100, false, None), "{name}");
        // The newest 100: from 100 minutes before the end.
        assert_eq!(s.from, Some(end - 100 * MIN), "{name}");
        seen.push((work, s.input_tokens, s.failed));
        Arc::try_unwrap(store).ok().unwrap().close().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
    assert_eq!(seen[0], seen[1], "the same work and the same numbers with 3,000 more old matches");
    assert!(seen[0].0.counted < 300, "counted {:?}: the work stops near the cap", seen[0].0);
    // And with no cap in the way, every match is read and counted once per window.
    let dir = temp("work-c");
    let store = refund_store(&dir, 300, 3000, end);
    let (s, work) = stats::compute_counted(&store, &q, 48, end, 100_000).unwrap();
    assert_eq!((s.scanned, s.complete, s.count), (3300, true, Some(3300)));
    assert!(work.counted >= 3300, "{work:?}");
    Arc::try_unwrap(store).ok().unwrap().close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// The bound that the windows put on span conditions changes no answer: for queries with span conditions at every
/// place (top, root, `and`, `or`, `not`), the read traces are those of `/v1/traces/find`.
#[test]
fn the_windows_give_the_answer_of_find() {
    let dir = temp("windows");
    let store = store(&dir);
    let now = T0 + 300 * MIN;
    for q in [
        json!({"anySpan": [{"text": {"words": "refund"}}]}),
        json!({"root": {"kind": "agent_run"}, "anySpan": [{"kind": "model_generation", "hasError": true}]}),
        json!({"filter": {"or": [{"anySpan": [{"text": {"words": "refund"}}]}, {"hasError": true}]}}),
        json!({"filter": {"not": {"anySpan": [{"text": {"words": "refund"}}]}}}),
        json!({"filter": {"and": [{"anySpan": [{"text": {"words": "hello"}}]}], "from": T0 + 50 * MIN, "to": T0 + 200 * MIN}}),
    ] {
        let q: TraceQuery = serde_json::from_value(q).unwrap();
        let (n, failed, p50, p95, input, output, cost, mut starts) = expected(&store, &q);
        let (s, _) = stats::compute_counted(&store, &q, 48, now, 100_000).unwrap();
        assert_eq!((s.count, s.scanned, s.failed, s.duration_p50_ms, s.duration_p95_ms), (Some(n), n, failed, p50, p95), "{q:?}");
        assert_eq!((s.input_tokens, s.output_tokens, s.cost_nanos), (input, output, cost), "{q:?}");
        starts.sort();
        assert_eq!(s.buckets.iter().map(|b| b.count).sum::<u64>(), starts.len() as u64, "{q:?}");
    }
    Arc::try_unwrap(store).ok().unwrap().close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// ANU-155: a root span written twice with another name. The numbers are those of the list, for every form of a root
/// condition on the name (which copy a form takes is the rule of the engine: ANU-81, item 33).
#[test]
fn a_root_written_twice_has_one_answer_in_the_list_and_in_the_numbers() {
    // The second copy starts later, or at the same time.
    for (place, at) in [T0 + 20, T0 + 10].into_iter().enumerate() {
        let dir = temp(&format!("root-twice-{place}"));
        let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
        let store = Store::open(dir.join("store"), opts).unwrap();
        for (name, at) in [("first", T0 + 10), ("later", at)] {
            let mut s = Span::new("run", "r", "agent_run", at);
            s.name = name.into();
            store.write(vec![s]).unwrap();
        }
        store.commit().unwrap();
        let q = |c: Value| -> TraceQuery { serde_json::from_value(c).unwrap() };
        let name = store.find_traces(&q(json!({}))).unwrap().traces[0].name.clone().unwrap();
        for asked in ["first", "later", "none"] {
            for root in [
                json!({"name": asked}),
                json!({"name": asked, "kind": "agent_run"}),
                json!({"name": asked, "from": T0 + 15}),
                json!({"and": [{"name": asked}]}),
                json!({"not": {"name": asked}}),
            ] {
                for c in [json!({"root": root}), json!({"filter": {"root": root}}), json!({"filter": {"not": {"root": root}}}), json!({"filter": {"or": [{"root": root}]}})] {
                    let list = store.find_traces(&q(c.clone())).unwrap().count;
                    let numbers = stats::compute(&store, &q(c.clone()), 48, T0 + MIN).unwrap().count;
                    assert_eq!(Some(list), numbers, "second copy at {at}, the name is {name}: {c}");
                }
            }
            let only_name = store.find_traces(&q(json!({"root": {"name": asked}}))).unwrap().count;
            assert_eq!(only_name, u64::from(asked == name), "{asked}, second copy at {at}");
        }
        store.close().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// Never more bars than asked (review of 4159e69, item 5): a window that is not on the grid of its width got one more
/// bucket (49 for 48: the review's request).
#[tokio::test]
async fn never_more_bars_than_asked() {
    let dir = temp("bars");
    let store = store(&dir);
    let app = Server::new(store.clone(), 1 << 20).http();
    for (from, to, bars) in [(1i64, 86_400_001i64, 48u32), (T0 + 1, T0 + 86_400_001, 48), (T0 + 7, T0 + 3_600_007, 12), (0, 1, 2), (-1, 1, 2), (T0 - 5, T0 + 7 * 24 * 60 * MIN, 48), (T0 + 1, T0 + 86_400_001, 49)] {
        let (status, v) = post(&app, "/v1/traces/stats", &json!({"query": {"filter": {"from": from, "to": to}}, "bars": bars}).to_string(), None).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let n = v["buckets"].as_array().unwrap().len() as u32;
        let w = v["bucketMs"].as_i64().unwrap();
        assert!(n <= bars && n >= 1, "{from}..{to} with {bars} bars: {n} buckets of {w}");
        let first = v["buckets"][0]["at"].as_i64().unwrap();
        assert!(first <= from && first + n as i64 * w >= to, "the buckets cover the window");
    }
    let (_, v) = post(&app, "/v1/traces/stats", &json!({"query": {"filter": {"from": T0 + 1, "to": T0 + 86_400_001}}, "bars": 49}).to_string(), None).await;
    assert_eq!((v["bucketMs"].as_i64(), v["buckets"].as_array().map(Vec::len)), (Some(30 * MIN), Some(49)), "a rolling day in 30 minutes: 49 bars");
    drop(app);
    Arc::try_unwrap(store).ok().unwrap().close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// The work bound must not follow the server's clock (re-check of e934aff, N1): a store whose newest trace is old
/// (an import, `scripts/demo.sh --real`) costs the same as a new one. With the windows going back from the clock, the
/// first window that reached a trace was about as long as the time from the clock to it: 1 day after the newest
/// trace the engine counted all 300 recent matches for a cap of 100, and 912 days after it all 3,300.
#[test]
fn the_work_does_not_follow_the_clock() {
    let end = T0 + 30 * 24 * 60 * MIN;
    let day = 24 * 60 * MIN;
    let q: TraceQuery = serde_json::from_value(json!({"anySpan": [{"text": {"words": "refund"}}]})).unwrap();
    for later in [912 * day, 0, 60 * MIN, day] {
        let mut seen = Vec::new();
        for (name, old) in [("clock-a", 0), ("clock-b", 3000)] {
            let dir = temp(name);
            let store = refund_store(&dir, 300, old, end);
            let (s, work) = stats::compute_counted(&store, &q, 48, end + later, 100).unwrap();
            assert_eq!((s.scanned, s.complete, s.count, s.from), (100, false, None, Some(end - 100 * MIN)), "clock {later} ms after, {name}");
            seen.push(work);
            Arc::try_unwrap(store).ok().unwrap().close().unwrap();
            std::fs::remove_dir_all(dir).unwrap();
        }
        assert_eq!(seen[0], seen[1], "clock {later} ms after the newest trace: the same work with 3,000 more old matches");
        assert!(seen[0].counted < 300, "clock {later} ms after the newest trace: counted {:?}, the work must stop near the cap", seen[0]);
    }
}

/// The windows of a query with a join, against those of before (`reference`): fewer plans, the same matches counted.
/// `ages`: the start of each trace, in minutes before the newest one; `matches`: which of them match, by place.
fn windows(name: &str, ages: &[i64], matches: fn(usize) -> bool, max: usize, filter: Value) -> (stats::Stats, stats::Work, stats::Work) {
    let dir = temp(name);
    let store = Store::open(dir.join("store"), Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap();
    // Several segments, each with traces of every age.
    for part in 0..4 {
        let of = ages.iter().enumerate().filter(|(i, _)| i % 4 == part);
        store.write(of.map(|(i, age)| Span { input: if matches(i) { "where is my refund" } else { "hello" }.into(), ..Span::new(format!("t{i:05}"), "s", "agent_run", T0 - age * MIN) })).unwrap();
        store.commit().unwrap();
    }
    let q: TraceQuery = serde_json::from_value(json!({"filter": filter, "anySpan": [{"text": {"contains": "efun"}}]})).unwrap();
    let (old, before) = reference::compute_counted(&store, &q, 48, T0, max).unwrap();
    let (new, now) = stats::compute_counted(&store, &q, 48, T0, max).unwrap();
    assert_eq!(new, old, "{name}");
    assert_eq!(now.counted, before.counted, "{name}");
    println!("{name}: {before:?} before, {now:?} now");
    store.close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    (new, now, before)
}

/// Each window walks the word list again for a `contains`: 30 days were 17 walks. A range with fewer traces than the
/// cap is one window; with more, the first window holds the cap, and the next ones double.
#[test]
fn a_join_is_not_run_in_every_small_window() {
    let ages: Vec<i64> = (0..720).map(|h| h * 60).collect();
    let (s, now, before) = windows("one-window", &ages, |i| i % 2 == 0, 100_000, json!({}));
    assert_eq!((s.count, now.calls, before.calls), (Some(360), 1, 17));
    // The last 24 hours, with an end that is before the newest trace.
    let (s, now, before) = windows("one-day", &ages, |i| i % 2 == 0, 100_000, json!({"from": T0 - 48 * 60 * MIN, "to": T0 - 24 * 60 * MIN}));
    assert_eq!((s.count, now.calls, before.calls), (Some(12), 1, 12));
    // The newest 100 traces lie in 99 hours: the first window is 2^13 minutes (137 hours), then 2^14 (273), where the
    // 100 matches are.
    let (s, now, before) = windows("capped", &ages, |i| i % 2 == 0, 100, json!({}));
    assert_eq!((s.scanned, s.complete, now.calls, before.calls), (100, false, 2, 15));
}

/// The promise of D-ui-9: the work covers at most twice the time that holds the newest matches of the cap. Few traces in
/// the last 5 hours over a dense older time: windows that grow faster than by 2 jump into the dense part (by 16: from 256
/// minutes to 4,096, all 3,000 old traces counted).
#[test]
fn a_thin_recent_time_does_not_pay_for_a_dense_older_one() {
    // One trace every 10 minutes for 5 hours, then ten a minute for 5 hours.
    let ages: Vec<i64> = (0..30).map(|i| i * 10).chain((0..3_000).map(|i| 300 + i / 10)).collect();
    let (all, half): (fn(usize) -> bool, fn(usize) -> bool) = (|_| true, |i| i % 2 == 0);
    for (matches, max) in [(all, 20), (all, 29), (all, 60), (half, 14), (half, 25), (half, 200)] {
        let (s, now, _) = windows("thin", &ages, matches, max, json!({}));
        assert_eq!((s.scanned, s.complete), (max as u64, false));
        let twice = 2 * (T0 + 1 - s.from.unwrap());
        let held = ages.iter().enumerate().filter(|&(i, age)| matches(i) && age * MIN < twice).count() as u64;
        assert!(now.counted <= held, "cap {max}: {} counted, {held} matches in twice the time of the cap", now.counted);
    }
}

/// Exactly as many matches as the cap, and older traces that do not match: all of them are within the window that holds
/// the matches (64 minutes), so the answer is complete. With a first window from the start of the newest trace number
/// `cap`, the reading stopped there and said that it is not.
#[test]
fn as_many_matches_as_the_cap_are_complete() {
    let ages: Vec<i64> = (0..60).collect();
    let (s, now, _) = windows("exact", &ages, |i| i < 40, 40, json!({}));
    assert_eq!((s.count, s.scanned, s.complete), (Some(40), 40, true), "{now:?}");
    let (s, ..) = windows("exact-spread", &ages, |i| i % 3 == 0, 20, json!({}));
    assert_eq!((s.count, s.scanned, s.complete), (Some(20), 20, true));
    let (s, ..) = windows("exact-less", &ages, |i| i < 40, 39, json!({}));
    assert_eq!((s.count, s.scanned, s.complete), (None, 39, false));
}

/// All traces start together, far more than the cap; and an empty store.
#[test]
fn one_start_and_no_trace() {
    let (s, now, _) = windows("one-start", &[0; 500], |i| i % 2 == 0, 100, json!({}));
    assert_eq!((s.scanned, s.complete, now.counted), (100, false, 250));
    let (s, now, _) = windows("no-trace", &[], |_| true, 100, json!({}));
    assert_eq!((s.count, now.calls), (Some(0), 0));
}

/// The engine refuses a pattern of steps with too many candidate traces in one call, so its windows stay small; a query
/// with no join keeps them too: its plans are cheap, and the look at the start times is not.
#[test]
fn steps_and_plain_queries_keep_their_windows() {
    let dir = temp("same-windows");
    let store = refund_store(&dir, 300, 30, T0);
    for q in [json!({}), json!({"filter": {"hasError": false}}), json!({"filter": {"or": [{"userId": "u"}, {"not": {"name": "x"}}]}}), json!({"steps": [{"span": {"kind": "agent_run"}}]}), json!({"anyOf": [[{"span": {"kind": "agent_run"}}]]})] {
        let query: TraceQuery = serde_json::from_value(q.clone()).unwrap();
        let (old, before) = reference::compute_counted(&store, &query, 48, T0, 1_000).unwrap();
        assert_eq!(stats::compute_counted(&store, &query, 48, T0, 1_000).unwrap(), (old, before), "{q}");
    }
    Arc::try_unwrap(store).ok().unwrap().close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// Numbers that look random and are the same in every run (splitmix64).
struct Rng(u64);
impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % n
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
    fn pick<T: Clone>(&mut self, of: &[T]) -> T {
        of[self.below(of.len() as u64) as usize].clone()
    }
}

const NOW: i64 = T0 + 30 * MIN;

/// A start: many of them equal; in the last minutes, hours before, before 1970, after `NOW`, near the ends of time.
fn start(r: &mut Rng) -> i64 {
    let few = r.below(3) as i64;
    match r.below(20) {
        0..=6 => T0 + few,
        7..=9 => T0 - r.below(90) as i64 * 1000,
        10..=12 => T0 - 6 * 60 * MIN - few,
        13 | 14 => T0 - r.below(1 << 33) as i64,
        15 => -(r.below(100_000) as i64),
        16 => -9_000_000_000_000 - few,
        17 | 18 => NOW + r.below(3) as i64 * 24 * 60 * MIN,
        _ => T0 * 40,
    }
}

fn random_span(r: &mut Rng) -> Span {
    // Ids whose order is not the order of the writes, in several segments.
    let (trace, at) = (r.below(150), start(r));
    let v = json!({
        "traceId": format!("{:02x}-{trace}", trace * 97 % 251), "spanId": format!("s{}", r.below(5)), "parentSpanId": r.pick(&[None, None, Some("s0"), Some("s1")]),
        "kind": r.pick(&["agent_run", "tool_call", "model_generation"]), "name": format!("n{}", r.below(4)), "startedAt": at,
        "endedAt": r.chance(60).then_some(at + r.below(100_000) as i64), "userId": r.chance(80).then(|| format!("u{}", r.below(3))),
        "status": if r.chance(20) { "error" } else { "ok" }, "input": r.pick(&["where is my refund", "hello", ""]), "tags": [r.pick(&["a", "b"])],
        "inputTokens": r.below(1000), "outputTokens": r.pick(&[0, 1, 77, u32::MAX as u64]), "cost": r.below(1 << 20) as f64 * 1e-6,
    });
    serde_json::from_value(v).unwrap()
}

fn span_condition(r: &mut Rng, deep: bool) -> Value {
    match r.below(if deep { 9 } else { 7 }) {
        0 => json!({"kind": "tool_call"}),
        1 => json!({"text": {"words": "refund"}}),
        2 => json!({"hasError": true, "name": "n1"}),
        3 => json!({"from": T0 - r.below(3) as i64 * MIN}),
        4 => json!({"to": T0 + 1}),
        5 => json!({"rootOnly": true, "userId": "u1"}),
        6 => json!({"tag": "a", "not": {"kind": "agent_run"}}),
        7 => json!({"or": [span_condition(r, false), span_condition(r, false)]}),
        _ => json!({"and": [span_condition(r, false), span_condition(r, false)]}),
    }
}

fn trace_condition(r: &mut Rng, deep: u32) -> Value {
    match r.below(if deep > 0 { 15 } else { 9 }) {
        0 => json!({"userId": format!("u{}", r.below(4))}),
        1 => json!({"hasError": r.chance(50)}),
        2 => json!({"anyScore": [{"name": "quality", "min": 0.5}]}),
        3 => json!({"root": span_condition(r, true)}),
        4 | 5 => json!({"anySpan": [span_condition(r, true)]}),
        6 => json!({"durationMs": {"min": 5000}}),
        7 => json!({"name": "n2"}),
        8 => json!({"inputTokens": {"max": 500}}),
        9 | 10 => json!({"and": [trace_condition(r, deep - 1), trace_condition(r, deep - 1)]}),
        11 | 12 => json!({"or": [trace_condition(r, deep - 1), trace_condition(r, deep - 1)]}),
        _ => json!({"not": trace_condition(r, deep - 1)}),
    }
}

fn random_query(r: &mut Rng) -> TraceQuery {
    let mut filter = if r.chance(75) { trace_condition(r, 2) } else { json!({}) };
    if r.chance(25) {
        filter["from"] = json!(start(r));
    }
    if r.chance(25) {
        filter["to"] = json!(start(r));
    }
    let mut q = json!({"filter": filter, "limit": r.below(9), "sort": r.pick(&["newest", "oldest"]), "previewChars": r.pick(&[None, Some(4)])});
    if r.chance(15) {
        q["root"] = span_condition(r, true);
    }
    if r.chance(15) {
        q["anySpan"] = json!([span_condition(r, true), span_condition(r, true)]);
    }
    if r.chance(10) {
        q["anyScore"] = json!([{"name": "quality", "max": 0.7}]);
    }
    if r.chance(10) {
        q["steps"] = json!([{"span": {"kind": "agent_run"}}, {"span": {"kind": "tool_call"}}]);
    } else if r.chance(15) {
        q["anyOf"] = json!([[{"span": {"kind": "agent_run"}}, {"span": {"kind": "tool_call"}}], [{"span": span_condition(r, false)}]]);
    }
    if r.chance(4) {
        q["anySpan"] = json!([{"text": {"contains": ""}}]); // an error
    }
    serde_json::from_value(q).unwrap()
}

/// F194: the numbers of the columns are those of the pages of `find_traces` that the route read before, in every field,
/// on random stores: starts that are equal across the cap, before 1970 and after now, traces with no end, deletes,
/// every kind of join, and wrong queries. `MAGPIE_STATS_SEEDS=200` runs more stores.
#[test]
fn the_answer_of_random_queries_is_the_one_of_before() {
    let seeds = std::env::var("MAGPIE_STATS_SEEDS").map_or(6, |n| n.parse::<u64>().unwrap());
    let (mut capped, mut whole, mut errors, mut tied, mut empty, mut joined) = (0, 0, 0, 0, 0, 0);
    for seed in 0..seeds {
        let mut r = Rng(seed);
        let dir = temp(&format!("random-{seed}"));
        let opts = Options { durability: Durability::None, commit_interval: None, pieces: seed % 3 == 2, ..Options::default() };
        let store = Store::open(dir.join("store"), opts).unwrap();
        for step in 0..8 {
            // On the calling thread, and on the search threads.
            magpiedb::testing::SPREAD_DOCS.set(r.pick(&[0, 50_000]));
            for _ in 0..40 {
                let (q, bars) = (random_query(&mut r), r.pick(&[2, 7, 48, 200]));
                let max = r.pick(&[0, 1, 2, 5, 10, 20, 40, 80, 149, 100_000]);
                let ctx = format!("seed {seed} step {step} cap {max} bars {bars} {}", serde_json::to_string(&q).unwrap());
                let old = reference::compute_counted(&store, &q, bars, NOW, max);
                let new = stats::compute_counted(&store, &q, bars, NOW, max);
                match (new, old) {
                    (Ok((new, work)), Ok((old, old_work))) => {
                        assert_eq!(new, old, "{ctx}");
                        // The caps are smaller than a page. The same matches are counted; the calls are fewer, because the
                        // first windows of a query with a join are read as one (the module comment of stats.rs).
                        assert_eq!(work.counted, old_work.counted, "{ctx}");
                        assert!(work.calls <= old_work.calls, "{ctx}: {work:?}, before {old_work:?}");
                        joined += u64::from(work.calls < old_work.calls);
                        (capped, whole, empty) = (capped + u64::from(!new.complete), whole + u64::from(new.complete), empty + u64::from(new.scanned == 0));
                        if !new.complete && max > 0 {
                            let more = reference::compute_counted(&store, &q, bars, NOW, max + 1).unwrap().0;
                            tied += u64::from(q.filter.from.is_none() && more.from == new.from && more.scanned > new.scanned);
                        }
                    }
                    (Err(new), Err(old)) => {
                        assert_eq!(new.to_string(), old.to_string(), "{ctx}");
                        errors += 1;
                    }
                    (new, old) => panic!("{ctx}: {new:?} {old:?}"),
                }
            }
            let spans: Vec<Span> = (0..r.below(120)).map(|_| random_span(&mut r)).collect();
            let ids: Vec<String> = spans.iter().map(|s| s.trace_id.clone()).collect();
            store.upsert(spans).unwrap();
            for id in ids.iter().step_by(4) {
                store.write_scores(vec![magpiedb::Score::new(id.clone(), "quality", r.below(10) as f64 / 10.0, T0)]).unwrap();
            }
            for id in ids.iter().step_by(17) {
                store.delete_trace(id).unwrap();
            }
            store.commit().unwrap();
        }
        store.close().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
    println!("{whole} whole, {capped} over the cap ({tied} cut through equal starts), {empty} of no trace, {errors} errors, {joined} with fewer windows");
    assert!(whole > 100 && capped > 100 && tied > 20 && errors > 10 && joined > 100, "{whole} {capped} {tied} {errors} {joined}");
}

/// F194: more traces than a page of `find_traces` (10,000), and the answer reads no string of a row. The old route read
/// five a trace: this test fails with it.
#[test]
fn many_traces_and_no_string_is_read() {
    let dir = temp("strings");
    let store = Store::open(dir.join("store"), Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap();
    for part in 0..3 {
        // 20 traces start together.
        store.write((0..8_000).map(|i| Span::new(format!("{:05}", (i * 7919 + part) % 100_003), "s", "agent_run", T0 + i / 20 * 60))).unwrap();
        store.commit().unwrap();
    }
    let n = store.find_traces(&TraceQuery { limit: 0, ..Default::default() }).unwrap().count;
    assert!(n > 20_000, "{n}");
    for max in [stats::MAX_TRACES, 15_005] {
        let old = reference::compute_counted(&store, &TraceQuery::default(), 48, NOW, max).unwrap().0;
        magpiedb::testing::LIST_WORK.set([0; 5]);
        let (new, work) = stats::compute_counted(&store, &TraceQuery::default(), 48, NOW, max).unwrap();
        let strings: u64 = magpiedb::testing::LIST_WORK.get()[1..3].iter().sum();
        assert_eq!(new, old, "cap {max}");
        println!("cap {max}: {} traces, {strings} strings, {work:?}", new.scanned);
        // At the cap: only the ids of the traces that start at the time of the cut (20 in each of 3 segments).
        assert!(strings <= if new.complete { 0 } else { 60 }, "cap {max}: {strings} strings read");
    }
    store.close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
