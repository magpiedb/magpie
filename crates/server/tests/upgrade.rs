//! `magpie-server upgrade` and `--upgrade auto` (ANU-118, gate C) through the real binary.
//!
//! The old stores are the release fixtures of format 14 (`testdata/stores/v14-*`, made by the code of the tag
//! v0.1.0). The normal build (format 15) upgrades them by a relink, the step of release 0.5.0. A build with the test
//! feature of the engine (format 16) upgrades them by a rebuild:
//!
//!     cargo test --release -p magpie-server --features magpiedb/test-next-format \
//!         --target-dir target/test-feature-test-next-format --test upgrade
//!
//! Both builds run every test of this file.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

mod common;

const BIN: &str = env!("CARGO_BIN_EXE_magpie-server");
/// The signal of `std::process::abort` (the step hook), on Linux and macOS.
const SIGABRT: i32 = 6;
/// The build has the test format 16: its upgrade of a store of format 14 is a rebuild. Else format 15: a relink.
const NEXT: bool = magpiedb::testing::NEXT_FORMAT;
const TO: u32 = if NEXT { 16 } else { 15 };
const KIND: &str = if NEXT { "rebuild" } else { "relink" };

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// Every build has an older format to upgrade from now: no test of this file is skipped for its build.
fn skipped(_name: &str) -> bool {
    false
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("magpie-upgrade-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

/// A copy of a release fixture of format 14: the files of the store only (not the expected answers of the fixture).
fn old_store(fixture: &str, to: &Path) {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/stores").join(fixture);
    copy_tree(&from, to);
    for extra in ["expected.jsonl", "expected-traces.jsonl", "seed.json"] {
        let _ = std::fs::remove_file(to.join(extra));
    }
}

/// Every file under `dir` with its bytes. Lock files are in it by name (they hold no bytes).
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_dir() {
                walk(root, &e.path(), out);
            } else {
                out.insert(e.path().strip_prefix(root).unwrap().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// What changed between two looks at a folder: names only.
fn changes(before: &BTreeMap<String, Vec<u8>>, after: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
    let mut out = vec![];
    for (k, v) in before {
        match after.get(k) {
            None => out.push(format!("{k}: gone")),
            Some(a) if a != v => out.push(format!("{k}: changed")),
            _ => {}
        }
    }
    out.extend(after.keys().filter(|k| !before.contains_key(*k)).map(|k| format!("{k}: new")));
    out
}

/// A server, ended (SIGINT, then waited for) when dropped.
struct Server {
    child: Child,
    http: u16,
    err: Option<JoinHandle<String>>,
}

impl Server {
    fn start(args: &[&str]) -> Server {
        let mut cmd = Command::new(BIN);
        cmd.args(args).arg("--no-ui");
        let common::Started { child, http, err, .. } = common::start(cmd);
        Server { child, http, err: Some(err) }
    }

    fn stop(mut self) -> String {
        let _ = Command::new("kill").args(["-INT", &self.child.id().to_string()]).status();
        let status = self.child.wait().unwrap();
        let log = self.err.take().unwrap().join().unwrap();
        assert!(status.success(), "the server ended with {status}: {log}");
        log
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = Command::new("kill").args(["-INT", &self.child.id().to_string()]).status();
            let _ = self.child.wait();
        }
    }
}

/// A command of the binary that ends by itself: its status and output (in files, never pipes).
#[derive(Debug)]
struct Out {
    status: ExitStatus,
    stdout: String,
    stderr: String,
}

impl Out {
    fn ok(&self) -> bool {
        self.status.success()
    }

    fn json(&self) -> Value {
        serde_json::from_str(self.stdout.trim()).unwrap_or_else(|e| panic!("not JSON ({e}): {self:?}"))
    }

    /// The first line of stderr: what happened, and what to do now.
    fn first(&self) -> &str {
        self.stderr.lines().next().unwrap_or("")
    }
}

fn run(work: &Path, tag: &str, args: &[&str], envs: &[(&str, &str)]) -> Out {
    let (o, e) = (work.join(format!("{tag}.out")), work.join(format!("{tag}.err")));
    let mut child = Command::new(BIN)
        .args(args)
        .envs(envs.iter().copied())
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(&o).unwrap())
        .stderr(std::fs::File::create(&e).unwrap())
        .spawn()
        .expect("magpie-server");
    let end = Instant::now() + Duration::from_secs(600);
    let status = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st;
        }
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            panic!("still running after 600 s: {}", std::fs::read_to_string(&e).unwrap_or_default());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    Out { status, stdout: std::fs::read_to_string(&o).unwrap_or_default(), stderr: std::fs::read_to_string(&e).unwrap_or_default() }
}

fn upgrade(work: &Path, tag: &str, args: &[&str]) -> Out {
    run(work, tag, &[&["upgrade"], args].concat(), &[])
}

type Headers = Vec<(String, String)>;

fn req(port: u16, headers: &[(String, String)], method: &str, path: &str, body: &str) -> (u16, String) {
    let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).expect("the server");
    c.set_read_timeout(Some(Duration::from_secs(120))).unwrap();
    let extra: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
    let head = format!("{method} {path} HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\n{extra}content-type: application/json\r\ncontent-length: {}\r\n\r\n", body.len());
    c.write_all(head.as_bytes()).and_then(|()| c.write_all(body.as_bytes())).expect("the request");
    let mut out = Vec::new();
    let _ = c.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    let status = text.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or_else(|| panic!("{method} {path}: no answer: {text:?}"));
    (status, text.split_once("\r\n\r\n").map_or(String::new(), |(_, b)| b.to_string()))
}

fn count_of(port: u16, h: &[(String, String)]) -> (u16, String) {
    req(port, h, "POST", "/v1/count", &json!({"filter": {}}).to_string())
}

fn count(port: u16, h: &[(String, String)]) -> u64 {
    let (status, text) = count_of(port, h);
    assert_eq!(status, 200, "{text}");
    serde_json::from_str::<Value>(&text).unwrap()["count"].as_u64().unwrap()
}

fn tenant(id: &str) -> Headers {
    vec![("x-magpie-tenant".to_string(), id.to_string())]
}

/// A store of this build with 3 spans, closed.
fn new_store(dir: &Path) {
    let st = magpiedb::Store::open(dir, magpiedb::Options { durability: magpiedb::Durability::Os, ..Default::default() }).unwrap();
    st.write((0..3).map(|i| magpiedb::Span::new(format!("t{i}"), "s", "llm_call", 1_700_000_000_000 + i))).unwrap();
    st.close().unwrap();
}

/// The spans that the upgrade of a fixture must carry: counted once, with the library, on a copy.
fn spans_of(fixture: &str, work: &Path) -> u64 {
    let dir = work.join(format!("count-{fixture}"));
    old_store(fixture, &dir);
    let r = magpiedb::upgrade::run(&dir, &magpiedb::Options { durability: magpiedb::Durability::Os, ..Default::default() }).unwrap();
    // The spans of the old files that were written again, and then the write log (it can add spans, and delete).
    assert!(r.spans > 0);
    live_spans(&dir)
}

/// The live spans of a store of this build, read with the library.
fn live_spans(dir: &Path) -> u64 {
    magpiedb::Store::open(dir, magpiedb::Options { read_only: true, ..Default::default() }).unwrap().span_count()
}

