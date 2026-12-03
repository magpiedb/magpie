//! The two listeners, with deadlines for slow and idle clients and a cap on connections (ANU-84, D264).
//!
//! `axum::serve` builds its HTTP connections with no timer, and hyper has no header deadline without one; tonic has
//! no request deadline unless it is given one. So: HTTP connections are served here, with hyper's header deadline
//! (`--header-timeout`: the headers of each request, and the wait of an idle keep-alive connection for its next
//! one); a body has `--body-timeout` (`Server::body`); gRPC has a deadline for the first byte of a connection, a
//! request deadline, keep-alive pings and a maximum connection age (`grpc_incoming`, `grpc`). Each port holds at most `--max-connections` connections: the next one waits in the
//! kernel's queue until one closes. With TLS, a connection counts from its first byte (`tls::TlsListener`).

use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch, OwnedSemaphorePermit, Semaphore};

/// `--header-timeout`, `--body-timeout`, `--max-connections`, `--grpc-max-connection-age`: the defaults.
pub const HEADER_TIMEOUT: Duration = Duration::from_secs(30);
pub const BODY_TIMEOUT: Duration = Duration::from_secs(60);
pub const MAX_CONNECTIONS: usize = 1024;
pub const GRPC_MAX_AGE: Duration = Duration::from_secs(600);
/// gRPC: a ping when a connection was quiet this long; no answer in `PING_TIMEOUT` closes it.
const PING_EVERY: Duration = Duration::from_secs(30);
const PING_TIMEOUT: Duration = Duration::from_secs(20);

/// A connection with its place among `--max-connections`: the place is free again when the connection is dropped.
pub struct Held<IO> {
    io: IO,
    _place: OwnedSemaphorePermit,
}

impl<IO> Held<IO> {
    pub fn new(io: IO, place: OwnedSemaphorePermit) -> Held<IO> {
        Held { io, _place: place }
    }
}

impl<IO: AsyncRead + Unpin> AsyncRead for Held<IO> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl<IO: AsyncWrite + Unpin> AsyncWrite for Held<IO> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
    fn poll_write_vectored(mut self: Pin<&mut Self>, cx: &mut Context<'_>, bufs: &[std::io::IoSlice<'_>]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.io).poll_write_vectored(cx, bufs)
    }
    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }
}

impl tonic::transport::server::Connected for Held<TcpStream> {
    type ConnectInfo = <TcpStream as tonic::transport::server::Connected>::ConnectInfo;
    fn connect_info(&self) -> Self::ConnectInfo {
        self.io.connect_info()
    }
}

