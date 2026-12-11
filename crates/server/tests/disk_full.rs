//! A full disk (the user review of 2026-12-04, findings F2 and F3). The real binary on a small disk image
//! (`hdiutil`, so macOS only): the server must refuse writes with a clear answer, say so in its log and on
//! `/healthz`, keep reading, write again by itself when there is room, lose no accepted write, and start on a disk
//! that is full.
#![cfg(target_os = "macos")]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

mod common;

/// A disk image of `mb` megabytes, mounted. It goes when this is dropped. If the test process is ended before that,
/// a helper detaches the image after 15 minutes and ends (a mounted image stays until the next start of the Mac).
struct Disk {
    root: PathBuf,
    mnt: PathBuf,
    helper: Child,
}

fn hdiutil(args: &[&str]) {
    let out = Command::new("hdiutil").args(args).output().expect("hdiutil");
    assert!(out.status.success(), "hdiutil {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

impl Disk {
    fn new(tag: &str, mb: u32) -> Disk {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
        let root = std::env::temp_dir().join(format!("magpie-disk-full-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let (image, mnt) = (root.join("disk.dmg"), root.join("mnt"));
        std::fs::create_dir(&mnt).unwrap();
        hdiutil(&["create", "-size", &format!("{mb}m"), "-fs", "APFS", "-volname", "magpie-test", "-quiet", image.to_str().unwrap()]);
        hdiutil(&["attach", image.to_str().unwrap(), "-mountpoint", mnt.to_str().unwrap(), "-nobrowse", "-quiet"]);
        let helper = Command::new("sh")
            .args(["-c", "sleep 900; hdiutil detach \"$1\" -force -quiet", "sh", mnt.to_str().unwrap()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the helper");
        Disk { root, mnt, helper }
    }

    /// Bytes that a write can still take.
    fn free(&self) -> u64 {
        let out = Command::new("df").args(["-k", self.mnt.to_str().unwrap()]).output().expect("df");
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let line = text.lines().nth(1).unwrap_or_else(|| panic!("df: {text}"));
        line.split_whitespace().nth(3).and_then(|kb| kb.parse::<u64>().ok()).unwrap_or_else(|| panic!("df: {text}")) * 1024
    }

    /// A file of `bytes` bytes that are not all the same (the file system keeps every one of them).
    fn filler(&self, name: &str, bytes: usize) -> PathBuf {
        let p = self.mnt.join(name);
        let mut f = std::fs::File::create(&p).unwrap();
        let block: Vec<u8> = (0..65_536u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let mut left = bytes;
        while left > 0 {
            let n = left.min(block.len());
            f.write_all(&block[..n]).unwrap();
            left -= n;
        }
        f.sync_all().unwrap();
        p
    }

    /// Fills what is left of the disk with a file, down to the last block: as another program does that fills the
    /// volume. Returns the file.
    fn fill(&self, name: &str) -> PathBuf {
        let p = self.mnt.join(name);
        // No file can be made: the disk is full already.
        let Ok(mut f) = std::fs::File::create(&p) else { return p };
        let block: Vec<u8> = (0..65_536u32).map(|i| (i.wrapping_mul(2_246_822_519) >> 11) as u8).collect();
        for size in [65_536, 4_096, 512, 1] {
            while f.write_all(&block[..size]).is_ok() {}
        }
        let _ = f.sync_all();
        p
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        let _ = self.helper.kill(); // the helper of this value: it sleeps
        let _ = self.helper.wait();
        let _ = Command::new("hdiutil").args(["detach", self.mnt.to_str().unwrap(), "-force", "-quiet"]).status();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The server, on a store folder of the image. Ended (SIGINT, then waited for) when this is dropped.
struct Bin {
    child: Child,
    http: u16,
    /// What the server wrote to its log until it ended: read it with `stop`.
    err: Option<std::thread::JoinHandle<String>>,
}

impl Drop for Bin {
    fn drop(&mut self) {
        // Only a server that still runs gets the signal: the number of one that ended can be another process now.
        if let Ok(None) = self.child.try_wait() {
            let _ = Command::new("kill").args(["-INT", &self.child.id().to_string()]).status();
            let _ = self.child.wait();
        }
    }
}

impl Bin {
    fn start(store: &Path, extra: &[&str]) -> Bin {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
        cmd.args(["--dir", store.to_str().unwrap(), "--no-ui"]).args(extra);
        let common::Started { child, http, err, .. } = common::start(cmd);
        Bin { child, http, err: Some(err) }
    }

    /// Ends the server and gives its whole log.
    fn stop(mut self) -> String {
        let _ = Command::new("kill").args(["-INT", &self.child.id().to_string()]).status();
        let _ = self.child.wait();
        self.err.take().expect("the log").join().unwrap()
    }

    /// Ends the server at once (SIGKILL: no commit, no close) and gives its whole log.
    fn kill(mut self) -> String {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.err.take().expect("the log").join().unwrap()
    }
}

/// One request on a new connection. The status and the body.
fn http(port: u16, method: &str, path: &str, body: &str) -> (u16, String) {
    http_as(port, None, method, path, body)
}

/// `http` for a tenant (`x-magpie-tenant`).
fn http_as(port: u16, tenant: Option<&str>, method: &str, path: &str, body: &str) -> (u16, String) {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).expect("the server");
    s.set_read_timeout(Some(Duration::from_secs(120))).unwrap();
    let tenant = tenant.map_or(String::new(), |t| format!("x-magpie-tenant: {t}\r\n"));
    let head = format!("{method} {path} HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\n{tenant}content-type: application/json\r\ncontent-length: {}\r\n\r\n", body.len());
    s.write_all(head.as_bytes()).and_then(|()| s.write_all(body.as_bytes())).expect("the request");
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    let status = text.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or_else(|| panic!("{method} {path}: no answer: {text:?}"));
    (status, text.split_once("\r\n\r\n").map_or(String::new(), |(_, b)| b.to_string()))
}

/// An OTLP/JSON export of one span, the only span of trace `n`, with a prompt of about `bytes` bytes: made-up words
/// that do not repeat (so the store cannot keep them small), and the word `needle<n>`.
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
        r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{{"traceId":"{n:032x}","spanId":"{n:016x}","name":"chat gpt-4o","kind":3,"startTimeUnixNano":"{}","endTimeUnixNano":"{}","attributes":[{{"key":"gen_ai.operation.name","value":{{"stringValue":"chat"}}}},{{"key":"gen_ai.prompt","value":{{"stringValue":"{prompt}"}}}}]}}]}}]}}]}}"#,
        1_764_000_000_000_000_000u64 + u64::from(n) * 1_000_000,
        1_764_000_000_100_000_000u64 + u64::from(n) * 1_000_000
    )
}

