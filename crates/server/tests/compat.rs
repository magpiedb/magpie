//! Gate D of the upgrade design (docs/DESIGN-UPGRADE.md A3): `magpie-server` on a store of a later build. With
//! `--dir`, with `import`, and as a tenant of `--tenants-dir`, it refuses the store, says both versions, and changes
//! not one byte of its folder. (The S3 writer and reader: `tests/s3.rs`.)

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use magpie_server::tenants::Tenants;
use magpie_server::Server;
use magpiedb::{Options, Span, Store};
use serde_json::Value;
use tower::ServiceExt;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-server-compat-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn tree(d: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![d.to_path_buf()];
    while let Some(p) = todo.pop() {
        let Ok(list) = std::fs::read_dir(&p) else { continue };
        for e in list.flatten() {
            let rel = e.path().strip_prefix(d).unwrap().to_path_buf();
            if e.file_type().unwrap().is_dir() {
                todo.push(e.path());
                out.insert(rel, None);
            } else {
                out.insert(rel, Some(std::fs::read(e.path()).unwrap()));
            }
        }
    }
    out
}

/// What differs, but for the empty lock file of a writer, which an open may make.
fn changes(before: &BTreeMap<PathBuf, Option<Vec<u8>>>, after: &BTreeMap<PathBuf, Option<Vec<u8>>>) -> Vec<String> {
    let mut out: Vec<String> = before
        .iter()
        .filter_map(|(p, v)| match after.get(p) {
            None => Some(format!("{} is gone", p.display())),
            Some(w) if w != v => Some(format!("{} changed", p.display())),
            _ => None,
        })
        .collect();
    out.extend(after.iter().filter(|(p, v)| !before.contains_key(*p) && !(*p == Path::new(".magpie-writer.lock") && v.as_ref().is_some_and(|b| b.is_empty()))).map(|(p, _)| format!("{} is new", p.display())));
    out
}

fn set_payload(meta: &Path, n: u64) {
    let mut m: Value = serde_json::from_slice(&std::fs::read(meta).unwrap()).unwrap();
    let mut p: Value = serde_json::from_str(m["payload"].as_str().unwrap()).unwrap();
    p["schema_version"] = n.into();
    m["payload"] = p.to_string().into();
    std::fs::write(meta, serde_json::to_vec(&m).unwrap()).unwrap();
}

