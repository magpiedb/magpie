use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use magpiedb::{Durability, Options, Store};
use magpie_server::auth::{self, Keys, DEFAULT_TENANT};
use magpie_server::tenants::Tenants;
use magpie_server::tls::{self, TlsListener};
use magpie_server::{genai, Server};
use tokio::net::TcpListener;
use tokio::sync::watch;

const USAGE: &str = "usage: magpie-server --dir <store directory> | --tenants-dir <directory>
  [--auth keys --keys-file <path>]  API keys on every request; the key decides the tenant (required: --auth, with
                                    --tenants-dir)
  [--auth trusted-header]        tenants: trust x-magpie-tenant (only behind a proxy that authenticates callers)
  [--tls-cert <pem> --tls-key <pem>]  TLS on both ports
  [--max-open-tenants 100]       tenants: stores open at once; the one used longest ago closes first
  [--tenant-idle-secs 300]       tenants: a store not used this long closes
  [--http-addr 127.0.0.1:4318]   OTLP/HTTP (POST /v1/traces) and the JSON query API
  [--grpc-addr 127.0.0.1:4317]   OTLP/gRPC
  [--durability disk|os|none]    what an accepted export survives (default disk: a machine crash)
  [--retention 30d]              keep spans this long (s, m, h or d), in every store; default: keep everything
  [--prices <json file>]         a price table: the cost of a span that comes with tokens and no cost is computed
                                 from it when the span is written (README: Cost); default: no cost is computed
  [--max-body-bytes 16777216]    largest request body, before and after gzip decoding
   or: magpie-server keygen [--tenant default] --rights read|write|read,write
                                 prints a new key's line for the key file (stdout) and the key (stderr, once)";

/// How often the key file is read again.
const KEYS_RELOAD: Duration = Duration::from_secs(2);
/// Retention: how often the stores of tenants with no requests are opened, so they drop their old spans too.
const RETENTION_VISIT: Duration = Duration::from_secs(3600);

enum AuthMode {
    None,
    Keys,
    TrustedHeader,
}

struct Args {
    dir: PathBuf,
    /// One store per tenant in this folder, instead of `dir`.
    tenants: bool,
    max_open: usize,
    idle: Duration,
    http: SocketAddr,
    grpc: SocketAddr,
    durability: Durability,
    /// Keep spans this long (`Options::retention`), in every store. None: keep everything.
    retention: Option<Duration>,
    /// A price table file (`Options::prices`), for every store.
    prices: Option<PathBuf>,
    max_body: usize,
    auth: AuthMode,
    keys_file: Option<PathBuf>,
    tls: Option<(PathBuf, PathBuf)>,
}

/// `(flag, value)` pairs, from `--flag value` or `--flag=value`. `-h`/`--help` prints the usage and exits.
fn flags(args: impl Iterator<Item = String>) -> Result<Vec<(String, String)>, String> {
    let mut it = args;
    let mut out = Vec::new();
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            println!("{USAGE}");
            std::process::exit(0);
        }
        out.push(match arg.split_once('=') {
            Some((f, v)) => (f.to_owned(), v.to_owned()),
            None => {
                let v = it.next().ok_or_else(|| format!("{arg} needs a value"))?;
                (arg, v)
            }
        });
    }
    Ok(out)
}

/// `magpie-server keygen`: the key file line on stdout (so `>> keys.jsonl` appends it), the key on stderr.
fn keygen(args: impl Iterator<Item = String>) -> Result<(), String> {
    let (mut tenant, mut rights) = (DEFAULT_TENANT.to_string(), None);
    for (flag, value) in flags(args)? {
        match flag.as_str() {
            "--tenant" => tenant = value,
            "--rights" => rights = Some(value),
            _ => return Err(format!("keygen: unknown flag {flag}")),
        }
    }
    let rights = rights.ok_or("keygen: --rights is required: read, write or read,write")?;
    let (key, line) = auth::new_key(&tenant, &rights)?;
    println!("{line}");
    eprintln!("magpie-server: a new API key of tenant {tenant:?} ({rights}). It is shown only now; the key file holds its hash:\n{key}");
    Ok(())
}

