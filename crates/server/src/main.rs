use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use magpie_core::{Durability, Options, Store};
use magpie_server::{genai, Server};
use tokio::net::TcpListener;
use tokio::sync::watch;

const USAGE: &str = "usage: magpie-server --dir <store directory>
  [--http-addr 127.0.0.1:4318]   OTLP/HTTP (POST /v1/traces) and the JSON query API
  [--grpc-addr 127.0.0.1:4317]   OTLP/gRPC
  [--durability disk|os|none]    what an accepted export survives (default disk: a machine crash)
  [--max-body-bytes 16777216]    largest request body, before and after gzip decoding";

struct Args {
    dir: PathBuf,
    http: SocketAddr,
    grpc: SocketAddr,
    durability: Durability,
    max_body: usize,
}

fn parse_args() -> Result<Args, String> {
    let mut dir = None;
    let mut a = Args {
        dir: PathBuf::new(),
        http: "127.0.0.1:4318".parse().unwrap(),
        grpc: "127.0.0.1:4317".parse().unwrap(),
        durability: Durability::Disk,
        max_body: 16 << 20,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            println!("{USAGE}");
            std::process::exit(0);
        }
        let (flag, value) = match arg.split_once('=') {
            Some((f, v)) => (f.to_owned(), v.to_owned()),
            None => {
                let v = it.next().ok_or_else(|| format!("{arg} needs a value"))?;
                (arg, v)
            }
        };
        let bad = |e: &dyn std::fmt::Display| format!("{flag} {value:?}: {e}");
        match flag.as_str() {
            "--dir" => dir = Some(PathBuf::from(&value)),
            "--http-addr" => a.http = value.parse().map_err(|e| bad(&e))?,
            "--grpc-addr" => a.grpc = value.parse().map_err(|e| bad(&e))?,
            "--max-body-bytes" => a.max_body = value.parse().map_err(|e| bad(&e))?,
            "--durability" => {
                a.durability = match value.as_str() {
                    "none" => Durability::None,
                    "os" => Durability::Os,
                    "disk" => Durability::Disk,
                    _ => return Err(bad(&"must be none, os or disk")),
                }
            }
            _ => return Err(format!("unknown flag {flag}")),
        }
    }
    a.dir = dir.ok_or("--dir is required")?;
    Ok(a)
}

async fn shutdown_signal() {
    let ctrl_c = tokio::signal::ctrl_c();
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("SIGTERM handler");
        tokio::select! {
            _ = ctrl_c => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = ctrl_c.await;
}

#[tokio::main]
async fn main() -> ExitCode {
    let a = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("magpie-server: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let store = match Store::open(&a.dir, Options { durability: a.durability, ..Options::default() }) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            eprintln!("magpie-server: cannot open store {}: {e}", a.dir.display());
            return ExitCode::FAILURE;
        }
    };
    let srv = Server::new(store.clone(), a.max_body);
    let (http, grpc) = match (TcpListener::bind(a.http).await, TcpListener::bind(a.grpc).await) {
        (Ok(h), Ok(g)) => (h, g),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("magpie-server: cannot listen on {} / {}: {e}", a.http, a.grpc);
            return ExitCode::FAILURE;
        }
    };
    eprintln!(
        "magpie-server: store {}, {} spans. OTLP/HTTP and query API on http://{}, OTLP/gRPC on {}. GenAI mapping v{} ({}).",
        a.dir.display(),
        store.span_count(),
        http.local_addr().unwrap_or(a.http),
        grpc.local_addr().unwrap_or(a.grpc),
        genai::MAPPING_VERSION,
        genai::SEMCONV
    );

    // Either server ending, or a signal, stops both. Then the store is closed: everything accepted is committed.
    let (tx, rx) = watch::channel(false);
    let stopped = || {
        let mut rx = rx.clone();
        async move {
            let _ = rx.wait_for(|v| *v).await;
        }
    };
    let http_run = async {
        let r = axum::serve(http, srv.http()).with_graceful_shutdown(stopped()).await;
        tx.send_replace(true);
        r.map_err(|e| format!("HTTP server: {e}"))
    };
    let grpc_run = async {
        let r = tonic::transport::Server::builder()
            .add_service(srv.grpc())
            .serve_with_incoming_shutdown(tonic::transport::server::TcpIncoming::from(grpc), stopped())
            .await;
        tx.send_replace(true);
        r.map_err(|e| format!("gRPC server: {e}"))
    };
    let signal = async {
        tokio::select! {
            _ = shutdown_signal() => eprintln!("magpie-server: stopping"),
            _ = stopped() => {}
        }
        tx.send_replace(true);
    };
    let (h, g, ()) = tokio::join!(http_run, grpc_run, signal);
    drop(srv);

    let mut ok = true;
    for e in [h.err(), g.err()].into_iter().flatten() {
        eprintln!("magpie-server: {e}");
        ok = false;
    }
    let closed = match Arc::try_unwrap(store) {
        Ok(s) => tokio::task::spawn_blocking(move || s.close()).await.expect("close"),
        Err(s) => s.commit().map(drop), // a request is still running; dropping the last handle stops the writer
    };
    match closed {
        Ok(()) => eprintln!("magpie-server: store closed"),
        Err(e) => {
            eprintln!("magpie-server: closing the store failed: {e}");
            ok = false;
        }
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
