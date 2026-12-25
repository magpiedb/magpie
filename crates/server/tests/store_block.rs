//! `--store-block-kb`: the size of the blocks of the stored spans, on the server (one store, tenants) and on the import.
//! The default stays the default of the engine (D74). The size that a store writes with is in its `meta.json`.

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use magpiedb::{Options, Store};
use serde_json::{json, Value};

fn server() -> Command {
    Command::new(env!("CARGO_BIN_EXE_magpie-server"))
}

/// The block size of the span index and of the traces index of a store.
fn blocks(store: &Path) -> (u64, u64) {
    let live = magpiedb::testing::live(store);
    let of = |file: &Path| {
        let meta: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        meta["index_settings"]["docstore_blocksize"].as_u64().unwrap()
    };
    (of(&live.join("meta.json")), of(&live.join("traces/meta.json")))
}

/// Sends one span over OTLP/HTTP; with `tenants`, to the tenant `acme`.
fn send(port: u16, trace: &str, tenants: bool) {
    let tenant = if tenants { "x-magpie-tenant: acme\r\n" } else { "" };
    let body = json!({"resourceSpans": [{"scopeSpans": [{"spans": [{"traceId": trace, "spanId": "00000000000000a1", "name": "x",
        "startTimeUnixNano": "1796860800000000000", "endTimeUnixNano": "1796860801000000000"}]}]}]})
    .to_string();
    let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    write!(c, "POST /v1/traces HTTP/1.1\r\nhost: 127.0.0.1\r\n{tenant}content-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut answer = String::new();
    c.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
}

/// Runs a server with these flags, sends it a span, waits until `store` holds `spans` committed spans, and stops it.
fn serve(flags: &[&str], store: &Path, trace: &str, spans: u64) {
    let mut cmd = server();
    cmd.args(flags).args(["--durability", "none", "--no-ui"]);
    let mut started = common::start(cmd);
    send(started.http, trace, flags[0] == "--tenants-dir");
    let until = Instant::now() + Duration::from_secs(30);
    let count = || Store::open(store, Options { read_only: true, ..Options::default() }).map_or(0, |s| s.span_count());
    while count() != spans && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    let found = count();
    started.child.kill().unwrap();
    started.child.wait().unwrap();
    assert_eq!(found, spans);
}

#[test]
fn the_server_writes_its_stores_with_the_block_size_of_the_flag() {
    let dir = tempfile::tempdir().unwrap();
    let one = dir.path().join("one");
    let d = one.to_str().unwrap();
    // The traces index keeps its small blocks.
    serve(&["--dir", d], &one, "000000000000000000000000000000b1", 1);
    assert_eq!(blocks(&one), (1 << 20, 16_384), "the default");
    // A store that is there takes the new size, and keeps its spans.
    serve(&["--dir", d, "--store-block-kb", "256"], &one, "000000000000000000000000000000b2", 2);
    assert_eq!(blocks(&one), (256 << 10, 16_384));

    let tenants = dir.path().join("tenants");
    let flags = ["--tenants-dir", tenants.to_str().unwrap(), "--auth", "trusted-header", "--store-block-kb=64"];
    let acme = tenants.join("acme");
    serve(&flags, &acme, "000000000000000000000000000000b1", 1);
    assert_eq!(blocks(&acme), (64 << 10, 16_384));
}

#[test]
fn an_import_writes_with_the_block_size_of_the_flag() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    for (id, flag, want) in [("a", None, 1 << 20), ("b", Some("256"), 256 << 10)] {
        let file = dir.path().join(id);
        std::fs::write(&file, json!({"traceId": id, "spanId": "s", "kind": "k", "startedAt": 1_796_860_800_000i64, "input": "refund"}).to_string()).unwrap();
        let mut cmd = server();
        cmd.args(["import", "--dir", store.to_str().unwrap(), "--format", "magpie"]);
        if let Some(kb) = flag {
            cmd.args(["--store-block-kb", kb]);
        }
        let out = cmd.arg(&file).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(blocks(&store), (want, 16_384), "{flag:?}");
    }
    let st = Store::open(&store, Options { read_only: true, ..Options::default() }).unwrap();
    for id in ["a", "b"] {
        assert_eq!(st.get_span(id, "s").unwrap().unwrap().input, "refund", "{id}");
    }
}