fn count(port: u16) -> (u16, String) {
    http(port, "POST", "/v1/count", r#"{"filter":{}}"#)
}

fn counted(port: u16) -> u64 {
    let (status, body) = count(port);
    assert_eq!(status, 200, "{body}");
    serde_json::from_str::<serde_json::Value>(&body).unwrap()["count"].as_u64().unwrap()
}

/// Sends spans of 256 KB, numbers `from..`, until one is refused. Returns the number of the first refused one, with
/// its status and body.
fn write_until_refused(port: u16, from: u32) -> (u32, u16, String) {
    for n in from..from + 400 {
        let (status, body) = http(port, "POST", "/v1/traces", &export(n, 256 << 10));
        if status != 200 {
            return (n, status, body);
        }
    }
    panic!("400 spans of 256 KB were accepted: the disk did not get full");
}

/// Waits until `ok` holds, for at most `secs`. Returns how long it took, or None.
fn within(secs: u64, mut ok: impl FnMut() -> bool) -> Option<Duration> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        if ok() {
            return Some(start.elapsed());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    None
}

/// F2 of the user review. The disk gets full while the server writes; then the operator frees space. The server
/// must write again BY ITSELF (no restart), `/healthz` must not say `ok` while writes are refused, the log must
/// say that writes are refused and that they are taken again, queries must answer the whole time, and every span
/// that was accepted must be there. (Before: every later write was a `503` until a restart, `/healthz` said `ok`,
/// and the log had no line.)
#[test]
fn a_full_disk_refuses_writes_and_the_server_writes_again_when_there_is_room() {
    let disk = Disk::new("f2", 40);
    let filler = disk.filler("filler", 14 << 20);
    let bin = Bin::start(&disk.mnt.join("store"), &[]);
    assert_eq!(http(bin.http, "GET", "/healthz", "").0, 200, "a server with room is healthy");
    let (refused, status, body) = write_until_refused(bin.http, 1);
    let accepted = u64::from(refused - 1);
    assert_eq!(status, 503, "the first refused write: {body}");
    // While writes are refused: queries answer, and the health check does not say ok.
    let (status, body) = count(bin.http);
    assert_eq!(status, 200, "a query on a full disk: {body}");
    let (health, body) = http(bin.http, "GET", "/healthz", "");
    assert_ne!(health, 200, "/healthz says {body:?} while every write is refused");
    // The operator frees space. The server must take a write again with no restart.
    std::fs::remove_file(&filler).unwrap();
    let free = disk.free();
    let mut last = (0, String::new());
    let back = within(90, || {
        last = http(bin.http, "POST", "/v1/traces", &export(100_000, 2_000));
        last.0 == 200
    });
    assert!(back.is_some(), "{free} bytes are free again, and after 90 s a small write is still refused: {} {}", last.0, last.1);
    assert_eq!(within(30, || http(bin.http, "GET", "/healthz", "").0 == 200).map(|_| ()), Some(()), "/healthz after the server writes again");
    // Every accepted span is there (a commit comes within the commit interval).
    let mut got = 0;
    assert!(within(30, || {
        got = counted(bin.http);
        got == accepted + 1
    })
    .is_some(), "{accepted} spans were accepted before the disk was full and 1 after: the store has {got}");
    let log = bin.stop();
    let lines: Vec<&str> = log.lines().filter(|l| !l.contains("OTLP/HTTP and query API on")).collect();
    assert!(lines.iter().any(|l| l.contains("refuse")), "the log has no line that says that writes are refused:\n{log}");
    assert!(lines.iter().any(|l| l.contains("again")), "the log has no line that says that writes are taken again:\n{log}");
}

/// F3 of the user review. The disk is full to the last block (another program filled the rest), and the server is
/// stopped and started. It must START: answer queries with every span of the last commit, say on `/healthz` and in
/// its log that it cannot write, and write again by itself when there is room, with every accepted span. (Before:
/// "cannot open store ...: io: No space left on device", and no server.)
#[test]
fn a_server_starts_on_a_full_disk_reads_and_writes_again_when_there_is_room() {
    let disk = Disk::new("f3", 40);
    let filler = disk.filler("filler", 14 << 20);
    let store = disk.mnt.join("store");
    let bin = Bin::start(&store, &[]);
    let (refused, status, body) = write_until_refused(bin.http, 1);
    let accepted = u64::from(refused - 1);
    assert_eq!(status, 503, "the first refused write: {body}");
    drop(bin.stop());
    let rest = disk.fill("rest"); // another program takes what is left
    // The start on the full disk.
    let bin = try_start(&store, &[]).unwrap_or_else(|log| panic!("the server did not start on the full disk: {log}"));
    let on_disk = counted(bin.http);
    assert!(on_disk <= accepted, "the store has {on_disk} spans, {accepted} were accepted");
    assert_ne!(http(bin.http, "GET", "/healthz", "").0, 200, "/healthz of a server that cannot write");
    let (status, body) = http(bin.http, "POST", "/v1/traces", &export(100_000, 2_000));
    assert_eq!(status, 503, "a write on the full disk: {body}");
    // Room again: the two fillers go. The server must write again with no restart, and hold every accepted span.
    let _ = std::fs::remove_file(&rest);
    std::fs::remove_file(&filler).unwrap();
    let mut last = (0, String::new());
    let back = within(90, || {
        last = http(bin.http, "POST", "/v1/traces", &export(100_001, 2_000));
        last.0 == 200
    });
    assert!(back.is_some(), "{} bytes are free again, and after 90 s a small write is still refused: {} {}", disk.free(), last.0, last.1);
    let mut got = 0;
    assert!(within(30, || {
        got = counted(bin.http);
        got == accepted + 1
    })
    .is_some(), "{accepted} spans were accepted before the disk was full and 1 after: the store has {got}");
    let log = bin.stop();
    assert!(log.lines().any(|l| l.contains("refused")), "the log does not say that writes are refused:\n{log}");
}

/// Starts the server on `store` and waits for its start line, or gives its log when it ends first.
fn try_start(store: &Path, extra: &[&str]) -> Result<Bin, String> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
    cmd.args(["--dir", store.to_str().unwrap(), "--no-ui", "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"]).args(extra).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut err = std::io::BufReader::new(child.stderr.take().unwrap());
    let reader = std::thread::spawn(move || {
        use std::io::BufRead;
        let (mut all, mut line) = (String::new(), String::new());
        while err.read_line(&mut line).unwrap_or(0) > 0 {
            if let Some(ports) = common::ports(&line) {
                let _ = tx.send(ports);
            }
            all.push_str(&line);
            line.clear();
        }
        all
    });
    match rx.recv_timeout(Duration::from_secs(60)) {
        Ok((port, _)) => Ok(Bin { child, http: port, err: Some(reader) }),
        Err(_) => {
            let _ = child.kill();
            let status = child.wait();
            Err(format!("({status:?}) {}", reader.join().unwrap()))
        }
    }
}

