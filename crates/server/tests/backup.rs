//! `magpie-server backup` (ANU-114) through the real binary, while a server runs on the store and a client sends
//! OTLP: the copy is the store at one commit (a prefix of the accepted writes, with the same answers), it opens with
//! `magpie-server --dir <copy>` and with the library (also read-only), a backup stopped or killed at any moment
//! leaves the live store as it was and no copy that opens, and a tenants folder is copied tenant by tenant.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

mod common;

const BIN: &str = env!("CARGO_BIN_EXE_magpie-server");
const MARK: &str = "backup-unfinished";
/// The signal of `std::process::abort` (the step hook), on Linux and macOS.
const SIGABRT: i32 = 6;

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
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

    /// Ends the server as a person does, and gives its log.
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
        // Only a server that still runs: the number of one that ended can be another process now.
        if let Ok(None) = self.child.try_wait() {
            let _ = Command::new("kill").args(["-INT", &self.child.id().to_string()]).status();
            let _ = self.child.wait();
        }
    }
}

/// A command of the binary that ends by itself: its status and output (in files, never pipes: docs/agents/lessons.md,
/// the hang in `Command::output()`).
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
}

/// Starts the binary with `args` and `envs`; output into files of `dir` named after `tag`.
fn spawn(dir: &Path, tag: &str, args: &[&str], envs: &[(&str, &str)]) -> (Child, PathBuf, PathBuf) {
    let (o, e) = (dir.join(format!("{tag}.out")), dir.join(format!("{tag}.err")));
    let child = Command::new(BIN)
        .args(args)
        .envs(envs.iter().copied())
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(&o).unwrap())
        .stderr(std::fs::File::create(&e).unwrap())
        .spawn()
        .expect("magpie-server");
    (child, o, e)
}

fn finish(mut child: Child, o: &Path, e: &Path, secs: u64) -> Out {
    let end = Instant::now() + Duration::from_secs(secs);
    let status = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st;
        }
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            panic!("still running after {secs} s: {}", std::fs::read_to_string(e).unwrap_or_default());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    Out { status, stdout: std::fs::read_to_string(o).unwrap_or_default(), stderr: std::fs::read_to_string(e).unwrap_or_default() }
}

fn run(dir: &Path, tag: &str, args: &[&str], envs: &[(&str, &str)]) -> Out {
    let (child, o, e) = spawn(dir, tag, args, envs);
    finish(child, &o, &e, 300)
}

/// A server that must not start with `flags`: its output.
fn refused_start(dir: &Path, tag: &str, flags: &[&str]) -> Out {
    let args = [flags, &["--no-ui", "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"]].concat();
    let out = run(dir, tag, &args, &[]);
    assert!(!out.ok(), "a server started on {flags:?}: {out:?}");
    out
}

/// A new API key with `rights`: the line of the key file, and the key.
fn keygen(dir: &Path, rights: &str) -> (String, String) {
    let out = run(dir, "keygen", &["keygen", "--rights", rights], &[]);
    assert!(out.ok(), "{out:?}");
    (out.stdout.clone(), out.stderr.trim().lines().last().unwrap().to_owned())
}

type Headers = Vec<(String, String)>;

/// One request on a new connection: the status and the body.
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

fn post(port: u16, h: &[(String, String)], path: &str, body: Value) -> Value {
    let (status, text) = req(port, h, "POST", path, &body.to_string());
    assert_eq!(status, 200, "POST {path}: {text}");
    serde_json::from_str(&text).unwrap()
}

fn count(port: u16, h: &[(String, String)]) -> u64 {
    post(port, h, "/v1/count", json!({"filter": {}}))["count"].as_u64().unwrap()
}

fn with_word(port: u16, h: &[(String, String)], word: &str) -> u64 {
    post(port, h, "/v1/count", json!({"filter": {"text": {"words": word}}}))["count"].as_u64().unwrap()
}

fn id(n: u32) -> String {
    format!("{n:032x}")
}