#[test]
fn the_flags_of_upgrade() {
    let work = scratch("flags");
    for (args, text) in [
        (&["--dir", "x", "--bogus", "1"][..], "unknown flag --bogus"),
        (&["--check", "--undo", "--dir", "x"], "give one of --check, --finalize and --undo"),
        (&["--lose-writes", "--dir", "x"], "--lose-writes is for --undo"),
        (&["--tenant", "a"], "--tenant is for --tenants-dir"),
        (&["--dir", "x", "--tenants-dir", "y"], "give --dir"),
    ] {
        let out = upgrade(&work, "flags", args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        assert!(out.stderr.contains(text) && out.stderr.contains("magpie-server upgrade --help") && out.stdout.is_empty(), "{args:?}: {out:?}");
    }
    let help = upgrade(&work, "help", &["--help"]);
    assert!(help.ok() && help.stdout.contains("--finalize") && help.stdout.contains("--undo") && help.stdout.contains("--check"), "{help:?}");
    // What it does with a store that ever had pieces (crates/core/tests/upgrade.rs, `a_store_with_pieces_is_rebuilt_whole`).
    assert!(help.stdout.contains("written with pieces again, also with off"), "{help:?}");
    // A folder that is no store: a failure that says so, and nothing is made.
    let none = work.join("none");
    for flags in [&["--check"][..], &[], &["--finalize"], &["--undo"]] {
        let out = upgrade(&work, "none", &[flags, &["--dir", s(&none)]].concat());
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(out.stderr.contains("no store at") && out.stdout.is_empty() && !none.exists(), "{flags:?}: {out:?}");
    }
    // `--upgrade` of the server takes two words.
    let bad = run(&work, "bad", &["--dir", s(&none), "--upgrade", "maybe"], &[]);
    assert!(bad.status.code() == Some(2) && bad.stderr.contains("must be auto or never") && !none.exists(), "{bad:?}");
    std::fs::remove_dir_all(&work).unwrap();
}

/// A store that a server has open: `--check` runs, takes no lock and makes no file; the upgrade, the finalize and
/// the undo are refused at the writer lock, and change nothing.
#[test]
fn a_store_that_a_server_has_open() {
    let work = scratch("open");
    let dir = work.join("store");
    new_store(&dir);
    let server = Server::start(&["--dir", s(&dir)]);
    assert_eq!(count(server.http, &[]), 3);
    let before = files(&dir);
    let out = upgrade(&work, "check", &["--check", "--dir", s(&dir)]);
    assert!(out.ok(), "{out:?}");
    let j = out.json();
    let this = magpiedb::internals::SCHEMA_VERSION;
    assert_eq!((&j["action"], &j["needed"], &j["from"], &j["to"], &j["oldCopyBytes"]), (&json!("check"), &json!(false), &json!(this), &json!(this), &json!(0)), "{j}");
    assert!(out.first().starts_with("magpie-server upgrade: no upgrade needed:") && out.first().contains("Nothing was changed"), "{out:?}");
    for (tag, flags) in [("up", &[][..]), ("fin", &["--finalize"]), ("undo", &["--undo"])] {
        let out = upgrade(&work, tag, &[flags, &["--dir", s(&dir)]].concat());
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(out.stderr.contains("another writer") && out.stdout.is_empty(), "{tag}: {out:?}");
        assert!(out.first().starts_with("magpie-server upgrade: NOT "), "{tag}: the first line says that nothing was done: {out:?}");
    }
    assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "a check and three refused commands changed the store folder");
    // The server still takes writes: nothing took its lock.
    assert_eq!(count(server.http, &[]), 3);
    server.stop();
    // With no server: a store of this build needs nothing, and every command says so and changes nothing.
    let before = files(&dir);
    let up = upgrade(&work, "none", &["--dir", s(&dir)]);
    assert!(up.ok() && up.json()["kind"] == "none" && up.first().starts_with("magpie-server upgrade: nothing to do:"), "{up:?}");
    let fin = upgrade(&work, "fin2", &["--finalize", "--dir", s(&dir)]);
    assert!(fin.ok() && fin.json()["freedBytes"] == 0 && fin.first().contains("nothing to do"), "{fin:?}");
    let undo = upgrade(&work, "undo2", &["--undo", "--dir", s(&dir)]);
    assert!(undo.status.code() == Some(1) && undo.stderr.contains("no upgrade to undo") && undo.first().starts_with("magpie-server upgrade: NOT undone:"), "{undo:?}");
    assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new());
    std::fs::remove_dir_all(&work).unwrap();
}

/// `--check` on a store of an older format: the numbers, the plain line with the command, no lock, no file.
#[test]
fn check_of_an_older_store_only_reads() {
    if skipped("check_of_an_older_store_only_reads") {
        return;
    }
    let work = scratch("check");
    let dir = work.join("store");
    old_store("v14-tail-filter", &dir);
    let before = files(&dir);
    let out = upgrade(&work, "check", &["--check", "--dir", s(&dir)]);
    assert!(out.ok(), "{out:?}");
    let j = out.json();
    assert_eq!((&j["needed"], &j["from"], &j["to"], &j["kind"], &j["generation"], &j["enoughRoom"]), (&json!(true), &json!(14), &json!(TO), &json!(KIND), &json!(1), &json!(true)), "{j}");
    assert!(j["sourceBytes"].as_u64().unwrap() > 0 && j["tailRecords"].as_u64().unwrap() > 0 && j["needBytes"].as_u64().unwrap() > j["sourceBytes"].as_u64().unwrap(), "{j}");
    assert_eq!(j["leftovers"], json!([]));
    let first = out.first();
    assert!(first.starts_with("magpie-server upgrade: needs an upgrade:") && first.contains(&format!("`magpie-server upgrade --dir {}`", dir.display())) && first.contains("stop the server") && first.contains("Nothing was changed"), "{out:?}");
    assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "--check changed the store folder");
    // No room: the check says so, with the numbers; the upgrade is refused before its first byte.
    let out = upgrade(&work, "check-room", &["--check", "--dir", s(&dir), "--min-free-mb", "900000000"]);
    assert!(out.ok() && out.json()["enoughRoom"] == false && out.first().contains("NOT ENOUGH ROOM"), "{out:?}");
    let out = upgrade(&work, "room", &["--dir", s(&dir), "--min-free-mb", "900000000"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.first().starts_with("magpie-server upgrade: NOT upgraded:") && out.stderr.contains("DISK_FULL") && out.stderr.contains("The store is as it was") && out.stdout.is_empty(), "{out:?}");
    assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "an upgrade refused for room changed the store folder");
    std::fs::remove_dir_all(&work).unwrap();
}

/// A server with no `--upgrade auto` on an older store does not start, changes nothing, and its message is the
/// whole instruction. With the flag it upgrades, serves, and keeps no old copy.
#[test]
fn a_server_on_an_older_store() {
    if skipped("a_server_on_an_older_store") {
        return;
    }
    let work = scratch("server");
    let want = spans_of("v14-clean", &work);
    let dir = work.join("store");
    old_store("v14-clean", &dir);
    let before = files(&dir);
    let out = run(&work, "start", &["--dir", s(&dir), "--no-ui", "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"], &[]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let d = dir.display();
    for text in [
        "the server did not start".to_string(),
        "needs an upgrade".to_string(),
        "Nothing was changed".to_string(),
        format!("magpie-server upgrade --check --dir {d}"),
        format!("magpie-server upgrade --dir {d}"),
        "--upgrade auto".to_string(),
    ] {
        assert!(out.stderr.contains(&text), "the message of the refused start lacks {text:?}: {out:?}");
    }
    assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "a refused start changed the store folder");
    // With the flag.
    let server = Server::start(&["--dir", s(&dir), "--upgrade", "auto"]);
    assert_eq!(count(server.http, &[]), want);
    server.stop();
    let j = upgrade(&work, "after", &["--check", "--dir", s(&dir)]).json();
    assert_eq!((&j["needed"], &j["from"], &j["generation"], &j["oldCopyBytes"]), (&json!(false), &json!(TO), &json!(2), &json!(0)), "{j}");
    // A second start has nothing to do.
    let server = Server::start(&["--dir", s(&dir), "--upgrade", "auto"]);
    assert_eq!(count(server.http, &[]), want);
    server.stop();
    std::fs::remove_dir_all(&work).unwrap();
}