/// The hard case: the reserve is off (`--min-free-mb 0`), so the disk gets full in the middle of a write and the
/// writer of the store fails. The server must say so (`/healthz`, the log), answer queries, and open the store
/// again BY ITSELF when there is room: then every accepted span is there, also those that no commit held when the
/// writer failed. (Before: a failed writer stayed failed until a person restarted the server.)
#[test]
fn a_writer_that_failed_on_a_full_disk_is_opened_again_by_the_server() {
    // An image of 96 MB with 70 MB taken: the store gets full with about 13 MB of accepted writes in its log, and
    // with the filler gone the open has the room to apply them again (about two times their bytes).
    let disk = Disk::new("hard", 96);
    let (filler, small) = (disk.filler("filler", 67 << 20), disk.filler("small", 3 << 20));
    let bin = Bin::start(&disk.mnt.join("store"), &["--min-free-mb", "0"]);
    let (refused, status, body) = write_until_refused(bin.http, 1);
    let accepted = u64::from(refused - 1);
    // The disk itself refuses (an append to the log, or a thread of the index that could not write): the writer fails.
    assert!(status == 503 && !body.contains("DISK_FULL"), "with no reserve the disk itself refuses: {status} {body}");
    assert_eq!(count(bin.http).0, 200, "a query while the writer is failed");
    let (health, text) = http(bin.http, "GET", "/healthz", "");
    assert_eq!((health, text.as_str()), (503, "writes are refused: the store cannot write\n"));
    let (status, body) = http(bin.http, "POST", "/v1/traces", &export(100_000, 2_000));
    assert_eq!(status, 503, "a write while the disk is full: {body}");
    // A little room (3 MB), less than the open needs: it must apply the accepted writes of the log again. The
    // server must NOT close the failed store for a try that cannot work: the store still answers queries from its
    // last commit, and closed it would answer nothing.
    std::fs::remove_file(&small).unwrap();
    std::thread::sleep(Duration::from_secs(4)); // four looks of the server
    assert_eq!(count(bin.http).0, 200, "a query with a little room: the failed store must stay open");
    assert_eq!(http(bin.http, "GET", "/healthz", ""), (503, "writes are refused: the store cannot write\n".to_string()));
    assert_eq!(http(bin.http, "POST", "/v1/traces", &export(100_000, 2_000)).0, 503);
    std::fs::remove_file(&filler).unwrap();
    let mut last = (0, String::new());
    let back = within(90, || {
        last = http(bin.http, "POST", "/v1/traces", &export(100_001, 2_000));
        last.0 == 200
    });
    assert!(back.is_some(), "{} bytes are free again, and after 90 s a small write is still refused: {} {}", disk.free(), last.0, last.1);
    let mut got = 0;
    assert!(within(30, || {
        got = counted(bin.http);
        got == accepted + 1
    })
    .is_some(), "{accepted} spans were accepted before the writer failed and 1 after: the store has {got}");
    assert_eq!(within(30, || http(bin.http, "GET", "/healthz", "").0 == 200).map(|_| ()), Some(()), "/healthz after the server writes again");
    let log = bin.stop();
    assert!(log.contains("the store cannot write") && log.contains("writes are taken again"), "the log must say that the store cannot write, and that it writes again:\n{log}");
}

