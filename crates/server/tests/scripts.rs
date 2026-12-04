//! The scripts of `scripts/` (ANU-83): `send-trace.sh` exits nonzero when a run is not accepted (no connection, an
//! HTTP error, an OTLP partial success that refused spans) and still tries every run; a model name with a quote is
//! sent as JSON; `demo.sh` stops its server and deletes its store when a live run of its start fails.
//! Needs bash and curl.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use magpiedb::{Durability, Filter, Options, Store};
use magpie_server::auth::{new_key, Keys};
use magpie_server::Server;

fn script(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts").join(name)
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("magpie-server-scripts-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").expect("a free port").local_addr().expect("address").port()
}

/// `send-trace.sh` with `args`: exit code, stdout, stderr.
fn send(url: &str, args: &[&str]) -> (i32, String, String) {
    let out = Command::new("bash").arg(script("send-trace.sh")).args(["--url", url]).args(args).output().expect("bash");
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// An HTTP server that answers every request with `200` and `body` (JSON): what a server that refused some spans
/// sends. Returns its URL.
fn fake(body: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let mut conn: TcpStream = conn;
            let mut req = Vec::new();
            let mut buf = [0u8; 65536];
            // Read the head, then the body by its length: curl waits for the answer only after it sent all.
            loop {
                let n = conn.read(&mut buf).unwrap_or(0);
                req.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&req).to_ascii_lowercase();
                if let Some(end) = text.find("\r\n\r\n") {
                    let len = text.lines().find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                    if req.len() >= end + 4 + len {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let _ = write!(conn, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
        }
    });
    url
}

#[tokio::test(flavor = "multi_thread")]
async fn send_trace_exits_nonzero_when_a_run_is_not_accepted() {
    let dir = temp("send");
    let store = Arc::new(Store::open(dir.join("store"), Options { durability: Durability::None, commit_interval: None, ..Options::default() }).unwrap());
    let (key, line) = new_key("default", "read,write").unwrap();
    std::fs::write(dir.join("keys.jsonl"), line).unwrap();
    let keys = Arc::new(Keys::open(dir.join("keys.jsonl"), true).unwrap());
    let app = Server::new(store.clone(), 1 << 20).with_keys(keys).http();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await });
    let run = |url: String, args: Vec<String>| tokio::task::spawn_blocking(move || send(&url, &args.iter().map(String::as_str).collect::<Vec<_>>()));
    let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();

    // No key: 401 for each run. Every run is tried, the summary stays, and the exit code says it failed.
    let (code, out, err) = run(url.clone(), args(&["--count", "2"])).await.unwrap();
    assert_ne!(code, 0, "{out}{err}");
    assert!(out.contains("send-trace: 0 of 2 runs accepted") && err.contains("HTTP 401"), "{out}{err}");

    // With the key: accepted, exit 0.
    let (code, out, err) = run(url.clone(), args(&["--key", &key])).await.unwrap();
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("send-trace: 1 of 1 runs accepted"), "{out}{err}");

    // A model name with a quote and a backslash is sent as JSON: in the attribute and in the span name.
    let model = r#"quoted"model\back"#;
    let (code, out, err) = run(url.clone(), args(&["--key", &key, "--model", model])).await.unwrap();
    assert_eq!(code, 0, "{out}{err}");
    let s = store.clone();
    let (by_model, by_name) = tokio::task::spawn_blocking(move || {
        s.commit().unwrap();
        let count = |f: Filter| s.count(&f).unwrap();
        (count(Filter { model: Some(model.into()), ..Default::default() }), count(Filter { name: Some(format!("chat {model}")), ..Default::default() }))
    })
    .await
    .unwrap();
    assert_eq!((by_model, by_name), (1, 1));

    // No server on the port: the connection is refused, every run is tried.
    let (code, out, err) = run(format!("http://127.0.0.1:{}", free_port()), args(&["--count", "3"])).await.unwrap();
    assert_ne!(code, 0, "{out}{err}");
    assert!(out.contains("send-trace: 0 of 3 runs accepted"), "{out}{err}");

    // HTTP 200 with a partial success that refused spans: the run is not accepted.
    let partial = fake(r#"{"partialSuccess": {"rejectedSpans": "1", "errorMessage": "1 span(s) refused. bad end time"}}"#);
    let (code, out, err) = run(partial, args(&[])).await.unwrap();
    assert_ne!(code, 0, "{out}{err}");
    assert!(out.contains("send-trace: 0 of 1 runs accepted") && err.contains("bad end time"), "{out}{err}");
    // A partial success with no refused span is a warning (OTLP): the run is accepted.
    let warning = fake(r#"{"partialSuccess": {"rejectedSpans": "0", "errorMessage": "a warning"}}"#);
    let (code, out, err) = run(warning, args(&[])).await.unwrap();
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("send-trace: 1 of 1 runs accepted"), "{out}{err}");

    server.abort();
    let _ = server.await;
    drop(store); // a connection task of the stopped server may still hold a handle; nothing is left to commit
    std::fs::remove_dir_all(dir).unwrap();
}

