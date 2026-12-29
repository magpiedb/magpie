//! The server while the upgrade in place of its store runs (`--upgrade auto`, ANU-118; docs/DESIGN-UPGRADE.md B14).
//!
//! An upgrade reads and writes every span of the store: minutes on a large one. Before, the server opened its ports
//! only after it, with no word in the log, and a limit on the time of a start (Kubernetes, systemd) stopped the
//! upgrade again and again. So the ports are open from the first moment, and until the store is there every request
//! gets a 503 that says what runs, how far it is and when to send again (`Waiting`).
//!
//! **No reads meanwhile.** The old files are whole, but they are files of an older format: the query code of this
//! build reads the fields and the rules of the new one. Reads of the old format would need the query code of every
//! older release in this one. A wrong answer is worse than none, so a read gets the same 503 as a write.
//!
//! The same desk serves a server with one local store and the writer of a store in a bucket. A server of many
//! tenants has no desk: only the tenant that is upgraded answers 503 (`tenants.rs`).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;
use magpiedb::upgrade::{UpgradeProgress, UpgradeReport};
use magpiedb::Options;
use tokio::net::TcpListener;
use tokio_rustls::rustls::ServerConfig;

use crate::say;
use crate::serve::{self, Limits};

/// How often the log says how far an upgrade is. The first line is the start of it.
const SAY_EVERY: Duration = Duration::from_secs(30);
/// After an upgrade that failed: how often the desk looks if the store opens now (a person ran the command).
const LOOK_AGAIN: Duration = Duration::from_secs(5);

/// The two ports of the server, held from the start of the upgrade until the server itself serves them: no other
/// process can take one in between, and a client that connects then waits for a moment.
pub struct Ports {
    pub http: TcpListener,
    pub grpc: TcpListener,
}

impl Ports {
    /// A second handle of both ports, for the desk. The sockets stay open when it goes.
    fn again(self) -> std::io::Result<(Ports, Ports)> {
        let two = |l: TcpListener| -> std::io::Result<(TcpListener, TcpListener)> {
            let l = l.into_std()?;
            Ok((TcpListener::from_std(l.try_clone()?)?, TcpListener::from_std(l)?))
        };
        let ((h1, h2), (g1, g2)) = (two(self.http)?, two(self.grpc)?);
        Ok((Ports { http: h1, grpc: g1 }, Ports { http: h2, grpc: g2 }))
    }
}

/// How the desk serves: the flags of the server that the ports have.
pub struct How {
    pub tls: Option<(Arc<ServerConfig>, Arc<ServerConfig>)>,
    pub limits: Limits,
    pub max_connections: usize,
    pub grpc_max_age: Duration,
}

/// What the answers of the desk are made from.
struct Waiting {
    progress: UpgradeProgress,
    failed: AtomicBool,
}

/// The first word of every answer of a store that waits for its upgrade. A client with code for it looks for this
/// word; `retry_after` (lib.rs) too.
pub(crate) const WORD: &str = "UPGRADE: ";

impl Waiting {
    fn text(&self) -> String {
        if self.failed.load(Relaxed) {
            return format!("{WORD}the upgrade of the store failed: see the log of the server");
        }
        format!("{WORD}the store is being upgraded, {}: send the request again later", far(&self.progress))
    }
}

/// "step 2 of 5 (copying the spans and scores), 41% of it done".
pub(crate) fn far(progress: &UpgradeProgress) -> String {
    match progress.now() {
        Some(n) => format!("step {} of {} ({}), {}% of it done", n.step, n.steps, n.what, n.percent),
        None => "it starts now".into(),
    }
}