/// F3 in its hard form: the writer failed on a full disk (no reserve), the server is stopped, and it is started
/// while the disk is still full. The open for writing cannot work: it must apply the accepted writes of the log
/// again, and that needs room. The server must start all the same, READ-ONLY: queries answer, `/healthz` and the log
/// say that it cannot write, a write is a `503` that says why. With room it opens the store for writing by itself,
/// and every accepted span is there. (Before: "cannot open store", and no server.)
#[test]
fn a_server_whose_store_cannot_open_for_writing_starts_read_only_and_recovers() {
    let disk = Disk::new("hard-start", 96);
    let filler = disk.filler("filler", 70 << 20);
    let store = disk.mnt.join("store");
    let bin = Bin::start(&store, &["--min-free-mb", "0"]);
    let (refused, status, body) = write_until_refused(bin.http, 1);
    let accepted = u64::from(refused - 1);
    assert!(status == 503 && !body.contains("DISK_FULL"), "with no reserve the disk itself refuses: {status} {body}");
    drop(bin.stop());
    // The disk is as the store filled it (the review: 624 KB free). No other file takes the last blocks: with not
    // one block free a store that stopped between its two commits opens in no way, also not read-only (the
    // repair must write a little); the server then starts with no store and says so (the README, "A full disk").
    let free_at_the_start = disk.free();
    let bin = try_start(&store, &["--min-free-mb", "0"]).unwrap_or_else(|log| panic!("the server did not start on the full disk ({free_at_the_start} bytes free): {log}"));
    let on_disk = counted(bin.http);
    assert!(on_disk <= accepted, "the last commit has {on_disk} spans, {accepted} were accepted");
    assert_eq!(http(bin.http, "GET", "/healthz", ""), (503, "writes are refused: the store cannot write\n".to_string()));
    let (status, body) = http(bin.http, "POST", "/v1/traces", &export(100_000, 2_000));
    assert!(status == 503 && body.contains("the store cannot write"), "a write on a store that is held read-only: {status} {body}");
    std::fs::remove_file(&filler).unwrap();
    let mut last = (0, String::new());
    let back = within(90, || {
        last = http(bin.http, "POST", "/v1/traces", &export(100_001, 2_000));
        last.0 == 200
    });
    assert!(back.is_some(), "{} bytes are free again, and after 90 s a small write is still refused: {} {}", disk.free(), last.0, last.1);
    let mut got = 0;
    assert!(within(30, || {
        got = counted(bin.http);
        got == accepted + 1
    })
    .is_some(), "{accepted} spans were accepted before the disk was full and 1 after: the store has {got}");
    let log = bin.stop();
    assert!(log.contains("The server starts read-only") && log.contains("writes are taken again"), "{log}");
}

