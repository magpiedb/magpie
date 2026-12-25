//! Linux with glibc: the server gives freed memory back once it rests after big answers (F193, `src/give_back.rs`).
//! It starts the real binary: only the binary starts the task.
#![cfg(all(target_os = "linux", target_env = "gnu"))]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::Command;
use std::time::{Duration, Instant};

mod common;

struct Kill(std::process::Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// One request on its own connection. Returns the answer, with its head.
fn ask(port: u16, head: &str, body: &str) -> Vec<u8> {
    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(c, "{head} HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut answer = Vec::new();
    c.read_to_end(&mut answer).unwrap();
    assert!(answer.starts_with(b"HTTP/1.1 200"), "{}", String::from_utf8_lossy(&answer[..answer.len().min(300)]));
    answer
}

/// The memory of the process that is not a file, in MB.
fn anon_mb(pid: u32) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let kb = status.lines().find_map(|l| l.strip_prefix("RssAnon:")).unwrap().trim().trim_end_matches(" kB").parse::<u64>().unwrap();
    kb / 1024
}

#[test]
fn a_burst_of_big_answers_leaves_no_big_resting_memory() {
    const TRACE: &str = "abababababababababababababababab";
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
    cmd.arg("--dir").arg(dir.path().join("store")).args(["--durability", "none"]);
    let started = common::start(cmd);
    let (port, server) = (started.http, Kill(started.child));
    let pid = server.0.id();

    // One trace of 24 MB: 1,500 spans, each with 16 KB of text.
    for part in 0..15 {
        let spans: Vec<String> = (0..100)
            .map(|i| {
                let n = part * 100 + i;
                let text: String = (0..1600).map(|w| format!("w{:08} ", (n * 1600 + w) as u64 * 2_654_435_761 % 100_000_000)).collect();
                format!(r#"{{"traceId":"{TRACE}","spanId":"{:016x}","name":"chat","kind":1,"startTimeUnixNano":"{}","endTimeUnixNano":"{}","attributes":[{{"key":"gen_ai.operation.name","value":{{"stringValue":"chat"}}}},{{"key":"input.value","value":{{"stringValue":"{text}"}}}}]}}"#, n + 1, 1_793_500_000_000_000_000u64 + n as u64, 1_793_500_000_001_000_000u64 + n as u64)
            })
            .collect();
        ask(port, "POST /v1/traces", &format!(r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{}]}}]}}]}}"#, spans.join(",")));
    }
    // A query sees them a moment later.
    let start = Instant::now();
    while !ask(port, "POST /v1/count", "{}").ends_with(b"{\"count\":1500}\n") {
        assert!(start.elapsed() < Duration::from_secs(60), "the spans are not there");
        std::thread::sleep(Duration::from_millis(100));
    }

    let readers: Vec<_> = (0..16).map(|_| std::thread::spawn(move || ask(port, &format!("GET /v1/traces/{TRACE}"), ""))).collect();
    for r in readers {
        assert!(r.join().unwrap().len() > 20 << 20, "the whole trace");
    }
    let after = anon_mb(pid);
    // The server rests now. No request here: only what it does by itself.
    let start = Instant::now();
    let mut rest = after;
    while rest > after / 2 && start.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_millis(500));
        rest = anon_mb(pid);
    }
    eprintln!("anonymous memory: {after} MB after the burst, {rest} MB after {:?}", start.elapsed());
    assert!(after > 200, "the burst left {after} MB: too little for this test to say anything");
    assert!(rest <= after / 2, "{after} MB after the burst, and still {rest} MB a minute later");
}
