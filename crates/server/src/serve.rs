//! The two listeners, with deadlines for slow and idle clients and a cap on connections (ANU-84, D264).
//!
//! `axum::serve` builds its HTTP connections with no timer, and hyper has no header deadline without one; tonic has
//! no request deadline unless it is given one. So: HTTP connections are served here, with hyper's header deadline
//! (`--header-timeout`: the headers of each request, and the wait of an idle keep-alive connection for its next
//! one); a body has `--body-timeout` (`Server::body`); gRPC has a deadline for the first request of a connection,
//! a request deadline (the door's), keep-alive pings and a graceful maximum connection age (`grpc`). Each port holds at most `--max-connections` connections: the next one waits in the
//! kernel's queue until one closes. With TLS, a connection counts from its first byte (`tls::TlsListener`). An
//! HTTP/1.1 body that an answer did not need is read and dropped after it, within the body limit and deadline, so its
//! client gets the answer and not a reset (`Watched`, D424).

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

/// Counts what a write took (`give_back`).
fn written(r: Poll<std::io::Result<usize>>) -> Poll<std::io::Result<usize>> {
    if let Poll::Ready(Ok(n)) = &r {
        crate::give_back::moved(*n);
    }
    r
}

impl<IO: AsyncRead + Unpin> AsyncRead for Held<IO> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let r = Pin::new(&mut self.io).poll_read(cx, buf);
        crate::give_back::moved(buf.filled().len() - before);
        r
    }
}

impl<IO: AsyncWrite + Unpin> AsyncWrite for Held<IO> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        written(Pin::new(&mut self.io).poll_write(cx, buf))
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
    fn poll_write_vectored(mut self: Pin<&mut Self>, cx: &mut Context<'_>, bufs: &[std::io::IoSlice<'_>]) -> Poll<std::io::Result<usize>> {
        written(Pin::new(&mut self.io).poll_write_vectored(cx, bufs))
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

/// The deadlines and the body limit of `http`: `--header-timeout`, `--body-timeout`, `--max-body-bytes`.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub header_timeout: Duration,
    pub body_timeout: Duration,
    pub max_body: u64,
}

