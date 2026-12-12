//! The write door (ANU-129): a switch that the program that embeds the server closes to stop every write and opens
//! again, while the queries go on. For a planned stop, a backup, a move, or a writer that lost its lease and must
//! send the writes to another one. `Server::with_write_door` gives it to a server; a server with none is as before.
//!
//! The check is in `Server::no_writes`, after the reasons of the storage (a read-only server stays `405`, a fenced
//! uploader keeps its `503` text) and after the key check of the route: a request with no valid key gets its `401`
//! and never sees the reason. A closed door answers `503` with `Retry-After: 1` and `WRITES_CLOSED: <reason>` (gRPC:
//! `UNAVAILABLE`), so an OTLP client sends the batch again later, to this server or to the next one. A write that
//! passed the check before the door closed ends as before and gets its answer: the door never drops a write in
//! silence. `GET /v1/storage` shows it (`writeDoor`); `/healthz` does not: a closed door is not a failure, and a
//! load balancer that checks `/healthz` keeps sending queries.
//!
//! With a route of the program itself and `route_access` (README "Use it as a library" has the same example):
//!
//! ```
//! use std::sync::Arc;
//! use axum::http::Method;
//! use axum::routing::get;
//! use magpie_server::{route_access, serve, Access, Server, WriteDoor, MAX_BODY};
//!
//! async fn run(store: Arc<magpiedb::Store>) -> std::io::Result<()> {
//!     let door = WriteDoor::new();
//!     let app = Server::new(store, MAX_BODY)
//!         .with_host_check(vec![]) // no keys: only localhost and IP addresses
//!         .with_write_door(door.clone())
//!         .with_route(Method::GET, "/admin/status", Access::Read, get(|| async { "running" }))
//!         .http();
//!     let listener = tokio::net::TcpListener::bind("127.0.0.1:4318").await?;
//!     let limits = serve::Limits { header_timeout: serve::HEADER_TIMEOUT, body_timeout: serve::BODY_TIMEOUT, max_body: MAX_BODY as u64 };
//!     tokio::spawn(serve::http(serve::Capped::new(listener, serve::MAX_CONNECTIONS), app, limits, std::future::pending()));
//!
//!     door.close("a planned stop"); // new writes: 503 with this reason; the queries answer. It does not wait for writes that came before
//!     // ... the work ...
//!     door.open();
//!     Ok(())
//! }
//!
//! // In a program in front of the server: which requests go to the writer?
//! assert_eq!(route_access(&Method::POST, "/v1/traces"), Some(Access::Write));
//! assert_eq!(route_access(&Method::GET, "/v1/traces/4bf92f3577b34da6"), Some(Access::Read));
//! assert_eq!(route_access(&Method::GET, "/healthz"), None);
//! ```

use std::sync::{Arc, Mutex, PoisonError};

/// Open, or closed with a reason. Shared: the program keeps one `Arc` and gives a clone to the server.
#[derive(Debug, Default)]
pub struct WriteDoor {
    closed: Mutex<Option<String>>,
}

impl WriteDoor {
    /// A door that is open.
    pub fn new() -> Arc<WriteDoor> {
        Arc::new(WriteDoor::default())
    }

    /// Closes the door: from now on every write gets `503` with this reason. Closed already: the new reason. Every
    /// caller with a valid key can read the reason (in the error and in `GET /v1/storage`, of every tenant): put no
    /// secret in it.
    pub fn close(&self, reason: impl Into<String>) {
        *self.closed.lock().unwrap_or_else(PoisonError::into_inner) = Some(reason.into());
    }

    /// Opens the door: writes are taken again.
    pub fn open(&self) {
        *self.closed.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// The reason, while the door is closed. None: open.
    pub fn closed(&self) -> Option<String> {
        self.closed.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}