/// A port `p` with `p - 1` free too: `demo.sh` puts gRPC on `p - 1`.
fn two_free_ports() -> u16 {
    loop {
        let p = free_port();
        if p > 1024 && TcpListener::bind(("127.0.0.1", p - 1)).is_ok() {
            return p;
        }
    }
}

/// `demo.sh` on `port` with the curl of `bin`, for at most 60 s: its exit (None: it did not stop; it is stopped) and
/// its stderr.
fn demo(port: u16, bin: &Path, tmp: &Path) -> (Option<std::process::ExitStatus>, String) {
    let mut child = Command::new("bash")
        .arg(script("demo.sh"))
        .args(["--empty", "--no-build", "--no-open", "--port", &port.to_string()])
        .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()))
        .env("TMPDIR", tmp)
        .env("MAGPIE_BIN", env!("CARGO_BIN_EXE_magpie-server"))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut err = child.stderr.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let end = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break Some(s);
        }
        if Instant::now() > end {
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if status.is_none() {
        let _ = Command::new("kill").args(["-TERM", &child.id().to_string()]).status(); // its cleanup stops the server
        let _ = child.wait();
    }
    (status, reader.join().unwrap())
}

#[test]
fn demo_stops_and_cleans_up_when_a_live_run_fails() {
    let dir = temp("demo");
    let tmp = dir.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    // A curl that fails every OTLP export (as with no connection) and passes everything else to the real curl.
    let real = String::from_utf8(Command::new("sh").args(["-c", "command -v curl"]).output().unwrap().stdout).unwrap();
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("curl"), format!("#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in */v1/traces) exit 7 ;; esac; done\nexec {} \"$@\"\n", real.trim())).unwrap();
    assert!(Command::new("chmod").arg("+x").arg(bin.join("curl")).status().unwrap().success());

    // `demo.sh` takes a fixed port, so another process can take it after `two_free_ports` looked: the script then
    // ends at its check of the ports, or the server cannot bind. That is not what this test checks: new ports, again.
    // Only for these two; any other end, or no end, fails at once.
    let taken = |status: &Option<std::process::ExitStatus>, log: &str| {
        status.is_some()
            && log.lines().any(|l| {
                (l.starts_with("magpie-server: cannot listen on ") && l.contains("Address already in use"))
                    || (l.contains("demo:") && l.contains(" is in use. Stop what runs there"))
            })
    };
    let (port, status, log) = (0..5)
        .map(|_| {
            let port = two_free_ports();
            let (status, log) = demo(port, &bin, &tmp);
            (port, status, log)
        })
        .find(|(_, status, log)| !taken(status, log))
        .expect("five times a port was taken before demo.sh used it");
    let status = status.unwrap_or_else(|| panic!("demo.sh did not stop after a failed live run:\n{log}"));
    assert_eq!(status.code(), Some(1), "{log}");
    assert!(log.contains("not accepted") && log.contains("the temp store is deleted"), "{log}");
    assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0, "a temp store is left:\n{log}");
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err(), "the server still runs:\n{log}");
    std::fs::remove_dir_all(dir).unwrap();
}