/// Serves `router` on `listener` (`Capped`, or `tls::TlsListener`) until `stop`: then no new connection is taken,
/// each connection ends after its request in progress, and this returns when all have ended. HTTP/1.1, with hyper's
/// header deadline `limits.header_timeout` (also the most an idle keep-alive connection waits for its next request).
/// A body that nobody read to its end is read and dropped after the answer, within the body limit and the body
/// deadline (`Watched`, D424): the client still sending it then gets its answer, not a reset. Every request carries
/// the peer of its connection (`axum::extract::ConnectInfo<SocketAddr>`): the caller of the MCP login's limits.
pub async fn http<L: axum::serve::Listener<Addr = SocketAddr>>(mut listener: L, router: Router, limits: Limits, stop: impl std::future::Future<Output = ()>) {
    let (stop_tx, stop_rx) = watch::channel(false);
    let (done_tx, done_rx) = watch::channel(()); // each connection holds a receiver: `closed` waits for all of them
    tokio::pin!(stop);
    loop {
        let (io, peer) = tokio::select! {
            c = listener.accept() => c,
            () = &mut stop => break,
        };
        let svc = {
            let inner = hyper_util::service::TowerToHyperService::new(router.clone());
            let stop = stop_rx.clone();
            hyper::service::service_fn(move |mut req: hyper::Request<hyper::body::Incoming>| {
                req.extensions_mut().insert(axum::extract::ConnectInfo(peer));
                hyper::service::Service::call(&inner, Watched::request(req, limits, stop.clone()))
            })
        };
        let (mut stop_rx, done) = (stop_rx.clone(), done_rx.clone());
        tokio::spawn(async move {
            let _done = done;
            let mut builder = hyper::server::conn::http1::Builder::new();
            builder.timer(hyper_util::rt::TokioTimer::new()).header_read_timeout(limits.header_timeout);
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

/// The body of an HTTP/1 request, watched (D424). A request refused from its head (a wrong or expired key, no
/// right, cross-site, another tenant, a content type, an unknown path or method, a full server) is answered without
/// its body. hyper then reads no more of that body and closes the connection after the answer; the bytes that still
/// arrive make the system answer with a reset, and a client that sends its whole body before it reads (Python's
/// `urllib`) got `Connection reset by peer` or `Broken pipe` and never the answer (ANU-113: 10 of 10 at 1, 4 and
/// 20 MB; Python `requests` read the answer after its failed send). So a body dropped before its end is read and dropped in its own
/// task, as nginx's `lingering_close` does and as RFC 9112 section 9.6 asks: hyper goes on reading it, the client sends
/// it all and reads its answer, and the connection stays usable. Bounded as a body is: at most `--max-body-bytes` of
/// it in all (a body that says it is longer is not read: the connection closes as before), and only until
/// `--body-timeout` from the head. A request with `Expect: 100-continue` whose body nobody read is not read: its client
/// waits for `100 Continue` and sends no body. The read ends at the server's stop too: a client that stopped sending
/// must not hold a stop for `--body-timeout` (its answer was sent; the connection then closes).
struct Watched {
    body: Option<hyper::body::Incoming>,
    /// Bytes of the body read so far, by the handler and its `Drain` (`lib.rs`).
    read: u64,
    /// Polled once: hyper then sent `100 Continue`, if it was asked.
    polled: bool,
    expects_continue: bool,
    length: Option<u64>,
    max: u64,
    deadline: tokio::time::Instant,
    /// `true` once the server stops (`http`).
    stop: watch::Receiver<bool>,
}

impl Watched {
    fn request(req: hyper::Request<hyper::body::Incoming>, limits: Limits, stop: watch::Receiver<bool>) -> hyper::Request<Watched> {
        let headers = req.headers();
        let expects_continue = headers.get(axum::http::header::EXPECT).is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"100-continue"));
        let length = headers.get(axum::http::header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
        let deadline = tokio::time::Instant::now() + limits.body_timeout;
        req.map(|body| Watched { body: Some(body), read: 0, polled: false, expects_continue, length, max: limits.max_body, deadline, stop })
    }
}

impl hyper::body::Body for Watched {
    type Data = axum::body::Bytes;
    type Error = hyper::Error;

    fn poll_frame(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        this.polled = true;
        let Some(body) = this.body.as_mut() else { return Poll::Ready(None) };
        let frame = Pin::new(body).poll_frame(cx);
        if let Poll::Ready(Some(Ok(f))) = &frame {
            this.read += f.data_ref().map_or(0, |d| d.len() as u64);
        }
        frame
    }

    fn is_end_stream(&self) -> bool {
        self.body.as_ref().is_none_or(|b| b.is_end_stream())
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        self.body.as_ref().map_or_else(|| hyper::body::SizeHint::with_exact(0), |b| b.size_hint())
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        use hyper::body::Body;
        let Some(mut body) = self.body.take() else { return };
        let left = self.max.saturating_sub(self.read);
        let declared_too_long = self.length.is_some_and(|n| n > self.max);
        let never_sent = self.expects_continue && !self.polled;
        let stopping = *self.stop.borrow();
        if body.is_end_stream() || declared_too_long || never_sent || left == 0 || stopping || tokio::time::Instant::now() >= self.deadline {
            return;
        }
        // Outside a runtime (it is ending) nothing can read: the body goes, as before.
        let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
        let (deadline, mut stop) = (self.deadline, self.stop.clone());
        rt.spawn(tokio::time::timeout_at(deadline, async move {
            let drain = async {
                let mut read = 0u64;
                while let Some(Ok(frame)) = std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await {
                    read += frame.data_ref().map_or(0, |d| d.len() as u64);
                    if read > left {
                        return; // over the limit: dropped here, and hyper closes the connection
                    }
                }
            };
            tokio::select! {
                () = drain => {}
                // The server stops: the body is dropped and hyper closes the connection, so the stop does not wait.
                _ = stop.wait_for(|s| *s) => {}
            }
        }));
    }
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
