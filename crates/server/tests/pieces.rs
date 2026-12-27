//! `--pieces`: a repeated piece of a long text is kept once. On when nobody says it, on the server (one store, tenants)
//! and the import; `--pieces off` turns it off; a bare `--pieces`, as before it was the default, is still on.
//! What a store wrote is in its commit: the number of its next piece, 0 with every text whole.

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use magpiedb::{Options, Store};
use serde_json::{json, Value};

/// On in a normal build; off in a build with the test feature `pieces-off-default`.
const DEFAULT: bool = !magpiedb::testing::PIECES_OFF_DEFAULT;

fn server() -> Command {
    Command::new(env!("CARGO_BIN_EXE_magpie-server"))
}

/// 9 KB of words.
fn long() -> String {
    (0..1200).map(|i| format!("word{} ", i * 7919 % 5000)).collect()
}

/// Has the store pieces in its last commit?
fn has_pieces(store: &Path) -> bool {
    let meta: Value = serde_json::from_slice(&std::fs::read(magpiedb::testing::live(store).join("meta.json")).unwrap()).unwrap();
    let payload: Value = serde_json::from_str(meta["payload"].as_str().unwrap()).unwrap();
    payload["next_piece"].as_u64().unwrap() > 0
}

/// Three steps of one trace with the same long input, read back whole.
fn check(store: &Path, trace: &str) {
    let st = Store::open(store, Options { read_only: true, ..Options::default() }).unwrap();
    let spans = st.get_trace(trace).unwrap();
    assert_eq!(spans.len(), 3);
    assert!(spans.iter().all(|s| s.input == long()), "a text came back changed");
}

