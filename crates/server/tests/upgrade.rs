//! `magpie-server upgrade` and `--upgrade auto` (ANU-118, gate C) through the real binary.
//!
//! A real upgrade needs a store of an older format. In the normal build there is none (the oldest format that
//! this build upgrades is its own), so the tests of a real upgrade run in the build with the test feature of the
//! engine, where the release fixtures of format 14 (`testdata/stores/v14-*`, made by the code of the tag v0.1.0)
//! are the old stores:
//!
//!     cargo test --release -p magpie-server --features magpiedb/test-next-format \
//!         --target-dir target/test-feature-test-next-format --test upgrade
//!
//! In the normal build those tests print SKIPPED (not a pass), and the others run.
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
/// The build has the test format: the fixtures of format 14 need an upgrade.
const NEXT: bool = magpiedb::testing::NEXT_FORMAT;

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn skipped(name: &str) -> bool {
    if !NEXT {
        eprintln!("SKIPPED {name}: this build has no older format to upgrade from. Run it with --features magpiedb/test-next-format (the command is at the top of tests/upgrade.rs)");
    }
    !NEXT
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
    assert_eq!((&j["needed"], &j["from"], &j["to"], &j["kind"], &j["generation"], &j["enoughRoom"]), (&json!(true), &json!(14), &json!(15), &json!("rebuild"), &json!(1), &json!(true)), "{j}");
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
    assert_eq!((&j["needed"], &j["from"], &j["generation"], &j["oldCopyBytes"]), (&json!(false), &json!(15), &json!(2), &json!(0)), "{j}");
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
    assert_eq!((&j["action"], &j["from"], &j["to"], &j["kind"], &j["generation"]), (&json!("upgrade"), &json!(14), &json!(15), &json!("rebuild"), &json!(2)), "{j}");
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
            assert_eq!(j["from"], 15, "step {step}: {j}");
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
    assert_eq!((&one["needed"], &one["from"], &one["generation"]), (&json!(false), &json!(15), &json!(2)), "{one}");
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
        assert!(log.contains(&format!("the store of tenant {id:?} is upgraded to format version 15")), "{log}");
    }
    // No old copy.
    let j = upgrade(&work, "check", &["--check", "--tenants-dir", &r]).json();
    assert!(j["needUpgrade"] == 0 && j["tenants"].as_array().unwrap().iter().all(|t| t["oldCopyBytes"] == 0), "{j}");
    std::fs::remove_dir_all(&work).unwrap();
}
