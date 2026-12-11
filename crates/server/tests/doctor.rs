//! `magpie-server doctor` as a person or a coding agent runs it: the real binary against a real server (no keys, API
//! keys, tenants, TLS), a server that is down, and a fake server (another version, another program). Each test reads
//! the exit code and the `--json` report, and checks that the test span is the only change.

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::Value;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_magpie-server"))
}

/// Runs `cmd` with stdout and stderr in files, not pipes. On macOS a pipe is made close-on-exec in a second step, so a
/// server that another test starts at that moment can keep a copy of its end: a read of the pipe to its end then
/// waits until that server ends (a test run hung so).
fn output(mut cmd: Command) -> std::io::Result<std::process::Output> {
    use std::io::Seek;
    let (mut out, mut err) = (tempfile::tempfile()?, tempfile::tempfile()?);
    let status = cmd.stdout(out.try_clone()?).stderr(err.try_clone()?).status()?;
    let read = |f: &mut std::fs::File| -> std::io::Result<Vec<u8>> {
        f.rewind()?;
        let mut all = Vec::new();
        f.read_to_end(&mut all)?;
        Ok(all)
    };
    Ok(std::process::Output { status, stdout: read(&mut out)?, stderr: read(&mut err)? })
}

/// A server of a test. It is killed when the test ends, also when the test fails: a server that runs on holds the
/// pipes it got by chance (see `output`), and other tests wait for it.
struct Server(common::Started);

impl std::ops::Deref for Server {
    type Target = common::Started;
    fn deref(&self) -> &common::Started {
        &self.0
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.child.kill(); // after `stop`: no signal, the child was waited for
        let _ = self.0.child.wait();
    }
}

fn start(cmd: Command) -> Server {
    Server(common::start(cmd))
}

/// The variables the doctor reads (the keys) and those its HTTP client reads (the proxies; on Linux the CA roots): a
/// test sets its own.
const VARS: [&str; 13] = ["MAGPIE_KEY", "MAGPIE_READ_KEY", "HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy", "NO_PROXY", "no_proxy", "REQUEST_METHOD", "SSL_CERT_FILE", "SSL_CERT_DIR"];

/// Runs `magpie-server doctor <args>` with only the key, proxy and CA variables of `env`: the exit code, stdout and
/// stderr.
fn run(args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, String, String) {
    let mut cmd = bin();
    cmd.arg("doctor").args(args).stdin(Stdio::null());
    for v in VARS {
        cmd.env_remove(v);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = output(cmd).unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// As `run`, with `--json`: the exit code, the report and the whole stdout.
fn doctor(args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, Value, String) {
    let args: Vec<&str> = args.iter().copied().chain(["--json"]).collect();
    let (code, out, err) = run(&args, env);
    let report = serde_json::from_str(&out).unwrap_or_else(|e| panic!("not JSON ({e}): {out} / {err}"));
    (code, report, out)
}

/// `name: status` of each check, in order.
fn statuses(r: &Value) -> Vec<String> {
    r["checks"].as_array().unwrap().iter().map(|c| format!("{}: {}", c["name"].as_str().unwrap(), c["status"].as_str().unwrap())).collect()
}

fn check<'a>(r: &'a Value, name: &str) -> &'a Value {
    r["checks"].as_array().unwrap().iter().find(|c| c["name"] == name).unwrap()
}

const ALL_PASS: [&str; 5] = ["server: pass", "auth: pass", "version: pass", "send: pass", "query: pass"];

/// One HTTP/1.1 request to the server: the status and the body.
fn http(port: u16, method: &str, path: &str, key: Option<&str>, body: &str) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let auth = key.map_or(String::new(), |k| format!("authorization: Bearer {k}\r\n"));
    let head = format!("{method} {path} HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/json\r\n{auth}content-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
    s.write_all(head.as_bytes()).unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).unwrap();
    let out = String::from_utf8_lossy(&out).into_owned();
    let (head, body) = out.split_once("\r\n\r\n").unwrap();
    (head.split(' ').nth(1).unwrap().parse().unwrap(), body.to_owned())
}

