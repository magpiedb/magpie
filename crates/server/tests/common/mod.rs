//! For the tests that start the real `magpie-server` binary. The server chooses its own ports (`127.0.0.1:0`) and the
//! test reads them from its start message. A port that the test chooses (bind port 0, read it, close it, give it to the
//! server) can be taken by another process before the server binds it: the server then ends with "Address already
//! in use" (seen on a busy machine). `hardening.rs` `a_port_taken_before_the_bind_does_not_stop_the_start` shows it.
#![allow(dead_code)] // each test file uses a part

use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

/// The HTTP and gRPC ports in the last row of the start message of the server: "  Send traces  http://127.0.0.1:PORT
/// (OTLP/HTTP), 127.0.0.1:PORT (OTLP/gRPC)" (`src/say.rs`). None for any other line.
pub fn ports(line: &str) -> Option<(u16, u16)> {
    let port = |s: &str| s.parse::<SocketAddr>().ok().map(|a| a.port());
    let addresses = line.split_once(" (OTLP/gRPC")?.0;
    Some((port(addresses.split_once("://")?.1.split(' ').next()?)?, port(addresses.rsplit(' ').next()?)?))
}

/// The text of one row of the start message: `row(&started.line, "Data")`.
pub fn row<'a>(message: &'a str, name: &str) -> Option<&'a str> {
    message.lines().find_map(|l| l.strip_prefix("  ")?.strip_prefix(name)?.strip_prefix("  ")).map(str::trim)
}

/// The port of `/metrics` with `--metrics-addr`, from the start message.
pub fn metrics_port(message: &str) -> Option<u16> {
    let addr = row(message, "Metrics")?.strip_prefix("http://")?.split_once("/metrics (no key)")?.0;
    addr.parse::<SocketAddr>().ok().map(|a| a.port())
}

/// A server that is started: its ports are bound and it serves (a request waits in the queue until it does).
pub struct Started {
    pub child: Child,
    pub http: u16,
    pub grpc: u16,
    /// The start message, up to and with its last row (the ports).
    pub line: String,
    /// The arguments the server got: both addresses are `127.0.0.1:0`.
    pub args: Vec<String>,
    /// All the server wrote to stderr, when the stderr closes (the server ended). A thread reads it all the time: a
    /// full pipe must never block the server.
    pub err: JoinHandle<String>,
}

/// Starts `cmd` (the binary with the flags of the test) on ports the server chooses, and waits for its start message.
/// Panics with its stderr if it ends first, or after 60 s with no start message.
pub fn start(mut cmd: Command) -> Started {
    cmd.args(["--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"]).stdout(Stdio::null()).stderr(Stdio::piped());
    let args = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    let mut child = cmd.spawn().expect("magpie-server");
    let mut err = BufReader::new(child.stderr.take().unwrap());
    let (tx, rx) = mpsc::channel();
    let err = std::thread::spawn(move || {
        let mut all = Vec::new();
        let (mut sent, mut message) = (false, 0);
        loop {
            let from = all.len();
            if err.read_until(b'\n', &mut all).unwrap_or(0) == 0 {
                break;
            }
            let line = String::from_utf8_lossy(&all[from..]).into_owned();
            if line.starts_with("magpie-server ") && line.contains(" is running.") {
                message = from;
            }
            if !sent && ports(&line).is_some() {
                sent = tx.send(String::from_utf8_lossy(&all[message..]).trim_end().to_owned()).is_ok();
            }
        }
        String::from_utf8_lossy(&all).into_owned()
    });
    match rx.recv_timeout(Duration::from_secs(60)) {
        Ok(line) => {
            let (http, grpc) = line.lines().find_map(ports).unwrap();
            Started { child, http, grpc, line, args, err }
        }
        Err(e) => {
            let _ = child.kill();
            let status = child.wait();
            panic!("the server did not start ({e}; {status:?}): {}", err.join().unwrap());
        }
    }
}
