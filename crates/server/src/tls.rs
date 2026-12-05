//! TLS on both ports (ANU-52): rustls with the ring crypto provider. Both ports use `TlsListener`, which does the
//! TLS handshakes (10 s at most) and hands the connections to `serve::http` (ALPN `http/1.1`) or `serve::grpc` (`h2`).
//!
//! The dates of the certificate (D-ur-5, user review F4). A server whose certificate has expired starts and
//! serves, and every client drops its spans: the server side shows nothing. So `load` reads the dates of every
//! certificate of the chain (`Validity`, a small DER reader of the X.509 fields `validity`), the binary refuses to
//! start when the chain is not valid now, warns when it ends soon (`judge`), and says it again while it runs. A
//! failed handshake is logged (`Failures`): the first at once, then at most one line a minute with a count.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use std::sync::Mutex;
use std::time::Instant;

use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Semaphore};
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::server::TlsStream;
use tokio_rustls::TlsAcceptor;
use crate::serve::Held;

/// A client that has not finished its TLS handshake in this time is dropped.
const HANDSHAKE: Duration = Duration::from_secs(10);

/// The TLS settings of both ports, from one certificate chain and its private key (PEM files).
pub struct Tls {
    pub http: Arc<ServerConfig>,
    /// The gRPC port: the same certificate, ALPN `h2` (served by `serve::grpc` through a `TlsListener`).
    pub grpc: Arc<ServerConfig>,
    /// When the server's own certificate (the first of the file) is valid: None when its dates could not be read.
    pub valid: Option<Validity>,
    /// The other certificates of the file (certificate 2, 3, ...), in order: None for one whose dates could not be
    /// read. One that is not valid now is a warning, never a stop (review of the branch, M1): a file can hold an old
    /// cross-signed copy of an intermediate that has expired while a client finds the chain through another one.
    pub others: Vec<Option<Validity>>,
}

/// When a certificate is valid, in Unix seconds: its `notBefore` and its `notAfter`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Validity {
    pub from: i64,
    pub until: i64,
}

/// A warning comes when the chain ends within this time, or within a third of its whole time if that is shorter
/// (a certificate of 6 days is warned of 2 days before its end, not all the time). D-ur-5.
pub const WARN_BEFORE: Duration = Duration::from_secs(30 * 86_400);

/// The server's own certificate at `now` (Unix seconds). Err: not valid now, and why (the server must not start).
/// Ok(Some): a warning, it ends soon. The texts name the dates in UTC.
pub fn judge(v: Validity, now: i64) -> Result<Option<String>, String> {
    let at = |t: i64| crate::import::iso(t.saturating_mul(1000));
    if now < v.from {
        return Err(format!(
            "the TLS certificate is not valid before {} (it is {} now): every client refuses it. Use a certificate that is valid now, or check the clock of this machine",
            at(v.from),
            at(now)
        ));
    }
    if now >= v.until {
        return Err(format!(
            "the TLS certificate expired at {} (it is {} now): every client refuses it, and its spans are lost. Renew it (--tls-cert), then start the server again",
            at(v.until),
            at(now)
        ));
    }
    let (left, life) = (v.until - now, v.until - v.from);
    let soon = (WARN_BEFORE.as_secs() as i64).min(life / 3);
    Ok((left < soon).then(|| {
        format!(
            "WARNING: the TLS certificate ends at {} (in {}): after that every client refuses it. Renew it and restart the server before then (a changed certificate is read at the start only)",
            at(v.until),
            span(left)
        )
    }))
}

/// Warnings about the other certificates of the file `file` (`Tls::others`) at `now`: one that is not valid now, ends
/// soon (the rule of `judge`), or whose dates could not be read, named by its place in the file. Never a stop: a client
/// that finds the chain without it connects; one that needs it refuses the chain.
pub fn others(others: &[Option<Validity>], file: &str, now: i64) -> Vec<String> {
    let at = |t: i64| crate::import::iso(t.saturating_mul(1000));
    let n = others.len() + 1;
    let mut lines = Vec::new();
    for (i, v) in others.iter().enumerate() {
        let place = format!("certificate {} of {n} in {file}", i + 2);
        let why = match v {
            None => format!("the dates of {place} could not be read"),
            Some(v) if now >= v.until => format!("{place} expired at {}: a client that needs it to trust the chain refuses the chain", at(v.until)),
            Some(v) if now < v.from => format!("{place} is not valid before {}: a client that needs it to trust the chain refuses the chain", at(v.from)),
            Some(v) => match judge(*v, now) {
                Ok(Some(_)) => format!("{place} ends at {} (in {}): a client that needs it to trust the chain refuses the chain after that", at(v.until), span(v.until - now)),
                _ => continue,
            },
        };
        lines.push(format!("WARNING: {why}"));
    }
    lines
}