/// A kill at the bad moment, with the reserve (the default): the server is killed (SIGKILL: no commit, no close)
/// while its disk is nearly full and it refuses writes. The accepted spans that no commit held are in its log. The
/// next start, on the disk as the kill left it, must be a start for writing with EVERY span that was answered `200`:
/// the reserve is the room in which the open applies the log again and commits.
#[test]
fn a_server_killed_while_its_disk_is_nearly_full_starts_with_every_accepted_span() {
    let disk = Disk::new("kill", 40);
    let filler = disk.filler("filler", 14 << 20);
    let store = disk.mnt.join("store");
    let bin = Bin::start(&store, &[]);
    let (refused, status, body) = write_until_refused(bin.http, 1);
    let accepted = u64::from(refused - 1);
    assert!(status == 503 && body.contains("DISK_FULL"), "the first refused write: {status} {body}");
    drop(bin.kill());
    let free = disk.free();
    let bin = try_start(&store, &[]).unwrap_or_else(|log| panic!("the server did not start after the kill ({free} bytes free): {log}"));
    assert_eq!(counted(bin.http), accepted, "the spans that were answered 200 before the kill ({free} bytes free at the start)");
    std::fs::remove_file(&filler).unwrap();
    let mut last = (0, String::new());
    let back = within(90, || {
        last = http(bin.http, "POST", "/v1/traces", &export(100_000, 2_000));
        last.0 == 200
    });
    assert!(back.is_some(), "{} bytes are free again, and after 90 s a small write is still refused: {} {}", disk.free(), last.0, last.1);
    assert!(within(30, || counted(bin.http) == accepted + 1).is_some(), "{accepted} spans before the kill and 1 after");
    drop(bin.stop());
}

