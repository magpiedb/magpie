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
            "diffTraces" => call("POST", "/v1/traces/diff".into(), Some(arg.clone())).await,
            // What it cost (time, memory, threads) is another number on each machine: not in the example.
            "checkContract" => call("POST", "/v1/contracts/check".into(), Some(arg.clone())).await,
            "verifyContract" => call("POST", "/v1/contracts/verify".into(), Some(arg.clone())).await,
            "whyTraces" => {
                let (status, mut r) = call("POST", "/v1/traces/why".into(), Some(arg.clone())).await;
                assert!(status != StatusCode::OK || r.as_object_mut().unwrap().remove("work").is_some(), "{name}: {r}");
                (status, r)
            }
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
        if SERVER_TAKES.contains(&name.as_str().unwrap()) {
            // The library refuses the short text form; the server takes it (ANU-100, D404): the answer is that
            // of the long form.
            assert_eq!(status, StatusCode::OK, "{name}: {r}");
            let mut long = arg.clone();
            for value in long.as_object_mut().unwrap().values_mut() {
                *value = json!({"words": value.as_str().unwrap()});
            }
            let (code, want) = call("POST", "/v1/count".into(), Some(json!({"filter": long}))).await;
            assert_eq!(code, StatusCode::OK, "{name}: {want}");
            assert_eq!(r, want, "{name}");
            continue;
        }
        if let Some(want) = ex["error"].as_str() {
            // A diff of a trace with no span: the library fails, the server answers 404 with the same message.
            let code = if ex["call"] == "diffTraces" && want.contains(" not found") { StatusCode::NOT_FOUND } else { StatusCode::BAD_REQUEST };
            assert_eq!(status, code, "{name}: {r}");
            let got = r["error"].as_str().unwrap();
            // The server never quotes the request (D262): where the message of the library names a value of the
            // request, the server gives the same message without it, and the hash and length of what it cut out.
            let ok = got.contains(want) || (got.contains("(detail sha256=") && served(want).iter().all(|part| got.contains(part.as_str())));
            assert!(ok, "{name}: {r} does not contain {want:?} (or its parts {:?})", served(want));
            continue;
        }
        // getSession, getSpan: null (no such session, no such span) is a 404 over HTTP
        if (ex["call"] == "getSession" || ex["call"] == "getSpan") && ex["answer"].is_null() {
            assert_eq!(status, StatusCode::NOT_FOUND, "{name}: {r}");
            continue;
        }
        assert_eq!(status, StatusCode::OK, "{name}: {r}");
        let r = without_readable(r);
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

/// Examples that the library refuses and the server takes (ANU-100): the short text form `"text": "refund"`.
const SERVER_TAKES: &[&str] = &["error: text must be words, phrase, contains or prefix", "error: errorText that is not a text", "error: inputText that is not a text", "error: outputText that is not a text"];

/// An answer without the fields the server adds for a person (ANU-100, `input::readable`): ISO times and dollars.
/// The library's answer has the raw numbers only.
fn without_readable(v: Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(m.into_iter().filter(|(k, _)| !k.ends_with("AtIso") && !k.ends_with("CostUsd") && k != "costUsd").map(|(k, v)| (k, without_readable(v))).collect()),
        Value::Array(a) => Value::Array(a.into_iter().map(without_readable).collect()),
        other => other,
    }
}

/// The parts of a message of the library that the server keeps (`src/redact.rs`, D267): serde's kinds in the
/// server's words, and of a message of the engine the words before the first value of the request in it (a quote, a
/// brace, `got`, a digit after `of `) or, for the ones the server words again, its own words.
fn served(want: &str) -> Vec<String> {
    let mut w = want.to_string();
    for (from, to) in [("unknown field `", "an unknown field"), ("unknown variant `", "an unknown name")] {
        while let Some(i) = w.find(from) {
            let end = w[i + from.len()..].find('`').map_or(w.len(), |j| i + from.len() + j + 1);
            w.replace_range(i..end, to);
        }
    }
    if let Some(rest) = w.strip_prefix("invalid type: ") {
        w = format!("a value of the wrong type, expected {}", rest.rsplit_once(", expected ").map_or("", |x| x.1));
    }
    if w.starts_with("invalid value: ") {
        w = "a value that is not allowed".into();
    }
    let reworded = [
        ("invalid query: sort by ", "invalid query: sort by a value that the query does not ask for"),
        ("invalid query: text \"", "invalid query: text has no searchable words"),
        ("cursor is from the list of ", "the cursor is of another list"),
    ];
    if let Some((_, server)) = reworded.iter().find(|(part, _)| w.contains(part)) {
        return vec![server.to_string()];
    }
    let cut = [", got", " got ", "\"", "{", " (this one has"].iter().filter_map(|c| w.find(c)).min().unwrap_or(w.len());
    w.truncate(cut);
    vec![w]
}