/// "3 days", "5 hours", "12 minutes".
fn span(secs: i64) -> String {
    let (n, unit) = match secs {
        s if s >= 2 * 86_400 => (s / 86_400, "days"),
        s if s >= 2 * 3600 => (s / 3600, "hours"),
        s => (s / 60, "minutes"),
    };
    format!("{n} {unit}")
}

/// Now, in Unix seconds.
pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// One DER item at the start of `b`: its tag, its content, and what comes after it. None: cut short, or a length
/// form that a certificate does not use.
fn der(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, b) = b.split_first()?;
    let (&first, b) = b.split_first()?;
    let (len, b) = if first < 0x80 {
        (first as usize, b)
    } else {
        let n = (first & 0x7f) as usize;
        if n == 0 || n > 4 {
            return None;
        }
        (b.get(..n)?.iter().fold(0usize, |a, x| a << 8 | *x as usize), b.get(n..)?)
    };
    Some((tag, b.get(..len)?, b.get(len..)?))
}

/// `notBefore` and `notAfter` of one certificate (DER), in Unix seconds (RFC 5280 4.1: Certificate, tbsCertificate,
/// [0] version, serialNumber, signature, issuer, validity). None: not a certificate this reader knows.
pub fn validity(cert: &[u8]) -> Option<Validity> {
    const SEQUENCE: u8 = 0x30;
    let (SEQUENCE, cert, _) = der(cert)? else { return None };
    let (SEQUENCE, mut tbs, _) = der(cert)? else { return None };
    if let (0xa0, _, rest) = der(tbs)? {
        tbs = rest; // the version
    }
    for _ in 0..3 {
        tbs = der(tbs)?.2; // serialNumber, signature, issuer
    }
    let (SEQUENCE, dates, _) = der(tbs)? else { return None };
    let (t1, from, rest) = der(dates)?;
    let (t2, until, _) = der(rest)?;
    Some(Validity { from: time(t1, from)?, until: time(t2, until)? })
}

/// An X.509 time: UTCTime (`YYMMDDHHMMSSZ`, a year from 1950 to 2049) or GeneralizedTime (`YYYYMMDDHHMMSSZ`).
fn time(tag: u8, t: &[u8]) -> Option<i64> {
    let (year, rest) = match tag {
        0x17 => (t.get(..2)?, t.get(2..)?),
        0x18 => (t.get(..4)?, t.get(4..)?),
        _ => return None,
    };
    if rest.len() != 11 || rest[10] != b'Z' || !year.iter().chain(&rest[..10]).all(u8::is_ascii_digit) {
        return None;
    }
    let num = |d: &[u8]| d.iter().fold(0i64, |n, c| n * 10 + i64::from(c - b'0'));
    let y = match (tag, num(year)) {
        (0x17, yy) if yy >= 50 => 1900 + yy,
        (0x17, yy) => 2000 + yy,
        (_, y) => y,
    };
    let (mo, d, h, mi, s) = (num(&rest[0..2]), num(&rest[2..4]), num(&rest[4..6]), num(&rest[6..8]), num(&rest[8..10]));
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    Some(crate::import::days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + s)
}

/// Reads the certificate chain (`cert`: the server's certificate first) and the private key, both PEM.
pub fn load(cert: &Path, key: &Path) -> Result<Tls, String> {
    // The workspace also builds rustls with aws-lc-rs (magpie-s3); with two providers rustls needs to be told.
    let _ = tokio_rustls::rustls::crypto::ring::default_provider().install_default();
    let read = |p: &Path| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
    let (cert_pem, key_pem) = (read(cert)?, read(key)?);
    let chain = CertificateDer::pem_slice_iter(&cert_pem).collect::<Result<Vec<_>, _>>().map_err(|e| format!("{}: {e}", cert.display()))?;
    if chain.is_empty() {
        return Err(format!("{}: no certificate in the file", cert.display()));
    }
    let mut dates = chain.iter().map(|c| validity(c));
    let valid = dates.next().flatten();
    let others = dates.collect();
    let private = PrivateKeyDer::from_pem_slice(&key_pem).map_err(|e| format!("{}: no private key: {e}", key.display()))?;
    let mut http = ServerConfig::builder().with_no_client_auth().with_single_cert(chain, private).map_err(|e| format!("TLS: {e}"))?;
    let mut grpc = http.clone();
    http.alpn_protocols = vec![b"http/1.1".to_vec()];
    grpc.alpn_protocols = vec![b"h2".to_vec()];
    Ok(Tls { http: Arc::new(http), grpc: Arc::new(grpc), valid, others })
}