/// Takes the next connection when a place is free. Errors of one connection go on at once; others (no file handles
/// left) wait a second, as `axum::serve` does.
pub async fn accept(tcp: &TcpListener, places: &Arc<Semaphore>) -> (Held<TcpStream>, SocketAddr) {
    let place = places.clone().acquire_owned().await.expect("the semaphore is never closed");
    loop {
        match tcp.accept().await {
            Ok((io, addr)) => {
                let _ = io.set_nodelay(true);
                return (Held::new(io, place), addr);
            }
            Err(e) => {
                use std::io::ErrorKind::*;
                if !matches!(e.kind(), ConnectionRefused | ConnectionAborted | ConnectionReset) {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }
}

/// A TCP listener whose connections hold a place among `max` (plain HTTP).
pub struct Capped {
    tcp: TcpListener,
    places: Arc<Semaphore>,
}

impl Capped {
    pub fn new(tcp: TcpListener, max: usize) -> Capped {
        Capped { tcp, places: Arc::new(Semaphore::new(max)) }
    }
}

impl axum::serve::Listener for Capped {
    type Io = Held<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        accept(&self.tcp, &self.places).await
    }

    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.tcp.local_addr()
    }
}

/// Serves `router` on `listener` (`Capped`, or `tls::TlsListener`) until `stop`: then no new connection is taken,
/// each connection ends after its request in progress, and this returns when all have ended. HTTP/1.1, with hyper's
/// header deadline `header_timeout` (also the most an idle keep-alive connection waits for its next request).
pub async fn http<L: axum::serve::Listener>(mut listener: L, router: Router, header_timeout: Duration, stop: impl std::future::Future<Output = ()>) {
    let (stop_tx, stop_rx) = watch::channel(false);
    let (done_tx, done_rx) = watch::channel(()); // each connection holds a receiver: `closed` waits for all of them
    tokio::pin!(stop);
    loop {
        let (io, _) = tokio::select! {
            c = listener.accept() => c,
            () = &mut stop => break,
        };
        let svc = hyper_util::service::TowerToHyperService::new(router.clone());
        let (mut stop_rx, done) = (stop_rx.clone(), done_rx.clone());
        tokio::spawn(async move {
            let _done = done;
            let mut builder = hyper::server::conn::http1::Builder::new();
            builder.timer(hyper_util::rt::TokioTimer::new()).header_read_timeout(header_timeout);
            let conn = builder.serve_connection(hyper_util::rt::TokioIo::new(io), svc);
            tokio::pin!(conn);
            tokio::select! {
                _ = conn.as_mut() => {}
                () = async { drop(stop_rx.wait_for(|s| *s).await) } => {
                    conn.as_mut().graceful_shutdown();
                    let _ = conn.await;
                }
            }
        });
    }
    drop(listener); // the port closes: no client waits in its queue during the shutdown
    stop_tx.send_replace(true);
    drop(done_rx);
    done_tx.closed().await;
}

/// The connections of the gRPC port, each holding a place among `max`, for `serve_with_incoming_shutdown`. A
/// connection that sends no byte in `first_byte` is dropped before tonic sees it: hyper waits for the HTTP/2 preface
/// with no deadline, and a graceful close does not end that wait. The accept loop ends when tonic drops the stream
/// (at shutdown), and the port closes with it.
pub fn grpc_incoming(tcp: TcpListener, max: usize, first_byte: Duration) -> tokio_stream::wrappers::ReceiverStream<std::io::Result<Held<TcpStream>>> {
    let (tx, rx) = mpsc::channel(1);
    let places = Arc::new(Semaphore::new(max));
    tokio::spawn(async move {
        loop {
            let conn = tokio::select! {
                c = accept(&tcp, &places) => c.0,
                _ = tx.closed() => return,
            };
            let tx = tx.clone();
            tokio::spawn(async move {
                // `peek`: a byte that is there, left for hyper (`readable` can be ready with no byte).
                if tokio::time::timeout(first_byte, conn.io.peek(&mut [0u8; 1])).await.is_ok_and(|r| r.is_ok_and(|n| n > 0)) {
                    let _ = tx.send(Ok(conn)).await;
                }
            });
        }
    });
    tokio_stream::wrappers::ReceiverStream::new(rx)
}

/// The gRPC server's deadlines: a request (its body, its wait for a place and its write) ends within
/// `request_timeout` (tonic answers CANCELLED, which OTLP clients send again); a quiet connection is pinged and
/// closed when it does not answer; and every connection is closed after `max_age` (and 1 s), so none keeps its
/// place forever, also one that sent half a preface. With a grace time, tonic 0.14.9 closes at `max_age` + grace
/// and sends no GOAWAY first (`connection_timeout_future`); without one, it asks hyper to close gracefully, and
/// hyper does not end a connection that never finished its preface. A request in progress at that moment fails with
/// a transport error, which OTLP clients send again; its write still runs to its end (the place is in the task).
pub fn grpc(request_timeout: Duration, max_age: Duration) -> tonic::transport::Server {
    tonic::transport::Server::builder()
        .timeout(request_timeout)
        .http2_keepalive_interval(Some(PING_EVERY))
        .http2_keepalive_timeout(Some(PING_TIMEOUT))
        .max_connection_age(max_age)
        .max_connection_age_grace(Duration::from_secs(1))
}
