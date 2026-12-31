//! A pack job that fails reaches the operator (the tight pack, ANU-157): `GET /v1/storage` has its reason, and the log
//! has one line for it, once a minute, with the tenant.
//!
//! The process that fails is a child of this test, so its stderr can be read. A file with the name `packs` stands where
//! the folder of the packs must be made.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::Request;
use magpie_server::tenants::Tenants;
use magpie_server::Server;
use magpiedb::{testing, Durability, Options, Store};
use serde_json::{json, Value};
use tower::ServiceExt;

/// A request, of tenant `acme` on a server with tenants.
fn ask(req: axum::http::request::Builder, tenant: bool) -> axum::http::request::Builder {
    if tenant { req.header("x-magpie-tenant", "acme") } else { req }
}

/// The packs in `GET /v1/storage`.
async fn packs(app: &axum::Router, tenant: bool) -> Value {
    let req = ask(Request::get("/v1/storage"), tenant).body(Body::empty()).unwrap();
    let body = axum::body::to_bytes(app.clone().oneshot(req).await.unwrap().into_body(), usize::MAX).await.unwrap();
    let all: Value = serde_json::from_slice(&body).unwrap();
    all["packs"].clone()
}

async fn until(app: &axum::Router, tenant: bool, what: &str, ok: impl Fn(&Value) -> bool) -> Value {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let now = packs(app, tenant).await;
        if ok(&now) {
            return now;
        }
        assert!(Instant::now() < end, "{what}: {now}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// One span over OTLP/HTTP, in JSON.
async fn write(app: &axum::Router, tenant: bool, trace: &str, at: u64) {
    let body = json!({"resourceSpans": [{"scopeSpans": [{"spans": [{"traceId": trace, "spanId": "00000000000000a1", "name": "x",
        "startTimeUnixNano": at.to_string(), "endTimeUnixNano": (at + 1_000_000).to_string(),
        "attributes": [{"key": "gen_ai.prompt", "value": {"stringValue": "a made-up question"}}]}]}]}]});
    let req = ask(Request::post("/v1/traces"), tenant).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap();
    let status = app.clone().oneshot(req).await.unwrap().status();
    assert!(status.is_success(), "{status}");
}

fn now_ns() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64
}

/// Jobs fail three times for one reason, then the reason goes and a job makes a pack.
async fn fails_then_packs(app: axum::Router, tenant: bool, folder: &Path) {
    write(&app, tenant, "00000000000000000000000000000001", now_ns()).await; // too new for a pack; it makes the store of a tenant
    let before = packs(&app, tenant).await;
    assert!(before["jobsFailed"] == 0 && before.get("lastError").is_some_and(Value::is_null), "no job has failed yet: {before}");
    std::fs::write(folder.join("packs"), b"in the way").unwrap();
    write(&app, tenant, "00000000000000000000000000000002", 1_600_000_000_000_000_000).await;
    let failed = until(&app, tenant, "a job fails", |p| p["jobsFailed"].as_u64().unwrap() >= 3).await;
    assert!(failed["lastError"].as_str().is_some_and(|e| e.contains("os error")), "the status has no reason of the failed job: {failed}");
    std::fs::remove_file(folder.join("packs")).unwrap();
    until(&app, tenant, "a job is tried again", |p| p["jobsDone"].as_u64().unwrap() >= 1).await;
}

#[tokio::test]
async fn child_with_a_failing_pack_job() {
    let Ok(dir) = std::env::var("MAGPIE_PACK_ERRORS_DIR") else { return };
    let (one, many) = (Path::new(&dir).join("one"), Path::new(&dir).join("many"));
    let opts = testing::packs_for_a_test(Options { durability: Durability::None, commit_interval: Some(Duration::from_millis(20)), ..magpie_server::store_options() }, Duration::from_secs(3600), Duration::from_millis(20));
    let store = Arc::new(Store::open(&one, opts.clone()).unwrap());
    fails_then_packs(Server::new(store, 1 << 20).http(), false, &one).await;
    let tenants = Arc::new(Tenants::new(&many, opts, 4).unwrap());
    fails_then_packs(Server::with_tenants(tenants, 1 << 20).http(), true, &many.join("acme")).await;
}

#[test]
fn a_failed_pack_job_is_in_the_status_and_once_in_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["child_with_a_failing_pack_job", "--exact", "--nocapture"])
        .env("MAGPIE_PACK_ERRORS_DIR", dir.path())
        .output()
        .unwrap();
    let (log, said) = (String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));
    assert!(out.status.success(), "{log}\n{said}");
    let lines: Vec<&str> = log.lines().filter(|l| l.starts_with("magpie-server: the tight pack")).collect();
    assert_eq!(lines.len(), 2, "one line for the store and one for the tenant, though each failed three times or more: {log}");
    assert!(lines[0].starts_with("magpie-server: the tight pack: the pack work failed: ") && lines[0].contains("os error"), "{log}");
    assert!(lines[1].starts_with("magpie-server: the tight pack of tenant \"acme\": the pack work failed: "), "{log}");
}