/// A look at the store in `dir` before the ports open. Ok(None): it needs no upgrade, or it cannot be looked at (its
/// open says why). Ok(Some(line)): the upgrade can begin, and the line says what it does. Err: what stops it before it
/// began (no room, an old copy), and what to do: the server does not start, as with any store that it cannot open.
pub fn look(dir: &Path, opts: &Options) -> Result<Option<String>, String> {
    let Ok(c) = magpiedb::upgrade::check(dir, opts) else { return Ok(None) };
    if !c.needed {
        return Ok(None);
    }
    let (d, mb) = (dir.display(), |b: u64| b.div_ceil(1 << 20));
    let needs = format!("the store {d} needs an upgrade: an older release of Magpie wrote it (format version {}; this build works with {})", c.from, c.to);
    if c.old_copy_bytes > 0 {
        let finalize = magpiedb::upgrade::command("--finalize", dir);
        let way = if c.can_undo { format!("When you are sure of that upgrade, remove the copy: {finalize}") } else { format!("A finalize began to remove it: let it end: {finalize}") };
        return Err(format!("the server did not start: {needs}. The old copy of an earlier upgrade is still there ({} MB), and a store keeps one at most. Nothing was changed. {way}\nThen start the server again.", mb(c.old_copy_bytes)));
    }
    if let (Some(need), Some(free), false) = (c.need_bytes, c.free_bytes, c.enough_room) {
        return Err(format!("the server did not start: {needs}, and the disk has NOT ENOUGH ROOM for it: it needs {} MB free on the volume of the store, and {} MB are free. Nothing was changed. Free {} MB, then start the server again.", mb(need), mb(free), mb(need - free)));
    }
    // A relink copies no span: the files of the store stay as they are, under a new list.
    let work = if c.kind == "relink" { format!("its files ({}) are kept as they are", say::size(c.source_bytes)) } else { format!("{} of files are read and written again", say::size(c.source_bytes)) };
    Ok(Some(format!("{needs}. Its upgrade starts now (--upgrade auto): {work}, then {} of the write log are applied. No old copy is kept.", say::count(c.tail_records, "record"))))
}

/// What a call of `upgrade` came to.
pub enum End {
    /// The store has the format of this build: open it. The ports are still held.
    Ready(Ports),
    /// The server was asked to stop.
    Stopped,
    /// The ports could not be served.
    Error(String),
}

/// Upgrades the store in `dir` with both ports open, until the store is ready or `stop` ends. An upgrade that fails
/// leaves the desk open (a server that ends would be started again by its supervisor, and would begin the whole
/// upgrade again): it answers that the upgrade failed, and goes on by itself when the store opens, after a person
/// ran the command.
pub async fn upgrade(dir: &Path, opts: Options, ports: Ports, how: &How, stop: impl std::future::Future<Output = ()>) -> End {
    let (desk, ports) = match ports.again() {
        Ok(p) => p,
        Err(e) => return End::Error(format!("the ports of the server cannot be served during the upgrade: {e}")),
    };
    let waiting = Arc::new(Waiting { progress: UpgradeProgress::new(), failed: AtomicBool::new(false) });
    let (close, closed) = tokio::sync::watch::channel(false);
    let until = || {
        let mut closed = closed.clone();
        async move { drop(closed.wait_for(|c| *c).await) }
    };
    let http = Router::new().fallback(answer).with_state(waiting.clone());
    let grpc = Router::new().fallback(answer_grpc).with_state(waiting.clone());
    let (limits, age) = (how.limits, how.grpc_max_age);
    let (http, grpc) = match &how.tls {
        None => (
            tokio::spawn(serve::http(serve::Capped::new(desk.http, how.max_connections), http, limits, until())),
            tokio::spawn(serve::grpc(serve::Capped::new(desk.grpc, how.max_connections), grpc, limits.header_timeout, age, until())),
        ),
        Some((h, g)) => {
            let tls = |l, c: &Arc<ServerConfig>, port| crate::tls::TlsListener::capped(l, c.clone(), how.max_connections, port);
            match (tls(desk.http, h, "HTTP"), tls(desk.grpc, g, "gRPC")) {
                (Ok(h), Ok(g)) => (tokio::spawn(serve::http(h, http, limits, until())), tokio::spawn(serve::grpc(g, grpc, limits.header_timeout, age, until()))),
                (Err(e), _) | (_, Err(e)) => return End::Error(format!("the ports of the server cannot be served during the upgrade: {e}")),
            }
        }
    };
    let (d, w) = (dir.to_path_buf(), waiting.clone());
    let mut work = tokio::task::spawn_blocking(move || run("the store", &d, &opts, &w.progress));
    tokio::pin!(stop);
    let done = tokio::select! {
        done = &mut work => done,
        () = &mut stop => {
            waiting.progress.stop();
            eprintln!("magpie-server: stopping: the upgrade ends first");
            let done = work.await;
            // The stop came too late when the upgrade is done: the next start opens the new store.
            match done {
                Ok(Ok(_)) => {}
                Ok(Err(e)) if waiting.progress.stopped() => eprintln!("magpie-server: {}", why(&e)),
                Ok(Err(e)) => eprintln!("magpie-server: the upgrade FAILED: {}", why(&e)),
                Err(_) => eprintln!("magpie-server: the upgrade stopped by a panic (above): the next start begins it again"),
            }
            close.send_replace(true);
            let _ = tokio::join!(http, grpc);
            return End::Stopped;
        }
    };
    let ready = match done {
        Ok(Ok(_)) => true,
        failed => {
            let why = match failed {
                Ok(Err(e)) => why(&e),
                _ => "it stopped by a panic (above)".into(),
            };
            waiting.failed.store(true, Relaxed);
            eprintln!(
                "magpie-server: the upgrade FAILED: {why}. No write is lost. The server stays up and answers every request with 503. \
                 Fix the cause, then either start the server again, or leave it up and run `{}`: the server sees when the store is upgraded and goes on by itself.",
                magpiedb::upgrade::command("", dir)
            );
            loop {
                tokio::select! {
                    () = &mut stop => {
                        eprintln!("magpie-server: stopping");
                        break false;
                    }
                    () = tokio::time::sleep(LOOK_AGAIN) => {}
                }
                let d = dir.to_path_buf();
                // Only a read of the record and of the two commits: no lock, so a command next to it is not refused.
                if let Ok(Ok(c)) = tokio::task::spawn_blocking(move || magpiedb::upgrade::check(d, &Options::default())).await {
                    if !c.needed {
                        eprintln!("magpie-server: the store has format version {} now: the server goes on with its start.", c.to);
                        break true;
                    }
                }
            }
        }
    };
    close.send_replace(true);
    let _ = tokio::join!(http, grpc);
    if ready {
        End::Ready(ports)
    } else {
        End::Stopped
    }
}