/// The spans in the server's store (`GET /v1/storage`).
fn spans(port: u16, key: Option<&str>) -> u64 {
    let (status, body) = http(port, "GET", "/v1/storage", key, "");
    assert_eq!(status, 200, "{body}");
    serde_json::from_str::<Value>(&body).unwrap()["spans"].as_u64().unwrap()
}

/// Stops the server as a person does (TERM), and waits for its end.
fn stop(mut server: Server) {
    assert!(Command::new("kill").args(["-TERM", &server.0.child.id().to_string()]).status().unwrap().success());
    server.0.child.wait().unwrap();
}

/// A new API key with `rights`: the line of the key file and the key.
fn keygen(rights: &str) -> (String, String) {
    let mut cmd = bin();
    cmd.args(["keygen", "--rights", rights]);
    let out = output(cmd).unwrap();
    assert!(out.status.success());
    let key = String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap().to_owned();
    (String::from_utf8_lossy(&out.stdout).into_owned(), key)
}

/// A server with no keys: every check passes, the test span is in the store (and nothing else is), it is found by
/// its trace id with the service `magpie-doctor`, and the delete request of the report deletes it.
#[test]
fn a_server_with_no_keys_passes_every_check() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = bin();
    cmd.args(["--dir", dir.path().join("store").to_str().unwrap(), "--durability", "none"]);
    let started = start(cmd);
    let url = format!("http://127.0.0.1:{}", started.http);
    assert_eq!(spans(started.http, None), 0);

    let (code, r, _) = doctor(&["--url", &url], &[]);
    assert_eq!(code, Some(0), "{r:#}");
    assert_eq!(statuses(&r), ALL_PASS);
    assert_eq!(r["ok"], true);
    assert_eq!(r["server"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(r["checks"].as_array().unwrap().iter().all(|c| c["fix"].is_null()));
    let t = &r["testSpan"];
    let trace = t["traceId"].as_str().unwrap();
    assert_eq!(spans(started.http, None), 1, "the test span is the only change");
    let (status, body) = http(started.http, "GET", &format!("/v1/traces/{trace}"), None, "");
    assert_eq!(status, 200);
    let stored: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(stored["spans"].as_array().unwrap().len(), 1);
    assert_eq!(stored["spans"][0]["service"], "magpie-doctor");
    assert_eq!(stored["spans"][0]["spanId"], t["spanId"]);
    assert!(stored["spans"][0]["input"].as_str().unwrap().contains(t["word"].as_str().unwrap()));

    // The delete of the report, as it is.
    let curl = t["delete"]["curl"].as_str().unwrap();
    assert!(curl.starts_with(&format!("curl -sS --noproxy '*' '{url}/v1/traces/delete' -H 'content-type: application/json'")) && curl.contains(trace), "{curl}");
    let (method, path) = (t["delete"]["method"].as_str().unwrap(), t["delete"]["path"].as_str().unwrap());
    let (status, body) = http(started.http, method, path, None, &t["delete"]["body"].to_string());
    assert_eq!(status, 200, "{body}");
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["tracesDeleted"], 1, "{body}");

    // The same for a person: short lines, the summary, how to delete.
    let (code, out, err) = run(&["--url", &url], &[]);
    assert_eq!(code, Some(0), "{out} {err}");
    assert!(out.contains("PASS  server") && out.contains("PASS  query") && out.contains("All 5 checks passed.") && out.contains("To delete it:\n  curl -sS --noproxy '*' "), "{out}");
    // The printed delete command works with a proxy variable set (curl reads `http_proxy` also for a local address;
    // re-check of the doctor, F1): it takes no proxy for a local server and shows an error (`-sS`).
    let line = out.lines().skip_while(|l| !l.contains("To delete it:")).nth(1).unwrap().trim();
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let proxy = format!("http://127.0.0.1:{closed}");
    let ran = std::process::Command::new("sh").arg("-c").arg(line).env("http_proxy", &proxy).env("HTTP_PROXY", &proxy).env("ALL_PROXY", &proxy).output().unwrap();
    let answer = String::from_utf8_lossy(&ran.stdout);
    assert!(ran.status.success(), "{line}: {answer} {}", String::from_utf8_lossy(&ran.stderr));
    assert_eq!(serde_json::from_str::<Value>(&answer).unwrap()["tracesDeleted"], 1, "{line}: {answer}");

    // The gRPC port by mistake: the hint names the HTTP port.
    let (code, r, _) = doctor(&["--url", &format!("http://127.0.0.1:{}", started.grpc)], &[]);
    assert_eq!(code, Some(1));
    assert_eq!(statuses(&r)[0], "server: fail");
    assert!(check(&r, "server")["fix"].as_str().unwrap().contains("default 4318; 4317 is gRPC"), "{r:#}");
    stop(started);
}

