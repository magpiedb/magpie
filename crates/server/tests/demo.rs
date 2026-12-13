//! `magpie-server demo` and the default store folder (ANU-95): the path of a new user, from the binary. The demo
//! writes its samples, starts, prints the viewer address first; the viewer page loads; a search finds a sample run;
//! a second run replaces the samples (no copies); a busy port 4318 does not stop it. With no `--dir`, the server
//! and the demo use the data folder of the user.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use serde_json::Value;

mod common;

fn server() -> Command {
    Command::new(env!("CARGO_BIN_EXE_magpie-server"))
}

/// One request on a new connection (HTTP/1.0: no chunks): the status and the body.
fn request(port: u16, method: &str, path: &str, body: &str) -> (u16, String) {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).expect("the server");
    let head = format!("{method} {path} HTTP/1.0\r\nhost: 127.0.0.1\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n", body.len());
    s.write_all(head.as_bytes()).and_then(|()| s.write_all(body.as_bytes())).expect("the request");
    let mut out = String::new();
    s.read_to_string(&mut out).expect("the answer");
    let (head, body) = out.split_once("\r\n\r\n").unwrap_or((&out, ""));
    (head.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0), body.to_owned())
}

fn post(port: u16, path: &str, body: &str) -> Value {
    let (code, body) = request(port, "POST", path, body);
    assert_eq!(code, 200, "{path}: {body}");
    serde_json::from_str(&body).unwrap()
}

/// A started server that is killed when the test ends, also when it fails.
struct Running(common::Started);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.child.kill();
        let _ = self.0.child.wait();
    }
}

impl Running {
    /// Stops it as Ctrl-C does; returns all it wrote to stderr.
    fn stop(mut self) -> String {
        assert!(Command::new("kill").args(["-TERM", &self.0.child.id().to_string()]).status().unwrap().success());
        assert!(self.0.child.wait().unwrap().success());
        let err = std::mem::replace(&mut self.0.err, std::thread::spawn(String::new));
        err.join().unwrap()
    }
}

/// The environment of a new user whose home folder is `home` (and nothing else of this machine's data folders).
fn as_user(cmd: &mut Command, home: &Path) {
    cmd.env("HOME", home).env_remove("XDG_DATA_HOME").env_remove("LOCALAPPDATA");
}

/// The data folder `demo::data_dir` gives for `home` on this system.
fn data_dir(home: &Path) -> PathBuf {
    let h = home.as_os_str().to_owned();
    magpie_server::demo::data_dir_of(std::env::consts::OS, |k| (k == "HOME").then(|| h.clone())).unwrap()
}

