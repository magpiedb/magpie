//! The two listeners, with deadlines for slow and idle clients and a cap on connections (ANU-84, D264).
//!
//! `axum::serve` builds its HTTP connections with no timer, and hyper has no header deadline without one; tonic has
//! no request deadline unless it is given one. So: HTTP connections are served here, with hyper's header deadline
//! (`--header-timeout`: the headers of each request, and the wait of an idle keep-alive connection for its next
//! one); a body has `--body-timeout` (`Server::body`); gRPC has a deadline for the first request of a connection,
//! a request deadline (the door's), keep-alive pings and a graceful maximum connection age (`grpc`). Each port holds at most `--max-connections` connections: the next one waits in the
//! kernel's queue until one closes. With TLS, a connection counts from its first byte (`tls::TlsListener`).

use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, OwnedSemaphorePermit, Semaphore};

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

/// Serves the gRPC `router` (HTTP/2) on `listener` (`Capped`, or `tls::TlsListener` with ALPN `h2`) until `stop`
/// (D270). tonic's own server is not used: with a grace time it closes a connection at its age by force, with no
/// GOAWAY, and a client then gets UNKNOWN, which the OTLP spec says not to send again; without one it asks hyper to
/// close gracefully, and hyper never ends a connection that sent half of its HTTP/2 preface. Here a connection that
/// has sent no request in `first_request` is dropped (it has nothing in flight); one that has is closed gracefully
/// (GOAWAY: the requests in progress end) at its age and at `stop`. A quiet connection is pinged, and closed when it
/// does not answer. The deadline of a request is the door's (`Grpc`).
pub async fn grpc<L: axum::serve::Listener>(mut listener: L, router: Router, first_request: Duration, max_age: Duration, stop: impl std::future::Future<Output = ()>) {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let (stop_tx, stop_rx) = watch::channel(false);
    let (done_tx, done_rx) = watch::channel(());
    tokio::pin!(stop);
    loop {
        let (io, _) = tokio::select! {
            c = listener.accept() => c,
            () = &mut stop => break,
        };
        let served = Arc::new(AtomicBool::new(false));
        let svc = {
            let (inner, served) = (hyper_util::service::TowerToHyperService::new(router.clone()), served.clone());
            hyper::service::service_fn(move |req| {
                served.store(true, Relaxed);
                hyper::service::Service::call(&inner, req)
            })
        };
        let (mut stop_rx, done) = (stop_rx.clone(), done_rx.clone());
        tokio::spawn(async move {
            let _done = done;
            let mut builder = hyper::server::conn::http2::Builder::new(hyper_util::rt::TokioExecutor::new());
            builder.timer(hyper_util::rt::TokioTimer::new()).keep_alive_interval(PING_EVERY).keep_alive_timeout(PING_TIMEOUT);
            let conn = builder.serve_connection(hyper_util::rt::TokioIo::new(io), svc);
            let (first, age) = (tokio::time::sleep(first_request), tokio::time::sleep(max_age));
            tokio::pin!(conn, first, age);
            let (mut checked, mut closing) = (false, false);
            loop {
                tokio::select! {
                    _ = conn.as_mut() => break,
                    () = &mut first, if !checked => {
                        checked = true;
                        if !served.load(Relaxed) {
                            break;
                        }
                    }
                    () = &mut age, if !closing => {
                        if !served.load(Relaxed) {
                            break;
                        }
                        closing = true;
                        conn.as_mut().graceful_shutdown();
                    }
                    () = async { drop(stop_rx.wait_for(|s| *s).await) }, if !closing => {
                        if !served.load(Relaxed) {
                            break;
                        }
                        closing = true;
                        conn.as_mut().graceful_shutdown();
                    }
                }
            }
        });
    }
    drop(listener);
    stop_tx.send_replace(true);
    drop(done_rx);
    done_tx.closed().await;
}