/// Nothing listens: the first check fails with the reason and the command that starts a server, the others are
/// skipped, exit code 1, no test span.
#[test]
fn a_server_that_is_down_fails_the_first_check() {
    // A port bound and closed again, so nothing listens there. Another test can take it before the doctor connects
    // (seen once: "Connection reset by peer" instead of "refused", ANU-76); then the port is not free after the run,
    // and the run counts for nothing: again on a new port, at most 5 times. (A socket bound and never listening is
    // no way out: macOS drops the connection with no answer, and the doctor waits for its deadline.)
    let ((code, r, _), (code2, out, _)) = (0..5)
        .find_map(|_| {
            let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            let url = format!("http://127.0.0.1:{port}");
            let runs = (doctor(&["--url", &url], &[]), run(&["--url", &url], &[]));
            TcpListener::bind(("127.0.0.1", port)).is_ok().then_some(runs)
        })
        .expect("5 closed ports were each taken by another process during the runs");
    assert_eq!(code, Some(1));
    assert_eq!(statuses(&r), ["server: fail", "auth: skip", "version: skip", "send: skip", "query: skip"]);
    let server = check(&r, "server");
    assert!(server["message"].as_str().unwrap().contains("refused"), "{server}");
    assert!(server["fix"].as_str().unwrap().contains("magpie-server --dir"), "{server}");
    assert!(r["testSpan"].is_null() && r["server"].is_null() && r["ok"] == false);

    assert_eq!(code2, Some(1));
    assert!(out.contains("FAIL  server") && out.contains("fix: nothing listens there") && out.contains("1 of 5 checks failed, 4 skipped."), "{out}");
}