#[test]
fn the_demo_shows_sample_runs_in_the_viewer_and_a_search_finds_them() {
    let home = tempfile::tempdir().unwrap();
    let mut cmd = server();
    cmd.arg("demo");
    as_user(&mut cmd, home.path());
    let run = Running(common::start(cmd));
    let port = run.0.http;
    let store = data_dir(home.path()).join("demo");
    assert!(common::row(&run.0.line, "Data").unwrap().starts_with(&format!("{} (", store.display())), "the default demo folder: {}", run.0.line);

    // The viewer page.
    let (code, page) = request(port, "GET", "/", "");
    assert_eq!(code, 200);
    assert!(page.contains("<html") || page.contains("<!doctype html") || page.contains("<!DOCTYPE html"), "{}", &page[..page.len().min(300)]);

    // A search finds a sample run: the phrase of the support bot, and its tool call.
    let found = post(port, "/v1/traces/find", r#"{"anySpan": [{"text": {"phrase": "refund policy"}}], "limit": 50}"#);
    assert!(found["count"].as_u64().unwrap() >= 1, "{found}");
    let all = post(port, "/v1/traces/find", r#"{"limit": 1000}"#);
    let traces = all["count"].as_u64().unwrap();
    let failed = post(port, "/v1/traces/find", r#"{"anySpan": [{"hasError": true}], "limit": 1000}"#)["count"].as_u64().unwrap();
    let retry = post(port, "/v1/count", r#"{"filter": {"errorText": {"words": "timeout"}}}"#)["count"].as_u64().unwrap();
    let sessions = post(port, "/v1/sessions/find", r#"{"limit": 100}"#);
    let models = post(port, "/v1/aggregate", r#"{"groupBy": {"field": "model"}, "metrics": ["inputTokens", "outputTokens", "costNanos"]}"#);
    let scored = |name: &str| post(port, "/v1/scores/aggregate", &format!(r#"{{"score": {{"name": "{name}"}}}}"#))["rows"][0]["count"].as_u64().unwrap_or(0);
    assert!(traces >= 20 && failed >= 4 && retry == 2, "traces {traces}, failed {failed}, timeouts {retry}");
    assert!(sessions["sessions"].as_array().is_some_and(|s| s.len() >= 6), "{sessions}");
    let rows = models["rows"].as_array().unwrap();
    for m in ["gpt-4o-mini", "claude-sonnet-4-5", "gpt-4.1"] {
        let row = rows.iter().find(|r| r["key"] == m).unwrap_or_else(|| panic!("{m}: {models}"));
        assert!(row["sums"].as_array().unwrap().iter().all(|v| v.as_f64().unwrap() > 0.0), "{m}: {row}");
    }
    assert!(scored("helpfulness") >= 10 && scored("task_success") == 2, "{} {}", scored("helpfulness"), scored("task_success"));

    // The viewer address comes first, before the start message of the server.
    let err = run.stop();
    let viewer = format!("Magpie demo: open http://127.0.0.1:{port}/ in your browser.");
    let (at_viewer, at_start) = (err.find(&viewer).unwrap_or_else(|| panic!("{err}")), err.find(" is running. Stop it with Ctrl-C.").unwrap());
    assert!(at_viewer < at_start, "{err}");
    assert!(err.contains(&format!("{traces} sample agent runs")), "{err}");

    // Again on the same store: the samples are replaced, not added.
    let mut cmd = server();
    cmd.arg("demo");
    as_user(&mut cmd, home.path());
    let run = Running(common::start(cmd));
    let again = post(run.0.http, "/v1/traces/find", r#"{"limit": 1000}"#)["count"].as_u64().unwrap();
    assert_eq!(again, traces);
    run.stop();
}

/// With no `--dir`, the server keeps its store in the data folder of the user, not where it starts. No home
/// folder: `--dir` is required, as before.
#[test]
fn the_server_with_no_dir_uses_the_data_folder_of_the_user() {
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    // A wrong flag stops the start before any folder is made.
    let mut cmd = server();
    cmd.current_dir(cwd.path()).args(["--auth", "keys"]).stdin(Stdio::null());
    as_user(&mut cmd, home.path());
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!data_dir(home.path()).exists(), "a wrong flag made {}", data_dir(home.path()).display());
    let mut cmd = server();
    cmd.current_dir(cwd.path()).arg("--no-ui");
    as_user(&mut cmd, home.path());
    let run = Running(common::start(cmd));
    let store = data_dir(home.path()).join("traces");
    assert_eq!(common::row(&run.0.line, "Data"), Some(format!("{} (0 spans)", store.display()).as_str()), "{}", run.0.line);
    run.stop();
    assert!(store.join("store.json").is_file(), "the store is in {}", store.display());
    assert_eq!(std::fs::read_dir(cwd.path()).unwrap().count(), 0, "nothing where the server started");
    // Traces hold prompts: the data folder the server made is for this user alone (on Linux a home folder is often
    // readable by others).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(data_dir(home.path())).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "the data folder is {mode:o}");
    }

    let out = server().env_remove("HOME").env_remove("XDG_DATA_HOME").env_remove("LOCALAPPDATA").stdin(Stdio::null()).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(err.contains("--dir or --tenants-dir is required") && err.contains("HOME"), "{err}");
}

/// A supervisor may stop the server as soon as it reads the start line: that is a clean stop too (exit code 0). Before,
/// the server heard SIGTERM only a moment after that line, and one that came sooner killed it.
#[cfg(unix)]
#[test]
fn a_stop_right_after_the_start_line_is_a_clean_one() {
    for _ in 0..3 {
        let home = tempfile::tempdir().unwrap();
        let mut cmd = server();
        cmd.current_dir(home.path()).arg("--no-ui");
        as_user(&mut cmd, home.path());
        let mut run = Running(common::start(cmd));
        // SAFETY: a signal to our own child, which was not waited for yet.
        assert_eq!(unsafe { libc::kill(run.0.child.id() as i32, libc::SIGTERM) }, 0);
        let status = run.0.child.wait().unwrap();
        assert_eq!(status.code(), Some(0), "{status:?}");
    }
}

/// The demo with what it cannot do, and with its store open in another server.
#[test]
fn the_demo_refuses_what_it_cannot_show() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().join("demo");
    let t = dir.path().join("tenants");
    for (args, want) in [(&["--dir", d.to_str().unwrap(), "--no-ui"][..], "--no-ui"), (&["--tenants-dir", t.to_str().unwrap(), "--auth", "trusted-header"], "--tenants-dir")] {
        let out = server().arg("demo").args(args).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {err}");
        assert!(err.contains("demo:") && err.contains(want), "{args:?}: {err}");
    }
    let mut cmd = server();
    cmd.args(["demo", "--dir", d.to_str().unwrap()]);
    let run = Running(common::start(cmd));
    let out = server().args(["demo", "--dir", d.to_str().unwrap(), "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"]).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("is open in another magpie-server"), "{err}");
    run.stop();
}

/// `demo --dir` on a store that has real traces: refused, and nothing is written (the made-up runs would mix with
/// the real ones, and sums of cost and tokens would be wrong).
#[test]
fn the_demo_does_not_write_into_a_store_with_real_traces() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().join("real");
    {
        let store = magpiedb::Store::open(&d, magpiedb::Options::default()).unwrap();
        let mut s = magpiedb::Span::new("aa11", "bb22", "model_generation", 1_700_000_000_000);
        s.input = "a real prompt".into();
        store.upsert(vec![s]).unwrap();
        store.commit().unwrap();
        store.close().unwrap();
    }
    // Before the fix the demo wrote its samples and served: a child that still runs after 60 s is killed and fails.
    let mut child = server()
        .args(["demo", "--dir", d.to_str().unwrap(), "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stderr.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = pipe.read_to_string(&mut s);
        s
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let code = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st.code();
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the demo started on a store with real traces: {}", reader.join().unwrap());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let err = reader.join().unwrap();
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("demo:") && err.contains("1 span that is not a demo sample"), "{err}");
    let store = magpiedb::Store::open(&d, magpiedb::Options { read_only: true, ..Default::default() }).unwrap();
    assert_eq!(store.count(&magpiedb::Filter::default()).unwrap(), 1, "no sample was written");
}

/// The demo's own store after the user sent traces to it (its banner says how) or ran `doctor` on it: a second
/// `demo` replaces the samples and keeps those traces, it does not refuse its own store.
#[test]
fn a_demo_store_with_own_traces_still_gets_the_samples() {
    let home = tempfile::tempdir().unwrap();
    let mut cmd = server();
    cmd.arg("demo");
    as_user(&mut cmd, home.path());
    let run = Running(common::start(cmd));
    let traces = post(run.0.http, "/v1/traces/find", r#"{"limit": 1000}"#)["count"].as_u64().unwrap();
    let own = r#"{"resourceSpans":[{"resource":{"attributes":[{"key":"service.name","value":{"stringValue":"my-app"}}]},"scopeSpans":[{"spans":[{"traceId":"0af7651916cd43dd8448eb211c80319c","spanId":"b7ad6b7169203331","name":"my own run","kind":1,"startTimeUnixNano":"1700000000000000000","endTimeUnixNano":"1700000001000000000"}]}]}]}"#;
    let (code, body) = request(run.0.http, "POST", "/v1/traces", own);
    assert_eq!(code, 200, "{body}");
    run.stop(); // closes the store: the trace is committed

    let mut cmd = server();
    cmd.arg("demo");
    as_user(&mut cmd, home.path());
    let run = Running(common::start(cmd));
    let again = post(run.0.http, "/v1/traces/find", r#"{"limit": 1000}"#)["count"].as_u64().unwrap();
    assert_eq!(again, traces + 1, "the samples once, and the own trace");
    run.stop();
}

/// Port 4318 in use (another server): the demo takes free ports and says so; the normal server does not.
#[test]
fn a_busy_port_does_not_stop_the_demo() {
    let dir = tempfile::tempdir().unwrap();
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let busy = taken.local_addr().unwrap().to_string();
    let mut child: Child = server()
        .args(["demo", "--dir", dir.path().join("demo").to_str().unwrap(), "--http-addr", &busy, "--grpc-addr", "127.0.0.1:0"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let mut seen = String::new();
    let ports = loop {
        let line = lines.next().expect("a start line").unwrap();
        seen.push_str(&line);
        seen.push('\n');
        if let Some(p) = common::ports(&line) {
            break p;
        }
        assert!(std::time::Instant::now() < deadline, "{seen}");
    };
    let _ = child.kill();
    let _ = child.wait();
    assert!(seen.contains(&format!("{busy} or 127.0.0.1:0 is in use")) && seen.contains("free ports"), "{seen}");
    assert_ne!(ports.0.to_string(), busy.rsplit(':').next().unwrap(), "{seen}");

    let out = server().args(["--dir", dir.path().join("plain").to_str().unwrap(), "--http-addr", &busy, "--grpc-addr", "127.0.0.1:0"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot listen"));
    drop(taken);
}

/// A demo that is refused changes nothing (F171). `--retention` drops old spans when a store opens for writing: the
/// refusal of a store with real traces came after that, and the old traces were gone. And a port that the demo cannot
/// have is refused before the samples are written.
#[test]
fn a_refused_demo_drops_nothing_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().join("real");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    {
        let store = magpiedb::Store::open(&d, magpiedb::Options::default()).unwrap();
        store.write([("old", now - 30 * 3_600_000), ("new", now)].map(|(t, at)| magpiedb::Span::new(t, "r", "agent_run", at))).unwrap();
        store.close().unwrap();
    }
    let free = ["--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"];
    let out = server().args(["demo", "--dir", d.to_str().unwrap(), "--retention", "1h"]).args(free).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("2 spans that are not a demo sample"), "the old span counts too: {err}");
    let store = magpiedb::Store::open(&d, magpiedb::Options { read_only: true, ..Default::default() }).unwrap();
    assert_eq!(store.count(&magpiedb::Filter::default()).unwrap(), 2, "the refused demo dropped a real trace: {err}");

    // The demo takes free ports for its two ports, not for --metrics-addr.
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let busy = taken.local_addr().unwrap().to_string();
    let fresh = dir.path().join("fresh");
    let out = server().args(["demo", "--dir", fresh.to_str().unwrap(), "--metrics-addr", &busy]).args(free).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.code() == Some(1) && err.contains("--metrics-addr"), "{err}");
    assert!(!fresh.exists(), "a refused demo made its store");
}

/// Two ports that cannot both listen: refused before the demo writes a sample. Linux binds both and says no at the
/// `listen`, which came after the 103 samples (the review of F171). On macOS a wildcard address and one of its own
/// addresses can both listen, so there only the flags say it.
#[test]
fn a_demo_whose_ports_cannot_both_listen_writes_nothing() {
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let of = |ip: &str| format!("{ip}:{free}");
    let mut cases = vec![vec!["--http-addr".to_owned(), of("0.0.0.0"), "--grpc-addr".to_owned(), of("127.0.0.1")], vec!["--http-addr".to_owned(), of("127.0.0.1"), "--grpc-addr".to_owned(), "127.0.0.1:0".to_owned(), "--metrics-addr".to_owned(), of("0.0.0.0")]];
    // Here the flags do not say it: whether an IPv6 wildcard takes the IPv4 port too is a setting of the machine.
    if cfg!(target_os = "linux") && std::net::TcpListener::bind("[::]:0").is_ok() {
        cases.push(vec!["--http-addr".to_owned(), of("[::]"), "--grpc-addr".to_owned(), of("127.0.0.1")]);
        cases.push(vec!["--http-addr".to_owned(), of("127.0.0.1"), "--grpc-addr".to_owned(), "127.0.0.1:0".to_owned(), "--metrics-addr".to_owned(), of("[::]")]);
    }
    for flags in cases {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        let mut child = server().args(["demo", "--dir", store.to_str().unwrap()]).args(&flags).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let code = loop {
            if let Some(code) = child.try_wait().unwrap() {
                break code.code();
            }
            if std::time::Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("{flags:?}: the demo runs, with two servers on one port");
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut err = String::new();
        child.stderr.take().unwrap().read_to_string(&mut err).unwrap();
        assert!(matches!(code, Some(1 | 2)), "{flags:?}: {code:?} {err}");
        assert!(!store.exists(), "{flags:?}: a demo that cannot listen wrote its samples: {err}");
    }
}
