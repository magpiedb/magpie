//! TLS on both ports (ANU-52): rustls with the ring crypto provider. gRPC uses tonic's own TLS; HTTP uses
//! `TlsListener`, which does the TLS handshakes and hands the connections to `axum::serve`.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Semaphore};
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::server::TlsStream;
use tokio_rustls::TlsAcceptor;
use tonic::transport::{Identity, ServerTlsConfig};

use crate::serve::Held;

/// A client that has not finished its TLS handshake in this time is dropped.
const HANDSHAKE: Duration = Duration::from_secs(10);

/// The TLS settings of both ports, from one certificate chain and its private key (PEM files).
pub struct Tls {
    pub http: Arc<ServerConfig>,
    pub grpc: ServerTlsConfig,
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
    let private = PrivateKeyDer::from_pem_slice(&key_pem).map_err(|e| format!("{}: no private key: {e}", key.display()))?;
    let mut http = ServerConfig::builder().with_no_client_auth().with_single_cert(chain, private).map_err(|e| format!("TLS: {e}"))?;
    http.alpn_protocols = vec![b"http/1.1".to_vec()];
    let grpc = ServerTlsConfig::new().identity(Identity::from_pem(cert_pem, key_pem)).timeout(HANDSHAKE);
    tonic::transport::Server::builder().tls_config(grpc.clone()).map_err(|e| format!("TLS for gRPC: {e}"))?; // fails now, not at serve
    Ok(Tls { http: Arc::new(http), grpc })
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
        TlsListener::capped(tcp, config, Semaphore::MAX_PERMITS)
    }

    /// At most `max` connections at a time, handshakes included.
    pub fn capped(tcp: TcpListener, config: Arc<ServerConfig>, max: usize) -> std::io::Result<TlsListener> {
        let addr = tcp.local_addr()?;
        let (tx, ready) = mpsc::channel(64);
        let acceptor = TlsAcceptor::from(config);
        let places = Arc::new(Semaphore::new(max));
        tokio::spawn(async move {
            loop {
                let (conn, peer) = tokio::select! {
                    c = crate::serve::accept(&tcp, &places) => c,
                    _ = tx.closed() => return, // the server stopped
                };
                let (acceptor, tx) = (acceptor.clone(), tx.clone());
                tokio::spawn(async move {
                    if let Ok(Ok(tls)) = tokio::time::timeout(HANDSHAKE, acceptor.accept(conn)).await {
                        let _ = tx.send((tls, peer)).await;
                    }
                });
            }
        });
        Ok(TlsListener { ready, addr })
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