/// A server with API keys: no key, a wrong key, a key with write only, the right key; the key from a file. The key
/// is never in the output.
#[test]
fn a_server_with_keys_checks_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let (rw_line, rw) = keygen("read,write");
    let (w_line, w) = keygen("write");
    std::fs::write(dir.path().join("keys.jsonl"), format!("{rw_line}{w_line}")).unwrap();
    let mut cmd = bin();
    cmd.args(["--dir", dir.path().join("store").to_str().unwrap(), "--durability", "none", "--auth", "keys", "--keys-file", dir.path().join("keys.jsonl").to_str().unwrap()]);
    let started = start(cmd);
    let url = format!("http://127.0.0.1:{}", started.http);

    let (code, r, _) = doctor(&["--url", &url], &[]);
    assert_eq!(code, Some(1));
    assert_eq!(statuses(&r), ["server: pass", "auth: fail", "version: skip", "send: fail", "query: skip"]);
    assert!(check(&r, "auth")["message"].as_str().unwrap().contains("needs an API key, and none was given"));
    assert!(check(&r, "auth")["fix"].as_str().unwrap().contains("MAGPIE_KEY"));
    assert!(check(&r, "send")["message"].as_str().unwrap().contains("401"));

    let wrong = format!("mgp_{}", "0".repeat(64));
    let (code, r, _) = doctor(&["--url", &url], &[("MAGPIE_KEY", &wrong)]);
    assert_eq!(code, Some(1));
    assert_eq!(statuses(&r), ["server: pass", "auth: fail", "version: skip", "send: fail", "query: skip"]);
    assert!(check(&r, "auth")["message"].as_str().unwrap().contains("does not know this one"), "{r:#}");

    // Write only: the span goes in, the read back cannot run.
    let (code, r, _) = doctor(&["--url", &url], &[("MAGPIE_KEY", &w)]);
    assert_eq!(code, Some(1));
    assert_eq!(statuses(&r), ["server: pass", "auth: fail", "version: skip", "send: pass", "query: skip"]);
    assert!(check(&r, "auth")["fix"].as_str().unwrap().contains("MAGPIE_READ_KEY"));

    // The right key.
    let (code, r, out) = doctor(&["--url", &url], &[("MAGPIE_KEY", &rw)]);
    assert_eq!(code, Some(0), "{r:#}");
    assert_eq!(statuses(&r), ALL_PASS);
    assert!(!out.contains(&rw[4..]), "the key is not printed");
    let curl = r["testSpan"]["delete"]["curl"].as_str().unwrap();
    assert!(curl.contains("-H \"authorization: Bearer $MAGPIE_KEY\""), "{curl}");
    // Two spans: of the write-only key and of this run (it waited for its commit, which holds the one before).
    assert_eq!(spans(started.http, Some(&rw)), 2, "only the test spans");

    // A write key from a file, the read key from its variable.
    let file = dir.path().join("app key.txt");
    std::fs::write(&file, format!("{w}\n")).unwrap();
    let (code, r, out) = doctor(&["--url", &url, "--key-file", file.to_str().unwrap()], &[("MAGPIE_READ_KEY", &rw)]);
    assert_eq!(code, Some(0), "{r:#}");
    assert!(!out.contains(&w[4..]) && !out.contains(&rw[4..]), "no key is printed");
    let curl = r["testSpan"]["delete"]["curl"].as_str().unwrap();
    assert!(curl.contains(&format!("Bearer $(cat '{}')", file.display())), "{curl}");

    // No key on the command line; the server's own key file is not a key.
    let (code, _, err) = run(&["--url", &url, "--key", &rw], &[]);
    assert_eq!(code, Some(2));
    assert!(err.contains("MAGPIE_KEY") && !err.contains(&rw[4..]), "{err}");
    let (code, _, err) = run(&["--url", &url, "--key-file", dir.path().join("keys.jsonl").to_str().unwrap()], &[]);
    assert_eq!(code, Some(2));
    assert!(err.contains("not the server's key file"), "{err}");
    stop(started);
}

/// A server with one store per tenant and a trusted header: without --tenant the send fails and says to give one.
#[test]
fn a_server_with_tenants_needs_the_tenant() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = bin();
    cmd.args(["--tenants-dir", dir.path().to_str().unwrap(), "--auth", "trusted-header", "--durability", "none"]);
    let started = start(cmd);
    let url = format!("http://127.0.0.1:{}", started.http);
    let (code, r, _) = doctor(&["--url", &url], &[]);
    assert_eq!(code, Some(1));
    assert_eq!(statuses(&r), ["server: pass", "auth: pass", "version: pass", "send: fail", "query: skip"]);
    assert!(check(&r, "send")["fix"].as_str().unwrap().contains("--tenant <id>"), "{r:#}");

    let (code, r, _) = doctor(&["--url", &url, "--tenant", "acme"], &[]);
    assert_eq!(code, Some(0), "{r:#}");
    assert_eq!(statuses(&r), ALL_PASS);
    assert!(r["testSpan"]["delete"]["curl"].as_str().unwrap().contains("-H 'x-magpie-tenant: acme'"));
    assert!(dir.path().join("acme").is_dir(), "the span went to the tenant's store");
    stop(started);
}

