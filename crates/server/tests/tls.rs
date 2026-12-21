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

/// Unix seconds -> the time form of `openssl ca -startdate` (`YYYYMMDDHHMMSSZ`).
fn asn1(secs: i64) -> String {
    iso(secs * 1000).chars().filter(|c| c.is_ascii_digit() || *c == 'Z').collect()
}

/// Signs the request `csr` with the CA `ca` (`<ca>.pem`, `<ca>.key`) into `out`, with serial number `serial`, valid
/// from `from` to `until` (Unix seconds), with the extensions of the file `ext`. `openssl ca -startdate/-enddate`,
/// not `openssl x509 -not_before/-not_after`: `x509` has those only since OpenSSL 3.4, and on Ubuntu 24.04 (OpenSSL
/// 3.0.13) all 5 tests of this file failed at the first certificate (2026-12-06; the CI runner, image ubuntu-26.04,
/// has OpenSSL 3.5.5).
#[allow(clippy::too_many_arguments)]
fn sign(dir: &Path, csr: &str, ca: &str, serial: u32, from: i64, until: i64, ext: &str, out: &str) {
    // `openssl ca` keeps a list of what it signed and the next serial number: a new list for each certificate.
    let (conf, db, next) = (format!("{out}.ca.cnf"), format!("{out}.index"), format!("{out}.serial"));
    std::fs::write(dir.join(&db), "").unwrap();
    std::fs::write(dir.join(&next), format!("{serial:02X}\n")).unwrap();
    std::fs::create_dir_all(dir.join("issued")).unwrap();
    let text = format!("[ca]\ndefault_ca = test\n[test]\ndatabase = {db}\nserial = {next}\nnew_certs_dir = issued\ndefault_md = sha256\npolicy = any\nunique_subject = no\n[any]\ncommonName = supplied\n");
    std::fs::write(dir.join(&conf), text).unwrap();
    let (cert, key) = (format!("{ca}.pem"), format!("{ca}.key"));
    openssl(dir, &["ca", "-batch", "-notext", "-config", &conf, "-cert", &cert, "-keyfile", &key, "-in", csr, "-startdate", &asn1(from), "-enddate", &asn1(until), "-extfile", ext, "-out", out]);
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
    sign(dir, &csr, "ca", 1, from, until, "ext.cnf", &pem);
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

/// Can a client that trusts `root` finish a handshake with a server that has `chain` and `key`?
async fn a_client_connects(chain: &Path, key: &Path, root: &Path) -> Result<(), String> {
    use axum::serve::Listener;
    let loaded = magpie_server::tls::load(chain, key)?;
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = tcp.local_addr().unwrap();
    let mut listener = magpie_server::tls::TlsListener::new(tcp, loaded.http.clone()).unwrap();
    let server = tokio::spawn(async move { tokio::time::timeout(Duration::from_secs(10), listener.accept()).await.is_ok() });
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_file(root).unwrap()).unwrap();
    let client = tokio_rustls::TlsConnector::from(Arc::new(ClientConfig::builder().with_root_certificates(roots).with_no_client_auth()));
    let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
    let got = client.connect(ServerName::try_from("localhost").unwrap(), tcp).await.map(drop).map_err(|e| e.to_string());
    let accepted = server.await.unwrap();
    got.and_then(|()| if accepted { Ok(()) } else { Err("the server saw no handshake".into()) })
}

