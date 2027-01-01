//! Deletes for privacy over HTTP (ANU-38): `POST /v1/traces/delete` and `POST /v1/purge` need the write right, stay
//! in the key's tenant, and answer after the commit.

use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use magpiedb::{Durability, Options, Store};
use magpie_server::auth::{new_key, Keys};
use magpie_server::tenants::Tenants;
use magpie_server::Server;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{any_value::Value as Av, AnyValue, KeyValue};
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span};
use prost::Message;
use serde_json::{json, Value};
use tower::ServiceExt;

const T0: u64 = 1_764_000_000_000_000_000;

async fn call(app: &Router, key: Option<&str>, req: axum::http::request::Builder, body: Body) -> (StatusCode, Value) {
    let req = match key {
        Some(k) => req.header("authorization", format!("Bearer {k}")),
        None => req,
    };
    let resp = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = resp.status();
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

async fn post(app: &Router, key: Option<&str>, path: &str, body: Value) -> (StatusCode, Value) {
    let body = if body.is_null() { Body::empty() } else { Body::from(body.to_string()) };
    call(app, key, Request::post(path).header("content-type", "application/json"), body).await
}

async fn otlp(app: &Router, key: &str, spans: Vec<Span>) -> StatusCode {
    let req = ExportTraceServiceRequest { resource_spans: vec![ResourceSpans { scope_spans: vec![ScopeSpans { spans, ..Default::default() }], ..Default::default() }] };
    call(app, Some(key), Request::post("/v1/traces").header("content-type", "application/x-protobuf"), Body::from(req.encode_to_vec())).await.0
}

/// One chat span, the only span of its trace.
fn chat(trace: u8, user: &str, session: &str, prompt: &str) -> Span {
    let kv = |k: &str, v: &str| KeyValue { key: k.into(), value: Some(AnyValue { value: Some(Av::StringValue(v.into())) }), ..Default::default() };
    Span {
        trace_id: vec![trace; 16],
        span_id: vec![trace; 8],
        name: "chat gpt-4o".into(),
        kind: 3,
        start_time_unix_nano: T0 + trace as u64 * 1_000_000,
        end_time_unix_nano: T0 + (trace as u64 + 100) * 1_000_000,
        attributes: vec![kv("gen_ai.operation.name", "chat"), kv("gen_ai.prompt", prompt), kv("user.id", user), kv("session.id", session)],
        ..Default::default()
    }
}

fn hexid(b: u8) -> String {
    format!("{b:02x}").repeat(16)
}

async fn count(app: &Router, key: &str, filter: Value) -> u64 {
    let (status, r) = post(app, Some(key), "/v1/count", json!({ "filter": filter })).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    r["count"].as_u64().unwrap()
}

#[tokio::test]
async fn deletes_need_the_write_right_stay_in_the_tenant_and_answer_after_the_commit() {
    let dir: PathBuf = std::env::temp_dir().join(format!("magpie-server-deletes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut file = String::new();
    let mut key = |tenant: &str, rights: &str| {
        let (key, line) = new_key(tenant, rights).unwrap();
        file += &(line + "\n");
        key
    };
    let (acme, acme_read, globex, initech) = (key("acme", "read,write"), key("acme", "read"), key("globex", "read,write"), key("initech", "read,write"));
    std::fs::write(dir.join("keys.jsonl"), &file).unwrap();
    let keys = Arc::new(Keys::open(dir.join("keys.jsonl"), false).unwrap());
    // No write log and no commit timer: only a call that commits makes a write show.
    let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
    let tenants = Arc::new(Tenants::new(dir.join("tenants"), opts, 10).unwrap());
    let srv = Server::with_tenants(tenants.clone(), 16 << 20).with_keys(keys.clone());
    let app = &srv.http();

    let spans = || vec![chat(0x11, "ann", "s1", "ann asks one"), chat(0x12, "bob", "s1", "bob asks"), chat(0x13, "ann", "s2", "ann asks two"), chat(0x14, "cat", "s3", "cat asks")];
    assert_eq!(otlp(app, &acme, spans()).await, StatusCode::OK);
    assert_eq!(otlp(app, &globex, vec![chat(0x21, "ann", "s1", "ann at globex")]).await, StatusCode::OK);

    // No key: 401. A key with the read right only: 403, and nothing is deleted.
    for path in ["/v1/traces/delete", "/v1/purge"] {
        assert_eq!(post(app, None, path, json!({"userId": "ann"})).await.0, StatusCode::UNAUTHORIZED, "{path}");
        let (status, r) = post(app, Some(&acme_read), path, json!({"userId": "ann"})).await;
        assert_eq!((status, &r["error"]), (StatusCode::FORBIDDEN, &json!("this API key may not write")), "{path}");
    }
    // Refused with a reason: a filter with no condition, an empty id, a field that is not one of the four, no body.
    for (body, why) in [(json!({"filter": {}}), "no condition"), (json!({"userId": ""}), "empty"), (json!({"user": "ann"}), "an unknown name, expected one of `userId`")] {
        let (status, r) = post(app, Some(&acme), "/v1/traces/delete", body.clone()).await;
        assert!(status == StatusCode::BAD_REQUEST && r["error"].as_str().unwrap().contains(why), "{body}: {status} {r}");
    }
    // A body that does not say which traces names the four fields (D591), and quotes nothing of the request.
    let which = "bad request body: say which traces to delete, with one of the fields userId, sessionId, traceIds or filter: {\"sessionId\": \"chat-1\"}";
    for body in [json!({}), Value::Null, json!([]), json!("userId"), json!({"userId": "ann", "sessionId": "s1"})] {
        let (status, r) = post(app, Some(&acme), "/v1/traces/delete", body.clone()).await;
        assert_eq!((status, r["error"].as_str().unwrap()), (StatusCode::BAD_REQUEST, which), "{body}");
    }
    // Not JSON: the place.
    let typed = || Request::post("/v1/traces/delete").header("content-type", "application/json");
    let (status, r) = call(app, Some(&acme), typed(), Body::from("{\"userId\": ")).await;
    assert!(status == StatusCode::BAD_REQUEST && r["error"].as_str().unwrap().contains("at line 1 column 11"), "{status} {r}");

    // A user. The answer comes after the commit: the spans above were never committed by this test, and right
    // after the answer the queries show them, without ann's.
    let (status, r) = post(app, Some(&acme), "/v1/traces/delete", json!({"userId": "ann"})).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!((&r["tracesDeleted"], &r["spansDeleted"], &r["scoresDeleted"], &r["segmentsTouched"]), (&json!(2), &json!(2), &json!(0), &json!(1)), "{r}");
    assert!(r["segmentsWithDeleted"].as_u64().unwrap() >= 1, "{r}");
    assert_eq!((count(app, &acme, json!({})).await, count(app, &acme, json!({"userId": "ann"})).await, count(app, &acme, json!({"text": {"words": "ann"}})).await), (2, 0, 0));
    let (status, _) = call(app, Some(&acme), Request::get(format!("/v1/traces/{}", hexid(0x11))), Body::empty()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, r) = post(app, Some(&acme), "/v1/sessions/find", json!({})).await;
    assert_eq!(r["sessions"].as_array().unwrap().iter().map(|s| (s["sessionId"].as_str().unwrap(), s["traceCount"].as_u64().unwrap())).collect::<Vec<_>>(), [("s3", 1), ("s1", 1)], "{r}");

    // The other tenant still has its ann. (A delete that matches nothing commits what was written before it.)
    let (status, r) = post(app, Some(&globex), "/v1/traces/delete", json!({"userId": "nobody"})).await;
    assert_eq!((status, &r["tracesDeleted"]), (StatusCode::OK, &json!(0)), "{r}");
    assert_eq!(count(app, &globex, json!({"userId": "ann"})).await, 1);
    // A tenant with no store: 404, and no folder is made.
    assert_eq!(post(app, Some(&initech), "/v1/traces/delete", json!({"userId": "ann"})).await.0, StatusCode::NOT_FOUND);
    assert!(!dir.join("tenants/initech").exists());

    // The bytes: the purge leaves no file with deleted documents.
    let (status, r) = post(app, Some(&acme), "/v1/purge", Value::Null).await;
    assert_eq!((status, &r["segmentsWithDeleted"]), (StatusCode::OK, &json!(0)), "{r}");
    assert!(r["docsRemoved"].as_u64().unwrap() >= 2, "{r}");

    // A session, a list of ids, a filter. The spans come again first: a span after a delete starts its trace again.
    assert_eq!(otlp(app, &acme, spans()).await, StatusCode::OK);
    let (_, r) = post(app, Some(&acme), "/v1/traces/delete", json!({"sessionId": "s1"})).await;
    assert_eq!((&r["tracesDeleted"], &r["spansDeleted"]), (&json!(2), &json!(2)), "{r}");
    let (_, r) = post(app, Some(&acme), "/v1/traces/delete", json!({"traceIds": [hexid(0x13), hexid(0x99)]})).await;
    assert_eq!(r["tracesDeleted"], 1, "{r}");
    let (_, r) = post(app, Some(&acme), "/v1/traces/delete", json!({"filter": {"or": [{"userId": "cat"}, {"anySpan": [{"text": {"words": "nothing"}}]}]}})).await;
    assert_eq!(r["tracesDeleted"], 1, "{r}");
    assert_eq!(count(app, &acme, json!({})).await, 0);
    assert_eq!(count(app, &globex, json!({})).await, 1);
    // A text in one field (ANU-162) is for queries: a delete with it, at any level, is refused and deletes nothing.
    for field in ["inputText", "outputText"] {
        let one = json!({ field: {"words": "secretword"} });
        for filter in [json!({"anySpan": [one]}), json!({"root": one}), json!({"or": [{"userId": "ann"}, {"not": {"anySpan": [{"and": [one]}]}}]})] {
            let (status, r) = post(app, Some(&globex), "/v1/traces/delete", json!({ "filter": filter })).await;
            let e = r["error"].as_str().unwrap_or("");
            assert!(status == StatusCode::BAD_REQUEST && e.contains(field) && !e.contains("secretword"), "{filter}: {status} {r}");
        }
    }
    assert_eq!(count(app, &globex, json!({})).await, 1);

    drop((srv, keys));
    assert!(tenants.close_all());
    std::fs::remove_dir_all(dir).unwrap();
}

/// D322: a delete by a filter whose text is over the word limit of `contains` is a `400`, nothing is deleted, and the
/// server goes on: it takes the next spans, and a new server on the same folder starts. The first call is refused at
/// the turn of the delete (the wide span is accepted and in no commit when the request comes), the second at the
/// call. (Before the fix: the `400`, then a `503` for every write, and the store did not open again.)
#[tokio::test]
async fn a_filter_over_the_word_limit_is_a_400_and_the_store_goes_on() {
    let dir: PathBuf = std::env::temp_dir().join(format!("magpie-server-deletes-limit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // A write log on disk and no commit timer: only a call that commits makes a write show.
    let opts = Options { durability: Durability::Disk, commit_interval: None, ..Options::default() };
    let send = |spans: Vec<Span>| ExportTraceServiceRequest { resource_spans: vec![ResourceSpans { scope_spans: vec![ScopeSpans { spans, ..Default::default() }], ..Default::default() }] }.encode_to_vec();
    let all = |app: Router| async move {
        let (status, r) = post(&app, None, "/v1/count", json!({ "filter": {} })).await;
        assert_eq!(status, StatusCode::OK, "{r}");
        r["count"].as_u64().unwrap()
    };
    // 17,000 different words that end in `x`, then `stop`: over the limit of 16,384 in every segment that holds it.
    let wide: String = (0..17_000).map(|i| format!("k{i}x ")).collect::<String>() + "stop";
    let too_wide = json!({"filter": {"anySpan": [{"text": {"contains": "x stop"}}]}});
    {
        let store = Arc::new(Store::open(&dir, opts.clone()).unwrap());
        let srv = Server::new(store.clone(), 16 << 20);
        let app = srv.http();
        let otlp = Request::post("/v1/traces").header("content-type", "application/x-protobuf");
        assert_eq!(call(&app, None, otlp, Body::from(send(vec![chat(0x11, "ann", "s1", &wide)]))).await.0, StatusCode::OK);
        for when in ["at its turn", "at the call"] {
            let (status, r) = post(&app, None, "/v1/traces/delete", too_wide.clone()).await;
            assert!(status == StatusCode::BAD_REQUEST && r["error"].as_str().unwrap_or("").contains("more than 16384 different words"), "{when}: {status} {r}");
            assert_eq!(all(app.clone()).await, 1, "{when}: the span of the refused delete is gone, or the write before the delete is in no commit");
        }
        let otlp = Request::post("/v1/traces").header("content-type", "application/x-protobuf");
        assert_eq!(call(&app, None, otlp, Body::from(send(vec![chat(0x12, "bob", "s1", "bob asks")]))).await.0, StatusCode::OK, "the server takes no spans after the refused delete");
        // A delete that passes: it commits the span before it.
        let (status, r) = post(&app, None, "/v1/traces/delete", json!({"userId": "nobody"})).await;
        assert_eq!((status, &r["tracesDeleted"]), (StatusCode::OK, &json!(0)), "{r}");
        assert_eq!(all(app.clone()).await, 2);
        drop((srv, app));
        Arc::try_unwrap(store).ok().expect("no other store handle").close().unwrap();
    }
    let store = Arc::new(Store::open(&dir, opts).unwrap_or_else(|e| panic!("the store does not open after the refused delete: {e}")));
    let srv = Server::new(store.clone(), 16 << 20);
    assert_eq!(all(srv.http()).await, 2);
    drop(srv);
    Arc::try_unwrap(store).ok().expect("no other store handle").close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
