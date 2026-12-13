//! `--tenant-settings` (ANU-121, `src/tenant_settings.rs`), on the real binary: a retention per tenant over
//! `--retention`. A bad file stops the start and changes nothing; the tenants with no requests lose their old spans
//! too (the test sends them no request before the drop: it reads their store folders read-only); a changed file
//! holds with no restart; a bad file at a later read is one log line and the settings before stay; `GET /v1/storage`
//! and `/metrics` after the drops.

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use magpiedb::{Durability, Options, Span, Store};

const HOUR: i64 = 3_600_000;

/// A started server, killed when the test fails.
struct Server(Option<common::Started>);

impl Server {
    fn start(args: &[&str]) -> Server {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
        cmd.args(["--durability", "none", "--no-ui"]).args(args);
        Server(Some(common::start(cmd)))
    }

    fn started(&self) -> &common::Started {
        self.0.as_ref().expect("running")
    }

    /// `--metrics-addr` 127.0.0.1:0, from the start message.
    fn metrics(&self) -> u16 {
        common::metrics_port(&self.started().line).expect("--metrics-addr")
    }

    /// Stops it (SIGINT): was the exit clean, and all it wrote to stderr.
    fn stop(mut self) -> (bool, String) {
        let mut s = self.0.take().expect("running");
        let _ = Command::new("kill").args(["-INT", &s.child.id().to_string()]).status();
        let t = Instant::now();
        let status = loop {
            if let Ok(Some(st)) = s.child.try_wait() {
                break Some(st);
            }
            if t.elapsed() > Duration::from_secs(30) {
                break None;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let _ = s.child.kill();
        let _ = s.child.wait();
        (status.is_some_and(|st| st.success()), s.err.join().unwrap())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(s) = &mut self.0 {
            let _ = s.child.kill();
            let _ = s.child.wait();
        }
    }
}

/// One HTTP/1.1 request with `connection: close`: the status and the body.
fn request(port: u16, method: &str, path: &str, headers: &str) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    s.write_all(format!("{method} {path} HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-length: 0\r\nconnection: close\r\n{headers}\r\n").as_bytes()).unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).unwrap();
    let end = out.windows(4).position(|w| w == b"\r\n\r\n").expect("an answer");
    let head = String::from_utf8_lossy(&out[..end]).into_owned();
    (head.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap(), String::from_utf8_lossy(&out[end + 4..]).into_owned())
}