/// The whole way of the command: upgrade, serve, undo (the old files come back byte for byte), upgrade again, a
/// write, an undo that is refused for the write, the undo that loses it, finalize.
#[test]
fn upgrade_undo_and_finalize() {
    if skipped("upgrade_undo_and_finalize") {
        return;
    }
    let work = scratch("way");
    let dir = work.join("store");
    old_store("v14-tail-filter", &dir);
    let d = dir.display().to_string();
    let before = files(&dir);
    let up = upgrade(&work, "up", &["--dir", &d]);
    assert!(up.ok(), "{up:?}");
    let j = up.json();
    assert_eq!((&j["action"], &j["from"], &j["to"], &j["kind"], &j["generation"]), (&json!("upgrade"), &json!(14), &json!(TO), &json!(KIND), &json!(2)), "{j}");
    assert!(j["spans"].as_u64().unwrap() > 0 && j["tailRecords"].as_u64().unwrap() > 0 && j["oldCopyBytes"].as_u64().unwrap() > 0, "{j}");
    let spans = live_spans(&dir);
    assert!(spans > 0);
    let first = up.first();
    assert!(
        first.starts_with("magpie-server upgrade: upgraded:") && first.contains("records of the write log were applied") && first.contains("start the server of this build") && first.contains(&format!("`magpie-server upgrade --finalize --dir {d}`")) && first.contains(&format!("`magpie-server upgrade --undo --dir {d}`")),
        "{up:?}"
    );
    // The old files are all there, not one changed.
    let after = files(&dir);
    assert!(changes(&before, &after).iter().all(|c| c.ends_with(": new") || c == "store.json: changed"), "{:?}", changes(&before, &after));
    let server = Server::start(&["--dir", &d]);
    assert_eq!(count(server.http, &[]), spans);
    let log = server.stop();
    assert!(log.contains("still has the old copy of its upgrade") && log.contains(&format!("magpie-server upgrade --finalize --dir {d}")), "the log of the server does not name the old copy: {log}");
    // A second upgrade: nothing to do. (The old copy stays.)
    let again = upgrade(&work, "again", &["--dir", &d]);
    assert!(again.ok() && again.json()["kind"] == "none", "{again:?}");
    let j = upgrade(&work, "check", &["--check", "--dir", &d]).json();
    assert!(j["needed"] == false && j["oldCopyBytes"].as_u64().unwrap() > 0, "{j}");
    // Undo with no write after the upgrade: the folder is the fixture again, byte for byte.
    let undo = upgrade(&work, "undo", &["--undo", "--dir", &d]);
    assert!(undo.ok() && undo.json()["writesLost"] == 0 && undo.first().starts_with("magpie-server upgrade: undone:") && undo.first().contains("No write was lost"), "{undo:?}");
    assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "after the undo the folder is not the fixture");
    // Again, then one write through the library, then the undo.
    assert!(upgrade(&work, "up2", &["--dir", &d]).ok());
    let st = magpiedb::Store::open(&dir, magpiedb::Options { durability: magpiedb::Durability::Os, ..Default::default() }).unwrap();
    st.write(vec![magpiedb::Span::new("after-the-upgrade", "s", "llm_call", 1_700_000_000_000)]).unwrap();
    st.close().unwrap();
    let held = files(&dir);
    let undo = upgrade(&work, "undo-refused", &["--undo", "--dir", &d]);
    assert_eq!(undo.status.code(), Some(1), "{undo:?}");
    assert!(undo.first().starts_with("magpie-server upgrade: NOT undone:") && undo.stderr.contains("1 writes were accepted after the upgrade") && undo.stderr.contains("--lose-writes"), "{undo:?}");
    assert_eq!(changes(&held, &files(&dir)), Vec::<String>::new(), "a refused undo changed the store folder");
    let undo = upgrade(&work, "undo-lose", &["--undo", "--lose-writes", "--dir", &d]);
    assert!(undo.ok() && undo.json()["writesLost"] == 1 && undo.first().contains("1 writes that came after the upgrade are LOST"), "{undo:?}");
    // The folder is the fixture, and the mark of the undo that lost writes.
    assert_eq!(changes(&before, &files(&dir)), vec![".magpie-undo.json: new".to_string()]);
    // The last time, and the finalize.
    assert!(upgrade(&work, "up3", &["--dir", &d]).ok());
    let fin = upgrade(&work, "fin", &["--finalize", "--dir", &d]);
    assert!(fin.ok() && fin.json()["freedBytes"].as_u64().unwrap() > 0 && fin.first().starts_with("magpie-server upgrade: finalized:") && fin.first().contains("no undo any more"), "{fin:?}");
    let undo = upgrade(&work, "undo-late", &["--undo", "--dir", &d]);
    assert!(undo.status.code() == Some(1) && undo.stderr.contains("the old copy of the store is gone"), "{undo:?}");
    let fin = upgrade(&work, "fin2", &["--finalize", "--dir", &d]);
    assert!(fin.ok() && fin.json()["freedBytes"] == 0, "{fin:?}");
    let server = Server::start(&["--dir", &d]);
    assert_eq!(count(server.http, &[]), spans);
    let log = server.stop();
    assert!(!log.contains("old copy"), "{log}");
    std::fs::remove_dir_all(&work).unwrap();
}

/// A kill right after each step of the upgrade (`MAGPIE_UPGRADE_ABORT_AT_STEP`): `--check` says where the store
/// is (and names the folder that the kill left), the command run again finishes, and the server answers every span.
#[test]
fn a_kill_at_each_step_of_the_upgrade() {
    if skipped("a_kill_at_each_step_of_the_upgrade") {
        return;
    }
    let work = scratch("kill");
    let want = spans_of("v14-tail-filter", &work);
    let (mut kills, mut with_leftover, mut after_publish) = (0, 0, 0);
    for step in 1..40 {
        let dir = work.join(format!("store-{step}"));
        old_store("v14-tail-filter", &dir);
        let d = dir.display().to_string();
        let before = files(&dir);
        let out = run(&work, "kill", &["upgrade", "--dir", &d], &[("MAGPIE_UPGRADE_ABORT_AT_STEP", &step.to_string())]);
        if out.ok() {
            assert!(kills >= 12, "the upgrade has more steps than {kills}");
            break;
        }
        assert_eq!(out.status.signal(), Some(SIGABRT), "step {step}: {out:?}");
        kills += 1;
        let check = upgrade(&work, "check", &["--check", "--dir", &d]);
        assert!(check.ok(), "step {step}: {check:?}");
        let j = check.json();
        if j["needed"] == true {
            // Before the publish: the store is the fixture, with at most the folder of the build next to it.
            let left: Vec<String> = changes(&before, &files(&dir));
            assert!(left.iter().all(|c| c.starts_with("gen-0000000002/") && c.ends_with(": new") || c == ".store.json.tmp: new"), "step {step}: {left:?}");
            if j["leftovers"] != json!([]) {
                with_leftover += 1;
                assert!(check.first().contains("gen-0000000002") && check.first().contains("an upgrade that did not finish"), "step {step}: {check:?}");
            }
        } else {
            after_publish += 1;
            assert_eq!(j["from"], TO, "step {step}: {j}");
        }
        let again = upgrade(&work, "again", &["--dir", &d]);
        assert!(again.ok(), "step {step}: {again:?}");
        let j = upgrade(&work, "check2", &["--check", "--dir", &d]).json();
        assert_eq!((&j["needed"], &j["leftovers"], &j["generation"]), (&json!(false), &json!([]), &json!(2)), "step {step}: {j}");
        let server = Server::start(&["--dir", &d]);
        assert_eq!(count(server.http, &[]), want, "step {step}");
        server.stop();
        std::fs::remove_dir_all(&dir).unwrap();
    }
    assert!(with_leftover >= 5 && after_publish >= 1, "{kills} kills, {with_leftover} with a folder left, {after_publish} after the publish");
    eprintln!("kills: {kills}, with a folder left: {with_leftover}, after the publish: {after_publish}");
    std::fs::remove_dir_all(&work).unwrap();
}

/// A killed upgrade leaves a folder with a copy of the text of the store. `--finalize` and `--undo` remove it too
/// (they are commands that a person runs before going back to the older release).
#[test]
fn every_command_removes_what_a_killed_upgrade_left() {
    if skipped("every_command_removes_what_a_killed_upgrade_left") {
        return;
    }
    let work = scratch("left");
    for flag in ["--finalize", "--undo"] {
        let dir = work.join(format!("store{flag}"));
        old_store("v14-clean", &dir);
        let d = dir.display().to_string();
        let before = files(&dir);
        // Step 3 is the build: the folder holds spans.
        let out = run(&work, "kill", &["upgrade", "--dir", &d], &[("MAGPIE_UPGRADE_ABORT_AT_STEP", "3")]);
        assert_eq!(out.status.signal(), Some(SIGABRT), "{out:?}");
        assert!(dir.join("gen-0000000002").is_dir());
        let out = upgrade(&work, "clean", &[flag, "--dir", &d]);
        // The finalize has nothing more to do; the undo has no upgrade to undo (and says so). Both removed the folder.
        assert_eq!(out.ok(), flag == "--finalize", "{out:?}");
        assert!(!dir.join("gen-0000000002").exists(), "{flag} left the folder of the killed upgrade");
        assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "{flag}");
    }
    std::fs::remove_dir_all(&work).unwrap();
}