/// A store of a later build in `d`: a store of this build whose record and payloads say the next number, with a
/// spool file of the run before. Returns this build's number.
fn later_store(d: &Path) -> u64 {
    let st = Store::open(d, Options { commit_interval: None, ..Options::default() }).unwrap();
    st.write(vec![Span::new("t", "r", "agent_run", 1)]).unwrap();
    st.close().unwrap();
    let m: Value = serde_json::from_slice(&std::fs::read(magpiedb::testing::live(&d).join("meta.json")).unwrap()).unwrap();
    let r = serde_json::from_str::<Value>(m["payload"].as_str().unwrap()).unwrap()["schema_version"].as_u64().unwrap();
    std::fs::write(d.join("store.json"), format!(r#"{{"format":"magpie-store","compat":{}}}"#, r + 1)).unwrap();
    set_payload(&magpiedb::testing::live(&d).join("meta.json"), r + 1);
    set_payload(&magpiedb::testing::live(&d).join("traces").join("meta.json"), r + 1);
    std::fs::create_dir_all(magpiedb::testing::live(&d).join("spool")).unwrap();
    std::fs::write(magpiedb::testing::live(&d).join("spool").join("00000000000000000099.log"), b"spans of the run before").unwrap();
    r
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        match e.file_type().unwrap().is_dir() {
            true => copy_dir(&e.path(), &to.join(e.file_name())),
            false => drop(std::fs::copy(e.path(), to.join(e.file_name())).unwrap()),
        }
    }
}

/// The release fixture of a later build (`testdata/stores/v14-newer`, D255), copied to `d`: (its number, this
/// build's number).
fn newer_fixture(d: &Path) -> (u64, u64) {
    copy_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/stores/v14-newer"), d);
    (u64::from(u32::MAX), this_build())
}

/// This build's number, from the record `store.json` of a new store: no copy of `SCHEMA_VERSION` in this file (a
/// copy here said 12 after schema 13, D282).
fn this_build() -> u64 {
    let d = dir("this-build");
    Store::open(&d, Options { commit_interval: None, ..Options::default() }).unwrap().close().unwrap();
    let record: Value = serde_json::from_slice(&std::fs::read(d.join("store.json")).unwrap()).unwrap();
    std::fs::remove_dir_all(&d).unwrap();
    record["compat"].as_u64().unwrap()
}

/// `later_store`: (its number, this build's number).
fn next_number(d: &Path) -> (u64, u64) {
    let r = later_store(d);
    (r + 1, r)
}

/// Runs the server binary; it must end by itself within 60 s. Its status and its standard error.
fn run(args: &[&str]) -> (bool, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_magpie-server")).args(args).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(60);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            panic!("magpie-server {args:?} served a store of a later build (it did not end in 60 s)");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = child.wait_with_output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn a_server_refuses_a_store_of_a_later_build_and_changes_nothing() {
    for (case, make) in [("the next number", next_number as fn(&Path) -> (u64, u64)), ("the newer fixture", newer_fixture)] {
        refused_by_the_server(case, make);
    }
}

fn refused_by_the_server(case: &str, make: fn(&Path) -> (u64, u64)) {
    let d = dir("dir");
    let (n, r) = make(&d);
    let before = tree(&d);
    let spans = d.with_extension("jsonl");
    std::fs::write(&spans, r#"{"traceId":"t2","spanId":"s","kind":"k","startedAt":5}"#).unwrap();
    let ds = d.to_string_lossy().into_owned();
    for (what, args) in [
        ("--dir", vec!["--dir", &ds, "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"]),
        ("import", vec!["import", "--format", "magpie", "--dir", &ds, spans.to_str().unwrap()]),
    ] {
        let (ok, err) = run(&args);
        let changed = changes(&before, &tree(&d));
        assert!(changed.is_empty(), "{case}, {what}: the folder changed: {changed:?}");
        assert!(!ok, "{case}, {what}: the server ended well on a store of a later build: {err}");
        assert!(err.contains(&format!("format version {n}")) && err.contains(&format!("format version {r}")), "{case}, {what}: the error does not name both versions: {err}");
    }
    std::fs::remove_file(&spans).unwrap();
    std::fs::remove_dir_all(&d).unwrap();
}

/// A tenant whose folder holds a store of a later build answers 503 with the reason, to a read and to a write, and
/// its folder does not change.
#[tokio::test]
async fn a_tenant_of_a_later_build_gets_503_and_keeps_its_bytes() {
    let root = dir("tenants");
    let r = later_store(&root.join("acme"));
    let before = tree(&root.join("acme"));
    let tenants = Arc::new(Tenants::new(&root, Options { commit_interval: None, ..Options::default() }, 4).unwrap());
    let app = Server::with_tenants(tenants.clone(), 16 << 20).http();
    for (path, body) in [("/v1/count", r#"{"filter":{}}"#), ("/v1/scores", r#"{"scores":[{"traceId":"t","name":"q","value":1,"at":1}]}"#)] {
        let req = Request::post(path).header("content-type", "application/json").header("x-magpie-tenant", "acme").body(Body::from(body)).unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let text = String::from_utf8_lossy(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).into_owned();
        let changed = changes(&before, &tree(&root.join("acme")));
        assert!(changed.is_empty(), "{path}: the folder of the tenant changed: {changed:?}");
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{path}: {text}");
        assert!(text.contains(&format!("format version {}", r + 1)) && text.contains(&format!("format version {r}")), "{path}: {text}");
    }
    assert!(tenants.close_all());
    std::fs::remove_dir_all(&root).unwrap();
}