/// The trace ids of the store, oldest first (trace `n` starts after trace `n - 1`).
fn ids(port: u16, h: &[(String, String)]) -> Vec<String> {
    let r = post(port, h, "/v1/traces/find", json!({"sort": "oldest", "limit": 10_000}));
    assert!(r["count"].as_u64().unwrap() < 10_000, "too many traces for one page");
    r["traces"].as_array().unwrap().iter().map(|t| t["traceId"].as_str().unwrap().to_owned()).collect()
}

fn trace(port: u16, h: &[(String, String)], n: u32) -> (u16, String) {
    req(port, h, "GET", &format!("/v1/traces/{}", id(n)), "")
}

/// An OTLP/JSON export of one span, the only span of trace `n`, with a prompt of about `bytes` bytes: the word
/// `needle<n>` and made-up words that do not repeat.
fn export(n: u32, bytes: usize) -> String {
    let mut prompt = format!("needle{n}");
    let mut x = n.wrapping_mul(2_654_435_761) | 1;
    while prompt.len() < bytes {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        prompt.push_str(&format!(" w{x:08x}"));
    }
    format!(
        r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{{"traceId":"{}","spanId":"{n:016x}","name":"chat gpt-4o","kind":3,"startTimeUnixNano":"{}","endTimeUnixNano":"{}","attributes":[{{"key":"gen_ai.operation.name","value":{{"stringValue":"chat"}}}},{{"key":"gen_ai.prompt","value":{{"stringValue":"{prompt}"}}}}]}}]}}]}}]}}"#,
        id(n),
        1_764_000_000_000_000_000u64 + u64::from(n) * 1_000_000,
        1_764_000_000_100_000_000u64 + u64::from(n) * 1_000_000
    )
}

