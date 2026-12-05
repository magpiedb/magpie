//! magpie-proof: the client of the launch proof campaign (docs/launch-proof.md). It drives the real
//! `magpie-server` binary over OTLP (HTTP protobuf, HTTP JSON, gRPC) and the query API, and checks every answer.
//! Each subcommand writes one JSON result (`--out`) and exits 0 PASS, 1 FAIL, 2 usage / refused start, 3 setup.
//! A failed check withholds every time of the run (`withheld_unchecked`): a time counts only with its checked answer.

mod client;
mod common;
mod gen;
mod ingest;
mod load;
mod readback;
mod server;
mod storebytes;

use std::process::ExitCode;

const USAGE: &str = "usage: magpie-proof <command> --flag value ...
  ingest       the highest sustained OTLP ingest rate (steps of clients, or fixed rates), every accepted span read back
  store-bytes  W, A and L of a store folder at rest (the disk contract's three sizes)
  (each command: --server <magpie-server> --work <new dir> --out <result.json> [--label TEXT] [--plant none|lost|wrong|refused])
See docs/launch-proof.md for every command and flag.";

fn main() -> ExitCode {
    let mut argv = std::env::args().skip(1);
    let Some(cmd) = argv.next() else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if cmd == "-h" || cmd == "--help" {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let args = match common::Args::parse(argv.collect()) {
        Ok(a) => a,
        Err(e) => return stop(e),
    };
    let r = match cmd.as_str() {
        "ingest" => ingest::run(args),
        "store-bytes" => storebytes::run(args),
        _ => Err(common::Stop::Usage(format!("unknown command {cmd:?}\n{USAGE}"))),
    };
    match r {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => stop(e),
    }
}

fn stop(e: common::Stop) -> ExitCode {
    match e {
        common::Stop::Usage(m) => {
            eprintln!("magpie-proof: {m}");
            ExitCode::from(2)
        }
        common::Stop::Setup(m) => {
            eprintln!("magpie-proof: setup failed, nothing measured: {m}");
            ExitCode::from(3)
        }
    }
}