/// Runs a server with these flags, sends it the three spans over OTLP/HTTP (with tenants: to `acme`), waits until
/// `store` holds them, and stops it.
fn serve(flags: &[&str], store: &Path) {
    let mut cmd = server();
    cmd.args(flags).args(["--durability", "none", "--no-ui"]);
    let mut started = common::start(cmd);
    let tenant = if flags.contains(&"trusted-header") { "x-magpie-tenant: acme\r\n" } else { "" };
    let spans: Vec<Value> = (1..=3)
        .map(|i| {
            json!({"traceId": "000000000000000000000000000000b1", "spanId": format!("00000000000000a{i}"), "name": "x", "startTimeUnixNano": "1796860800000000000",
                "endTimeUnixNano": "1796860801000000000", "attributes": [{"key": "input.value", "value": {"stringValue": long()}}]})
        })
        .collect();
    let body = json!({"resourceSpans": [{"scopeSpans": [{"spans": spans}]}]}).to_string();
    let mut c = TcpStream::connect(("127.0.0.1", started.http)).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    write!(c, "POST /v1/traces HTTP/1.1\r\nhost: 127.0.0.1\r\n{tenant}content-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut answer = String::new();
    c.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    let until = Instant::now() + Duration::from_secs(30);
    let count = || Store::open(store, Options { read_only: true, ..Options::default() }).map_or(0, |s| s.span_count());
    while count() != 3 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    started.child.kill().unwrap();
    started.child.wait().unwrap();
    check(store, "000000000000000000000000000000b1");
}

/// Every spelling, and what it says.
const SPELLINGS: [(&[&str], bool); 8] = [
    (&[], DEFAULT),
    (&["--pieces"], true),
    (&["--pieces", "on"], true),
    (&["--pieces=on"], true),
    (&["--pieces=true"], true),
    (&["--pieces", "off"], false),
    (&["--pieces=off"], false),
    (&["--pieces=false"], false),
];

#[test]
fn a_server_keeps_a_repeated_piece_once_unless_it_is_told_not_to() {
    let dir = tempfile::tempdir().unwrap();
    for (i, (flags, on)) in SPELLINGS.into_iter().enumerate() {
        let one = dir.path().join(format!("one-{i}"));
        serve(&[&["--dir", one.to_str().unwrap()], flags].concat(), &one);
        assert_eq!(has_pieces(&one), on, "{flags:?}");
    }
    // The flag before another flag: that one is not its value.
    let one = dir.path().join("first");
    serve(&["--pieces", "--dir", one.to_str().unwrap()], &one);
    assert!(has_pieces(&one));
    for (name, flags, on) in [("tenants", &[][..], DEFAULT), ("tenants-off", &["--pieces", "off"][..], false)] {
        let tenants = dir.path().join(name);
        serve(&[&["--tenants-dir", tenants.to_str().unwrap(), "--auth", "trusted-header"], flags].concat(), &tenants.join("acme"));
        assert_eq!(has_pieces(&tenants.join("acme")), on, "{name}");
    }
}

#[test]
fn an_import_keeps_a_repeated_piece_once_unless_it_is_told_not_to() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("spans.ndjson");
    let lines: Vec<String> = (0..3).map(|i| json!({"traceId": "t", "spanId": format!("s{i}"), "kind": "k", "startedAt": 1_796_860_800_000i64 + i, "input": long()}).to_string()).collect();
    std::fs::write(&file, lines.join("\n")).unwrap();
    let file = file.to_str().unwrap();
    let import = |i: usize, flags: &[&str], files: &[&str]| {
        let store = dir.path().join(format!("store-{i}"));
        let out = server().args(["import", "--dir", store.to_str().unwrap(), "--format", "magpie"]).args(flags).args(files).output().unwrap();
        (store, out)
    };
    for (i, (flags, on)) in SPELLINGS.into_iter().enumerate() {
        // The bare flag stands right before the file here: the file is not its value.
        let (store, out) = import(i, flags, &[file]);
        assert!(out.status.success(), "{flags:?}: {}", String::from_utf8_lossy(&out.stderr));
        check(&store, "t");
        assert_eq!(has_pieces(&store), on, "{flags:?}");
    }
    let (store, out) = import(99, &["--pieces=none"], &[file]);
    assert!(out.status.code() == Some(2) && !store.exists(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("--pieces \"none\": must be on or off"), "{out:?}");
}

/// A command from before the switch had a value: the word after a bare `--pieces` was a file. One named `on` or `off` is
/// never left out with no error: the import takes it, or stops before it makes a store.
#[test]
fn an_import_never_leaves_out_a_file_named_as_a_value_of_the_switch() {
    let dir = tempfile::tempdir().unwrap();
    let line = |trace: &str| json!({"traceId": trace, "spanId": "s", "kind": "k", "startedAt": 1_796_860_800_000i64}).to_string();
    for name in ["on", "off", "more.ndjson"] {
        std::fs::write(dir.path().join(name), line(name)).unwrap();
    }
    let import = |store: &str, words: &[&str]| {
        let out = server().current_dir(dir.path()).args(["import", "--dir", store, "--format", "magpie"]).args(words).output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let traces = |store: &str, want: &[&str]| {
        let st = Store::open(dir.path().join(store), Options { read_only: true, ..Options::default() }).unwrap();
        assert_eq!(st.span_count(), want.len() as u64, "{store}");
        assert!(want.iter().all(|t| st.get_trace(t).unwrap().len() == 1), "{store}");
    };
    for name in ["on", "off"] {
        for words in [&["--pieces", name, "more.ndjson"][..], &["--pieces", name], &["more.ndjson", "--pieces", name]] {
            let (code, err) = import("refused", words);
            assert_eq!(code, Some(2), "{words:?}: {err}");
            assert!(err.contains(&format!("--pieces={name}")) && err.contains(&format!("./{name}")), "{words:?}: {err}");
            assert!(!dir.path().join("refused").exists(), "{words:?}");
        }
        // The two clear ways, as the message says them.
        let (value, file) = (format!("--pieces={name}"), format!("./{name}"));
        for (i, words) in [&[value.as_str(), "more.ndjson"][..], &[&value, &file, "more.ndjson"], &["--pieces", &file, "more.ndjson"]].into_iter().enumerate() {
            let store = format!("{name}-{i}");
            let (code, err) = import(&store, words);
            assert_eq!(code, Some(0), "{words:?}: {err}");
            traces(&store, &[name, "more.ndjson"][usize::from(i == 0)..]);
        }
        // A folder of that name is no file of an import, and no file at all is the everyday case.
        std::fs::remove_file(dir.path().join(name)).unwrap();
        for i in 3..5 {
            let store = format!("{name}-{i}");
            let (code, err) = import(&store, &["--pieces", name, "more.ndjson"]);
            assert_eq!(code, Some(0), "{err}");
            traces(&store, &["more.ndjson"]);
            if i == 3 {
                std::fs::create_dir(dir.path().join(name)).unwrap();
            }
        }
    }
}
