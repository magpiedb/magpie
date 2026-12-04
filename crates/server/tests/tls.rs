//! The dates of the TLS certificate and failed handshakes, with the real binary (user review F4, D-ur-5). Before, a
//! server with an expired certificate started with no word, served, and logged nothing while every client refused
//! it: every span was lost and the server side showed no fault.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use magpie_server::import::iso;
use magpie_server::tls::{validity, Validity};
use tokio_rustls::rustls::pki_types::{pem::PemObject, CertificateDer, ServerName};
use tokio_rustls::rustls::{ClientConfig, RootCertStore};

fn server() -> Command {
    Command::new(env!("CARGO_BIN_EXE_magpie-server"))
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("magpie-server-tls-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn openssl(dir: &Path, args: &[&str]) {
    let out = Command::new("openssl").args(args).current_dir(dir).output().expect("the openssl command is needed for this test");
    assert!(out.status.success(), "openssl {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// Unix seconds -> the time form of `openssl x509 -not_before` (`YYYYMMDDHHMMSSZ`).
fn asn1(secs: i64) -> String {
    iso(secs * 1000).chars().filter(|c| c.is_ascii_digit() || *c == 'Z').collect()
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

/// A test CA (made once per folder) and a server certificate `name` for localhost that it signed, valid from `from`
/// to `until` (Unix seconds). Returns the paths of the certificate and of its key.
fn cert(dir: &Path, name: &str, from: i64, until: i64) -> (PathBuf, PathBuf) {
    if !dir.join("ca.pem").exists() {
        std::fs::write(dir.join("ext.cnf"), "subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\n").unwrap();
        openssl(dir, &["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "ca.key", "-out", "ca.pem", "-days", "3650", "-subj", "/CN=magpie-test-ca"]);
    }
    let (key, csr, pem) = (format!("{name}.key"), format!("{name}.csr"), format!("{name}.pem"));
    openssl(dir, &["req", "-newkey", "rsa:2048", "-nodes", "-keyout", &key, "-out", &csr, "-subj", "/CN=localhost"]);
    openssl(dir, &["x509", "-req", "-in", &csr, "-CA", "ca.pem", "-CAkey", "ca.key", "-set_serial", "1", "-not_before", &asn1(from), "-not_after", &asn1(until), "-extfile", "ext.cnf", "-out", &pem]);
    (dir.join(pem), dir.join(key))
}

/// Runs the binary to its end (at most 30 s) and returns its exit code and stderr. A server that is still
/// running after 30 s is stopped, and the code is None.
fn run_to_end(mut cmd: Command) -> (Option<i32>, String) {
    let mut child = cmd.stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
    let start = Instant::now();
    let code = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status.code();
        }
        if start.elapsed() > Duration::from_secs(30) {
            child.kill().unwrap();
            child.wait().unwrap();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut err = String::new();
    std::io::Read::read_to_string(child.stderr.as_mut().unwrap(), &mut err).unwrap();
    (code, err)
}

/// The dates are read from the certificate as openssl wrote them: UTCTime up to 2049, GeneralizedTime after.
#[test]
fn the_dates_of_a_certificate_are_read() {
    let dir = temp("dates");
    for (from, until) in [(1_764_576_979, 1_764_749_779), (946_684_800, 2_524_608_000), (now() - 86_400, now() + 7 * 86_400)] {
        let (pem, _) = cert(&dir, "c", from, until);
        let der = CertificateDer::from_pem_file(&pem).unwrap();
        assert_eq!(validity(&der), Some(Validity { from, until }), "{} to {}", iso(from * 1000), iso(until * 1000));
    }
    assert_eq!(validity(b"not a certificate"), None);
    assert_eq!(validity(&[0x30, 0x84, 0xff, 0xff, 0xff, 0xff]), None, "a length past the end");
    std::fs::remove_dir_all(dir).unwrap();
}

/// A certificate that is not valid now stops the start, with the dates, before a store folder is made.
#[test]
fn a_certificate_that_is_not_valid_now_stops_the_start() {
    let dir = temp("refused");
    let day = 86_400;
    for (name, from, until, says) in [("expired", now() - 3 * day, now() - day, "expired at"), ("later", now() + day, now() + 3 * day, "is not valid before")] {
        let (pem, key) = cert(&dir, name, from, until);
        let store = dir.join(format!("store-{name}"));
        let mut cmd = server();
        cmd.args(["--dir", store.to_str().unwrap(), "--tls-cert", pem.to_str().unwrap(), "--tls-key", key.to_str().unwrap(), "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"]);
        let (code, err) = run_to_end(cmd);
        assert_eq!(code, Some(1), "{name}: the server must not start: {err}");
        assert!(err.contains(says) && err.contains(&iso(if name == "expired" { until } else { from } * 1000)) && err.contains("every client refuses it"), "{name}: {err}");
        assert!(!store.exists(), "{name}: a store folder was made");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A certificate that ends soon: the server starts, names the end, and warns. One that ends later: no warning.
#[test]
fn a_certificate_that_ends_soon_is_a_warning() {
    let dir = temp("soon");
    let day = 86_400;
    for (name, from, until, warned) in [("soon", now() - 10 * day, now() + 2 * day, true), ("fine", now() - day, now() + 60 * day, false)] {
        let (pem, key) = cert(&dir, name, from, until);
        let mut cmd = server();
        cmd.args(["--dir", dir.join(format!("store-{name}")).to_str().unwrap(), "--tls-cert", pem.to_str().unwrap(), "--tls-key", key.to_str().unwrap(), "--durability", "none"]);
        let started = common::start(cmd);
        // The lines come before the start line. A SIGTERM this early can come before the server's signal handler
        // is in place (it ends by the signal then): not what this test is about, so the server is killed.
        let mut child = started.child;
        child.kill().unwrap();
        child.wait().unwrap();
        let err = started.err.join().unwrap();
        assert!(err.contains(&format!("valid until {}", iso(until * 1000))), "{name}: {err}");
        assert_eq!(err.contains("WARNING: the TLS certificate ends at"), warned, "{name}: {err}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A failed handshake is logged: the first at once, with the reason of the client, and then at most one line a
/// minute. A connection that closes before it sends a byte (a TCP health check) is no failure.
#[tokio::test]
async fn failed_handshakes_are_logged_once_a_minute() {
    use tokio::io::AsyncWriteExt;
    // The workspace builds rustls with two crypto providers: this process needs one named (crates/server/AGENTS.md).
    let _ = tokio_rustls::rustls::crypto::ring::default_provider().install_default();
    let dir = temp("handshakes");
    let (pem, key) = cert(&dir, "ok", now() - 86_400, now() + 60 * 86_400);
    let mut cmd = server();
    cmd.args(["--dir", dir.join("store").to_str().unwrap(), "--tls-cert", pem.to_str().unwrap(), "--tls-key", key.to_str().unwrap(), "--durability", "none"]);
    let started = common::start(cmd);
    let addr = format!("127.0.0.1:{}", started.http);
    // Health checks: connect, close.
    for _ in 0..5 {
        drop(tokio::net::TcpStream::connect(&addr).await.unwrap());
    }
    // Clients that do not trust the CA: each refuses the certificate (an alert to the server).
    let untrusting = tokio_rustls::TlsConnector::from(Arc::new(ClientConfig::builder().with_root_certificates(RootCertStore::empty()).with_no_client_auth()));
    for _ in 0..20 {
        let tcp = tokio::net::TcpStream::connect(&addr).await.unwrap();
        assert!(untrusting.connect(ServerName::try_from("localhost").unwrap(), tcp).await.is_err());
    }
    // A client that sends plain HTTP to the TLS port.
    let mut plain = tokio::net::TcpStream::connect(&addr).await.unwrap();
    plain.write_all(b"GET /healthz HTTP/1.1\r\nhost: localhost\r\n\r\n").await.unwrap();
    let mut buf = Vec::new();
    let _ = tokio::io::AsyncReadExt::read_to_end(&mut plain, &mut buf).await;
    // A client that trusts the CA still gets in.
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_file(dir.join("ca.pem")).unwrap()).unwrap();
    let trusting = tokio_rustls::TlsConnector::from(Arc::new(ClientConfig::builder().with_root_certificates(roots).with_no_client_auth()));
    trusting.connect(ServerName::try_from("localhost").unwrap(), tokio::net::TcpStream::connect(&addr).await.unwrap()).await.unwrap();

    assert!(Command::new("kill").args(["-TERM", &started.child.id().to_string()]).status().unwrap().success());
    let mut child = started.child;
    assert!(child.wait().unwrap().success());
    let err = started.err.join().unwrap();
    let lines: Vec<&str> = err.lines().filter(|l| l.contains("TLS handshake")).collect();
    assert_eq!(lines.len(), 1, "one line in the first minute: {err}");
    assert!(lines[0].contains("a TLS handshake failed on the HTTP port: received fatal alert: UnknownCA") && lines[0].contains("at most once a minute"), "{err}");
    std::fs::remove_dir_all(dir).unwrap();
}