/// An error of the engine as a part of a sentence of the log: with no word for programs in front, and no full stop.
pub(crate) fn why(e: &magpiedb::Error) -> String {
    let text = e.to_string();
    text.strip_prefix("io: ").unwrap_or(&text).trim_end_matches('.').to_string()
}

/// The upgrade of one store with no old copy kept, with its lines in the log: every `SAY_EVERY` how far it is, and at
/// its end what it did. `what`: "the store", "the store of tenant ..". The caller says that it starts, and why it
/// failed. Blocks until the upgrade ends.
pub(crate) fn run(what: &str, dir: &Path, opts: &Options, progress: &UpgradeProgress) -> Result<UpgradeReport, magpiedb::Error> {
    let started = Instant::now();
    let (end, ended) = std::sync::mpsc::channel::<()>();
    let done = std::thread::scope(|s| {
        // With no thread for the lines (the limit of the system) the upgrade runs without them.
        let _ = std::thread::Builder::new().name("magpie-upgrade-log".into()).spawn_scoped(s, move || {
            while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = ended.recv_timeout(SAY_EVERY) {
                eprintln!("magpie-server: the upgrade of {what} runs: {}, {} so far", far(progress), say::took(started.elapsed()));
            }
        });
        let _end = end; // dropped at the end of this block, also by a panic of the upgrade: the thread ends
        magpiedb::upgrade::run_with(dir, opts, false, progress)
    })?;
    eprintln!("magpie-server: {}", upgraded(what, &done, started.elapsed()));
    if let Some(line) = not_run(what, &done) {
        eprintln!("magpie-server: {line}");
    }
    Ok(done)
}

fn upgraded(what: &str, r: &UpgradeReport, time: Duration) -> String {
    let work = if r.kind == "relink" { "are in the files of before, which were kept as they are" } else { "were written again and checked against the old files" };
    format!(
        "{what} is upgraded to format version {} in {}: {} and {} {work}, and {} of the write log were applied. The old files are removed.",
        r.to,
        say::took(time),
        say::count(r.spans, "span"),
        say::count(r.scores, "score"),
        say::count(r.tail_records, "record")
    )
}

/// The deletes of the write log that the upgrade did not run: somebody asked for them, and only this line says it.
fn not_run(what: &str, r: &UpgradeReport) -> Option<String> {
    (r.deletes_not_run > 0).then(|| {
        format!(
            "WARNING: {} of the write log of {what} {} NOT run: this upgrade changes what a query means, and a delete by a filter, a user id, a session id or a list of trace ids could then delete other traces. Send {} again.",
            say::count(r.deletes_not_run, "delete"),
            if r.deletes_not_run == 1 { "was" } else { "were" },
            if r.deletes_not_run == 1 { "it" } else { "them" }
        )
    })
}

