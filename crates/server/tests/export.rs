//! The routes for very large traces and for export, through HTTP (ANU-57, ANU-59): the light list of the spans of a
//! trace by pages, one span by its ids, and spans and scores as JSON lines in a body that is sent in chunks.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use magpiedb::{Durability, ExportQuery, Options, Score, ScoreExportQuery, Span, Store, TraceSpansQuery};
use magpie_server::Server;
use serde_json::{json, Value};
use tokio_stream::StreamExt;
use tower::ServiceExt;

/// Every line end there is, quotes, and text in scripts with and without spaces.
const NASTY: &str = "one\ntwo\r\nnel\u{85}ls\u{2028}ps\u{2029} \"q\" back\\slash 日本語 ภาษาไทย 🙂";

/// Status, content type, and the body as the frames it was sent in.
async fn call(app: &Router, req: Request<Body>) -> (StatusCode, String, Vec<Vec<u8>>) {
    let resp = app.clone().oneshot(req).await.unwrap();
    let (status, ct) = (resp.status(), resp.headers().get("content-type").map_or(String::new(), |v| v.to_str().unwrap().to_owned()));
    let mut body = resp.into_body().into_data_stream();
    let mut frames = Vec::new();
    while let Some(frame) = body.next().await {
        frames.push(frame.unwrap().to_vec());
    }
    (status, ct, frames)
}

async fn get(app: &Router, path: &str) -> (StatusCode, Value) {
    let (status, _, frames) = call(app, Request::get(path).body(Body::empty()).unwrap()).await;
    (status, serde_json::from_slice(&frames.concat()).unwrap_or(Value::Null))
}

async fn post(app: &Router, path: &str, body: Value) -> (StatusCode, String, Vec<Vec<u8>>) {
    call(app, Request::post(path).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap()).await
}

fn lines<T: serde::de::DeserializeOwned>(text: &str) -> Vec<T> {
    assert!(text.is_empty() || text.ends_with('\n'));
    let by_newline: Vec<&str> = text.split_terminator('\n').collect();
    let strict = text.split(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}']).filter(|l| !l.is_empty()).count();
    assert_eq!(strict, by_newline.len(), "a line break inside a line");
    by_newline.iter().map(|l| serde_json::from_str(l).unwrap()).collect()
}