/// The value of a metric with no labels.
fn metric(port: u16, name: &str) -> Option<f64> {
    let (status, body) = request(port, "GET", "/metrics", "");
    assert_eq!(status, 200, "{body}");
    body.lines().find_map(|l| l.strip_prefix(name).and_then(|rest| rest.strip_prefix(' ')).and_then(|v| v.parse().ok()))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

/// A tenant store written some time ago by a server with no retention: spans from 30 hours ago, 3 hours ago and now.
fn old_tenant(root: &Path, id: &str) {
    let st = Store::open(root.join(id), Options { durability: Durability::None, commit_interval: None, ..Default::default() }).unwrap();
    let now = now_ms();
    st.write([("h30", now - 30 * HOUR - 1), ("h3", now - 3 * HOUR - 1), ("new", now)].map(|(t, at)| Span::new(t, "r", "agent_run", at))).unwrap();
    st.close().unwrap();
}

/// The spans of each tenant's store, read from its folder with no request to the server (a read-only open, as
/// another process may do). So a tenant stays "with no requests".
fn spans_on_disk(root: &Path, ids: &[&str]) -> Vec<u64> {
    ids.iter().map(|id| Store::open(root.join(id), Options { read_only: true, ..Default::default() }).unwrap().span_count()).collect()
}

fn wait_on_disk(root: &Path, ids: &[&str], want: &[u64], what: &str) {
    let t = Instant::now();
    loop {
        let seen = spans_on_disk(root, ids);
        if seen == want {
            return;
        }
        assert!(t.elapsed() < Duration::from_secs(60), "{what}: spans {seen:?}, expected {want:?}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn wait_metric(port: u16, name: &str, want: f64, what: &str) {
    let t = Instant::now();
    while metric(port, name) != Some(want) {
        assert!(t.elapsed() < Duration::from_secs(60), "{what}: {name} is {:?}, expected {want}", metric(port, name));
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Every file under `dir` with its bytes.
fn files(dir: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            match e.path() {
                p if p.is_dir() => todo.push(p),
                p => out.push((p.clone(), std::fs::read(&p).unwrap())),
            }
        }
    }
    out.sort();
    out
}

/// The exit code and the stderr of a server that must refuse to start. One that starts all the same is stopped after
/// 20 s (code None). Its output is in `file`: a pipe would wait for a server that never ends.
fn ended(file: &Path, args: &[&str]) -> (Option<i32>, String) {
    let err = std::fs::File::create(file).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_magpie-server")).args(args).stdout(std::process::Stdio::null()).stderr(err).spawn().unwrap();
    let t = Instant::now();
    let code = loop {
        match child.try_wait().unwrap() {
            Some(st) => break st.code(),
            None if t.elapsed() > Duration::from_secs(20) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    (code, std::fs::read_to_string(file).unwrap())
}

/// A settings file that is wrong, or is not there, stops the start with the reason, and before any store opens: no
/// span of a tenant goes (the server's `--retention 2h` would drop two of the three at the first open).
#[test]
fn a_bad_settings_file_stops_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("tenants");
    old_tenant(&root, "acme");
    let before = files(&root);
    let file = dir.path().join("settings.json");
    let (root_s, file_s) = (root.display().to_string(), file.display().to_string());
    let run = |args: &[&str]| ended(&dir.path().join("stderr.txt"), &[args, &["--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"]].concat());
    let tenants = ["--tenants-dir", &root_s, "--auth", "trusted-header", "--retention", "2h", "--tenant-settings", &file_s];
    for (text, reason) in [
        (None, "No such file"),
        (Some(r#"{"tenants": {"Acme": {"retention": "7d"}}}"#), "tenant id \"Acme\": 1 to 64 characters of a-z, 0-9, _ and -"),
        (Some(r#"{"tenants": {"acme": {"retention": "7 days"}}}"#), "tenant \"acme\": \"retention\" \"7 days\" is not a time span"),
        (Some(r#"{"tenants": {"acme": {"retention": "7d", "mask": "x"}}}"#), "tenant \"acme\": unknown field `mask`"),
        (Some(r#"{"tenants": {"acme": {"retention": "7d"}}, "default": "30d"}"#), "unknown field `default`"),
        (Some(r#"{"tenants": {"acme": {"retention": "7d"}, "acme": {"retention": "forever"}}}"#), "tenant \"acme\" is in the file twice"),
        (Some(r#"{"tenants": {"acme": {"retention": "7d"}"#), "EOF"),
        (Some(""), "EOF"),
    ] {
        match text {
            Some(t) => std::fs::write(&file, t).unwrap(),
            None => assert!(!file.exists()),
        }
        let (code, err) = run(&tenants);
        assert_eq!(code, Some(1), "{text:?}: {err}");
        let lines: Vec<&str> = err.lines().collect();
        assert_eq!(lines.len(), 1, "{text:?}: one line: {err}");
        assert!(lines[0].starts_with(&format!("magpie-server: tenant settings {file_s}: ")) && lines[0].contains(reason), "{text:?}: {err}");
        assert!(files(&root) == before, "{text:?}: a file of a tenant store changed");
    }
    // The flag is for tenants only.
    std::fs::write(&file, r#"{"tenants": {}}"#).unwrap();
    let one = dir.path().join("one").display().to_string();
    let (code, err) = run(&["--dir", &one, "--tenant-settings", &file_s]);
    assert_eq!(code, Some(2), "{err}");
    assert!(err.contains("--tenant-settings is for --tenants-dir"), "{err}");
    assert!(!Path::new(&one).exists());
}

/// The whole way on the binary. Four tenants with old data and NO request before their drop. The server keeps 24
/// hours; `short` has 2 hours of its own and `forever` keeps everything. Then the file changes, with no restart: a
/// shorter value and a tenant back at the server's value hold within seconds, also for the tenants with no
/// requests. A bad file then changes nothing and is one log line.
#[test]
fn each_tenant_gets_its_retention_with_no_request_and_a_changed_file_holds_with_no_restart() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("tenants");
    let ids = ["short", "plain", "forever", "later"];
    ids.iter().for_each(|id| old_tenant(&root, id));
    let file = dir.path().join("settings.json");
    // A change of the file as an operator makes it: a new file next to it, then a rename.
    let write = |text: &str| {
        let tmp = dir.path().join("settings.json.new");
        std::fs::write(&tmp, text).unwrap();
        std::fs::rename(&tmp, &file).unwrap();
    };
    write(r#"{"tenants": {"short": {"retention": "2h"}, "forever": {"retention": "forever"}, "later": {"retention": "forever"}}}"#);
    let s = Server::start(&["--tenants-dir", &root.display().to_string(), "--auth", "trusted-header", "--retention", "24h", "--tenant-settings", &file.display().to_string(), "--metrics-addr", "127.0.0.1:0"]);
    assert!(s.started().line.contains("3 tenants with a retention of their own"), "{}", s.started().line);
    let (http, mport) = (s.started().http, s.metrics());

    // No request to any tenant: the round of the server opens the stores that have a retention.
    wait_on_disk(&root, &ids, &[1, 2, 3, 3], "at the start");
    assert_eq!(metric(mport, "magpie_tenant_settings_retention_overrides"), Some(3.0));
    assert_eq!(metric(mport, "magpie_tenant_settings_last_reload_ok"), Some(1.0));
    // The two tenants that keep everything were not opened: they have nothing to drop.
    assert_eq!(metric(mport, "magpie_tenant_stores_open"), Some(2.0));

    // `later` gets 2 hours, and `forever` is back at the server's 24 hours. Still no request.
    write(r#"{"tenants": {"short": {"retention": "2h"}, "later": {"retention": "2h"}}}"#);
    wait_on_disk(&root, &ids, &[1, 2, 2, 1], "after the change of the file");
    assert_eq!(metric(mport, "magpie_tenant_settings_retention_overrides"), Some(2.0));

    // A bad file (a value that would drop nearly everything is in it): nothing changes, and the metric says so.
    // (By a rename: a plain write empties the file first, and the server can read it empty: then it logs two bad
    // files, one line each. Seen in a run of this test.)
    write(r#"{"tenants": {"plain": {"retention": "1h"}, "short": {"retention": "soon"}}}"#);
    wait_metric(mport, "magpie_tenant_settings_last_reload_ok", 0.0, "a bad file");
    std::thread::sleep(Duration::from_secs(5)); // two more reads of the file
    assert_eq!(metric(mport, "magpie_tenant_settings_retention_overrides"), Some(2.0), "the settings from before stay");
    assert_eq!(spans_on_disk(&root, &ids), [1, 2, 2, 1], "a bad file changed a store");
    // A good file again: `plain` keeps everything from now on (what went is gone), and the metric is 1 again.
    write(r#"{"tenants": {"short": {"retention": "2h"}, "later": {"retention": "2h"}, "plain": {"retention": "forever"}}}"#);
    wait_metric(mport, "magpie_tenant_settings_last_reload_ok", 1.0, "a good file again");
    assert_eq!(metric(mport, "magpie_tenant_settings_retention_overrides"), Some(3.0));

    // `GET /v1/storage` of each tenant: what is left. No value of the file is in an answer.
    for (id, left) in ids.iter().zip([1, 2, 2, 1]) {
        let (status, body) = request(http, "GET", "/v1/storage", &format!("x-magpie-tenant: {id}\r\n"));
        assert_eq!(status, 200, "{id}: {body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!((v["spans"].as_u64(), v["traces"].as_u64()), (Some(left), Some(left)), "{id}: {body}");
        assert!(!body.contains("retention") && !body.contains("forever") && !body.contains("2h"), "{id}: {body}");
    }
    // No tenant id of the file is in the metrics.
    let (_, text) = request(mport, "GET", "/metrics", "");
    assert!(ids.iter().all(|id| !text.contains(id)), "a tenant id is in /metrics");

    let (clean, log) = s.stop();
    assert!(clean, "{log}");
    let lines = |word: &str| log.lines().filter(|l| l.contains(word)).collect::<Vec<_>>();
    assert_eq!(lines("tenant settings file changed").len(), 2, "{log}");
    assert!(lines("tenant settings file changed")[0].contains("2 tenants with a retention of their own; for 2 tenants the spans go sooner than before"), "{log}");
    let bad = lines("The settings from before stay in use");
    assert_eq!(bad.len(), 1, "a bad file is one line: {log}");
    assert!(bad[0].contains("settings.json") && bad[0].contains("is not a time span"), "{log}");
    // One line for each drop that removed a span (D593), and none for the many looks that dropped nothing.
    let drops = lines("retention of tenant ");
    for (id, what) in [("short", "dropped 2 spans"), ("plain", "dropped 1 span "), ("forever", "dropped 1 span "), ("later", "dropped 2 spans")] {
        assert_eq!(drops.iter().filter(|l| l.contains(&format!("retention of tenant \"{id}\": {what}"))).count(), 1, "{id}: {log}");
    }
    assert_eq!(drops.len(), 4, "{log}");
}

/// The server with one store says in its log what the retention dropped: one line for a drop, how much and up to
/// which time. A start with nothing to drop has no such line.
#[test]
fn the_log_says_what_the_retention_dropped() {
    let dir = tempfile::tempdir().unwrap();
    old_tenant(dir.path(), "store");
    let store = dir.path().join("store").display().to_string();
    for lines in [1, 0] {
        let s = Server::start(&["--dir", &store, "--retention", "24h"]);
        assert_eq!(common::row(&s.started().line, "Retention"), Some("1 day; older spans are dropped"), "{}", s.started().line);
        let t = Instant::now();
        while !request(s.started().http, "GET", "/v1/storage", "").1.contains("\"spans\":2,") {
            assert!(t.elapsed() < Duration::from_secs(60), "the old span stays");
            std::thread::sleep(Duration::from_millis(50));
        }
        let before = now_ms();
        let (clean, log) = s.stop();
        assert!(clean, "{log}");
        let said: Vec<&str> = log.lines().filter(|l| l.contains("retention")).collect();
        assert_eq!(said.len(), lines, "{log}");
        if let Some(line) = said.first() {
            // The cutoff is a whole hour, at most one hour before `now - 24 h`.
            let at = line.strip_prefix("magpie-server: retention: dropped 1 span that started before ").unwrap_or_else(|| panic!("{line}"));
            let (time, rest) = at.split_once(' ').unwrap();
            assert_eq!(rest, "(1 trace went whole).");
            let cutoff = magpie_server::auth::parse_end(time).unwrap();
            assert!(cutoff % HOUR == 0 && before - 24 * HOUR - cutoff < HOUR + 60_000 && cutoff <= before - 24 * HOUR, "{time}");
        }
    }
}

/// A start that is refused changes nothing (F-RC-1). The retention drops old spans as soon as a store is open for
/// writing, so everything that can refuse the start comes before that: each port that is in use, two flags with the same
/// port, and a login file that cannot be made. Not one byte of the store changes: not of one store, not of a tenant.
#[test]
fn a_refused_start_drops_nothing() {
    let dir = tempfile::tempdir().unwrap();
    old_tenant(dir.path(), "store");
    let root = dir.path().join("tenants");
    old_tenant(&root, "acme");
    let before = (files(&dir.path().join("store")), files(&root));
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let busy = taken.local_addr().unwrap().to_string();
    let (store, root_s) = (dir.path().join("store").display().to_string(), root.display().to_string());
    let keys = dir.path().join("keys.jsonl");
    assert!(Command::new(env!("CARGO_BIN_EXE_magpie-server")).args(["keygen", "--rights", "read,write", "--keys-file"]).arg(&keys).output().unwrap().status.success());
    let keys = keys.display().to_string();
    let logins = dir.path().join("no-such-folder").join("logins.json").display().to_string();
    let free = "127.0.0.1:0";
    // A port for two flags: refused before anything is bound, so the port that this test names can be in use.
    let (one, tenants) = (["--dir", &store, "--retention", "1h"], ["--tenants-dir", &root_s, "--auth", "trusted-header", "--retention", "1h"]);
    for (what, args, want) in [
        ("the HTTP port", [&one[..], &["--http-addr", &busy, "--grpc-addr", free]].concat(), "cannot listen on"),
        ("the gRPC port", [&one[..], &["--http-addr", free, "--grpc-addr", &busy]].concat(), "cannot listen on"),
        ("the metrics port", [&one[..], &["--http-addr", free, "--grpc-addr", free, "--metrics-addr", &busy]].concat(), "(--metrics-addr)"),
        ("the same port twice", [&one[..], &["--http-addr", &busy, "--grpc-addr", free, "--metrics-addr", &busy]].concat(), "--http-addr and --metrics-addr"),
        ("the login file", [&one[..], &["--http-addr", free, "--grpc-addr", free, "--auth", "keys", "--keys-file", &keys, "--public-url", "https://traces.example.com", "--logins-file", &logins]].concat(), "--logins-file"),
        ("the HTTP port, tenants", [&tenants[..], &["--http-addr", &busy, "--grpc-addr", free]].concat(), "cannot listen on"),
        ("the metrics port, tenants", [&tenants[..], &["--http-addr", free, "--grpc-addr", free, "--metrics-addr", &busy]].concat(), "(--metrics-addr)"),
    ] {
        let (code, err) = ended(&dir.path().join("stderr.txt"), &args);
        assert!(matches!(code, Some(1 | 2)) && err.contains(want), "{what}: {code:?} {err}");
        assert!(!err.contains("dropped"), "{what}: {err}");
        assert!(files(&dir.path().join("store")) == before.0 && files(&root) == before.1, "{what}: a file of a store changed: {err}");
    }
    // The same flags with free ports: the server starts, and the retention does its work.
    drop(taken);
    let s = Server::start(&one);
    wait_on_disk(dir.path(), &["store"], &[1], "the retention after a good start");
    assert!(s.stop().0);
}