/// Every HTTP request meanwhile: 503, in the shape that the path answers with.
async fn answer(State(w): State<Arc<Waiting>>, req: Request) -> Response {
    let (path, headers) = (req.uri().path(), req.headers());
    let text = w.text();
    if path == "/healthz" {
        // As every answer of `/healthz`: one plain line (`Server::health`).
        return (StatusCode::SERVICE_UNAVAILABLE, [(header::RETRY_AFTER, "5")], health(&text)).into_response();
    }
    if ["/v1/traces", "/v1/metrics", "/v1/logs"].contains(&path) {
        let json = headers.get(header::CONTENT_TYPE).is_some_and(|v| v.as_bytes().starts_with(b"application/json"));
        return crate::otlp_error(json, (StatusCode::SERVICE_UNAVAILABLE, text));
    }
    if req.method() == Method::GET && wants_page(headers) {
        return page(&text, w.failed.load(Relaxed));
    }
    crate::api::ApiError(StatusCode::SERVICE_UNAVAILABLE, text).into_response()
}

/// "the store is being upgraded, step 2 of 5 (..), 41% of it done\n": the line of `/healthz`.
fn health(text: &str) -> String {
    let text = text.strip_prefix(WORD).unwrap_or(text);
    format!("{}\n", text.strip_suffix(": send the request again later").unwrap_or(text))
}

async fn answer_grpc(State(w): State<Arc<Waiting>>, _req: Request) -> Response {
    // UNAVAILABLE: an OTLP client sends the same spans again (the OTLP spec).
    let (parts, body) = tonic::Status::unavailable(w.text()).into_http::<tonic::body::Body>().into_parts();
    Response::from_parts(parts, axum::body::Body::new(body))
}

/// A browser (the viewer of the server): it asks for a page.
fn wants_page(h: &HeaderMap) -> bool {
    h.get(header::ACCEPT).is_some_and(|v| v.as_bytes().windows(9).any(|w| w == b"text/html"))
}

/// A page for a person who opens the viewer meanwhile. It loads itself again, so the viewer comes by itself.
fn page(text: &str, failed: bool) -> Response {
    let now = health(text); // the server's own words: no text of a request is in it
    let (title, more) = match failed {
        false => ("Magpie upgrades its store", "Traces and queries are taken again when it is done. This page loads again by itself."),
        true => ("The upgrade of the store failed", "No trace is lost. The log of the server says why, and what to do now."),
    };
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"5\"><meta name=\"viewport\" content=\"width=device-width\"><title>{title}</title>\
         <style>body{{font:16px/1.5 system-ui,sans-serif;max-width:34rem;margin:20vh auto;padding:0 1rem;color:#222;background:#fff}}@media(prefers-color-scheme:dark){{body{{color:#ddd;background:#151515}}}}h1{{font-size:1.25rem}}</style></head>\
         <body><h1>{title}</h1><p role=\"status\">{}</p><p>{more}</p></body></html>\n",
        now.trim()
    );
    let mut resp = (StatusCode::SERVICE_UNAVAILABLE, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response();
    let h = resp.headers_mut();
    h.insert(header::RETRY_AFTER, HeaderValue::from_static("5"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_of_the_log() {
        let r = UpgradeReport { from: 14, to: 15, spans: 1234, scores: 1, tail_records: 2, ..Default::default() };
        assert_eq!(
            upgraded("the store", &r, Duration::from_secs(200)),
            "the store is upgraded to format version 15 in 3 min 20 s: 1,234 spans and 1 score were written again and checked against the old files, and 2 records of the write log were applied. The old files are removed."
        );
        assert_eq!(
            upgraded("the store", &UpgradeReport { kind: "relink".into(), ..r.clone() }, Duration::from_secs(2)),
            "the store is upgraded to format version 15 in 2.00 s: 1,234 spans and 1 score are in the files of before, which were kept as they are, and 2 records of the write log were applied. The old files are removed."
        );
        assert_eq!(not_run("the store", &r), None);
        let one = not_run("the store of tenant \"acme\"", &UpgradeReport { deletes_not_run: 1, ..r.clone() }).unwrap();
        assert!(one.starts_with("WARNING: 1 delete of the write log of the store of tenant \"acme\" was NOT run") && one.ends_with("Send it again."), "{one}");
        assert!(not_run("the store", &UpgradeReport { deletes_not_run: 3, ..r }).unwrap().contains("3 deletes of the write log of the store were NOT run"));
    }

    #[test]
    fn the_health_line_has_no_word_for_programs() {
        let w = Waiting { progress: UpgradeProgress::new(), failed: AtomicBool::new(false) };
        assert_eq!(w.text(), "UPGRADE: the store is being upgraded, it starts now: send the request again later");
        assert_eq!(health(&w.text()), "the store is being upgraded, it starts now\n");
        w.failed.store(true, Relaxed);
        assert_eq!(health(&w.text()), "the upgrade of the store failed: see the log of the server\n");
    }
}