#[tokio::test]
async fn light_list_one_span_and_export() {
    let dir = std::env::temp_dir().join(format!("magpie-server-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Arc::new(Store::open(&dir, Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap());
    let app = Server::new(store.clone(), 1 << 20).http();

    // One trace of 1,200 spans, and one whose ids need escapes in a URL.
    let mut spans: Vec<Span> = (0..1200)
        .map(|i| {
            let mut s = Span::new("big", format!("s{i:04}"), if i == 0 { "agent_run" } else { "tool_call" }, 1_000 + i as i64 / 2);
            s.parent_span_id = (i > 0).then(|| format!("s{:04}", (i - 1) / 3));
            (s.name, s.input, s.ended_at) = (format!("step {}", i % 5), format!("input {i} {NASTY}"), (i % 4 != 0).then_some(2_000 + i as i64));
            if i % 7 == 0 {
                (s.model, s.input_tokens, s.cost, s.error) = (Some("gpt-x".into()), i as u64, Some(i as f64 / 1e6), (i % 2 == 0).then(|| "boom".into()));
            }
            s
        })
        .collect();
    let mut odd = Span::new("tr ü/1", "sp 🙂", "tool_call", 5);
    odd.output = NASTY.into();
    spans.push(odd);
    store.write(spans).unwrap();
    store.write_scores(vec![Score::new("big", "quality", 0.5, 7), Score { comment: Some(NASTY.into()), ..Score::new("tr ü/1", "quality", 1.0, 8) }]).unwrap();
    store.commit().unwrap();

    // The light list by pages of 500, each from the cursor of the page before: the rows of the library, in order.
    let (mut rows, mut path, mut pages) = (Vec::new(), "/v1/traces/big/spans?limit=500".to_string(), 0);
    loop {
        let (status, r) = get(&app, &path).await;
        assert_eq!((status, &r["count"]), (StatusCode::OK, &json!(1200)), "{path}: {r}");
        rows.extend(r["spans"].as_array().unwrap().iter().cloned());
        pages += 1;
        match r["nextCursor"].as_str() {
            Some(c) => path = format!("/v1/traces/big/spans?limit=500&cursor={c}"),
            None => break,
        }
    }
    let all = store.trace_spans(&TraceSpansQuery { trace_id: "big".into(), limit: usize::MAX, cursor: None }).unwrap();
    assert_eq!((pages, rows.len()), (3, 1200));
    assert_eq!(without_readable(Value::Array(rows)), serde_json::to_value(&all.spans).unwrap());
    assert_eq!(serde_json::to_value(&all.spans[1]).unwrap(), json!({"spanId": "s0001", "parentSpanId": "s0000", "name": "step 1", "kind": "tool_call", "model": null, "startedAt": 1000, "endedAt": 2001, "hasError": false, "inputTokens": 0, "outputTokens": 0, "cost": null}));
    // No limit: 50 rows. limit=0: only the count. A trace that is not there: an empty list.
    let (_, r) = get(&app, "/v1/traces/big/spans").await;
    assert_eq!((r["spans"].as_array().unwrap().len(), r["nextCursor"].is_string()), (50, true));
    assert_eq!(get(&app, "/v1/traces/big/spans?limit=0").await.1, json!({"count": 1200, "spans": [], "nextCursor": null}));
    assert_eq!(get(&app, "/v1/traces/nope/spans").await, (StatusCode::OK, json!({"count": 0, "spans": [], "nextCursor": null})));
    for bad in ["limit=x", "limit=-1", "limit=10001", "offset=5", "limit", "cursor=nope", "limit=5&sort=newest"] {
        let (status, r) = get(&app, &format!("/v1/traces/big/spans?{bad}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {r}");
        assert!(r["error"].as_str().is_some_and(|m| !m.is_empty()), "{bad}: {r}");
    }

    // One span with its text; 404 when there is none. Ids are percent-encoded in the path.
    let (status, r) = get(&app, "/v1/traces/big/spans/s0007").await;
    assert_eq!((status, &without_readable(r.clone())), (StatusCode::OK, &serde_json::to_value(store.get_span("big", "s0007").unwrap().unwrap()).unwrap()));
    assert_eq!((&r["startedAtIso"], &r["endedAtIso"]), (&json!("1970-01-01T00:00:01.003Z"), &json!("1970-01-01T00:00:02.007Z")));
    assert_eq!((&r["input"], &r["error"], &r["status"]), (&json!(format!("input 7 {NASTY}")), &json!(null), &json!("unset")));
    for path in ["/v1/traces/big/spans/nope", "/v1/traces/nope/spans/s0007"] {
        let (status, r) = get(&app, path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert!(r["error"].is_string());
    }
    let (status, r) = get(&app, "/v1/traces/tr%20%C3%BC%2F1/spans/sp%20%F0%9F%99%82").await;
    assert_eq!((status, &r["output"]), (StatusCode::OK, &json!(NASTY)));
    assert_eq!(get(&app, "/v1/traces/tr%20%C3%BC%2F1/spans").await.1["spans"][0]["spanId"], "sp 🙂");

    // Export: JSON lines, sent in more than one piece, and the same text as the library's export of this commit.
    let (status, ct, frames) = post(&app, "/v1/export", json!({})).await;
    assert_eq!((status, ct.as_str()), (StatusCode::OK, "application/x-ndjson"));
    assert!(frames.len() > 1, "the body came in {} piece(s)", frames.len());
    let text = String::from_utf8(frames.concat()).unwrap();
    assert_eq!(text, store.export(&ExportQuery::default()).unwrap().map(|c| c.unwrap()).collect::<String>());
    let got: Vec<Span> = lines(&text);
    assert_eq!(got.len(), 1201);
    assert!(got.windows(2).all(|w| w[0].started_at <= w[1].started_at));
    assert!(got[0].trace_id == "tr ü/1" && got[0].output == NASTY);
    // An empty body is `{}`; a filter with a time range; nothing matches: an empty body.
    let (_, _, frames) = call(&app, Request::post("/v1/export").body(Body::empty()).unwrap()).await;
    assert_eq!(String::from_utf8(frames.concat()).unwrap(), text);
    let (_, _, frames) = post(&app, "/v1/export", json!({"filter": {"traceId": "big", "from": 1100, "to": 1200, "hasError": true}})).await;
    let part: Vec<Span> = lines(std::str::from_utf8(&frames.concat()).unwrap());
    assert_eq!(part.len() as u64, store.count(&magpiedb::Filter { trace_id: Some("big".into()), from: Some(1100), to: Some(1200), has_error: Some(true), ..Default::default() }).unwrap());
    assert!(!part.is_empty() && part.iter().all(|s| s.error.is_some() && (1100..1200).contains(&s.started_at)));
    let (status, ct, frames) = post(&app, "/v1/export", json!({"filter": {"userId": "nobody"}})).await;
    assert_eq!((status, ct.as_str(), frames.concat().len()), (StatusCode::OK, "application/x-ndjson", 0));

    // Scores, with a time range on their own time.
    let (status, ct, frames) = post(&app, "/v1/export/scores", json!({})).await;
    assert_eq!((status, ct.as_str()), (StatusCode::OK, "application/x-ndjson"));
    let text = String::from_utf8(frames.concat()).unwrap();
    assert_eq!(text, store.export_scores(&ScoreExportQuery::default()).unwrap().map(|c| c.unwrap()).collect::<String>());
    let mut scores: Vec<Score> = lines(&text);
    scores.sort_by_key(|s| s.at);
    assert_eq!(scores.iter().map(|s| (s.trace_id.as_str(), s.at)).collect::<Vec<_>>(), [("big", 7), ("tr ü/1", 8)]);
    assert_eq!(scores[1].comment.as_deref(), Some(NASTY));
    let (_, _, frames) = post(&app, "/v1/export/scores", json!({"from": 8, "to": null})).await;
    assert_eq!(lines::<Score>(std::str::from_utf8(&frames.concat()).unwrap()).len(), 1);

    // A request that cannot run is a 400 with a message, before any line is sent.
    for (path, body) in [
        ("/v1/export", json!({"filter": {"userID": "x"}})),
        ("/v1/export", json!({"limit": 5})),
        ("/v1/export", Value::Null),
        ("/v1/export", json!({"filter": {"text": {"words": "!!!"}}})),
        ("/v1/export/scores", json!({"traceId": "big"})),
        ("/v1/export/scores", json!({"from": "yesterday"})),
    ] {
        let (status, ct, frames) = post(&app, path, body.clone()).await;
        let r: Value = serde_json::from_slice(&frames.concat()).unwrap();
        assert_eq!((status, ct.as_str()), (StatusCode::BAD_REQUEST, "application/json"), "{path} {body} -> {r}");
        assert!(r["error"].as_str().is_some_and(|m| !m.is_empty()), "{path} {body} -> {r}");
    }

    // A client that goes away after the first piece. The export holds no handle of the store: the store closes.
    // (That the export then stops: the unit test in src/api.rs.)
    let resp = app.clone().oneshot(Request::post("/v1/export").body(Body::empty()).unwrap()).await.unwrap();
    let mut body = resp.into_body().into_data_stream();
    assert!(body.next().await.unwrap().unwrap().ends_with(b"\n"));
    drop(body);
    drop(app);
    Arc::try_unwrap(store).ok().expect("no other store handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// An answer of the HTTP API without the readable fields that the server adds (ANU-100: `startedAtIso`,
/// `endedAtIso`, `costUsd`, `inputCostUsd`, `outputCostUsd`): the rest is the answer of the engine.
fn without_readable(v: Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(m.into_iter().filter(|(k, _)| !k.ends_with("AtIso") && !k.ends_with("CostUsd") && k != "costUsd").map(|(k, v)| (k, without_readable(v))).collect()),
        Value::Array(a) => Value::Array(a.into_iter().map(without_readable).collect()),
        v => v,
    }
}
