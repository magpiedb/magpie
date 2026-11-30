//! The shared JSON examples (testdata/query-examples.json) through the HTTP API. The Node package runs the same file
//! (bindings/node/test/examples.test.mjs) and must get the same answers.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use magpiedb::{Durability, Options, Span, Store};
use magpie_server::Server;
use serde_json::{json, Value};
use tower::ServiceExt;

#[tokio::test]
async fn query_examples() {
    let file: Value = serde_json::from_str(include_str!("../../../testdata/query-examples.json")).unwrap();
    let dir = std::env::temp_dir().join(format!("magpie-server-examples-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Arc::new(Store::open(&dir, Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap());
    let app = Server::new(store.clone(), 1 << 20).http();
    let call = |method: &str, path: String, body: Option<Value>| {
        let req = Request::builder().method(method).uri(path).header("content-type", "application/json");
        let req = req.body(body.map_or(Body::empty(), |b| Body::from(b.to_string()))).unwrap();
        let app = app.clone();
        async move {
            let resp = app.oneshot(req).await.unwrap();
            let status = resp.status();
            let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
            (status, serde_json::from_slice::<Value>(&body).unwrap())
        }
    };

    // Spans in: the server takes them over OTLP only, so they go to the store directly (as core `Span` JSON).
    let spans: Vec<Span> = serde_json::from_value(file["spans"].clone()).unwrap();
    store.write(spans).unwrap();
    let (status, r) = call("POST", "/v1/scores".into(), Some(json!({"scores": file["scores"]}))).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    store.commit().unwrap();

    for ex in file["examples"].as_array().unwrap() {
        let (name, arg) = (&ex["name"], ex["arg"].clone());
        let id = || arg.as_str().unwrap().to_owned();
        let (status, r) = match ex["call"].as_str().unwrap() {
            "search" | "searchPage" => call("POST", "/v1/search".into(), Some(arg.clone())).await,
            "count" => call("POST", "/v1/count".into(), Some(json!({"filter": arg}))).await,
            "findTraces" => call("POST", "/v1/traces/find".into(), Some(arg.clone())).await,
            "aggregate" => call("POST", "/v1/aggregate".into(), Some(arg.clone())).await,
            "getTrace" => call("GET", format!("/v1/traces/{}", id()), None).await,
            "getScores" => call("GET", format!("/v1/traces/{}/scores", id()), None).await,
            "getSessionScores" => call("GET", format!("/v1/sessions/{}/scores", id()), None).await,
            "aggregateScores" => call("POST", "/v1/scores/aggregate".into(), Some(arg.clone())).await,
            "traceSpans" => {
                // GET /v1/traces/{traceId}/spans?limit=..&cursor=..
                let params: Vec<String> = ["limit", "cursor"]
                    .iter()
                    .filter(|k| !arg[**k].is_null())
                    .map(|k| format!("{k}={}", arg[*k].as_str().map_or_else(|| arg[*k].to_string(), str::to_owned)))
                    .collect();
                call("GET", format!("/v1/traces/{}/spans?{}", arg["traceId"].as_str().unwrap(), params.join("&")), None).await
            }
            "getSpan" => call("GET", format!("/v1/traces/{}/spans/{}", arg["traceId"].as_str().unwrap(), arg["spanId"].as_str().unwrap()), None).await,
            "writeScores" => call("POST", "/v1/scores".into(), Some(json!({"scores": arg}))).await,
            "findSessions" => call("POST", "/v1/sessions/find".into(), Some(arg.clone())).await,
            "getSession" => call("GET", format!("/v1/sessions/{}", id()), None).await,
            // Not an HTTP route (spans come in over OTLP): to the store, as the first spans. An error is a 400 here.
            "write" => match serde_json::from_value::<Vec<Span>>(arg.clone()).map_err(|e| e.to_string()).and_then(|spans| store.write(spans).map_err(|e| e.to_string())) {
                Ok(n) => {
                    store.commit().unwrap();
                    (StatusCode::OK, json!(n))
                }
                Err(e) => (StatusCode::BAD_REQUEST, json!({"error": e})),
            },
            other => panic!("{name}: unknown call {other}"),
        };
        if let Some(want) = ex["error"].as_str() {
            assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {r}");
            assert!(r["error"].as_str().unwrap().contains(want), "{name}: {r} does not contain {want:?}");
            continue;
        }
        // getSession, getSpan: null (no such session, no such span) is a 404 over HTTP
        if (ex["call"] == "getSession" || ex["call"] == "getSpan") && ex["answer"].is_null() {
            assert_eq!(status, StatusCode::NOT_FOUND, "{name}: {r}");
            continue;
        }
        assert_eq!(status, StatusCode::OK, "{name}: {r}");
        let got = match ex["call"].as_str().unwrap() {
            "search" | "getTrace" => &r["spans"],
            "count" => &r["count"],
            "aggregate" | "aggregateScores" => &r["rows"],
            "getScores" | "getSessionScores" => &r["scores"],
            "writeScores" => &r["written"],
            _ => &r,
        };
        assert_eq!(got, &ex["answer"], "{name}");
    }
    drop(app);
    Arc::try_unwrap(store).ok().expect("no other store handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