/// Two kills at bad moments in the hard case (no reserve). The first: right after the writer failed on the full
/// disk, when a part of a record can be in the log and files of a commit that did not end are on the disk. The
/// server must start on the full disk and answer queries. The second: at some moment in the 2.5 s after there is
/// room again, while the server opens the store for writing by itself (before, in or after that open: the moment
/// is another one in each run, and what must hold is the same). The start after it has EVERY span that was
/// answered `200`: a recovery writes nothing of its own to the disk, so a kill in it is a kill of a server that
/// starts.
#[test]
fn a_server_killed_after_its_writer_failed_and_killed_again_while_it_recovers_loses_no_accepted_span() {
    let disk = Disk::new("kill-hard", 96);
    let filler = disk.filler("filler", 70 << 20);
    let store = disk.mnt.join("store");
    let bin = Bin::start(&store, &["--min-free-mb", "0"]);
    let (refused, status, body) = write_until_refused(bin.http, 1);
    let accepted = u64::from(refused - 1);
    assert!(status == 503 && !body.contains("DISK_FULL"), "with no reserve the disk itself refuses: {status} {body}");
    drop(bin.kill());
    let free = disk.free();
    let bin = try_start(&store, &["--min-free-mb", "0"]).unwrap_or_else(|log| panic!("the server did not start on the full disk after the kill ({free} bytes free): {log}"));
    let on_disk = counted(bin.http);
    assert!(on_disk <= accepted, "the store has {on_disk} spans, {accepted} were accepted");
    // Room again, and a kill while the server recovers.
    std::fs::remove_file(&filler).unwrap();
    let wait = u64::from(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos() % 2_500);
    std::thread::sleep(Duration::from_millis(wait));
    let log = bin.kill();
    println!("{accepted} accepted; {free} bytes free at the start on the full disk, {on_disk} spans in it; the second kill {wait} ms after there was room; the log until then:\n{log}");
    let bin = try_start(&store, &["--min-free-mb", "0"]).unwrap_or_else(|log| panic!("the server did not start after the second kill: {log}"));
    assert_eq!(counted(bin.http), accepted, "the spans that were answered 200 before the first kill");
    assert_eq!(http(bin.http, "POST", "/v1/traces", &export(100_000, 2_000)).0, 200, "a write after the start with room");
    assert!(within(30, || counted(bin.http) == accepted + 1).is_some(), "{accepted} spans before the kills and 1 after");
    assert_eq!(http(bin.http, "GET", "/healthz", "").0, 200);
    drop(bin.stop());
}