/// A client that sends traces `from..` one request after the other until it is stopped. `last`: the newest trace
/// the server accepted (every one before it was accepted too).
struct Writer {
    stop: Arc<AtomicBool>,
    last: Arc<AtomicU32>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    fn start(port: u16, headers: Headers, from: u32, bytes: usize) -> Writer {
        let (stop, last) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU32::new(from - 1)));
        let (st, la) = (stop.clone(), last.clone());
        let thread = std::thread::spawn(move || {
            let mut n = from;
            while !st.load(SeqCst) {
                let (status, body) = req(port, &headers, "POST", "/v1/traces", &export(n, bytes));
                assert_eq!(status, 200, "trace {n}: {body}");
                assert!(!body.contains("rejected"), "trace {n}: {body}");
                la.store(n, SeqCst);
                n += 1;
                assert!(n < from + 9_000, "the client wrote 9,000 traces: the test waits for something that does not come");
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        Writer { stop, last, thread: Some(thread) }
    }

    fn last(&self) -> u32 {
        self.last.load(SeqCst)
    }

    /// Waits until the server accepted trace `n`.
    fn wait_for(&self, n: u32) {
        let end = Instant::now() + Duration::from_secs(120);
        while self.last() < n {
            assert!(!self.thread.as_ref().unwrap().is_finished(), "the client stopped");
            assert!(Instant::now() < end, "trace {n} was not accepted in 120 s (last {})", self.last());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Stops the client: the newest accepted trace.
    fn stop(mut self) -> u32 {
        self.stop.store(true, SeqCst);
        self.thread.take().unwrap().join().expect("the client failed");
        self.last()
    }
}

/// Waits until `ok` holds (120 s at most).
fn wait(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(120);
    while !ok() {
        assert!(Instant::now() < end, "{what}: not in 120 s");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn open(dir: &Path, read_only: bool) -> magpiedb::Result<magpiedb::Store> {
    magpiedb::Store::open(dir, magpiedb::Options { read_only, durability: magpiedb::Durability::Os, ..Default::default() })
}

/// The store at `dir` holds exactly traces 1..=n, one span each.
fn holds_traces_up_to(dir: &Path, n: u32) {
    let st = open(dir, true).unwrap();
    assert_eq!((st.span_count(), st.trace_count()), (u64::from(n), u64::from(n)), "{}", dir.display());
    for k in [1, n.div_ceil(2), n] {
        let spans = st.get_trace(&id(k)).unwrap();
        assert!(spans.len() == 1 && spans[0].input.contains(&format!("needle{k} ")), "trace {k} of {}", dir.display());
    }
    assert!(st.get_trace(&id(n + 1)).unwrap().is_empty(), "trace {} is in {}", n + 1, dir.display());
}

/// The backup runs while a client sends OTLP to a server with `--auth keys` (the backup gets no key: it reads the
/// folder). The copy is the store at one commit: the traces 1..=k of the client, nothing after, each with the
/// answer of the live server. It opens with the library (read-only) and with `magpie-server --dir <copy>`, as a
/// store of its own that takes writes. The live store keeps every accepted trace.
#[test]
fn a_backup_while_a_client_sends_otlp_answers_as_the_store_did_at_its_commit() {
    let dir = tempfile::tempdir().unwrap();
    let (live, copy, keys) = (dir.path().join("live"), dir.path().join("copy"), dir.path().join("keys.jsonl"));
    let (line, key) = keygen(dir.path(), "read,write");
    std::fs::write(&keys, line).unwrap();
    let a = Server::start(&["--dir", s(&live), "--durability", "os", "--auth", "keys", "--keys-file", s(&keys)]);
    let auth: Headers = vec![("authorization".into(), format!("Bearer {key}"))];
    let w = Writer::start(a.http, auth.clone(), 1, 2_000);
    wait("100 traces committed", || count(a.http, &auth) >= 100);

    let out = run(dir.path(), "backup", &["backup", "--dir", s(&live), "--to", s(&copy)], &[]);
    let at_end = w.last();
    assert!(out.ok(), "{out:?}");
    let r = out.json();
    let k = u32::try_from(r["spans"].as_u64().unwrap()).unwrap();
    // The client goes on after the backup.
    w.wait_for(at_end + 50);
    let last = w.stop();
    // A query reads the last commit: the live server commits on after the backup.
    wait("the commit of every accepted trace", || count(a.http, &auth) == u64::from(last));
    assert_eq!(r["traces"].as_u64(), Some(u64::from(k)), "{r}");
    assert!(k >= 100 && k <= at_end, "the copy has {k} traces; the server had accepted {at_end} at the end of the backup");
    assert!(r["walSeq"].as_u64().unwrap() >= u64::from(k) && r["files"].as_u64().unwrap() > 0 && r["bytes"].as_u64().unwrap() > 0, "{r}");
    assert!(!copy.join(MARK).exists() && !live.join(MARK).exists());

    // The library opens the copy read-only.
    holds_traces_up_to(&copy, k);
    // A server on the copy (no key: loopback) answers as the live one did for every trace of the copy.
    let b = Server::start(&["--dir", s(&copy), "--durability", "os"]);
    assert_eq!(count(b.http, &[]), u64::from(k));
    assert_eq!(ids(b.http, &[]), (1..=k).map(id).collect::<Vec<_>>(), "the copy is not traces 1..={k}");
    for n in [1, k / 3, k / 2, k] {
        let (on_copy, on_live) = (trace(b.http, &[], n), trace(a.http, &auth, n));
        assert_eq!(on_copy.0, 200);
        assert_eq!(on_copy, on_live, "trace {n}");
    }
    assert_eq!((with_word(b.http, &[], &format!("needle{k}")), with_word(b.http, &[], &format!("needle{}", k + 1))), (1, 0));
    assert_eq!(with_word(a.http, &auth, &format!("needle{}", k + 1)), 1);
    // A store of its own: it takes writes.
    let (status, body) = req(b.http, &[], "POST", "/v1/traces", &export(50_000, 100));
    assert_eq!(status, 200, "{body}");
    wait("the write to the copy", || count(b.http, &[]) == u64::from(k) + 1);
    b.stop();

    // The live store has every accepted trace.
    a.stop();
    holds_traces_up_to(&live, last);
}

/// A backup that stops at a step (an abort: no clean-up, as a kill) while the server takes writes: the folder of
/// the copy keeps its mark, no server and no library open takes it (writer or read-only), a backup into it is
/// refused, and the live server answers and writes on. A backup into a new folder then works.
#[test]
fn a_backup_stopped_in_the_middle_leaves_the_store_and_no_copy_that_opens() {
    let dir = tempfile::tempdir().unwrap();
    let live = dir.path().join("live");
    let a = Server::start(&["--dir", s(&live), "--durability", "os"]);
    let w = Writer::start(a.http, vec![], 1, 20_000);
    wait("50 traces committed", || count(a.http, &[]) >= 50);
    // Step 1 is the look at the commit, 2 the folder, 3 the mark, then one step per file.
    for step in ["3", "4", "6"] {
        let copy = dir.path().join(format!("copy-{step}"));
        let out = run(dir.path(), &format!("abort-{step}"), &["backup", "--dir", s(&live), "--to", s(&copy)], &[("MAGPIE_BACKUP_ABORT_AT_STEP", step)]);
        assert_eq!(out.status.signal(), Some(SIGABRT), "{out:?}");
        assert!(copy.join(MARK).exists(), "step {step}: no mark");
        let o = refused_start(dir.path(), &format!("start-{step}"), &["--dir", s(&copy)]);
        assert!(o.stderr.contains("a backup into this folder did not finish"), "step {step}: {o:?}");
        for read_only in [true, false] {
            let e = open(&copy, read_only).err().expect("the library opened a copy that did not finish").to_string();
            assert!(e.contains("did not finish"), "{e}");
        }
        let again = run(dir.path(), &format!("again-{step}"), &["backup", "--dir", s(&live), "--to", s(&copy)], &[]);
        assert!(again.status.code() == Some(1) && again.stderr.contains("holds a backup that did not finish"), "{again:?}");
        // The live server answers and takes writes.
        let (status, body) = req(a.http, &[], "GET", "/healthz", "");
        assert_eq!(status, 200, "{body}");
        let n = w.last();
        w.wait_for(n + 5);
        assert!(!live.join(MARK).exists());
    }
    let whole = dir.path().join("whole");
    let out = run(dir.path(), "whole", &["backup", "--dir", s(&live), "--to", s(&whole)], &[]);
    assert!(out.ok(), "{out:?}");
    let k = u32::try_from(out.json()["spans"].as_u64().unwrap()).unwrap();
    let last = w.stop();
    a.stop();
    holds_traces_up_to(&whole, k);
    holds_traces_up_to(&live, last);
}

/// A backup killed (SIGKILL) at moments spread over its run, while the server takes writes. After each kill the
/// folder of the copy is absent or empty, or holds the mark (and no open takes it), or is a whole store at one
/// commit; never files that open as a store and are not one. At least one kill must come in the middle (the
/// mark is there), or the test proves nothing: every second kill waits for the mark first. The live store keeps every accepted trace.
#[test]
fn a_backup_killed_at_any_moment_leaves_no_copy_that_looks_whole() {
    let dir = tempfile::tempdir().unwrap();
    let live = dir.path().join("live");
    let a = Server::start(&["--dir", s(&live), "--durability", "os"]);
    // Some megabytes first, so that a copy takes some time; then small writes go on during the kills.
    // 300 and no more: with a client that sent until 300 were COMMITTED the store had 498 MB on a busy machine, and the
    // stop of the server at the end waited minutes for a merge of them.
    let big = Writer::start(a.http, vec![], 1, 64 << 10);
    big.wait_for(300);
    let from = big.stop() + 1;
    wait("300 big traces committed", || count(a.http, &[]) >= 300);
    let w = Writer::start(a.http, vec![], from, 500);

    // Waits for the mark of the copy (the backup makes it before its first file), or for the end of the backup.
    let until_marked = |child: &mut Child, copy: &Path| {
        while !copy.join(MARK).exists() && child.try_wait().unwrap().is_none() {
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    // A whole run has two parts: what comes before the mark (the start, and the wait for a whole commit: seconds on a
    // busy machine, and no two runs wait the same time), and the copy.
    let (t0, timed) = (Instant::now(), dir.path().join("timed"));
    let (mut child, o, e) = spawn(dir.path(), "timed", &["backup", "--dir", s(&live), "--to", s(&timed)], &[]);
    until_marked(&mut child, &timed);
    let before = t0.elapsed();
    let out = finish(child, &o, &e, 900);
    let copying = t0.elapsed() - before;
    assert!(out.ok(), "{out:?}");
    let mut kinds: BTreeMap<&str, u32> = BTreeMap::new();
    for i in 0..40u32 {
        let copy = dir.path().join(format!("kill-{i}"));
        let (mut child, o, e) = spawn(dir.path(), &format!("kill-{i}"), &["backup", "--dir", s(&live), "--to", s(&copy)], &[]);
        // Every second kill is counted from the mark, spread over the copy; the others from the start, spread over the
        // part before the copy. Counted from the start alone, 40 of 40 kills hit the wait and none the copy (ANU-136).
        let at = i / 2 % 5;
        if i % 2 == 1 {
            until_marked(&mut child, &copy);
            std::thread::sleep(copying * at / 5);
        } else {
            std::thread::sleep(before * (at + 1) / 5);
        }
        let killed = child.try_wait().unwrap().is_none();
        if killed {
            child.kill().unwrap(); // SIGKILL, by the PID of the child this test started
        }
        let out = finish(child, &o, &e, 120);
        let kind = if out.ok() {
            let n = u32::try_from(out.json()["spans"].as_u64().unwrap()).unwrap();
            holds_traces_up_to(&copy, n);
            "finished"
        } else {
            assert!(killed && out.status.signal() == Some(9), "the backup failed by itself: {out:?}");
            let names: Vec<_> = std::fs::read_dir(&copy).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
            if names.is_empty() {
                "nothing"
            } else if copy.join(MARK).exists() {
                for read_only in [true, false] {
                    let e = open(&copy, read_only).err().expect("a store opened on a killed copy").to_string();
                    assert!(e.contains("did not finish"), "{e}");
                }
                "marked"
            } else {
                // Killed after the mark went (the copy and its record are flushed by then), before its check.
                let n = u32::try_from(open(&copy, true).unwrap().span_count()).unwrap();
                holds_traces_up_to(&copy, n);
                "whole"
            }
        };
        *kinds.entry(kind).or_default() += 1;
        let _ = std::fs::remove_dir_all(&copy);
        if i >= 9 && kinds.get("marked").copied().unwrap_or(0) >= 3 {
            break;
        }
    }
    assert!(kinds.get("marked").copied().unwrap_or(0) >= 1, "no kill came in the middle of a backup ({before:?} to the mark, then {copying:?}): {kinds:?}");
    let (status, _) = req(a.http, &[], "GET", "/healthz", "");
    assert_eq!(status, 200);
    let last = w.stop();
    a.stop();
    assert!(!live.join(MARK).exists());
    holds_traces_up_to(&live, last);
}

/// ANU-136. The server of a store is between the two commits of one commit for 12 s (a busy machine; here the store is
/// open in this process, and its writer is held there). The command waits, says on stderr why, and copies that commit.
/// Before, it gave up after 10 s: no backup. A folder whose writer was killed there (no process holds it) is refused at
/// once, with the way out.
#[test]
fn a_backup_waits_for_a_busy_server_and_not_for_a_dead_one() {
    let dir = tempfile::tempdir().unwrap();
    let (live, dead) = (dir.path().join("live"), dir.path().join("dead"));
    let hold = Arc::new(magpiedb::testing::Hold::default());
    let st = Arc::new(magpiedb::Store::open(&live, magpiedb::Options { durability: magpiedb::Durability::Os, commit_interval: None, ..Default::default() }).unwrap());
    let write = |n: u32| st.write(vec![magpiedb::Span::new(&id(n), "s1", "agent_run", 1_700_000_000_000 + i64::from(n))]).unwrap();
    write(1);
    st.commit().unwrap();
    write(2);
    magpiedb::testing::hold_between_commits(&st, hold.clone());
    let commit = {
        let st = st.clone();
        std::thread::spawn(move || st.commit())
    };
    let t0 = Instant::now();
    while !hold.waiting.load(SeqCst) {
        // Not for ever: a writer that waits keeps its store, and this test, from ending.
        assert!(t0.elapsed() < Duration::from_secs(120) && !commit.is_finished(), "the writer did not come to the hold");
        std::thread::sleep(Duration::from_millis(1));
    }
    // What a writer that was killed here leaves: the same files, and no process that has them.
    copy_dir(&live, &dead);

    let (child, o, e) = spawn(dir.path(), "busy", &["backup", "--dir", s(&live), "--to", s(&dir.path().join("copy"))], &[]);
    let gone = run(dir.path(), "dead", &["backup", "--dir", s(&dead), "--to", s(&dir.path().join("dead-copy"))], &[]);
    std::thread::sleep(Duration::from_secs(12));
    let said = std::fs::read_to_string(&e).unwrap();
    hold.release.store(true, SeqCst);
    let out = finish(child, &o, &e, 900);
    commit.join().unwrap().unwrap();
    assert!(out.ok() && out.json()["spans"] == 2, "{out:?}");
    assert!(said.contains("between the two commits") && said.contains("waits") && said.lines().count() == 1, "one line in 12 s: {said:?}");
    assert!(gone.status.code() == Some(1) && gone.stderr.contains("no writer runs") && gone.stderr.contains("Open the store for writing once"), "{gone:?}");
    assert!(!dir.path().join("dead-copy").exists());
}

/// Every file of a folder of the store into another folder (a file that is gone at its copy is passed over).
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let t = to.join(e.file_name());
        match e.file_type().unwrap().is_dir() {
            true => copy_dir(&e.path(), &t),
            false => drop(std::fs::copy(e.path(), &t)),
        }
    }
}

/// A tenants folder (`--tenants-dir`, here with `--auth trusted-header`): every tenant into `<to>/<tenant>`, the
/// folder's mark gone at the end, and a server on the copy answers per tenant as the live one. One tenant with
/// `--tenant`. A tenant that cannot be copied: the others are, the answer names it, the mark stays, and a server
/// does not start on that folder as `--tenants-dir`. A copy inside the tenants folder is refused.
#[test]
fn a_backup_of_a_tenants_folder_copies_every_tenant() {
    let dir = tempfile::tempdir().unwrap();
    let (root, to) = (dir.path().join("tenants"), dir.path().join("to"));
    let a = Server::start(&["--tenants-dir", s(&root), "--auth", "trusted-header", "--durability", "os"]);
    let h = |t: &str| -> Headers { vec![("x-magpie-tenant".into(), t.into())] };
    for (t, n) in [("acme", 30), ("beta", 20)] {
        for k in 1..=n {
            let (status, body) = req(a.http, &h(t), "POST", "/v1/traces", &export(k, 300));
            assert_eq!(status, 200, "{body}");
        }
        // A query reads the last commit: when it has every trace, the commit on disk has them.
        wait("the commit of the tenant", || count(a.http, &h(t)) == u64::from(n));
    }
    // Not tenants: an empty folder of a valid id (no store yet), a name that is no id, a file.
    std::fs::create_dir(root.join("gamma")).unwrap();
    std::fs::create_dir(root.join("Not-An-Id")).unwrap();
    std::fs::write(root.join("notes.txt"), b"x").unwrap();

    let out = run(dir.path(), "tenants", &["backup", "--tenants-dir", s(&root), "--to", s(&to)], &[]);
    assert!(out.ok(), "{out:?}");
    let r = out.json();
    let got: Vec<(String, u64)> = r["tenants"].as_array().unwrap().iter().map(|t| (t["tenant"].as_str().unwrap().to_owned(), t["spans"].as_u64().unwrap())).collect();
    assert_eq!(got, [("acme".to_owned(), 30), ("beta".to_owned(), 20)], "{r}");
    assert_eq!(r["noStore"], json!(["gamma"]), "{r}");
    assert_eq!(r["failed"], json!([]), "{r}");
    assert!(!to.join(MARK).exists());
    let mut names: Vec<String> = std::fs::read_dir(&to).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["acme", "beta"]);

    // A server on the copy answers per tenant as the live one.
    let b = Server::start(&["--tenants-dir", s(&to), "--auth", "trusted-header", "--durability", "os"]);
    for t in ["acme", "beta"] {
        assert_eq!(ids(b.http, &h(t)), ids(a.http, &h(t)), "tenant {t}");
        assert_eq!(trace(b.http, &h(t), 7), trace(a.http, &h(t), 7), "tenant {t}");
    }
    b.stop();

    // One tenant: a store of its own.
    let one = dir.path().join("one");
    let out = run(dir.path(), "one", &["backup", "--tenants-dir", s(&root), "--tenant", "beta", "--to", s(&one)], &[]);
    assert!(out.ok() && out.json()["spans"] == 20, "{out:?}");
    holds_traces_up_to(&one, 20);

    // A copy inside the tenants folder would be a tenant of the server.
    let inside = run(dir.path(), "inside", &["backup", "--tenants-dir", s(&root), "--to", s(&root.join("bk"))], &[]);
    assert!(inside.status.code() == Some(1) && inside.stderr.contains("inside the tenants folder"), "{inside:?}");
    assert!(!root.join("bk").exists());

    // A tenant folder that is not a store (files and no record): the others are copied, the mark stays.
    std::fs::create_dir(root.join("zeta")).unwrap();
    std::fs::write(root.join("zeta").join("junk"), b"x").unwrap();
    let part = dir.path().join("part");
    let out = run(dir.path(), "part", &["backup", "--tenants-dir", s(&root), "--to", s(&part)], &[]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let r = out.json();
    assert_eq!(r["failed"][0]["tenant"], "zeta", "{r}");
    assert!(r["failed"][0]["error"].as_str().unwrap().contains("no store.json"), "{r}");
    assert!(out.stderr.contains("1 of 4 tenants were not copied") && out.stderr.contains(MARK), "{out:?}");
    assert!(part.join(MARK).exists());
    holds_traces_up_to(&part.join("acme"), 30);
    let o = refused_start(dir.path(), "part-start", &["--tenants-dir", s(&part), "--auth", "trusted-header"]);
    assert!(o.stderr.contains("a backup of tenants into this folder did not finish"), "{o:?}");
    assert!(part.join(MARK).exists() && !part.join("zeta").exists());
    // A backup into it is refused.
    let again = run(dir.path(), "part-again", &["backup", "--tenants-dir", s(&root), "--to", s(&part)], &[]);
    assert!(again.status.code() == Some(1) && again.stderr.contains("holds a backup that did not finish"), "{again:?}");
    a.stop();
}

/// The flags: help, a missing `--to`, a store that is not there, a copy into the store.
#[test]
fn the_flags_of_backup() {
    let dir = tempfile::tempdir().unwrap();
    let help = run(dir.path(), "help", &["backup", "--help"], &[]);
    assert!(help.ok() && help.stdout.contains("usage: magpie-server backup"), "{help:?}");
    let no_to = run(dir.path(), "no-to", &["backup", "--dir", s(dir.path())], &[]);
    assert!(no_to.status.code() == Some(2) && no_to.stderr.contains("--to <new folder> is required"), "{no_to:?}");
    let none = run(dir.path(), "none", &["backup", "--dir", s(&dir.path().join("nothing")), "--to", s(&dir.path().join("c"))], &[]);
    assert!(none.status.code() == Some(1) && none.stderr.contains("no store at"), "{none:?}");
    assert!(!dir.path().join("c").exists());
    let st = dir.path().join("st");
    open(&st, false).unwrap().close().unwrap();
    let into = run(dir.path(), "into", &["backup", "--dir", s(&st), "--to", s(&st.join("bk"))], &[]);
    assert!(into.status.code() == Some(1) && into.stderr.contains("inside"), "{into:?}");
    assert!(!st.join("bk").exists());
}

/// The reserve of the store's volume: `--min-free-mb` as the server's. A backup on the volume of the store that
/// would leave less free than that is refused before its first byte, with `DISK_FULL` (no folder).
#[test]
fn a_backup_keeps_the_reserve_that_it_is_given() {
    let dir = tempfile::tempdir().unwrap();
    let st = dir.path().join("st");
    let w = open(&st, false).unwrap();
    w.write(vec![magpiedb::Span::new("t1", "s1", "agent_run", 1_700_000_000_000)]).unwrap();
    w.close().unwrap();
    let c = dir.path().join("c");
    let big = run(dir.path(), "big", &["backup", "--dir", s(&st), "--to", s(&c), "--min-free-mb", "999999999"], &[]);
    assert!(big.status.code() == Some(1) && big.stderr.contains("DISK_FULL") && big.stderr.contains("--min-free-mb"), "{big:?}");
    assert!(!c.exists());
    let bad = run(dir.path(), "bad", &["backup", "--dir", s(&st), "--to", s(&c), "--min-free-mb", "x"], &[]);
    assert!(bad.status.code() == Some(2) && bad.stderr.contains("--min-free-mb"), "{bad:?}");
    let ok = run(dir.path(), "ok", &["backup", "--dir", s(&st), "--to", s(&c), "--min-free-mb", "0"], &[]);
    assert!(ok.ok() && ok.json()["spans"] == 1, "{ok:?}");
}

/// One tenant into a folder inside the tenants folder would be a new tenant of the server, with the traces of
/// another: refused, as for every tenant.
#[test]
fn one_tenant_is_not_copied_into_the_tenants_folder() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("tenants");
    let w = open(&root.join("acme"), false).unwrap();
    w.write(vec![magpiedb::Span::new("t1", "s1", "agent_run", 1_700_000_000_000)]).unwrap();
    w.close().unwrap();
    let inside = run(dir.path(), "inside", &["backup", "--tenants-dir", s(&root), "--tenant", "acme", "--to", s(&root.join("bk"))], &[]);
    assert!(inside.status.code() == Some(1) && inside.stderr.contains("inside the tenants folder"), "{inside:?}");
    assert!(!root.join("bk").exists());
}

/// The backup holds every file of the commit open at once (a merge may delete them during the copy). A store of
/// more files than the soft limit of open files of the shell: the command raises its soft limit to the hard one.
#[test]
fn a_backup_of_more_files_than_the_soft_limit_of_open_files() {
    let dir = tempfile::tempdir().unwrap();
    let st = dir.path().join("st");
    let w = magpiedb::Store::open(&st, magpiedb::Options { durability: magpiedb::Durability::Os, commit_interval: None, ..Default::default() }).unwrap();
    for i in 0..6 {
        let mut sp = magpiedb::Span::new(&format!("t{i}"), "s1", "agent_run", 1_700_000_000_000 + i);
        sp.input = format!("words of span {i}");
        w.write(vec![sp]).unwrap();
        w.commit().unwrap();
    }
    w.close().unwrap();
    let c = dir.path().join("c");
    let (o, e) = (dir.path().join("lim.out"), dir.path().join("lim.err"));
    let child = Command::new("sh")
        .args(["-c", "ulimit -S -n 24 && exec \"$0\" \"$@\"", BIN, "backup", "--dir", s(&st), "--to", s(&c)])
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(&o).unwrap())
        .stderr(std::fs::File::create(&e).unwrap())
        .spawn()
        .unwrap();
    let out = finish(child, &o, &e, 120);
    assert!(out.ok(), "{out:?}");
    let r = out.json();
    assert!(r["files"].as_u64().unwrap() > 24 && r["spans"] == 6, "{r}");
}