/// A tenants folder: `--check` lists every tenant and the room for all old copies; a tenant that fails does not
/// stop the others and makes the exit code 1; the server refuses the tenant that is not upgraded with a fixed
/// text and one log line, and serves the others.
#[test]
fn the_tenants_of_a_folder() {
    if skipped("the_tenants_of_a_folder") {
        return;
    }
    let work = scratch("tenants");
    let (want_clean, want_tail) = (spans_of("v14-clean", &work), spans_of("v14-tail-filter", &work));
    let root = work.join("tenants");
    // "a-broken" comes first: an old store that lost a file of a segment.
    old_store("v14-clean", &root.join("a-broken"));
    let lost = std::fs::read_dir(root.join("a-broken")).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "store")).unwrap();
    std::fs::remove_file(lost).unwrap();
    old_store("v14-clean", &root.join("clean"));
    old_store("v14-tail-filter", &root.join("tail"));
    new_store(&root.join("new"));
    std::fs::create_dir(root.join("empty")).unwrap();
    std::fs::create_dir(root.join("Not-A-Tenant")).unwrap();
    let r = root.display().to_string();
    let before = files(&root);
    let check = upgrade(&work, "check", &["--check", "--tenants-dir", &r]);
    let j = check.json();
    let names = |list: &Value| -> Vec<String> { list.as_array().unwrap().iter().map(|t| t["tenant"].as_str().unwrap().to_string()).collect() };
    assert_eq!(j["noStore"], json!(["empty"]), "{j}");
    assert!(j["needUpgrade"].as_u64().unwrap() >= 2 && j["oldCopiesBytes"].as_u64().unwrap() > 0 && j["needBytesWithOldCopies"].as_u64().unwrap() > j["oldCopiesBytes"].as_u64().unwrap(), "{j}");
    assert!(names(&j["tenants"]).contains(&"clean".to_string()) && names(&j["tenants"]).contains(&"new".to_string()), "{j}");
    assert!(check.first().contains("need an upgrade") && check.first().contains(&format!("`magpie-server upgrade --tenants-dir {r}`")) && check.first().contains("Nothing was changed"), "{check:?}");
    assert_eq!(changes(&before, &files(&root)), Vec::<String>::new(), "--check changed the tenants folder");
    // The upgrade: the broken tenant fails, the others are done.
    let up = upgrade(&work, "up", &["--tenants-dir", &r]);
    assert_eq!(up.status.code(), Some(1), "{up:?}");
    let j = up.json();
    assert_eq!(names(&j["failed"]), vec!["a-broken"], "{j}");
    assert_eq!(names(&j["tenants"]), vec!["clean", "new", "tail"], "{j}");
    assert_eq!(j["noStore"], json!(["empty"]));
    assert!(up.first().starts_with("magpie-server upgrade: 1 of 4 tenants FAILED") && up.first().contains("run the command again"), "{up:?}");
    assert!(up.stderr.contains("tenant a-broken: NOT upgraded:") && up.stderr.contains("tenant clean: upgraded:"), "{up:?}");
    let broken = |all: &BTreeMap<String, Vec<u8>>| -> BTreeMap<String, Vec<u8>> { all.iter().filter(|(k, _)| k.starts_with("a-broken/")).map(|(k, v)| (k.clone(), v.clone())).collect() };
    assert_eq!(changes(&broken(&before), &broken(&files(&root))), Vec::<String>::new(), "the tenant that failed was changed");
    // One tenant alone.
    let one = upgrade(&work, "one", &["--check", "--tenants-dir", &r, "--tenant", "tail"]).json();
    assert_eq!((&one["needed"], &one["from"], &one["generation"]), (&json!(false), &json!(TO), &json!(2)), "{one}");
    // The server: the others work, the broken one answers 503 with the fixed text, and the log has one line for it.
    let server = Server::start(&["--tenants-dir", &r, "--auth", "trusted-header"]);
    assert_eq!((count(server.http, &tenant("clean")), count(server.http, &tenant("tail")), count(server.http, &tenant("new"))), (want_clean, want_tail, 3));
    for _ in 0..3 {
        let (status, text) = count_of(server.http, &tenant("a-broken"));
        assert_eq!((status, text.trim()), (503, r#"{"error":"UPGRADE: the store of this tenant needs an upgrade: run magpie-server upgrade"}"#));
    }
    assert_eq!(count(server.http, &tenant("clean")), want_clean);
    let log = server.stop();
    assert_eq!(log.matches("the store of tenant \"a-broken\" needs an upgrade").count(), 1, "{log}");
    assert!(log.contains(&format!("magpie-server upgrade --tenants-dir {r}")), "{log}");
    // Finalize of all: the old copies go; the broken tenant has none.
    let fin = upgrade(&work, "fin", &["--finalize", "--tenants-dir", &r]);
    let j = fin.json();
    let freed: BTreeMap<String, u64> = j["tenants"].as_array().unwrap().iter().map(|t| (t["tenant"].as_str().unwrap().to_string(), t["freedBytes"].as_u64().unwrap())).collect();
    assert!(freed["clean"] > 0 && freed["tail"] > 0 && freed["new"] == 0, "{j}");
    std::fs::remove_dir_all(&work).unwrap();
}

/// `--upgrade auto` with tenants: the first request of a tenant of an older format starts its upgrade, the tenant
/// answers 503 with a fixed text until it is done, then it answers; a tenant of this build's format is not held up.
#[test]
fn a_server_with_auto_upgrades_its_tenants() {
    if skipped("a_server_with_auto_upgrades_its_tenants") {
        return;
    }
    let work = scratch("auto");
    let (want_clean, want_tail) = (spans_of("v14-clean", &work), spans_of("v14-tail-filter", &work));
    let root = work.join("tenants");
    old_store("v14-clean", &root.join("clean"));
    old_store("v14-tail-filter", &root.join("tail"));
    new_store(&root.join("new"));
    let r = root.display().to_string();
    let server = Server::start(&["--tenants-dir", &r, "--auth", "trusted-header", "--upgrade", "auto"]);
    let mut refused = 0;
    for (id, want) in [("clean", want_clean), ("tail", want_tail)] {
        let end = Instant::now() + Duration::from_secs(300);
        loop {
            let (status, text) = count_of(server.http, &tenant(id));
            if status == 200 {
                assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["count"], want, "tenant {id}");
                break;
            }
            assert_eq!((status, text.trim()), (503, r#"{"error":"UPGRADE: the store of this tenant is being upgraded: send the request again later"}"#), "tenant {id}");
            refused += 1;
            // The other tenants answer meanwhile.
            assert_eq!(count(server.http, &tenant("new")), 3);
            assert!(Instant::now() < end, "tenant {id}: not upgraded in 300 s");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    assert!(refused >= 2, "each tenant answers 503 at least once");
    let log = server.stop();
    for id in ["clean", "tail"] {
        assert!(log.contains(&format!("the store of tenant {id:?} is upgraded to format version {TO}")), "{log}");
    }
    // No old copy.
    let j = upgrade(&work, "check", &["--check", "--tenants-dir", &r]).json();
    assert!(j["needUpgrade"] == 0 && j["tenants"].as_array().unwrap().iter().all(|t| t["oldCopyBytes"] == 0), "{j}");
    std::fs::remove_dir_all(&work).unwrap();
}

/// A server whose ports are open while its store is upgraded: started with its stderr in a file (the tests read the
/// log while it runs), ended by a signal.
struct Waits {
    child: Child,
    log: PathBuf,
    http: u16,
    grpc: u16,
}

impl Waits {
    /// Starts the server and waits for the line that names both ports, or (with no upgrade) for its start message.
    fn start(work: &Path, tag: &str, args: &[&str], envs: &[(&str, &str)]) -> Waits {
        let log = work.join(format!("{tag}.log"));
        let child = Command::new(BIN)
            .args(args)
            .args(["--no-ui", "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"])
            .envs(envs.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .expect("magpie-server");
        let mut w = Waits { child, log, http: 0, grpc: 0 };
        let port = |text: &str, before: &str| -> Option<u16> { text.split_once(before)?.1.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok() };
        w.until("the line with the ports", |text| text.contains("every request gets 503 (") && text.contains("leaves the store as it was.") || text.contains("(OTLP/gRPC"));
        let text = w.text();
        (w.http, w.grpc) = match text.lines().find(|l| l.contains("every request gets 503 (")) {
            Some(l) => (port(l, "http://127.0.0.1:").unwrap(), port(l, "and gRPC 127.0.0.1:").unwrap()),
            None => text.lines().find_map(common::ports).unwrap(),
        };
        w
    }

    /// The whole lines of the log: stderr has no buffer, so a line that is written now is in the file in parts.
    fn text(&self) -> String {
        let mut text = std::fs::read_to_string(&self.log).unwrap();
        text.truncate(text.rfind('\n').map_or(0, |at| at + 1));
        text
    }

    /// Waits until the log has what `found` looks for. Panics after 120 s, or when the server ended.
    fn until(&mut self, what: &str, found: impl Fn(&str) -> bool) {
        let end = Instant::now() + Duration::from_secs(120);
        while !found(&self.text()) {
            let ended = self.child.try_wait().unwrap();
            assert!(ended.is_none() || found(&self.text()), "the server ended ({ended:?}) before {what}: {}", self.text());
            assert!(Instant::now() < end, "not in 120 s: {what}: {}", self.text());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn signal(&self, name: &str) {
        assert!(Command::new("kill").args([name, &self.child.id().to_string()]).status().unwrap().success());
    }

    /// Waits for the end of the server: its status and its whole log.
    fn ended(mut self) -> (ExitStatus, String) {
        let end = Instant::now() + Duration::from_secs(120);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return (status, self.text());
            }
            assert!(Instant::now() < end, "the server does not end: {}", self.text());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn stop(self) -> String {
        self.signal("-TERM");
        let (status, log) = self.ended();
        assert!(status.success(), "{status}: {log}");
        log
    }
}

impl Drop for Waits {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// A whole answer: the status, the headers (lower case) and the body.
fn whole(port: u16, headers: &[(&str, &str)], method: &str, path: &str, body: &str) -> (u16, String, String) {
    let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).expect("the port is open");
    c.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let extra: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
    c.write_all(format!("{method} {path} HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\n{extra}content-length: {}\r\n\r\n{body}", body.len()).as_bytes()).unwrap();
    let mut out = Vec::new();
    let _ = c.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or_else(|| panic!("{method} {path}: no answer: {text:?}"));
    (head.split(' ').nth(1).unwrap().parse().unwrap(), head.to_lowercase(), body.to_string())
}

/// One export over gRPC: what the server answers.
fn export(port: u16) -> Result<(), tonic::Status> {
    use opentelemetry_proto::tonic::collector::trace::v1::{trace_service_client::TraceServiceClient, ExportTraceServiceRequest};
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let mut client = TraceServiceClient::connect(format!("http://127.0.0.1:{port}")).await.expect("the gRPC port is open");
        client.export(ExportTraceServiceRequest::default()).await.map(drop)
    })
}

/// The file that holds an upgrade at one step (`MAGPIE_UPGRADE_HOLD`): the upgrade waits until `go`.
struct Hold {
    file: PathBuf,
    env: String,
}

impl Hold {
    fn at(work: &Path, step: u32) -> Hold {
        let file = work.join(format!("hold-{step}"));
        std::fs::write(&file, b"").unwrap();
        Hold { env: format!("{step}:{}", file.display()), file }
    }

    fn env(&self) -> (&str, &str) {
        ("MAGPIE_UPGRADE_HOLD", &self.env)
    }

    fn go(&self) {
        std::fs::remove_file(&self.file).unwrap();
    }
}

/// Point 1 of the last review: the port is open from the first moment of the upgrade, the log says what runs, health
/// says how far it is, every request gets a 503 that a client understands, and then the same ports answer.
#[test]
fn the_ports_are_open_while_the_store_is_upgraded() {
    if skipped("the_ports_are_open_while_the_store_is_upgraded") {
        return;
    }
    let work = scratch("ports");
    let want = spans_of("v14-tail-filter", &work);
    let dir = work.join("store");
    old_store("v14-tail-filter", &dir);
    // Held before the copy is compared: the spans are written.
    let hold = Hold::at(&work, 4);
    let mut server = Waits::start(&work, "server", &["--dir", s(&dir), "--upgrade", "auto"], &[hold.env()]);
    let (http, grpc) = (server.http, server.grpc);
    let first = server.text().lines().find(|l| l.starts_with("magpie-server: the store")).unwrap().to_string();
    assert!(first.contains("needs an upgrade") && first.contains("Its upgrade starts now (--upgrade auto)") && first.contains("GET /healthz says how far it is"), "{first}");
    let end = Instant::now() + Duration::from_secs(60);
    let line = loop {
        let (status, head, body) = whole(http, &[], "GET", "/healthz", "");
        assert!(status == 503 && head.contains("retry-after: 5"), "{head}{body}");
        if body.contains("step 2 of 5") && body.contains("100%") {
            break body;
        }
        assert!(Instant::now() < end, "health does not go on: {body}");
        std::thread::sleep(Duration::from_millis(10));
    };
    let step_2 = if NEXT { "copying the spans and scores" } else { "giving the old files a second name" };
    assert_eq!(line, format!("the store is being upgraded, step 2 of 5 ({step_2}), 100% of it done\n"));
    // A write (OTLP), a read and a write of the API, and the same over gRPC.
    let (status, head, body) = whole(http, &[("content-type", "application/json")], "POST", "/v1/traces", "{\"resourceSpans\":[]}");
    assert!(status == 503 && head.contains("retry-after: 5") && head.contains("content-type: application/json") && body.contains("\"message\":\"UPGRADE: the store is being upgraded, step 2 of 5"), "{head}{body}");
    let (status, head, body) = whole(http, &[("content-type", "application/x-protobuf")], "POST", "/v1/traces", "");
    assert!(status == 503 && head.contains("retry-after: 5") && head.contains("content-type: application/x-protobuf") && body.contains("UPGRADE: the store is being upgraded"), "{head}{body}");
    for (path, body) in [("/v1/count", "{\"filter\":{}}"), ("/v1/scores", "[]")] {
        let (status, head, body) = whole(http, &[("content-type", "application/json")], "POST", path, body);
        let j: Value = serde_json::from_str(&body).unwrap_or_else(|e| panic!("{path}: {e}: {body}"));
        assert!(status == 503 && head.contains("retry-after: 5") && j["error"].as_str().unwrap().starts_with("UPGRADE: the store is being upgraded, step 2 of 5") && j["error"].as_str().unwrap().ends_with("send the request again later"), "{path}: {head}{body}");
    }
    let (status, head, body) = whole(http, &[("accept", "text/html,*/*")], "GET", "/", "");
    assert!(status == 503 && head.contains("text/html") && body.contains("Magpie upgrades its store") && body.contains("http-equiv=\"refresh\""), "{head}{body}");
    let refused = export(grpc).unwrap_err();
    assert!(refused.code() == tonic::Code::Unavailable && refused.message().starts_with("UPGRADE: the store is being upgraded"), "{refused:?}");
    // The other tools that ask a server how it is: `doctor` says to wait, and the image's health check is content (a
    // tool that stops an unhealthy container would stop the upgrade again and again).
    let (code, out) = doctor(http);
    assert!(code == Some(1) && out.contains("GET /healthz says: the store is being upgraded, step 2 of 5") && out.contains("fix: wait: the server takes writes and queries by itself when the upgrade is done") && out.contains("4 skipped"), "{out}");
    let (code, out) = health_check(http);
    assert!(code == Some(0) && out.contains("the store is being upgraded, step 2 of 5"), "{code:?}: {out}");
    hold.go();
    server.until("the start message", |t| t.lines().any(|l| common::ports(l) == Some((http, grpc))));
    assert_eq!(count(http, &[]), want);
    assert_eq!(whole(http, &[], "GET", "/healthz", "").0, 200);
    assert_eq!(health_check(http), (Some(0), String::new()));
    export(grpc).unwrap();
    let log = server.stop();
    assert!(log.contains(&format!("magpie-server: the store is upgraded to format version {TO} in ")) && log.contains("The old files are removed."), "{log}");
    std::fs::remove_dir_all(&work).unwrap();
}

/// `magpie-server doctor` on a local server: its exit code and what it says.
fn doctor(port: u16) -> (Option<i32>, String) {
    let out = Command::new(BIN).args(["doctor", "--url", &format!("http://127.0.0.1:{port}")]).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The health check of the Docker image, on this port. (It needs `timeout` of Linux: on a Mac the answers that it must
/// give are returned, and nothing is run.)
fn health_check(port: u16) -> (Option<i32>, String) {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/dist/healthcheck.sh");
    if !cfg!(target_os = "linux") {
        let (status, _, body) = whole(port, &[], "GET", "/healthz", "");
        return match status {
            200 => (Some(0), String::new()),
            _ if body.starts_with("the store is being upgraded") => (Some(0), body),
            _ => (Some(1), "no 200 answer".into()),
        };
    }
    let out = Command::new("bash").args([script, &format!("127.0.0.1:{port}")]).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A stop (SIGTERM) in the middle of the upgrade: the server ends cleanly, the store is as it was, and the next start
/// upgrades it. A stop by the system at a fixed time, three times, ends the upgrades that start by themselves: the
/// server then stays up, says what to do, and goes on by itself when a person ran the command.
#[test]
fn a_stop_in_the_middle_of_the_upgrade_of_a_server() {
    if skipped("a_stop_in_the_middle_of_the_upgrade_of_a_server") {
        return;
    }
    let work = scratch("stop");
    let want = spans_of("v14-clean", &work);
    let dir = work.join("store");
    old_store("v14-clean", &dir);
    let before = files(&dir);
    let args = ["--dir", s(&dir), "--upgrade", "auto"];
    let hold = Hold::at(&work, 4);
    let mut server = Waits::start(&work, "term", &args, &[hold.env()]);
    server.signal("-TERM");
    server.until("the stop is heard", |t| t.contains("magpie-server: stopping: the upgrade ends first"));
    hold.go();
    let log = server.stop_is_heard();
    assert!(log.contains("the upgrade was stopped in step"), "{log}");
    let count_file = ".magpie-upgrade-starts.json: new".to_string();
    assert_eq!(changes(&before, &files(&dir)), vec![count_file.clone()], "a stopped upgrade left something");
    // Two kills: with the stop, three starts that never ended.
    for n in 0..2 {
        let out = run(&work, "killed", &[&args[..], &["--no-ui", "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"]].concat(), &[("MAGPIE_UPGRADE_ABORT_AT_STEP", "3")]);
        assert_eq!(out.status.signal(), Some(SIGABRT), "kill {n}: {out:?}");
    }
    // Now no upgrade starts by itself; the server is up and says so.
    let mut server = Waits::start(&work, "limit", &args, &[]);
    server.until("the failure", |t| t.contains("the upgrade FAILED"));
    let log = server.text();
    assert!(log.contains("was started 3 times and never came to its end") && log.contains(&format!("`magpie-server upgrade --dir {}`", dir.display())), "{log}");
    let (status, _, body) = whole(server.http, &[], "GET", "/healthz", "");
    assert_eq!((status, body.as_str()), (503, "the upgrade of the store failed: see the log of the server\n"));
    let (code, out) = doctor(server.http);
    assert!(code == Some(1) && out.contains("fix: see the server's log: it says why, and what to do now"), "{out}");
    let (code, out) = health_check(server.http);
    assert!(code == Some(1) && out.contains("no 200 answer"), "{code:?}: {out}");
    let up = upgrade(&work, "by-hand", &["--dir", s(&dir)]);
    assert!(up.ok(), "{up:?}");
    server.until("the start message", |t| t.contains("(OTLP/gRPC"));
    assert_eq!(count(server.http, &[]), want);
    let log = server.stop();
    assert!(log.contains(&format!("the store has format version {TO} now: the server goes on with its start.")), "{log}");
    assert!(!dir.join(".magpie-upgrade-starts.json").exists());
    std::fs::remove_dir_all(&work).unwrap();
}

impl Waits {
    /// The server was asked to stop: it must end with exit code 0.
    fn stop_is_heard(self) -> String {
        let (status, log) = self.ended();
        assert!(status.success(), "{status}: {log}");
        log
    }
}

/// An old copy of an earlier upgrade, or no room: the server does not start, and the line says what to do. The ports
/// are not opened for an upgrade that cannot begin.
#[test]
fn an_upgrade_that_cannot_begin_stops_the_start() {
    if skipped("an_upgrade_that_cannot_begin_stops_the_start") {
        return;
    }
    let work = scratch("begin");
    let dir = work.join("store");
    old_store("v14-clean", &dir);
    let before = files(&dir);
    let out = run(&work, "room", &["--dir", s(&dir), "--upgrade", "auto", "--no-ui", "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0", "--min-free-mb", "900000000"], &[]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.first().starts_with("magpie-server: the server did not start:") && out.first().contains("NOT ENOUGH ROOM") && out.first().contains("Nothing was changed"), "{out:?}");
    assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new());
    std::fs::remove_dir_all(&work).unwrap();
}

/// The commands that a text names: in backticks, or alone at the end of a line after two spaces.
fn commands(text: &str) -> Vec<String> {
    let quoted = text.split('`').skip(1).step_by(2).filter(|c| c.starts_with("magpie-server upgrade ")).map(String::from);
    let alone = text.lines().filter_map(|l| Some(format!("magpie-server upgrade {}", l.split_once("  magpie-server upgrade ")?.1)));
    quoted.chain(alone).collect()
}

/// Runs a command as a person does who copies it out of a message into a shell.
fn paste(command: &str) -> Out {
    let out = Command::new("sh").args(["-c", &command.replacen("magpie-server", BIN, 1)]).output().unwrap();
    Out { status: out.status, stdout: String::from_utf8(out.stdout).unwrap(), stderr: String::from_utf8(out.stderr).unwrap() }
}

/// Point 3 of the last review: the default folder on macOS has a space ("Application Support"), and a command in a
/// message is copied into a shell. Every command of the whole way is run as the message before it gives it.
#[test]
fn the_commands_of_the_messages_work_for_a_folder_with_a_space() {
    if skipped("the_commands_of_the_messages_work_for_a_folder_with_a_space") {
        return;
    }
    let work = scratch("space");
    let has = |out: &str, flags: &str| -> String {
        let all = commands(out);
        let gap = if flags.is_empty() { "magpie-server upgrade --" } else { flags };
        all.iter().find(|c| c.contains(gap) && (!flags.is_empty() || !["--check", "--undo", "--finalize"].iter().any(|f| c.contains(f)))).unwrap_or_else(|| panic!("no command {flags:?} in {out}")).clone()
    };
    for (n, name) in ["Application Support/it's magpie", "plain", "a $HOME;b"].iter().enumerate() {
        let dir = work.join(format!("{n}")).join(name);
        old_store("v14-clean", &dir);
        let out = run(&work, "start", &["--dir", s(&dir), "--no-ui", "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"], &[]);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let check = paste(&has(&out.stderr, "--check"));
        assert!(check.ok() && check.json()["needed"] == true, "{check:?}");
        let up = paste(&has(&check.stderr, ""));
        assert!(up.ok() && up.json()["kind"] == KIND, "{up:?}");
        let undo = paste(&has(&up.stderr, "--undo"));
        assert!(undo.ok() && undo.json()["action"] == "undo", "{undo:?}");
        let up = paste(&has(&out.stderr, ""));
        let fin = paste(&has(&up.stderr, "--finalize"));
        assert!(fin.ok() && fin.json()["freedBytes"].as_u64().unwrap() > 0, "{fin:?}");
    }
    // The same for a folder of tenants, from the line of the check.
    let root = work.join("all my tenants");
    old_store("v14-clean", &root.join("a"));
    let check = upgrade(&work, "check", &["--check", "--tenants-dir", s(&root)]);
    let up = paste(&has(&check.stderr, ""));
    assert!(up.ok() && up.json()["tenants"][0]["tenant"] == "a", "{up:?}");
    std::fs::remove_dir_all(&work).unwrap();
}

/// What a tenant answers: (status, the error text or the count).
fn answer_of(port: u16, id: &str) -> (u16, String) {
    let (status, text) = count_of(port, &tenant(id));
    let j: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"));
    (status, j["error"].as_str().map_or_else(|| j["count"].to_string(), String::from))
}

/// Asks a tenant until its upgrade has ended in some way, and gives that answer.
fn until_upgraded(port: u16, id: &str) -> (u16, String) {
    let end = Instant::now() + Duration::from_secs(120);
    loop {
        let (status, text) = answer_of(port, id);
        if status == 200 || !text.contains("is being upgraded") {
            return (status, text);
        }
        assert!(Instant::now() < end, "tenant {id}: {text}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

const TENANTS: [&str; 4] = ["--auth", "trusted-header", "--upgrade", "auto"];

/// Point 5 of the last review: a panic in the upgrade of one tenant is a failed upgrade of that tenant. It has its
/// answer and its line, and the tenant after it in the line gets its turn. Before, both answered "is being upgraded"
/// until a restart.
#[test]
fn a_panic_in_the_upgrade_of_a_tenant_is_a_failure_of_that_tenant() {
    if skipped("a_panic_in_the_upgrade_of_a_tenant_is_a_failure_of_that_tenant") {
        return;
    }
    let work = scratch("panic");
    let want = spans_of("v14-tail-filter", &work);
    let root = work.join("tenants");
    old_store("v14-clean", &root.join("first"));
    old_store("v14-tail-filter", &root.join("second"));
    let before = files(&root.join("first"));
    let hold = Hold::at(&work, 3);
    let args = [&["--tenants-dir", s(&root)], &TENANTS[..]].concat();
    let server = Waits::start(&work, "server", &args, &[hold.env(), ("MAGPIE_UPGRADE_PANIC_AT_STEP", "3")]);
    assert_eq!(answer_of(server.http, "first").0, 503);
    assert_eq!(answer_of(server.http, "second").0, 503);
    hold.go();
    assert_eq!(until_upgraded(server.http, "second"), (200, want.to_string()));
    assert_eq!(answer_of(server.http, "first"), (503, "UPGRADE: the upgrade of the store of this tenant failed: see the log of the server".to_string()));
    let log = server.stop();
    assert!(log.contains("the upgrade of the store of tenant \"first\" FAILED: it stopped by a panic (above)"), "{log}");
    // The next start upgrades it, and the files that the panic left are gone.
    assert!(changes(&before, &files(&root.join("first"))).iter().all(|c| c.ends_with(": new")));
    let server = Waits::start(&work, "again", &args, &[]);
    assert_eq!(until_upgraded(server.http, "first").0, 200);
    server.stop();
    std::fs::remove_dir_all(&work).unwrap();
}

/// Point 6 of the last review: a delete of the write log that the upgrade does not run (the meaning of a query
/// changes) is somebody's delete: the log says it, for one store and for a tenant.
#[test]
fn a_delete_that_an_upgrade_by_itself_did_not_run_is_in_the_log() {
    if skipped("a_delete_that_an_upgrade_by_itself_did_not_run_is_in_the_log") {
        return;
    }
    let work = scratch("deletes");
    let root = work.join("tenants");
    old_store("v14-tail-filter", &root.join("acme"));
    old_store("v14-tail-filter", &work.join("store"));
    let change = ("MAGPIE_UPGRADE_QUERIES_CHANGE", "1");
    let server = Waits::start(&work, "tenants", &[&["--tenants-dir", s(&root)], &TENANTS[..]].concat(), &[change]);
    assert_eq!(until_upgraded(server.http, "acme").0, 200);
    let log = server.stop();
    assert!(log.contains("magpie-server: WARNING: 1 delete of the write log of the store of tenant \"acme\" was NOT run") && log.contains("Send it again."), "{log}");
    let mut server = Waits::start(&work, "store", &["--dir", s(&work.join("store")), "--upgrade", "auto"], &[change]);
    server.until("the start message", |t| t.contains("(OTLP/gRPC"));
    let log = server.stop();
    assert!(log.contains("magpie-server: WARNING: 1 delete of the write log of the store was NOT run"), "{log}");
    std::fs::remove_dir_all(&work).unwrap();
}

/// Point 8 of the last review: with room for one open store, an upgrade does not take it: the other tenants answer.
#[test]
fn an_upgrade_never_takes_the_last_place_of_the_open_tenants() {
    if skipped("an_upgrade_never_takes_the_last_place_of_the_open_tenants") {
        return;
    }
    let work = scratch("places");
    let want = spans_of("v14-clean", &work);
    for max in ["1", "2"] {
        let root = work.join(format!("tenants-{max}"));
        old_store("v14-clean", &root.join("old"));
        new_store(&root.join("one"));
        new_store(&root.join("two"));
        let hold = Hold::at(&work, 3);
        let server = Waits::start(&work, "server", &[&["--tenants-dir", s(&root), "--max-open-tenants", max], &TENANTS[..]].concat(), &[hold.env()]);
        assert_eq!(answer_of(server.http, "old"), (503, "UPGRADE: the store of this tenant is being upgraded: send the request again later".to_string()));
        for _ in 0..2 {
            assert_eq!(answer_of(server.http, "one"), (200, "3".to_string()), "--max-open-tenants {max}");
            assert_eq!(answer_of(server.http, "two"), (200, "3".to_string()), "--max-open-tenants {max}");
        }
        hold.go();
        assert_eq!(until_upgraded(server.http, "old"), (200, want.to_string()));
        server.stop();
    }
    std::fs::remove_dir_all(&work).unwrap();
}

/// Point 2 of the last review: a kill right after the publish of an upgrade by itself leaves the old files. The next
/// open of that tenant removes them, whatever `--upgrade` says: nobody runs a finalize for an upgrade that he did
/// not start.
#[test]
fn the_old_files_of_a_killed_upgrade_of_a_tenant_go_at_its_next_open() {
    if skipped("the_old_files_of_a_killed_upgrade_of_a_tenant_go_at_its_next_open") {
        return;
    }
    let work = scratch("after-publish");
    let want = spans_of("v14-clean", &work);
    for auto in ["auto", "never"] {
        let root = work.join(format!("tenants-{auto}"));
        old_store("v14-clean", &root.join("acme"));
        // 13: the rename of the record, the publish.
        let server = Waits::start(&work, "killed", &[&["--tenants-dir", s(&root)], &TENANTS[..]].concat(), &[("MAGPIE_UPGRADE_ABORT_AT_STEP", "13")]);
        let _ = std::panic::catch_unwind(|| answer_of(server.http, "acme"));
        assert_eq!(server.ended().0.signal(), Some(SIGABRT));
        let old = upgrade(&work, "check", &["--check", "--dir", s(&root.join("acme"))]).json();
        assert!(old["needed"] == false && old["oldCopyBytes"].as_u64().unwrap() > 0, "{old}");
        let server = Waits::start(&work, "again", &["--tenants-dir", s(&root), "--auth", "trusted-header", "--upgrade", auto], &[]);
        assert_eq!(answer_of(server.http, "acme"), (200, want.to_string()));
        server.stop();
        let after = upgrade(&work, "check", &["--check", "--dir", s(&root.join("acme"))]).json();
        assert_eq!(after["oldCopyBytes"], 0, "--upgrade {auto}: {after}");
    }
    std::fs::remove_dir_all(&work).unwrap();
}

/// Point 10 of the last review: after a finalize that stopped in the middle, what each command says is true: no undo
/// is offered, and the finalize run again ends it.
#[test]
fn after_a_finalize_that_stopped_every_line_is_true() {
    if skipped("after_a_finalize_that_stopped_every_line_is_true") {
        return;
    }
    let work = scratch("half-finalize");
    for step in ["1", "2"] {
        let dir = work.join(format!("store-{step}"));
        old_store("v14-clean", &dir);
        assert!(upgrade(&work, "up", &["--dir", s(&dir)]).ok());
        let out = run(&work, "kill", &["upgrade", "--finalize", "--dir", s(&dir)], &[("MAGPIE_UPGRADE_ABORT_AT_STEP", step)]);
        assert_eq!(out.status.signal(), Some(SIGABRT), "{out:?}");
        let check = upgrade(&work, "check", &["--check", "--dir", s(&dir)]);
        assert!(check.ok() && !check.first().contains("--undo"), "step {step}: {check:?}");
        if step == "1" {
            assert!(check.json()["canUndo"] == false && check.first().contains("there is no undo any more"), "{check:?}");
        }
        let undo = upgrade(&work, "undo", &["--undo", "--dir", s(&dir)]);
        assert!(!undo.ok() && !undo.stderr.contains("to go back, run"), "step {step}: {undo:?}");
        let fin = upgrade(&work, "fin", &["--finalize", "--dir", s(&dir)]);
        assert!(fin.ok(), "step {step}: {fin:?}");
        let check = upgrade(&work, "check", &["--check", "--dir", s(&dir)]).json();
        assert_eq!(check["oldCopyBytes"], 0);
    }
    std::fs::remove_dir_all(&work).unwrap();
}

/// Point 10 again, with a finalize that FAILS (files that may not be removed): before the first file of the old copy is
/// gone the line says so and the undo is still there; after it the line says that there is no undo any more.
#[test]
fn a_failed_finalize_says_what_is_left_of_the_old_copy() {
    use std::os::unix::fs::PermissionsExt;
    let name = "a_failed_finalize_says_what_is_left_of_the_old_copy";
    if skipped(name) {
        return;
    }
    let work = scratch("failed-finalize");
    let mode = |dir: &Path, bits: u32| std::fs::set_permissions(dir, std::fs::Permissions::from_mode(bits)).unwrap();
    let probe = work.join("probe");
    std::fs::create_dir(&probe).unwrap();
    mode(&probe, 0o555);
    if std::fs::write(probe.join("x"), "").is_ok() {
        return eprintln!("SKIPPED {name}: this user may write everywhere (root)");
    }
    mode(&probe, 0o755);
    // The folder that may not change, and if the old copy is whole after the try.
    for (locked, whole) in [("", true), ("traces", false)] {
        let dir = work.join(format!("store-{whole}"));
        old_store("v14-clean", &dir);
        assert!(upgrade(&work, "up", &["--dir", s(&dir)]).ok());
        mode(&dir.join(locked), 0o555);
        let fin = upgrade(&work, "fin", &["--finalize", "--dir", s(&dir)]);
        mode(&dir.join(locked), 0o755);
        assert!(fin.status.code() == Some(1) && fin.first().contains("NOT finalized"), "{fin:?}");
        assert_eq!(fin.first().contains("Nothing of the old copy was removed"), whole, "{fin:?}");
        assert_eq!(fin.first().contains("there is no undo any more"), !whole, "{fin:?}");
        assert_eq!(upgrade(&work, "check", &["--check", "--dir", s(&dir)]).json()["canUndo"], whole);
        // The cause is gone: the same command ends it.
        let fin = upgrade(&work, "fin", &["--finalize", "--dir", s(&dir)]);
        assert!(fin.ok(), "{fin:?}");
        assert_eq!(upgrade(&work, "check", &["--check", "--dir", s(&dir)]).json()["oldCopyBytes"], 0);
    }
    std::fs::remove_dir_all(&work).unwrap();
}

/// The user and the group of every file and folder of a store.
fn owners(dir: &Path) -> BTreeMap<String, (u32, u32)> {
    use std::os::unix::fs::MetadataExt;
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(p) = todo.pop() {
        let m = std::fs::symlink_metadata(&p).unwrap();
        if m.is_dir() {
            todo.extend(std::fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
        }
        out.insert(p.strip_prefix(dir).unwrap().to_string_lossy().into_owned(), (m.uid(), m.gid()));
    }
    out
}

/// Point 9 of the last review: the server runs as a user of its own (the package: `magpie`; the image: 10001), and a
/// person runs the upgrade as root. Every file that it makes belongs to the owner of the store, also after `--undo`, so
/// the server of that user opens the store and writes to it. With no root the test takes a group of this user that is
/// not the first one (that the files can be given to with no right); a user with one group: SKIPPED.
#[test]
fn the_files_of_an_upgrade_belong_to_the_owner_of_the_store() {
    let name = "the_files_of_an_upgrade_belong_to_the_owner_of_the_store";
    if skipped(name) {
        return;
    }
    let id = |flag: &str| -> Vec<u32> { String::from_utf8(Command::new("id").arg(flag).output().unwrap().stdout).unwrap().split_whitespace().map(|n| n.parse().unwrap()).collect() };
    let (me, groups) = (id("-u")[0], id("-G"));
    let root = me == 0;
    let want = match groups.iter().find(|g| **g != id("-g")[0]) {
        _ if root => (54321, 54321),
        Some(g) => (me, *g),
        None => return eprintln!("SKIPPED {name}: it needs root, or a user with two groups"),
    };
    let work = scratch("owner");
    let dir = work.join("store");
    old_store("v14-tail-filter", &dir);
    let give = |p: &Path| {
        let who = format!("{}:{}", want.0, want.1);
        assert!(Command::new("chown").args(["-R", &who, s(p)]).status().unwrap().success());
    };
    give(&dir);
    if root {
        // The folder above, for the files of the server's own start.
        std::os::unix::fs::chown(&work, Some(want.0), Some(want.1)).unwrap();
    }
    // As the user of the server: it opens the store, says how many spans it has, and takes a write.
    let serves = |when: &str| {
        let mut cmd = Command::new(BIN);
        cmd.args(["--dir", s(&dir), "--no-ui"]).env("HOME", &work).current_dir("/");
        if root {
            std::os::unix::process::CommandExt::gid(std::os::unix::process::CommandExt::uid(&mut cmd, want.0), want.1);
        }
        let common::Started { child, http, err, .. } = common::start(cmd);
        let server = Server { child, http, err: Some(err) };
        let n = count(server.http, &[]);
        let (status, body) = req(server.http, &[], "POST", "/v1/traces", "{\"resourceSpans\":[{\"scopeSpans\":[{\"spans\":[{\"traceId\":\"0af7651916cd43dd8448eb211c80319c\",\"spanId\":\"b7ad6b7169203331\",\"name\":\"n\",\"startTimeUnixNano\":\"1765432100000000000\",\"endTimeUnixNano\":\"1765432101000000000\"}]}]}]}");
        assert_eq!(status, 200, "{when}: {body}");
        server.stop();
        if !root {
            // On Linux a new file has the first group of its process, not the group of its folder (macOS). With no
            // root the server cannot run in the other group, so its own new files are given to it here: the checks
            // below are about the files of the upgrade.
            give(&dir);
        }
        n
    };
    let right = |when: &str| {
        let wrong: Vec<_> = owners(&dir).into_iter().filter(|(_, o)| *o != want).collect();
        assert!(wrong.is_empty(), "{when}: these belong to another user or group than {want:?}: {wrong:?}");
    };
    let spans = spans_of("v14-tail-filter", &work);
    assert!(upgrade(&work, "up", &["--dir", s(&dir)]).ok());
    right("after the upgrade");
    let undo = upgrade(&work, "undo", &["--undo", "--dir", s(&dir)]);
    assert!(undo.ok(), "{undo:?}");
    right("after the undo");
    assert!(upgrade(&work, "again", &["--dir", s(&dir)]).ok());
    assert_eq!(serves("with the old copy"), spans);
    let done = upgrade(&work, "finalize", &["--finalize", "--dir", s(&dir)]);
    assert!(done.ok(), "{done:?}");
    right("after the finalize");
    assert_eq!(serves("after the finalize"), spans + 1);
    eprintln!("{name}: ran as {}", if root { "root, with a server of the user 54321" } else { "a user with two groups" });
    std::fs::remove_dir_all(&work).unwrap();
}