/// What makes room on a full disk works on a full disk: with the reserve (the default), a server whose disk is full
/// still takes a delete and a purge, they give space back, and then it takes spans again. And with `--retention` the
/// server makes that room by itself. (Before: a delete and a purge on a full disk were a `503` too.)
#[test]
fn a_delete_and_a_purge_make_room_on_a_full_disk() {
    let disk = Disk::new("room", 40);
    let bin = Bin::start(&disk.mnt.join("store"), &[]);
    let (refused, status, first_refusal) = write_until_refused(bin.http, 1);
    assert_eq!(status, 503, "{first_refusal}");
    let accepted = u64::from(refused - 1);
    assert!(accepted >= 10, "only {accepted} spans fit");
    // The older half of the traces goes: a delete by ids, then the purge.
    let ids: Vec<String> = (1..=accepted / 2).map(|n| format!("\"{n:032x}\"")).collect();
    let (status, body) = http(bin.http, "POST", "/v1/traces/delete", &format!("{{\"traceIds\":[{}]}}", ids.join(",")));
    assert!(status == 200 && body.contains(&format!("\"tracesDeleted\":{}", accepted / 2)), "a delete on the full disk: {status} {body}");
    let (status, body) = http(bin.http, "POST", "/v1/purge", "");
    assert!(status == 200 && body.contains("\"segmentsWithDeleted\":0"), "a purge on the full disk: {status} {body}");
    let mut last = (0, String::new());
    let back = within(60, || {
        last = http(bin.http, "POST", "/v1/traces", &export(100_000, 256 << 10));
        last.0 == 200
    });
    assert!(back.is_some(), "after the delete and the purge {} bytes are free, and a span of 256 KB is still refused: {} {}", disk.free(), last.0, last.1);
    let mut got = 0;
    assert!(within(30, || {
        got = counted(bin.http);
        got == accepted - accepted / 2 + 1
    })
    .is_some(), "the store has {got} spans, {} are expected", accepted - accepted / 2 + 1);
    // How it stayed alive: the reserve refused the write before the disk did.
    assert!(first_refusal.contains("DISK_FULL"), "{first_refusal}");
    drop(bin.stop());
}