/// Only the server's own certificate (the first of the file) stops the start; another certificate of the file that
/// is not valid now is a warning that names its place (review of the branch, M1). The case of an operator after an
/// old cross-signed intermediate has expired (the AddTrust root of 2020): the leaf, its intermediate signed by the new
/// root, and the same intermediate signed by an old root, expired. A client that trusts the new root connects, so the
/// server must serve. Before, the earliest end of ALL certificates stopped the start, with "every client refuses it".
#[tokio::test]
async fn an_expired_extra_certificate_is_a_warning_not_a_stop() {
    let _ = tokio_rustls::rustls::crypto::ring::default_provider().install_default();
    let dir = temp("cross-signed");
    let d = dir.as_path();
    let (now, day) = (now(), 86_400);
    std::fs::write(d.join("ca.cnf"), "basicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign,cRLSign\n").unwrap();
    std::fs::write(d.join("leaf.cnf"), "subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\n").unwrap();
    openssl(d, &["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "root.key", "-out", "root.pem", "-days", "3650", "-subj", "/CN=magpie-test-new-root"]);
    openssl(d, &["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "old.key", "-out", "old.pem", "-days", "3650", "-subj", "/CN=magpie-test-old-root"]);
    // One intermediate key, signed twice: by the new root (valid), and by the old root (expired 30 days ago).
    let old_end = now - 30 * day;
    openssl(d, &["req", "-newkey", "rsa:2048", "-nodes", "-keyout", "int.key", "-out", "int.csr", "-subj", "/CN=magpie-test-intermediate"]);
    sign(d, "int.csr", "root", 2, now - 400 * day, now + 3000 * day, "ca.cnf", "int.pem");
    sign(d, "int.csr", "old", 3, now - 400 * day, old_end, "ca.cnf", "int-old.pem");
    let leaf_end = now + 300 * day;
    openssl(d, &["req", "-newkey", "rsa:2048", "-nodes", "-keyout", "leaf.key", "-out", "leaf.csr", "-subj", "/CN=localhost"]);
    sign(d, "leaf.csr", "int", 4, now - day, leaf_end, "leaf.cnf", "leaf.pem");
    let read = |name: &str| std::fs::read_to_string(d.join(name)).unwrap();
    for (name, pem, client_ok, place) in [
        ("leaf, intermediate, expired copy", format!("{}{}{}", read("leaf.pem"), read("int.pem"), read("int-old.pem")), true, "certificate 3 of 3"),
        ("leaf, expired copy, intermediate", format!("{}{}{}", read("leaf.pem"), read("int-old.pem"), read("int.pem")), true, "certificate 2 of 3"),
        // Only the expired copy: a client refuses the chain; the server still starts (its own certificate is valid)
        // and says which certificate clients refuse.
        ("leaf, only the expired copy", format!("{}{}", read("leaf.pem"), read("int-old.pem")), false, "certificate 2 of 2"),
    ] {
        let chain = d.join("chain.pem");
        std::fs::write(&chain, pem).unwrap();
        let client = a_client_connects(&chain, &d.join("leaf.key"), &d.join("root.pem")).await;
        assert_eq!(client.is_ok(), client_ok, "{name}: the client: {client:?}");
        let mut cmd = server();
        cmd.args(["--dir", d.join("store").to_str().unwrap(), "--tls-cert", chain.to_str().unwrap(), "--tls-key", d.join("leaf.key").to_str().unwrap(), "--durability", "none"]);
        let started = common::start(cmd); // panics with the server's stderr when it does not start
        let mut child = started.child;
        child.kill().unwrap();
        child.wait().unwrap();
        let err = started.err.join().unwrap();
        assert!(err.contains(&format!("valid until {}", iso(leaf_end * 1000))), "{name}: the end of the leaf: {err}");
        let warning = err.lines().find(|l| l.contains("WARNING") && l.contains(place)).unwrap_or_else(|| panic!("{name}: no warning about {place}: {err}"));
        assert!(warning.contains(&format!("expired at {}", iso(old_end * 1000))) && warning.contains(chain.to_str().unwrap()), "{name}: {warning}");
        assert!(!err.contains("every client refuses it"), "{name}: {err}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// Sends one HTTP/1.1 request on `conn` (kept open) and reads its answer: the status, the head in lower case, the body.
async fn request<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(conn: &mut tokio::io::BufReader<S>, head: &str, body: &str) -> (u16, String, String) {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
    conn.get_mut().write_all(format!("{head}content-length: {}\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
    let mut got = String::new();
    loop {
        let mut line = String::new();
        assert!(conn.read_line(&mut line).await.unwrap() > 0, "the server closed the connection");
        if line == "\r\n" {
            break;
        }
        got += &line.to_ascii_lowercase();
    }
    let len: usize = got.lines().find_map(|l| l.strip_prefix("content-length: ")).expect("a content-length").trim().parse().unwrap();
    let mut b = vec![0; len];
    conn.read_exact(&mut b).await.unwrap();
    (got[9..12].parse().unwrap(), got, String::from_utf8(b).unwrap())
}

/// The MCP login behind a TLS-terminating proxy on loopback (`--trusted-proxy 127.0.0.1`): on one TLS connection,
/// two forwarded callers have a minute of login pages each (ANU-117).
#[tokio::test]
async fn behind_tls_each_forwarded_caller_has_its_own_login_pages() {
    let _ = tokio_rustls::rustls::crypto::ring::default_provider().install_default();
    let dir = temp("proxy");
    let (pem, key) = cert(&dir, "ok", now() - 86_400, now() + 60 * 86_400);
    let (_, line) = magpie_server::auth::new_key("default", "read").unwrap();
    std::fs::write(dir.join("keys.jsonl"), format!("{line}\n")).unwrap();
    let mut cmd = server();
    cmd.args(["--dir", dir.join("store").to_str().unwrap(), "--tls-cert", pem.to_str().unwrap(), "--tls-key", key.to_str().unwrap(), "--durability", "none", "--no-ui"]);
    cmd.args(["--auth", "keys", "--keys-file", dir.join("keys.jsonl").to_str().unwrap(), "--public-url", "https://magpie.example.com", "--trusted-proxy", "127.0.0.1"]);
    let started = common::start(cmd);
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_file(dir.join("ca.pem")).unwrap()).unwrap();
    let tls = tokio_rustls::TlsConnector::from(Arc::new(ClientConfig::builder().with_root_certificates(roots).with_no_client_auth()));
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", started.http)).await.unwrap();
    let mut conn = tokio::io::BufReader::new(tls.connect(ServerName::try_from("localhost").unwrap(), tcp).await.unwrap());
    let host = format!("host: localhost:{}\r\n", started.http);
    let registration = r#"{"client_name":"Test Agent","redirect_uris":["http://127.0.0.1/callback"]}"#;
    let (status, _, body) = request(&mut conn, &format!("POST /oauth/register HTTP/1.1\r\n{host}content-type: application/json\r\nx-forwarded-for: 198.51.100.1\r\n"), registration).await;
    assert_eq!(status, 201, "{body}");
    let client_id = body.split("\"client_id\":\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    let page = format!("GET /oauth/authorize?response_type=code&client_id={client_id}&redirect_uri=http%3A%2F%2F127.0.0.1%3A53123%2Fcallback&code_challenge={}&code_challenge_method=S256 HTTP/1.1\r\n{host}", "a".repeat(43));
    for i in 0..30 {
        assert_eq!(request(&mut conn, &format!("{page}x-forwarded-for: 203.0.113.1\r\n"), "").await.0, 200, "{i}");
    }
    let (status, head, body) = request(&mut conn, &format!("{page}x-forwarded-for: 203.0.113.1\r\n"), "").await;
    assert!(status == 429 && head.contains("retry-after: 60\r\n") && !body.contains("203.0.113"), "{status} {head}");
    for i in 0..30 {
        assert_eq!(request(&mut conn, &format!("{page}forwarded: for=\"[2001:db8::7]:443\";proto=https\r\n"), "").await.0, 200, "the second caller: {i}");
    }
    assert_eq!(request(&mut conn, &format!("{page}x-forwarded-for: 2001:db8::8\r\n"), "").await.0, 429, "the same /64");
    let mut child = started.child;
    child.kill().unwrap();
    child.wait().unwrap();
    let err = started.err.join().unwrap();
    assert!(err.contains("MCP proxies") && !err.contains("203.0.113") && !err.contains("2001:db8"), "{err}");
    std::fs::remove_dir_all(dir).unwrap();
}