/// A server with TLS and a certificate of a test CA: with `--ca` every check passes; without it the first check
/// fails and says to give the CA.
#[test]
fn a_server_with_tls_needs_its_ca() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let openssl = |args: &[&str]| {
        let mut cmd = Command::new("openssl");
        cmd.args(args).current_dir(d);
        let out = output(cmd).expect("the openssl command is needed for this test");
        assert!(out.status.success(), "openssl {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    std::fs::write(d.join("ext.cnf"), "subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\n").unwrap();
    openssl(&["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "ca.key", "-out", "ca.pem", "-days", "2", "-subj", "/CN=magpie-doctor-test-ca"]);
    openssl(&["req", "-newkey", "rsa:2048", "-nodes", "-keyout", "key.pem", "-out", "leaf.csr", "-subj", "/CN=localhost"]);
    openssl(&["x509", "-req", "-in", "leaf.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-set_serial", "1", "-days", "2", "-extfile", "ext.cnf", "-out", "cert.pem"]);
    let mut cmd = bin();
    cmd.args(["--dir", d.join("store").to_str().unwrap(), "--durability", "none", "--tls-cert", d.join("cert.pem").to_str().unwrap(), "--tls-key", d.join("key.pem").to_str().unwrap()]);
    let started = start(cmd);
    let url = format!("https://127.0.0.1:{}", started.http);

    let (code, r, _) = doctor(&["--url", &url, "--ca", d.join("ca.pem").to_str().unwrap()], &[]);
    assert_eq!(code, Some(0), "{r:#}");
    assert_eq!(statuses(&r), ALL_PASS);
    assert!(r["testSpan"]["delete"]["curl"].as_str().unwrap().starts_with("curl -sS --noproxy '*' --cacert '"));
    // `--ca` needs no CA certificates of the system (the fix of `a_system_with_no_ca_certificates` says to give it).
    let no_ca = tempfile::tempdir().unwrap();
    let (code, r, _) = doctor(&["--url", &url, "--ca", d.join("ca.pem").to_str().unwrap()], &[("SSL_CERT_DIR", no_ca.path().to_str().unwrap())]);
    assert_eq!(code, Some(0), "{r:#}");
    assert_eq!(statuses(&r), ALL_PASS);

    let (code, r, _) = doctor(&["--url", &url], &[]);
    assert_eq!(code, Some(1));
    assert_eq!(statuses(&r), ["server: fail", "auth: skip", "version: skip", "send: skip", "query: skip"]);
    assert!(check(&r, "server")["fix"].as_str().unwrap().contains("--ca"), "{r:#}");

    // http:// to the TLS port: the hint names https.
    let (code, r, _) = doctor(&["--url", &format!("http://127.0.0.1:{}", started.http)], &[]);
    assert_eq!(code, Some(1));
    assert!(check(&r, "server")["fix"].as_str().unwrap().contains("https://"), "{r:#}");
    stop(started);
}

/// A system with no CA certificates, as `debian:bookworm-slim` (no `/etc/ssl/certs`). An `http://` URL needs none:
/// every check passes. An `https://` URL with no `--ca` fails the first check with how to get them, exit code 1 (a
/// check failed). Before: every run stopped with exit code 2 ("wrong flags") and "No CA certificates were loaded from
/// the system", for `http://` too (customer test of 0.1.0, 3 of 3 on Linux). On Linux the HTTP client reads the roots
/// from `SSL_CERT_DIR` alone when it is set (rustls-native-certs 0.8.5 `load_native_certs`): here an empty folder.
/// macOS gets its roots from its own system and does not read the variable, so there only the `http://` part runs.
#[test]
fn a_system_with_no_ca_certificates() {
    let dir = tempfile::tempdir().unwrap();
    let empty = tempfile::tempdir().unwrap();
    let no_ca = [("SSL_CERT_DIR", empty.path().to_str().unwrap())];
    let mut cmd = bin();
    cmd.args(["--dir", dir.path().join("store").to_str().unwrap(), "--durability", "none"]);
    let started = start(cmd);
    let url = format!("http://127.0.0.1:{}", started.http);

    let (code, r, _) = doctor(&["--url", &url], &no_ca);
    assert_eq!(code, Some(0), "{r:#}");
    assert_eq!(statuses(&r), ALL_PASS);

    if cfg!(target_os = "linux") {
        // No root can trust a TLS server: the doctor says what to do, and sends nothing.
        let https = format!("https://127.0.0.1:{}", started.http);
        let (code, r, _) = doctor(&["--url", &https], &no_ca);
        assert_eq!(code, Some(1), "{r:#}");
        assert_eq!(statuses(&r), ["server: fail", "auth: skip", "version: skip", "send: skip", "query: skip"]);
        let server = check(&r, "server");
        assert!(server["message"].as_str().unwrap().starts_with("no CA certificates on this system"), "{server}");
        let fix = server["fix"].as_str().unwrap();
        assert!(fix.contains("apt-get update && apt-get install -y ca-certificates") && fix.contains("--ca <") && fix.contains("SSL_CERT_DIR is set"), "{server}");
        let (code, out, err) = run(&["--url", &https], &no_ca);
        assert_eq!(code, Some(1), "{out} {err}");
        assert!(out.contains("FAIL  server   no CA certificates") && out.contains("1 of 5 checks failed, 4 skipped.") && !err.contains("--help"), "{out} {err}");
    }
    stop(started);
}

/// The requests a fake server got: `METHOD path`, and ` (key)` when it had an `authorization` header.
type Got = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

/// A fake server on a port of its own: `answer(path)` gives the status and the body. It ends with the test.
fn fake(answer: fn(&str) -> (u16, &'static str)) -> u16 {
    fake_got(answer).0
}

/// As `fake`, and what it got.
fn fake_got(answer: fn(&str) -> (u16, &'static str)) -> (u16, Got) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let got = Got::default();
    let seen = got.clone();
    std::thread::spawn(move || {
        for s in listener.incoming() {
            let Ok(mut s) = s else { return };
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            // The head, then as many body bytes as content-length says.
            while let Ok(n) = s.read(&mut buf) {
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&req).to_ascii_lowercase();
                if let Some(end) = text.find("\r\n\r\n") {
                    let len = text.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                    if req.len() >= end + 4 + len {
                        break;
                    }
                }
            }
            let text = String::from_utf8_lossy(&req);
            let path = text.split(' ').nth(1).unwrap_or("/").to_owned();
            let key = if text.to_ascii_lowercase().contains("\r\nauthorization:") { " (key)" } else { "" };
            seen.lock().unwrap().push(format!("{} {path}{key}", text.split(' ').next().unwrap_or("")));
            let (status, body) = answer(&path);
            let _ = write!(s, "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
        }
    });
    (port, got)
}

/// Another version of magpie-server: the version check fails and names both versions; the other checks still run.
/// A server that takes the span and never finds it: the query fails. Another program on the port: the first check
/// says it is not magpie-server, and nothing more is tried.
#[test]
fn another_version_or_another_program_fails_with_a_hint() {
    let port = fake(|path| match path {
        "/healthz" => (200, "ok\n"),
        "/v1/version" => (200, r#"{"name":"magpie-server","version":"0.0.1","storeFormat":1,"genaiMapping":1}"#),
        "/v1/traces" => (503, "the store cannot write"),
        _ => (404, ""),
    });
    let (code, r, _) = doctor(&["--url", &format!("http://127.0.0.1:{port}")], &[]);
    assert_eq!(code, Some(1));
    assert_eq!(statuses(&r), ["server: pass", "auth: pass", "version: fail", "send: fail", "query: skip"]);
    let v = check(&r, "version");
    assert_eq!(v["message"], format!("the server is 0.0.1, this doctor is {}", env!("CARGO_PKG_VERSION")));
    assert!(v["fix"].as_str().unwrap().contains("same release"));
    assert!(check(&r, "send")["fix"].as_str().unwrap().contains("cannot write now"), "{r:#}");

    // A server of this version that takes the span and never finds it: the query fails when --wait is over.
    let port = fake(|path| match path {
        "/healthz" => (200, "ok\n"),
        "/v1/version" => (200, concat!(r#"{"name":"magpie-server","version":""#, env!("CARGO_PKG_VERSION"), r#"","storeFormat":1,"genaiMapping":1}"#)),
        "/v1/traces" => (200, ""),
        "/v1/search" => (200, r#"{"spans":[],"nextCursor":null}"#),
        _ => (404, ""),
    });
    let started = std::time::Instant::now();
    let (code, r, _) = doctor(&["--url", &format!("http://127.0.0.1:{port}"), "--wait", "1s"], &[]);
    assert_eq!(code, Some(1));
    assert_eq!(statuses(&r), ["server: pass", "auth: pass", "version: pass", "send: pass", "query: fail"]);
    assert!(check(&r, "query")["message"].as_str().unwrap().contains("does not find it after 1 s"), "{r:#}");
    assert!(started.elapsed() < Duration::from_secs(10), "--wait holds");

    let port = fake(|_| (404, "not found"));
    let (code, r, _) = doctor(&["--url", &format!("http://127.0.0.1:{port}")], &[]);
    assert_eq!(code, Some(1));
    assert_eq!(statuses(&r), ["server: fail", "auth: skip", "version: skip", "send: skip", "query: skip"]);
    assert!(check(&r, "server")["message"].as_str().unwrap().contains("not the OTLP/HTTP port of magpie-server"), "{r:#}");
}

/// The flags: `--help` of its own, a wrong flag is exit code 2 with one hint.
#[test]
fn doctor_help_and_wrong_flags() {
    let (code, out, _) = run(&["--help"], &[]);
    assert_eq!(code, Some(0));
    assert!(out.starts_with("usage: magpie-server doctor") && out.contains("--key-file") && out.contains("Exit code: 0"), "{out}");
    for args in [&["--no-such-flag", "1"][..], &["--url", "127.0.0.1:4318"], &["--wait", "soon"], &["--tenant", "Acme"]] {
        let (code, out, err) = run(args, &[]);
        assert_eq!(code, Some(2), "{args:?}: {err}");
        assert!(out.is_empty(), "{args:?}: {out}");
        assert!(err.starts_with("magpie-server: doctor: ") && err.trim_end().ends_with("Run `magpie-server doctor --help` for every flag."), "{args:?}: {err}");
    }
    let missing = Path::new("/no/such/ca.pem");
    let (code, _, err) = run(&["--ca", missing.to_str().unwrap()], &[]);
    assert_eq!(code, Some(2), "{err}");
    assert!(err.contains("--ca /no/such/ca.pem"), "{err}");
}

/// A proxy variable must not send a request for a server on this machine through the proxy: the proxy's
/// `127.0.0.1` is the proxy's own machine. Before: `server` failed with "Connection refused" (the proxy's port) and
/// the fix "nothing listens there", for a server that runs. A server on another host still goes through the proxy,
/// and a failed connect names the variable and NO_PROXY.
#[test]
fn a_proxy_variable_does_not_take_a_local_server() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = bin();
    cmd.args(["--dir", dir.path().join("store").to_str().unwrap(), "--durability", "none"]);
    let started = start(cmd);
    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port(); // nothing listens there
    let proxy = format!("http://127.0.0.1:{closed}");
    let proxies = [("HTTP_PROXY", proxy.as_str()), ("HTTPS_PROXY", proxy.as_str()), ("ALL_PROXY", proxy.as_str())];
    for host in ["127.0.0.1", "localhost"] {
        let (code, r, _) = doctor(&["--url", &format!("http://{host}:{}", started.http)], &proxies);
        assert_eq!(code, Some(0), "{host}: {r:#}");
        assert_eq!(statuses(&r), ALL_PASS, "{host}");
    }
    stop(started);

    // Another host: through the proxy, which is down here.
    let (code, r, _) = doctor(&["--url", "http://magpie-doctor-test.invalid:4318"], &[("HTTP_PROXY", &proxy)]);
    assert_eq!(code, Some(1));
    let server = check(&r, "server");
    let fix = server["fix"].as_str().unwrap();
    assert!(fix.contains("HTTP_PROXY") && fix.contains("NO_PROXY"), "{server}");
    assert!(!fix.contains(&proxy), "the value of the variable (it can hold a password) is not in the fix: {fix}");
}

/// A service that answers `/healthz` with ok but is not magpie-server (no `/v1/version`, or other JSON there): no
/// test span is sent, so the key never goes to it. Before: `POST /v1/traces` went out with the authorization header.
#[test]
fn no_key_goes_to_a_service_that_is_not_magpie() {
    let not_found: fn(&str) -> (u16, &'static str) = |path| match path {
        "/healthz" => (200, "ok\n"),
        _ => (404, "not found"),
    };
    let other_json: fn(&str) -> (u16, &'static str) = |path| match path {
        "/healthz" => (200, "ok\n"),
        "/v1/version" => (200, r#"{"version":"9.9.9"}"#),
        _ => (404, "not found"),
    };
    for (answer, want) in [(not_found, ["server: pass", "auth: skip", "version: fail", "send: skip", "query: skip"]), (other_json, ["server: pass", "auth: pass", "version: fail", "send: skip", "query: skip"])] {
        let (port, got) = fake_got(answer);
        let (code, r, _) = doctor(&["--url", &format!("http://127.0.0.1:{port}")], &[("MAGPIE_KEY", "mgp_secret")]);
        assert_eq!(code, Some(1));
        assert_eq!(statuses(&r), want, "{r:#}");
        assert!(check(&r, "send")["message"].as_str().unwrap().contains("not magpie-server"), "{r:#}");
        let got = got.lock().unwrap().clone();
        assert!(got.iter().all(|g| !g.starts_with("POST ")), "a test span was sent: {got:?}");
        assert!(r["testSpan"].is_null());
    }
}

/// With API keys and tenants, the tenant comes from the key: a `--tenant` that is not the key's own fails with
/// the fix to leave it out. Before: "the key has no read right" and "use a key with read,write" for a key with
/// both rights. Without `--tenant` every check passes.
#[test]
fn with_keys_the_tenant_comes_from_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = bin();
    cmd.args(["keygen", "--tenant", "acme", "--rights", "read,write"]);
    let out = output(cmd).unwrap();
    assert!(out.status.success());
    let key = String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap().to_owned();
    std::fs::write(dir.path().join("keys.jsonl"), &out.stdout).unwrap();
    let mut cmd = bin();
    cmd.args(["--tenants-dir", dir.path().join("t").to_str().unwrap(), "--durability", "none", "--auth", "keys", "--keys-file", dir.path().join("keys.jsonl").to_str().unwrap()]);
    let started = start(cmd);
    let url = format!("http://127.0.0.1:{}", started.http);

    let (code, r, _) = doctor(&["--url", &url, "--tenant", "globex"], &[("MAGPIE_KEY", &key)]);
    assert_eq!(code, Some(1));
    assert_eq!(statuses(&r), ["server: pass", "auth: fail", "version: skip", "send: fail", "query: skip"]);
    for name in ["auth", "send"] {
        let fix = check(&r, name)["fix"].as_str().unwrap();
        assert!(fix.contains("leave out --tenant") && !fix.contains("read,write"), "{name}: {fix}");
    }

    let (code, r, _) = doctor(&["--url", &url], &[("MAGPIE_KEY", &key)]);
    assert_eq!(code, Some(0), "{r:#}");
    assert_eq!(statuses(&r), ALL_PASS);
    stop(started);
}