/// A TCP listener whose connections are TLS. Handshakes run in their own tasks, so a slow client does not hold up
/// the others. A connection holds its place among `--max-connections` from its first byte, its handshake too (D264).
pub struct TlsListener {
    ready: mpsc::Receiver<(TlsStream<Held<TcpStream>>, SocketAddr)>,
    addr: SocketAddr,
}

impl TlsListener {
    /// With no cap on connections.
    pub fn new(tcp: TcpListener, config: Arc<ServerConfig>) -> std::io::Result<TlsListener> {
        TlsListener::capped(tcp, config, Semaphore::MAX_PERMITS, "TLS")
    }

    /// At most `max` connections at a time, handshakes included. `port` names the port in the log ("HTTP", "gRPC").
    pub fn capped(tcp: TcpListener, config: Arc<ServerConfig>, max: usize, port: &'static str) -> std::io::Result<TlsListener> {
        let addr = tcp.local_addr()?;
        let (tx, ready) = mpsc::channel(64);
        let acceptor = TlsAcceptor::from(config);
        let places = Arc::new(Semaphore::new(max));
        let failures = Arc::new(Failures::new(port));
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(LOG_EVERY);
            loop {
                let (conn, peer) = tokio::select! {
                    c = crate::serve::accept(&tcp, &places) => c,
                    _ = tick.tick() => {
                        failures.flush();
                        continue;
                    }
                    _ = tx.closed() => return, // the server stopped
                };
                let (acceptor, tx, failures) = (acceptor.clone(), tx.clone(), failures.clone());
                tokio::spawn(async move {
                    match tokio::time::timeout(HANDSHAKE, acceptor.accept(conn)).await {
                        Ok(Ok(tls)) => drop(tx.send((tls, peer)).await),
                        Ok(Err(e)) => failures.failed(&e),
                        Err(_) => drop(failures.add(format!("no handshake within {HANDSHAKE:?}"))),
                    }
                });
            }
        });
        Ok(TlsListener { ready, addr })
    }
}

/// At most one line a minute about failed handshakes of one port.
const LOG_EVERY: Duration = Duration::from_secs(60);

/// The failed TLS handshakes of one port (D-ur-5): the first is logged at once, then at most one line each
/// `LOG_EVERY` with their count and the last reason. The reason is the text of rustls (a fixed text: an alert of the
/// client, such as `CertificateExpired` or `UnknownCA`, or what was wrong in its message); the peer is not named.
/// A connection that closes before it sends a byte (a TCP health check of a load balancer) is no failure.
pub struct Failures {
    port: &'static str,
    state: Mutex<Pending>,
}

#[derive(Default)]
struct Pending {
    /// When the last line was written; None: none yet.
    last_line: Option<Instant>,
    count: u64,
    last_reason: String,
}

impl Failures {
    pub fn new(port: &'static str) -> Failures {
        Failures { port, state: Mutex::new(Pending::default()) }
    }

    /// A handshake that ended with an error of tokio-rustls.
    fn failed(&self, e: &std::io::Error) {
        use std::io::ErrorKind::*;
        if !matches!(e.kind(), UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe) {
            self.add(e.to_string());
        }
    }

    /// One more failure. Returns the line it wrote, if it wrote one (for the tests).
    pub fn add(&self, reason: String) -> Option<String> {
        let mut p = self.state.lock().unwrap_or_else(|e| e.into_inner());
        p.count += 1;
        p.last_reason = reason;
        match p.last_line {
            None => {
                let line = format!(
                    "magpie-server: a TLS handshake failed on the {} port: {}. (Failed handshakes are logged at most once a minute, with a count.)",
                    self.port, p.last_reason
                );
                (p.last_line, p.count) = (Some(Instant::now()), 0);
                eprintln!("{line}");
                Some(line)
            }
            Some(t) if t.elapsed() >= LOG_EVERY => Self::line(self.port, &mut p),
            Some(_) => None,
        }
    }