/// Tenants, the hard case (no reserve): the writer of a tenant's store fails on the full disk. The tenant's queries
/// answer, `/healthz` says that a store cannot write, and with room the store is opened again at the tenant's next
/// request, with every accepted span. Another tenant, whose store was not open, writes as soon as there is room.
#[test]
fn a_tenant_whose_writer_failed_on_a_full_disk_writes_again_when_there_is_room() {
    let disk = Disk::new("tenants", 96);
    let filler = disk.filler("filler", 70 << 20);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
    cmd.args(["--tenants-dir", disk.mnt.join("tenants").to_str().unwrap(), "--auth", "trusted-header", "--no-ui", "--min-free-mb", "0"]);
    let common::Started { child, http: port, err, .. } = common::start(cmd);
    let bin = Bin { child, http: port, err: Some(err) };
    let acme = Some("acme");
    let mut accepted = 0u64;
    let (status, body) = loop {
        let (status, body) = http_as(port, acme, "POST", "/v1/traces", &export(accepted as u32 + 1, 256 << 10));
        if status != 200 {
            break (status, body);
        }
        accepted += 1;
        assert!(accepted < 400, "400 spans of 256 KB were accepted: the disk did not get full");
    };
    // The disk itself refuses (an append to the log, or a thread of the index that could not write): the writer fails.
    assert!(status == 503 && !body.contains("DISK_FULL"), "with no reserve the disk itself refuses: {status} {body}");
    assert_eq!(http_as(port, acme, "POST", "/v1/count", r#"{"filter":{}}"#).0, 200, "a query of the tenant while its writer is failed");
    assert_eq!(http(port, "GET", "/healthz", ""), (503, "writes are refused: the store cannot write\n".to_string()));
    std::fs::remove_file(&filler).unwrap();
    let mut last = (0, String::new());
    let back = within(90, || {
        last = http_as(port, acme, "POST", "/v1/traces", &export(100_000, 2_000));
        last.0 == 200
    });
    assert!(back.is_some(), "{} bytes are free again, and after 90 s a small write of the tenant is still refused: {} {}", disk.free(), last.0, last.1);
    let count_of = |tenant| {
        let (status, body) = http_as(port, tenant, "POST", "/v1/count", r#"{"filter":{}}"#);
        assert_eq!(status, 200, "{body}");
        serde_json::from_str::<serde_json::Value>(&body).unwrap()["count"].as_u64().unwrap()
    };
    let mut got = 0;
    assert!(within(30, || {
        got = count_of(acme);
        got == accepted + 1
    })
    .is_some(), "{accepted} spans of the tenant were accepted before its writer failed and 1 after: its store has {got}");
    assert_eq!(http_as(port, Some("globex"), "POST", "/v1/traces", &export(1, 2_000)).0, 200, "another tenant");
    assert_eq!(within(30, || http(port, "GET", "/healthz", "").0 == 200).map(|_| ()), Some(()), "/healthz after the stores write again");
    let log = bin.stop();
    assert!(log.contains("the store's writer failed earlier") && log.contains("it is open for writing again: its writes are taken again"), "{log}");
}

/// A store that does not open for ANOTHER reason than room still stops the start, with its error: here a second
/// server on a folder that a first server has open. It must not start read-only next to it (the fall-back to
/// read-only is for a disk with no room only).
#[test]
fn a_store_that_does_not_open_for_another_reason_still_stops_the_start() {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
    let root = std::env::temp_dir().join(format!("magpie-disk-full-second-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let store = root.join("store");
    let first = Bin::start(&store, &[]);
    assert_eq!(http(first.http, "GET", "/healthz", ""), (200, "ok\n".to_string()));
    let second = try_start(&store, &[]);
    let log = match second {
        Ok(bin) => panic!("a second server started on the store of the first one: {}", bin.stop()),
        Err(log) => log,
    };
    assert!(log.contains("cannot open store") && log.contains("another writer has this store open"), "{log}");
    drop(first.stop());
    std::fs::remove_dir_all(root).unwrap();
}

/// `magpie-server backup` (ANU-114) onto a volume with too little room for the copy, while the server runs: it ends
/// with exit 1 and a `DISK_FULL` message before it copies a byte, leaves no folder, and the server reads and writes
/// on. (A volume that fills while the copy runs: `crates/core/tests/backup.rs`, module `disk`.)
#[test]
fn a_backup_onto_a_volume_with_too_little_room_fails_and_the_server_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    let srv = Bin::start(&store, &["--durability", "os"]);
    for n in 1..=100 {
        let (status, body) = http(srv.http, "POST", "/v1/traces", &export(n, 256 << 10));
        assert_eq!(status, 200, "{body}");
    }
    within(60, || counted(srv.http) == 100).expect("the commit of 100 traces");
    let disk = Disk::new("backup", 20);
    let to = disk.mnt.join("copy");
    let (o, e) = (dir.path().join("backup.out"), dir.path().join("backup.err"));
    let status = Command::new(env!("CARGO_BIN_EXE_magpie-server"))
        .args(["backup", "--dir", store.to_str().unwrap(), "--to", to.to_str().unwrap()])
        .stdout(std::fs::File::create(&o).unwrap())
        .stderr(std::fs::File::create(&e).unwrap())
        .status()
        .unwrap();
    let err = std::fs::read_to_string(&e).unwrap();
    assert_eq!(status.code(), Some(1), "{err}");
    assert!(err.contains("DISK_FULL: the backup needs") && err.contains("the store was not changed"), "{err}");
    assert!(!to.exists(), "the refused backup left a folder");
    let (status, body) = http(srv.http, "POST", "/v1/traces", &export(101, 1_000));
    assert_eq!(status, 200, "{body}");
    within(60, || counted(srv.http) == 101).expect("the write after the refused backup");
    srv.stop();
}
