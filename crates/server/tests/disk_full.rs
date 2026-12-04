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
        let mut f = std::fs::File::create(&p).unwrap();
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
        let _ = Command::new("kill").args(["-INT", &self.child.id().to_string()]).status();
        let _ = self.child.wait();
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
}

/// One request on a new connection. The status and the body.
fn http(port: u16, method: &str, path: &str, body: &str) -> (u16, String) {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).expect("the server");
    s.set_read_timeout(Some(Duration::from_secs(120))).unwrap();
    let head = format!("{method} {path} HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n", body.len());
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
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_magpie-server"));
    cmd.args(["--dir", store.to_str().unwrap(), "--no-ui", "--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"]).stdout(Stdio::null()).stderr(Stdio::piped());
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
    let Ok((port, _)) = rx.recv_timeout(Duration::from_secs(60)) else {
        let _ = child.kill();
        let status = child.wait();
        panic!("the server did not start on the full disk ({status:?}): {}", reader.join().unwrap());
    };
    let bin = Bin { child, http: port, err: Some(reader) };
    let on_disk = counted(bin.http);
    assert!(on_disk <= accepted, "the store has {on_disk} spans, {accepted} were accepted");
    assert_ne!(http(bin.http, "GET", "/healthz", "").0, 200, "/healthz of a server that cannot write");
    let (status, body) = http(bin.http, "POST", "/v1/traces", &export(100_000, 2_000));
    assert_eq!(status, 503, "a write on the full disk: {body}");
    // Room again: the two fillers go. The server must write again with no restart, and hold every accepted span.
    std::fs::remove_file(&rest).unwrap();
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
    assert!(log.lines().any(|l| l.contains("cannot write")), "the log does not say that the store cannot write:\n{log}");
}