    /// Writes the count of failures since the last line, if there were any and the last line is old enough.
    pub fn flush(&self) -> Option<String> {
        let mut p = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match p.last_line {
            Some(t) if p.count > 0 && t.elapsed() >= LOG_EVERY => Self::line(self.port, &mut p),
            _ => None,
        }
    }

    fn line(port: &str, p: &mut Pending) -> Option<String> {
        let line = format!(
            "magpie-server: {} TLS handshake{} failed on the {port} port in the last {} s; the last: {}",
            p.count,
            if p.count == 1 { "" } else { "s" },
            p.last_line.map_or(0, |t| t.elapsed().as_secs()),
            p.last_reason
        );
        (p.last_line, p.count) = (Some(Instant::now()), 0);
        eprintln!("{line}");
        Some(line)
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = TlsStream<Held<TcpStream>>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.ready.recv().await {
            Some(c) => c,
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        Ok(self.addr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not valid yet and expired stop the start; the warning comes at 30 days, or at a third of a short certificate.
    #[test]
    fn the_dates_decide() {
        let day = 86_400;
        let year = Validity { from: 0, until: 365 * day };
        assert!(judge(year, -1).unwrap_err().contains("not valid before 1970-01-01T00:00:00Z"));
        assert!(judge(year, 365 * day).unwrap_err().contains("expired at 1971-01-01T00:00:00Z"));
        assert_eq!(judge(year, 0), Ok(None));
        assert_eq!(judge(year, 335 * day), Ok(None), "30 days left: no warning yet");
        assert!(judge(year, 335 * day + 1).unwrap().unwrap().contains("in 29 days"));
        assert!(judge(year, 365 * day - 3600).unwrap().unwrap().contains("in 60 minutes"));
        let six = Validity { from: 0, until: 6 * day };
        assert_eq!(judge(six, 4 * day), Ok(None), "2 days left of 6: the third");
        assert!(judge(six, 4 * day + 1).unwrap().is_some());
    }

    /// The other certificates of a file only warn, each named by its place; a valid one says nothing (review M1).
    #[test]
    fn the_other_certificates_only_warn() {
        let day = 86_400;
        let now = 1000 * day;
        let certs = [
            Some(Validity { from: 0, until: 2000 * day }),               // valid: nothing
            Some(Validity { from: 0, until: now - day }),                // expired
            Some(Validity { from: now + day, until: 2000 * day }),       // not valid yet
            Some(Validity { from: now - 100 * day, until: now + 5 * day }), // ends within 30 days
            None,                                                         // dates not read
        ];
        let lines = others(&certs, "cert.pem", now);
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(lines[0].starts_with("WARNING: certificate 3 of 6 in cert.pem expired at ") && lines[0].contains("refuses the chain"), "{}", lines[0]);
        assert!(lines[1].starts_with("WARNING: certificate 4 of 6 in cert.pem is not valid before "), "{}", lines[1]);
        assert!(lines[2].starts_with("WARNING: certificate 5 of 6 in cert.pem ends at ") && lines[2].contains("(in 5 days)"), "{}", lines[2]);
        assert_eq!(lines[3], "WARNING: the dates of certificate 6 of 6 in cert.pem could not be read");
        assert!(others(&[], "cert.pem", now).is_empty());
    }

    /// The first failure is a line; the next ones in the same minute are counted, not written.
    #[test]
    fn failed_handshakes_are_one_line_a_minute() {
        let f = Failures::new("HTTP");
        assert!(f.add("received fatal alert: UnknownCA".into()).unwrap().contains("a TLS handshake failed on the HTTP port: received fatal alert: UnknownCA"));
        for _ in 0..100 {
            assert_eq!(f.add("x".into()), None);
        }
        assert_eq!(f.flush(), None, "not a minute yet");
        f.state.lock().unwrap().last_line = Instant::now().checked_sub(LOG_EVERY);
        assert!(f.flush().unwrap().contains("100 TLS handshakes failed on the HTTP port in the last 60 s; the last: x"));
        assert_eq!(f.flush(), None, "nothing new");
        // EOF and resets before a handshake (a TCP health check) are no failure.
        let g = Failures::new("gRPC");
        g.failed(&std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
        g.failed(&std::io::Error::from(std::io::ErrorKind::ConnectionReset));
        assert_eq!(g.state.lock().unwrap().last_line, None);
    }
}
