//! The second customer test of 0.1.0 (2026-12-07): `POST /v1/scores` on a full disk was a `500` ("a bug") with no
//! `Retry-After`, while a span write was a `503`. The docs promise a `503` with `Retry-After` for every write, so an
//! eval job that retries on `503` keeps its scores. A reserve larger than any disk makes every write "full": no disk
//! image is needed, so this runs on every system (the tests of `disk_full.rs` need `hdiutil`).

use std::io::{Read, Write};
use std::process::Command;

mod common;

/// One POST on a new connection: the whole answer (head and body), in lower case.
fn post(port: u16, path: &str, body: &str) -> String {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).expect("the server");
    let head = format!("POST {path} HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n", body.len());
    s.write_all(head.as_bytes()).and_then(|()| s.write_all(body.as_bytes())).expect("the request");
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out.to_ascii_lowercase()
}

#[test]
fn a_score_write_on_a_full_disk_is_a_503_with_retry_after_as_a_span_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
    cmd.args(["--dir", dir.path().join("store").to_str().unwrap(), "--no-ui", "--min-free-mb", "99999999"]);
    let common::Started { mut child, http, .. } = common::start(cmd);
    let span = r#"{"resourceSpans":[{"scopeSpans":[{"spans":[{"traceId":"5b8efff798038103d269b633813fc60c","spanId":"eee19b7ec3c1b174","name":"run","startTimeUnixNano":"1764547200000000000","endTimeUnixNano":"1764547201000000000"}]}]}]}"#;
    let spans = post(http, "/v1/traces", span);
    let scores = post(http, "/v1/scores", r#"{"scores":[{"traceId":"t1","name":"q","value":1,"at":1}]}"#);
    let _ = child.kill();
    let _ = child.wait();
    assert!(spans.starts_with("http/1.1 503") && spans.contains("retry-after: 1"), "a span write on a full disk: {spans}");
    assert!(scores.starts_with("http/1.1 503") && scores.contains("retry-after: 1") && scores.contains("disk_full"), "a score write on a full disk: {scores}");
}
