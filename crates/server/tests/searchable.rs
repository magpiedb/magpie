//! How long after its `200` a span is found by a search, with the binary's defaults (user review F9: the README said
//! "about 0.5 s"; the guide saw 1.1 to 1.2 s on a busy Mac). A timed run: not in the normal suite. Run it alone, on a
//! quiet machine on AC power (AGENTS.md rule 2):
//!
//!   cargo test --release -p magpie-server --test searchable -- --ignored --nocapture
//!
//! It prints one line of JSON: the counts of sends per time bucket, and the least, the middle and the most. Each
//! send comes after 1 s with no write, so the commit timer starts at that send (the store commits 0.5 s after the
//! first write that waits, `Options::commit_interval`): the delay is the timer, then the commit (with
//! `--durability disk` a full flush of the disk), then the new reader. A send that comes while the timer runs is
//! found sooner.

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::Command;
use std::time::{Duration, Instant};

/// One HTTP/1.1 request; the body of the answer.
fn post(port: u16, path: &str, body: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(s, "POST {path} HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    assert!(out.starts_with("HTTP/1.1 200"), "{path}: {out}");
    out.split_once("\r\n\r\n").unwrap().1.to_owned()
}

#[test]
#[ignore = "timed: run alone on a quiet machine"]
fn a_span_is_searchable_after_the_next_commit() {
    const SENDS: usize = 40;
    let dir = std::env::temp_dir().join(format!("magpie-searchable-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
    cmd.args(["--dir", dir.join("store").to_str().unwrap(), "--durability", "disk", "--no-ui"]);
    let started = common::start(cmd);
    let mut ms = Vec::new();
    for i in 0..SENDS {
        std::thread::sleep(Duration::from_secs(1));
        let word = format!("visibleword{i}");
        let body = format!(
            r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{{"traceId":"{:032x}","spanId":"{:016x}","name":"chat m","startTimeUnixNano":"1764000000000000000","attributes":[{{"key":"gen_ai.completion","value":{{"stringValue":"{word}"}}}}]}}]}}]}}]}}"#,
            i + 1,
            i + 1
        );
        post(started.http, "/v1/traces", &body);
        let sent = Instant::now();
        let query = format!(r#"{{"filter":{{"text":{{"words":"{word}"}}}}}}"#);
        while post(started.http, "/v1/count", &query) != r#"{"count":1}"# {
            assert!(sent.elapsed() < Duration::from_secs(30), "{word} not found in 30 s");
            std::thread::sleep(Duration::from_millis(10));
        }
        ms.push(sent.elapsed().as_millis() as u64);
    }
    assert!(Command::new("kill").args(["-TERM", &started.child.id().to_string()]).status().unwrap().success());
    let mut child = started.child;
    assert!(child.wait().unwrap().success());
    std::fs::remove_dir_all(&dir).unwrap();

    let bucket = |lo: u64, hi: u64| ms.iter().filter(|m| (lo..hi).contains(m)).count();
    let mut sorted = ms.clone();
    sorted.sort_unstable();
    let edges = [0, 500, 600, 750, 1000, 1250, 1500, 2000, u64::MAX];
    let buckets: Vec<String> = edges.windows(2).map(|w| format!(r#""{}-{}ms":{}"#, w[0], if w[1] == u64::MAX { "".into() } else { w[1].to_string() }, bucket(w[0], w[1]))).collect();
    println!(
        r#"{{"sends":{SENDS},"durability":"disk","commitIntervalMs":500,"pollMs":10,"buckets":{{{}}},"minMs":{},"medianMs":{},"maxMs":{},"allMs":{:?}}}"#,
        buckets.join(","),
        sorted[0],
        sorted[SENDS / 2],
        sorted[SENDS - 1],
        ms
    );
    // What the code makes sure of: never before the timer of 0.5 s (minus the poll's 10 ms).
    assert!(sorted[0] >= 490, "a span was found {} ms after its 200, before the commit timer", sorted[0]);
}