fn parse_args() -> Result<Args, String> {
    let mut dir = None;
    let mut a = Args {
        dir: PathBuf::new(),
        tenants: false,
        max_open: 100,
        idle: Duration::from_secs(300),
        http: "127.0.0.1:4318".parse().unwrap(),
        grpc: "127.0.0.1:4317".parse().unwrap(),
        durability: Durability::Disk,
        retention: None,
        prices: None,
        max_body: 16 << 20,
        auth: AuthMode::None,
        keys_file: None,
        tls: None,
    };
    let (mut cert, mut key) = (None, None);
    for (flag, value) in flags(std::env::args().skip(1))? {
        let bad = |e: &dyn std::fmt::Display| format!("{flag} {value:?}: {e}");
        match flag.as_str() {
            "--dir" | "--tenants-dir" if dir.is_some() => return Err("give one of --dir and --tenants-dir".into()),
            "--dir" => dir = Some(PathBuf::from(&value)),
            "--tenants-dir" => {
                dir = Some(PathBuf::from(&value));
                a.tenants = true;
            }
            "--max-open-tenants" => a.max_open = value.parse().map_err(|e| bad(&e))?,
            "--tenant-idle-secs" => a.idle = Duration::from_secs(value.parse().map_err(|e| bad(&e))?),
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
            "--retention" => a.retention = Some(magpie_server::duration(&value).map_err(|e| bad(&e))?),
            "--prices" => a.prices = Some(PathBuf::from(&value)),
            "--auth" => {
                a.auth = match value.as_str() {
                    "keys" => AuthMode::Keys,
                    "trusted-header" => AuthMode::TrustedHeader,
                    _ => return Err(bad(&"must be keys or trusted-header")),
                }
            }
            "--keys-file" => a.keys_file = Some(PathBuf::from(&value)),
            "--tls-cert" => cert = Some(PathBuf::from(&value)),
            "--tls-key" => key = Some(PathBuf::from(&value)),
            _ => return Err(format!("unknown flag {flag}")),
        }
    }
    a.dir = dir.ok_or("--dir or --tenants-dir is required")?;
    match (&a.auth, &a.keys_file) {
        (AuthMode::Keys, None) => return Err("--auth keys needs --keys-file <path>".into()),
        (AuthMode::None | AuthMode::TrustedHeader, Some(_)) => return Err("--keys-file needs --auth keys".into()),
        (AuthMode::TrustedHeader, _) if !a.tenants => return Err("--auth trusted-header is for --tenants-dir".into()),
        (AuthMode::None, _) if a.tenants => {
            return Err("--tenants-dir needs --auth: `--auth keys --keys-file <path>` (API keys decide the tenant), or \
                `--auth trusted-header` (x-magpie-tenant is trusted: only behind a proxy that authenticates callers and sets it)"
                .into())
        }
        _ => {}
    }
    a.tls = match (cert, key) {
        (Some(c), Some(k)) => Some((c, k)),
        (None, None) => None,
        _ => return Err("give both --tls-cert and --tls-key".into()),
    };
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
    if std::env::args().nth(1).as_deref() == Some("keygen") {
        return match keygen(std::env::args().skip(2)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("magpie-server: {e}\n{USAGE}");
                ExitCode::from(2)
            }
        };
    }
    let a = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("magpie-server: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    // Keys and certificates first: a bad file stops the server before it opens a store.
    let keys = match &a.keys_file {
        None => None,
        Some(path) => match Keys::open(path, !a.tenants) {
            Ok(k) => Some(Arc::new(k)),
            Err(e) => {
                eprintln!("magpie-server: {e}");
                return ExitCode::FAILURE;
            }
        },
    };
    let tls = match &a.tls {
        None => None,
        Some((cert, key)) => match tls::load(cert, key) {
            Ok(t) => Some(t),
            Err(e) => {
                eprintln!("magpie-server: {e}");
                return ExitCode::FAILURE;
            }
        },
    };
    let prices = match a.prices.as_deref().map(magpie_server::prices).transpose() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("magpie-server: {e}");
            return ExitCode::FAILURE;
        }
    };
    let priced = prices.as_ref().map_or("no price table".to_string(), |p| format!("price table: {} model names", p.len()));
    // Tenants: one store per tenant, each with a smaller write budget than one store gets, since up to
    // `max_open` of them may take writes at once (README "Tenants").
    let (srv, store, tenants) = if a.tenants {
        let opts = Options { durability: a.durability, retention: a.retention, prices, writer_heap_bytes: 32 << 20, max_queued_bytes: 32 << 20, ..Options::default() };
        match Tenants::new(&a.dir, opts, a.max_open) {
            Ok(t) => {
                let t = Arc::new(t);
                (Server::with_tenants(t.clone(), a.max_body), None, Some(t))
            }
            Err(e) => {
                eprintln!("magpie-server: cannot use {} for tenants: {e}", a.dir.display());
                return ExitCode::FAILURE;
            }
        }
    } else {
        match Store::open(&a.dir, Options { durability: a.durability, retention: a.retention, prices, ..Options::default() }) {
            Ok(s) => {
                let s = Arc::new(s);
                (Server::new(s.clone(), a.max_body), Some(s), None)
            }
            Err(e) => {
                eprintln!("magpie-server: cannot open store {}: {e}", a.dir.display());
                return ExitCode::FAILURE;
            }
        }
    };
    let srv = match &keys {
        Some(k) => srv.with_keys(k.clone()),
        None => srv,
    };
    if let Some(k) = &keys {
        // Read the key file again now and then: a new key works, and a removed key stops working, without a restart.
        let k = k.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(KEYS_RELOAD).await;
                let k = k.clone();
                match tokio::task::spawn_blocking(move || k.reload()).await {
                    Ok(Ok(Some(n))) => eprintln!("magpie-server: key file changed, {n} keys"),
                    Ok(Err(e)) => eprintln!("magpie-server: {e}. The keys from before stay in use."),
                    _ => {}
                }
            }
        });
    }
    if let Some(t) = &tenants {
        // Close stores that were idle for `idle`, checked four times per `idle`.
        let (t, idle) = (t.clone(), a.idle);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep((idle / 4).max(Duration::from_secs(1))).await;
                let t = t.clone();
                let _ = tokio::task::spawn_blocking(move || t.sweep(idle)).await;
            }
        });
    }
    if let (Some(t), Some(_)) = (&tenants, a.retention) {
        // A store drops its old spans while it is open. A tenant with no requests has no open store: open each
        // one now and then (the idle sweep above closes it again).
        let t = t.clone();
        tokio::spawn(async move {
            loop {
                let all = t.clone();
                let _ = tokio::task::spawn_blocking(move || all.open_all()).await;
                tokio::time::sleep(RETENTION_VISIT).await;
            }
        });
    }
    let (http, grpc) = match (TcpListener::bind(a.http).await, TcpListener::bind(a.grpc).await) {
        (Ok(h), Ok(g)) => (h, g),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("magpie-server: cannot listen on {} / {}: {e}", a.http, a.grpc);
            return ExitCode::FAILURE;
        }
    };
    let what = match &store {
        Some(s) => format!("store {}, {} spans", a.dir.display(), s.span_count()),
        None => format!("one store per tenant in {}, at most {} open", a.dir.display(), a.max_open),
    };
    let auth = match (&a.auth, &keys) {
        (_, Some(k)) => format!("API keys: {} in {}", k.len(), a.keys_file.as_ref().expect("keys").display()),
        (AuthMode::TrustedHeader, _) => "no API keys: x-magpie-tenant is trusted".into(),
        _ => "no API keys".into(),
    };
    eprintln!(
        "magpie-server: {what}; {auth}; {priced}. OTLP/HTTP and query API on {}://{}, OTLP/gRPC on {}{}. GenAI mapping v{} ({}).",
        if tls.is_some() { "https" } else { "http" },
        http.local_addr().unwrap_or(a.http),
        grpc.local_addr().unwrap_or(a.grpc),
        if tls.is_some() { " (TLS)" } else { "" },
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
    let (http_tls, grpc_tls) = match tls {
        Some(t) => (Some(t.http), Some(t.grpc)),
        None => (None, None),
    };
    let http_run = async {
        let r = match http_tls {
            None => axum::serve(http, srv.http()).with_graceful_shutdown(stopped()).await,
            Some(config) => match TlsListener::new(http, config) {
                Ok(l) => axum::serve(l, srv.http()).with_graceful_shutdown(stopped()).await,
                Err(e) => Err(e),
            },
        };
        tx.send_replace(true);
        r.map_err(|e| format!("HTTP server: {e}"))
    };
    let grpc_run = async {
        let mut builder = tonic::transport::Server::builder();
        if let Some(config) = grpc_tls {
            builder = match builder.tls_config(config) {
                Ok(b) => b,
                Err(e) => {
                    tx.send_replace(true);
                    return Err(format!("gRPC server: TLS: {e}"));
                }
            };
        }
        let r = builder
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
    if let Some(store) = store {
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
    }
    if let Some(t) = tenants {
        let all = tokio::task::spawn_blocking(move || t.close_all()).await.expect("close");
        eprintln!("magpie-server: tenant stores closed{}", if all { "" } else { ", with errors (above)" });
        ok &= all;
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
