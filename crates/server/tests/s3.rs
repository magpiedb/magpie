//! `magpie-server --s3` against a local MinIO (ANU-67, docs/S3.md, README "S3"). The tests start the MinIO and the
//! servers as processes, one test after another (but `MOSTLY_WAITING`), and talk to them over HTTP as a client does.
//!
//! ```sh
//! MINIO_BIN=<path to the minio binary> cargo test --release -p magpie-server --test s3 [-- <part of a test name>] [--skip <part of a test name>]
//! ```
//!
//! Without a MinIO binary (`MINIO_BIN`, or `minio` on the PATH) every test prints SKIPPED: that is not a pass.
//! `S3_TESTS=require` makes that an error. How to get the binary: README "S3", "The tests".
//!
//! **Another S3 service (Amazon S3 too)**: `S3_TEST_BUCKET=<bucket>` runs the same tests against a bucket that is
//! there already, and starts no MinIO. Keys and region: the usual AWS variables, as the server reads them (this
//! file sets none then, and prints none). `S3_TEST_ENDPOINT=<url>`: a service that is not AWS. Every store of the
//! run is under one new prefix (`S3_TEST_PREFIX`, or `magpie-s3-tests-<time>-<pid>`), and the run deletes what is
//! under it at its end. `S3_TEST_TIME_SCALE=<n>` (default 4 there, 1 on the local MinIO): every lease, grace time
//! and wait of the tests is n times longer, for a service that is far away. The fault tests (the last group of
//! `TESTS`) put a proxy between the server and the service: they need a plain `http://` endpoint, and print
//! NOT RUN without one (that is not a pass either). The script of a whole run on a real bucket:
//! `scripts/s3-real-run.sh`.
//!
//! `S3_TEST_BEFORE_CLAIM=ok`: every `prepare` of this process that has no check of its own gets a check before the
//! claim that says `Ok` (ANU-130); the run must pass as without it, and prints how often the check was asked.
//!
//! `S3_CRASH_KILLS=<n>` (default 20): how often `crash_loop` kills the writer. `S3_CRASH_RESULT=<file>`: where it
//! writes its counts; `S3_COLD_RESULT=<file>`: where `cold_queries_count_requests` writes its counts (the files in
//! `results/` are made this way).
//!
//! **The upgrade of a store in a bucket** (`s3/upgrade.rs`, ANU-118): an old server, its readers and the new server on
//! one bucket. These tests need a build with the test format, and a server of format 14 next to it: the normal build,
//! or the server of the release 0.2.1 (`gh release download v0.2.1`, check its SHA-256):
//!
//! ```sh
//! cargo build --release -p magpie-server
//! MAGPIE_OLD_BIN=$PWD/target/release/magpie-server MINIO_BIN=<minio> S3_TESTS=require cargo test --release -p magpie-server \
//!     --features magpiedb/test-next-format --target-dir target/test-feature-test-next-format --test s3 -- upgrade
//! ```
//!
//! **Packs** (`s3/packs.rs`, ANU-157) need the test format too, and no older server: `-- pack_` with the same feature.
//!
//! Without the two they print NOT RUN. `S3_UPGRADE_KILLS=<n>` (default 40): the kills of `upgrade_killed_at_any_moment`.
//! `MAGPIE_OLD_BIN` may be the server of a release (0.2.1, from its GitHub release) or of the normal build: a delete
//! takes one log record in 0.2.1 and two since D699. The run asks the older server once which it is (ANU-153), and
//! counts the writes of each server by the rule of its own build.
//!
//! MinIO on localhost says nothing about real S3: these tests check the rules of the code, not a real bucket.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use magpie_s3::{Bucket, InBucket, NotInBucket};
use magpie_s3_fault::{Fault, Proxy, Rule, RuleId};
use serde_json::{json, Value};

/// Fixed test values, clearly not real keys. The MinIO of the tests is on 127.0.0.1 and lives for one run.
const USER: &str = "magpie-test-user";
const PASS: &str = "magpie-test-not-a-secret";
const BUCKET: &str = "magpie-test";
const T0: u64 = 1_764_000_000_000_000_000;

type Res<T> = Result<T, String>;

macro_rules! ensure {
    ($cond:expr, $($msg:tt)+) => {
        if !$cond {
            return Err(format!($($msg)+));
        }
    };
}

/// The upgrade in place of a store in a bucket (ANU-118, gate S).
#[path = "s3/upgrade.rs"]
mod upgrade;
/// A folder that follows the bucket, and the full copy of a reader (ANU-145).
#[path = "s3/sync.rs"]
mod sync;
#[path = "s3/copy.rs"]
mod copy;
/// A server that answers a write when it is in the bucket (`--s3-ack bucket`).
#[path = "s3/ack.rs"]
mod ack;
/// The tight packs of a store in a bucket (ANU-157, gate 9b).
#[path = "s3/packs.rs"]
#[allow(dead_code)] // the look into every file is the one of the core's tests
mod packs;
/// A disk that really fills.
#[cfg(target_os = "macos")]
#[path = "../../core/tests/shared/disk_image.rs"]
#[allow(dead_code)]
mod disk_image;

// ---------- processes ----------

/// The port in MinIO's line "API: http://127.0.0.1:PORT" (MinIO RELEASE.2025-10-15 with `--address 127.0.0.1:0`
/// names the port it bound there).
fn minio_port(line: &str) -> Option<u16> {
    let url = line.split_once("API: ")?.1.split_whitespace().next()?;
    url.strip_prefix("http://")?.parse::<std::net::SocketAddr>().ok().map(|a| a.port()).filter(|&p| p != 0)
}

/// How many times longer every lease, grace time and wait of the tests is (`S3_TEST_TIME_SCALE`): 1 on the local
/// MinIO, more for a service that is far away.
static SCALE: AtomicU64 = AtomicU64::new(1);

fn scale() -> u64 {
    SCALE.load(Relaxed)
}

/// A wait of the tests, in the time of the service they run against.
fn pause(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms * scale()));
}

/// A time span of a flag (`100ms`, `4s`, `1h`), `scale()` times longer.
fn scaled(flag_value: &str) -> String {
    let digits = flag_value.chars().take_while(char::is_ascii_digit).count();
    match flag_value[..digits].parse::<u64>() {
        Ok(n) if scale() != 1 => format!("{}{}", n * scale(), &flag_value[digits..]),
        _ => flag_value.to_string(),
    }
}

/// The flags of the server whose value is a time span that the tests choose.
const TIME_FLAGS: [&str; 5] = ["--s3-upload-interval", "--s3-lease", "--s3-gc-grace", "--s3-gc-interval", "--s3-refresh"];

fn wait_for(what: &str, secs: u64, mut ok: impl FnMut() -> Res<bool>) -> Res<()> {
    let secs = secs * scale();
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        if ok()? {
            return Ok(());
        }
        ensure!(Instant::now() < end, "waited {secs} s for: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct Env {
    /// The S3 service. None: AWS, by the region of the environment.
    endpoint: Option<String>,
    bucket: String,
    /// Every store of the run is under this: empty on the MinIO of the tests, `<a new prefix>/` on a bucket that
    /// was there before.
    root: String,
    work: PathBuf,
    /// The MinIO that this run started. None: a bucket that was there before (`S3_TEST_BUCKET`).
    minio: Option<Child>,
    /// A bug planted in the servers (`tests/s3-planted.sh`, a build with the feature `planted-bugs`). The servers
    /// get it; this process, which reads the bucket to check them, does not.
    planted: Option<String>,
}

impl Drop for Env {
    fn drop(&mut self) {
        if let Some(minio) = &mut self.minio {
            let _ = minio.kill();
            let _ = minio.wait();
        }
        let _ = std::fs::remove_dir_all(&self.work);
    }
}

/// A new folder for the stores, caches and logs of this run. Its name is random: a folder that an earlier run
/// left is never taken, and never deleted.
fn work_dir() -> Res<PathBuf> {
    use std::hash::{BuildHasher, Hasher};
    let random = std::collections::hash_map::RandomState::new().build_hasher().finish();
    let work = std::env::temp_dir().join(format!("magpie-s3-tests-{}-{random:016x}", std::process::id()));
    std::fs::create_dir(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    Ok(work)
}

fn find_minio() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MINIO_BIN") {
        return Some(PathBuf::from(p)).filter(|p| p.is_file());
    }
    std::env::var_os("PATH").and_then(|path| std::env::split_paths(&path).map(|d| d.join("minio")).find(|p| p.is_file()))
}

impl Env {
    fn start(minio: &Path, planted: Option<String>) -> Res<Env> {
        let work = work_dir()?;
        // A folder in the data folder is a bucket: no request needed to make one.
        std::fs::create_dir_all(work.join("minio").join(BUCKET)).map_err(|e| e.to_string())?;
        let log = std::fs::File::create(work.join("minio.log")).map_err(|e| e.to_string())?;
        // MinIO chooses its port and names it in its log: no port chosen here can be taken first (`common`).
        let child = Command::new(minio)
            .args(["server", "--address", "127.0.0.1:0"])
            .arg(work.join("minio"))
            .envs([("MINIO_ROOT_USER", USER), ("MINIO_ROOT_PASSWORD", PASS), ("MINIO_BROWSER", "off")])
            .stdout(log.try_clone().map_err(|e| e.to_string())?)
            .stderr(log)
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", minio.display()))?;
        let mut env = Env { endpoint: None, bucket: BUCKET.into(), root: String::new(), work, minio: Some(child), planted };
        let mut port = 0;
        wait_for("MinIO to name its port", 30, || {
            let log = std::fs::read_to_string(env.work.join("minio.log")).unwrap_or_default();
            if let Some(p) = log.lines().find_map(minio_port) {
                port = p;
                return Ok(true);
            }
            match env.minio.as_mut().map(Child::try_wait) {
                Some(Ok(Some(status))) => Err(format!("MinIO ended ({status}): {log}")),
                _ => Ok(false),
            }
        })
        .map_err(|e| format!("{e}: {}", std::fs::read_to_string(env.work.join("minio.log")).unwrap_or_default()))?;
        env.endpoint = Some(format!("http://127.0.0.1:{port}"));
        wait_for("MinIO to be ready", 30, || Ok(http(port, "GET", "/minio/health/ready", None).is_ok_and(|r| r.0 == 200)))?;
        // The health check can say ready before requests work: wait for a real one.
        let probe = env.bucket("probe")?;
        wait_for("MinIO to answer a list", 30, || Ok(probe.manifests().is_ok()))?;
        Ok(env)
    }

    /// A bucket that is there already (`S3_TEST_BUCKET`), on AWS or on the service at `S3_TEST_ENDPOINT`. No
    /// process is started, and no key is set: the servers and this process read the AWS variables of the caller.
    fn external(bucket: String, planted: Option<String>) -> Res<Env> {
        let endpoint = std::env::var("S3_TEST_ENDPOINT").ok().filter(|e| !e.is_empty());
        // The run deletes everything under its prefix at its end. So the prefix must name a folder of the bucket
        // (never the bucket itself: `/` once deleted the objects of someone else, F88), and nothing may be under
        // it yet (it would be deleted with the rest).
        let root = match std::env::var("S3_TEST_PREFIX") {
            Ok(given) => {
                let root = given.trim_matches('/').to_string();
                ensure!(!root.is_empty(), "S3_TEST_PREFIX={given:?} names no prefix. The run deletes everything under its prefix at its end: with no prefix that is every object of the bucket. Give a prefix that is new, or leave the variable out (the run then makes a new one).");
                root
            }
            Err(_) => format!("magpie-s3-tests-{}-{}", magpie_s3::now_ms(), std::process::id()),
        };
        let env = Env { endpoint, bucket, root: format!("{root}/"), work: work_dir()?, minio: None, planted };
        // One real request before the first test: a wrong key, region or bucket shows here, with the error of
        // the service, and not as 13 tests that fail.
        let under = env.bucket("")?.list("").map_err(|e| format!("the bucket of S3_TEST_BUCKET cannot be listed: {e}"))?;
        ensure!(under.is_empty(), "the prefix of the run (S3_TEST_PREFIX, {root:?}) holds {} objects already. The run deletes everything under its prefix at its end: give a prefix that is new.", under.len());
        Ok(env)
    }

    fn url(&self, prefix: &str) -> String {
        format!("s3://{}/{}{prefix}", self.bucket, self.root)
    }

    /// The test's own view of a store in the bucket.
    fn bucket(&self, prefix: &str) -> Res<Arc<Bucket>> {
        // The keys of this process: set once, before any thread of a test runs.
        self.bucket_at(prefix, self.endpoint.as_deref())
    }

    /// The same store through another endpoint: the fault proxy.
    fn bucket_at(&self, prefix: &str, endpoint: Option<&str>) -> Res<Arc<Bucket>> {
        Bucket::open(&self.url(prefix), endpoint).map_err(|e| e.to_string())
    }

    /// A fault proxy in front of the S3 service of the run. Err: the service is not on plain HTTP.
    fn proxy(&self) -> Res<Proxy> {
        let plain = self.endpoint.as_deref().filter(|e| e.starts_with("http://")).ok_or("the fault proxy needs a plain http:// endpoint")?;
        Proxy::start(plain).map_err(|e| format!("cannot start the fault proxy: {e}"))
    }

    /// Deletes every object under the prefix of the run. Only for a bucket that was there before: the MinIO of
    /// the tests goes with its folder. Returns how many objects it deleted.
    fn sweep(&self) -> Res<usize> {
        ensure!(!self.root.trim_matches('/').is_empty(), "the run has no prefix of its own: nothing is deleted");
        let mut deleted = 0;
        for round in 0..20 {
            // What a server that was killed had sent can still arrive: look again until nothing is left.
            let all = self.bucket("")?;
            let n = magpie_s3::testing::delete_all_under(&all).map_err(|e| format!("the prefix of the run could not be emptied: {e}"))?;
            deleted += n;
            if n == 0 && round > 0 {
                return Ok(deleted);
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err(format!("objects kept arriving under {} for 10 s", self.url("")))
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.work.join(name)
    }

    /// For a result file: what the run was against. Never a key, and no bucket name.
    fn service(&self) -> String {
        match (&self.minio, &self.endpoint) {
            (Some(_), _) => "MinIO on localhost, started by the test; says nothing about real S3".into(),
            (None, Some(_)) => "a bucket that was there before, on the service of S3_TEST_ENDPOINT".into(),
            (None, None) => format!("a bucket that was there before, on AWS (region {})", std::env::var("AWS_REGION").or_else(|_| std::env::var("AWS_DEFAULT_REGION")).unwrap_or_else(|_| "us-east-1, the default".into())),
        }
    }
}

/// The requests that the servers of this run sent to the S3 service, by kind (`magpie_s3::wire`): added up when a
/// server ends. A server that is stopped says its counts in its last lines; a server that is killed is counted up
/// to the last look at its status (so the sum is a little low after a kill).
static SERVER_WIRE: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());

/// Every request of the run so far: the servers that ended, and this process.
fn wire_total() -> BTreeMap<String, u64> {
    let mut all = SERVER_WIRE.lock().unwrap().clone();
    if let Some(mine) = magpie_s3::testing::requests_of_this_process().as_object() {
        for (k, v) in mine {
            *all.entry(k.clone()).or_default() += v.as_u64().unwrap_or(0);
        }
    }
    all
}

/// The requests that the price list of S3 bills: every kind but the deletes.
fn billed(wire: &BTreeMap<String, u64>) -> u64 {
    wire.iter().filter(|(k, _)| !["delete", "deleteBatches", "failed"].contains(&k.as_str())).map(|(_, v)| *v).sum()
}

/// A `magpie-server` process.
struct Srv {
    child: Child,
    port: u16,
    log: PathBuf,
    /// The `wire` of the last status that a test read.
    wire: Mutex<Value>,
    counted: bool,
    /// The log records of a delete in the build of this server: `DELETE_RECORDS`, or the older build's (`upgrade::old_server`).
    delete_records: u64,
}

impl Drop for Srv {
    fn drop(&mut self) {
        // One more look at the counts while the server is alive (not after a kill or a stop).
        if !self.counted && self.child.try_wait().is_ok_and(|s| s.is_none()) {
            let _ = self.storage();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.count();
    }
}

impl Srv {
    /// Starts a server with `--s3 <prefix>` and `args`, and waits until it serves. Err: it ended; its output.
    /// `endpoint`: the S3 service (in a fault test: the proxy). None: AWS, by the region of the environment.
    fn start_at(env: &Env, endpoint: Option<&str>, name: &str, prefix: &str, args: &[&str]) -> Res<Srv> {
        Srv::start_bin(env, Path::new(env!("CARGO_BIN_EXE_magpie-server")), endpoint, name, prefix, args, &[])?.served(name)
    }

    /// `start_at` of the server `bin` with more environment, with no wait: its port is not known yet (`served`).
    fn start_bin(env: &Env, bin: &Path, endpoint: Option<&str>, name: &str, prefix: &str, args: &[&str], envs: &[(&str, &str)]) -> Res<Srv> {
        let log = env.dir(&format!("{name}.log"));
        let out = std::fs::File::create(&log).map_err(|e| e.to_string())?;
        // The time spans of the test, in the time of the service (`scale`).
        let args: Vec<String> = args.iter().enumerate().map(|(i, a)| if i > 0 && TIME_FLAGS.contains(&args[i - 1]) { scaled(a) } else { a.to_string() }).collect();
        // The keys of the MinIO that this run started. For a bucket that was there before: the variables of the
        // caller, as they are.
        let keys = env.minio.is_some().then_some([("AWS_ACCESS_KEY_ID", USER), ("AWS_SECRET_ACCESS_KEY", PASS), ("AWS_REGION", "us-east-1")]);
        let child = Command::new(bin)
            .args(["--s3", &env.url(prefix)])
            .args(endpoint.iter().flat_map(|e| ["--s3-endpoint", *e]))
            .args(["--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"]) // its own ports: `common`
            .args(&args)
            .envs(keys.into_iter().flatten())
            .envs(env.planted.as_ref().map(|bug| ("MAGPIE_S3_PLANT", bug)))
            .envs(envs.iter().copied())
            .stdout(Stdio::null())
            .stderr(out)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(Srv { child, port: 0, log, wire: Mutex::new(Value::Null), counted: false, delete_records: DELETE_RECORDS })
    }

    /// Waits until the server serves its store. Err: it ended; its output.
    fn served(mut self, name: &str) -> Res<Srv> {
        let end = Instant::now() + Duration::from_secs(60 * scale());
        loop {
            // The start line names the ports the server bound.
            if let Some((port, _)) = self.output().lines().find_map(common::ports) {
                self.port = port;
                return Ok(self);
            }
            if let Some(status) = self.child.try_wait().map_err(|e| e.to_string())? {
                return Err(format!("{name} ended ({status}): {}", self.output()));
            }
            ensure!(Instant::now() < end, "{name} did not start in {} s: {}", 60 * scale(), self.output());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A writer on `dir`: the write log goes to the OS only (the tests kill processes, not the machine).
    fn writer(env: &Env, name: &str, prefix: &str, dir: &Path, args: &[&str]) -> Res<Srv> {
        Srv::writer_at(env, env.endpoint.as_deref(), name, prefix, dir, args)
    }

    /// A writer that reaches the S3 service through `endpoint` (the fault proxy).
    fn writer_at(env: &Env, endpoint: Option<&str>, name: &str, prefix: &str, dir: &Path, args: &[&str]) -> Res<Srv> {
        let dir = dir.to_string_lossy().into_owned();
        Srv::start_at(env, endpoint, name, prefix, &[&["--dir", &dir, "--durability", "os"], args].concat())
    }

    fn reader(env: &Env, name: &str, prefix: &str, cache: &Path, args: &[&str]) -> Res<Srv> {
        Srv::reader_at(env, env.endpoint.as_deref(), name, prefix, cache, args)
    }

    fn reader_at(env: &Env, endpoint: Option<&str>, name: &str, prefix: &str, cache: &Path, args: &[&str]) -> Res<Srv> {
        let cache = cache.to_string_lossy().into_owned();
        Srv::start_at(env, endpoint, name, prefix, &[&["--read-only", "--cache-dir", &cache], args].concat())
    }

    fn output(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// Adds this server's requests to the sum of the run, once: from its last lines if it said them (a clean
    /// stop), else from the last status that a test read.
    fn count(&mut self) {
        if std::mem::replace(&mut self.counted, true) {
            return;
        }
        let said = self.output().lines().rev().find_map(|l| l.split_once("requests to the bucket: ").and_then(|(_, json)| serde_json::from_str::<Value>(json).ok()));
        let wire = said.unwrap_or_else(|| self.wire.lock().unwrap().clone());
        let mut all = SERVER_WIRE.lock().unwrap();
        for (k, v) in wire.as_object().into_iter().flatten() {
            *all.entry(k.clone()).or_default() += v.as_u64().unwrap_or(0);
        }
    }

    /// SIGKILL: the process ends at once, with no last commit and no last upload.
    fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// SIGTERM: the server closes its store and uploads the last commit. Returns its output; Err if it failed.
    fn stop(mut self) -> Res<String> {
        Command::new("kill").args(["-TERM", &self.child.id().to_string()]).status().map_err(|e| e.to_string())?;
        let status = self.child.wait().map_err(|e| e.to_string())?;
        let out = self.output();
        ensure!(status.success(), "the server ended with {status}: {out}");
        Ok(out)
    }

    fn get(&self, path: &str) -> Res<Value> {
        let (code, v) = http(self.port, "GET", path, None)?;
        ensure!(code == 200, "GET {path}: {code} {v}");
        Ok(v)
    }

    fn post(&self, path: &str, body: &Value) -> Res<Value> {
        let (code, v) = http(self.port, "POST", path, Some(body))?;
        ensure!(code == 200, "POST {path}: {code} {v}");
        Ok(v)
    }

    fn storage(&self) -> Res<Value> {
        let s = self.get("/v1/storage")?;
        if s["wire"].is_object() {
            *self.wire.lock().unwrap() = s["wire"].clone();
        }
        Ok(s)
    }

    /// Waits until the writer's newest manifest holds write `seq`.
    fn uploaded(&self, seq: u64) -> Res<()> {
        wait_for(&format!("the upload of write {seq}"), 60, || Ok(self.storage()?["walSeq"].as_u64() >= Some(seq)))
    }

    /// Sends `op`. Returns it as the log of this server holds it: a delete takes the records of this server's build.
    fn write(&self, mut op: Op) -> Res<Op> {
        if let Op::Delete { records, .. } = &mut op {
            *records = self.delete_records;
        }
        send(self.port, &op)?;
        Ok(op)
    }
}

/// One HTTP/1.1 request on a new connection. The body of the answer as JSON (`null` if it is not JSON).
fn http(port: u16, method: &str, path: &str, body: Option<&Value>) -> Res<(u16, Value)> {
    let e = |e: std::io::Error| format!("{method} {path} on port {port}: {e}");
    let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(e)?;
    s.set_read_timeout(Some(Duration::from_secs(120))).map_err(e)?;
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    write!(s, "{method} {path} HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len()).map_err(e)?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).map_err(e)?;
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| format!("{method} {path}: no answer"))?;
    let head = String::from_utf8_lossy(&raw[..split]).to_ascii_lowercase();
    let code: u16 = head.split(' ').nth(1).and_then(|c| c.parse().ok()).ok_or_else(|| format!("{method} {path}: bad status line"))?;
    let mut rest = &raw[split + 4..];
    let mut out = Vec::new();
    if head.contains("transfer-encoding: chunked") {
        while let Some(end) = rest.windows(2).position(|w| w == b"\r\n") {
            let n = usize::from_str_radix(String::from_utf8_lossy(&rest[..end]).trim(), 16).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&rest[end + 2..end + 2 + n]);
            rest = &rest[end + 4 + n..];
        }
    } else {
        out.extend_from_slice(rest);
    }
    Ok((code, serde_json::from_slice(&out).unwrap_or(Value::Null)))
}

// ---------- the reference: what the store must hold ----------

/// One accepted write: one request. A delete takes two records of the store's write log in this build, every other
/// write one (`Op::records`): a test counts the records of its writes with `records`, never with the number of
/// writes. (The tests check this where no process is killed: `writer_and_reader_agree`.)
#[derive(Clone, Debug)]
enum Op {
    /// New spans of a trace, or new versions of its spans (the server upserts).
    Put { trace: u64, spans: Vec<(u64, String)> },
    /// `records`: what it takes in the log of the server that took it. `DELETE_RECORDS` when it is made; a server of
    /// the older build sets its own (`Srv::write`, `upgrade::old_delete_records`).
    Delete { trace: u64, records: u64 },
    Score { trace: u64, name: String, value: f64 },
}

/// The records of the write log that one delete of traces takes in this build: its own, and the one of its outcome
/// (D699, ANU-149). The older build of the upgrade tests has its own rule: `upgrade::old_delete_records`.
const DELETE_RECORDS: u64 = 2;

impl Op {
    fn records(&self) -> u64 {
        if let Op::Delete { records, .. } = self { *records } else { 1 }
    }
}

/// The log record that the last of `ops` ends at, in a store that started empty: the `walSeq` of a commit of them.
fn records(ops: &[Op]) -> u64 {
    ops.iter().map(Op::records).sum()
}

/// How many of `ops` a store at log record `seq` holds. Err: no write ends at `seq` (a commit point of these tests
/// always ends a write: the commit of a delete holds its outcome).
fn writes_at(ops: &[Op], seq: u64) -> Res<usize> {
    let mut end = 0;
    for (k, op) in ops.iter().enumerate() {
        if end >= seq {
            ensure!(end == seq, "log record {seq} is inside write {k}, which ends at record {end}: no commit of the test is there");
            return Ok(k);
        }
        end += op.records();
    }
    ensure!(end == seq, "log record {seq} is not the end of a write: the {} writes end at record {end}", ops.len());
    Ok(ops.len())
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Trace {
    /// Span number -> its input text.
    spans: BTreeMap<u64, String>,
    /// Score name -> value.
    scores: BTreeMap<String, f64>,
}

type State = BTreeMap<u64, Trace>;

fn state(ops: &[Op]) -> State {
    let mut st = State::new();
    for op in ops {
        match op {
            Op::Put { trace, spans } => st.entry(*trace).or_default().spans.extend(spans.iter().cloned()),
            Op::Delete { trace, .. } => drop(st.remove(trace)),
            Op::Score { trace, name, value } => drop(st.entry(*trace).or_default().scores.insert(name.clone(), *value)),
        }
    }
    st
}

fn trace_id(t: u64) -> String {
    format!("{:032x}", t + 1)
}

fn span_id(s: u64) -> String {
    format!("{:016x}", s + 1)
}

/// The path and the JSON body of the request of `op`.
fn request(op: &Op) -> (&'static str, Value) {
    match op {
        Op::Put { trace, spans } => {
            let spans: Vec<Value> = spans
                .iter()
                .map(|(s, text)| {
                    let at = T0 + (trace * 1000 + s) * 1_000_000;
                    json!({
                        "traceId": trace_id(*trace), "spanId": span_id(*s), "name": format!("step {s}"),
                        "parentSpanId": if *s == 0 { String::new() } else { span_id(0) },
                        "startTimeUnixNano": at.to_string(), "endTimeUnixNano": (at + 5_000_000).to_string(),
                        "attributes": [{"key": "gen_ai.prompt", "value": {"stringValue": text}}],
                    })
                })
                .collect();
            ("/v1/traces", json!({"resourceSpans": [{"scopeSpans": [{"spans": spans}]}]}))
        }
        Op::Delete { trace, .. } => ("/v1/traces/delete", json!({"traceIds": [trace_id(*trace)]})),
        Op::Score { trace, name, value } => ("/v1/scores", json!({"scores": [{"traceId": trace_id(*trace), "name": name, "value": value, "at": 1}]})),
    }
}

fn send(port: u16, op: &Op) -> Res<()> {
    let (path, body) = request(op);
    let (code, v) = http(port, "POST", path, Some(&body))?;
    ensure!(code == 200, "POST {path}: {code} {v}");
    ensure!(v.get("partialSuccess").is_none(), "POST {path}: spans refused: {v}");
    Ok(())
}

/// A small random number generator: the same writes in every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    /// `bytes` of random words: they do not compress much, so a store has about the size of its text.
    fn text(&mut self, bytes: usize) -> String {
        let mut s = String::with_capacity(bytes + 12);
        while s.len() < bytes {
            for _ in 0..3 + self.below(7) {
                s.push((b'a' + self.below(26) as u8) as char);
            }
            s.push(' ');
        }
        s.pop(); // no space at the end: the server keeps a text as it comes, but the test compares whole texts
        s
    }
}

/// The word that only version `v` of span `s` of trace `t` holds.
fn needle(t: u64, s: u64, v: u64) -> String {
    format!("nd{t}x{s}v{v}")
}

/// Makes the writes of a test. Traces are new, written again (some spans replaced, one added: the old versions
/// become deleted documents in the store), scored, or deleted.
struct Writes {
    rng: Rng,
    next_trace: u64,
    version: u64,
    text_bytes: usize,
    /// The traces that exist, with their span count.
    live: BTreeMap<u64, u64>,
}

impl Writes {
    fn new(seed: u64, text_bytes: usize) -> Writes {
        Writes { rng: Rng(seed | 1), next_trace: 0, version: 0, text_bytes, live: BTreeMap::new() }
    }

    fn put(&mut self, trace: u64, spans: impl Iterator<Item = u64>) -> Op {
        self.version += 1;
        let v = self.version;
        let spans = spans.map(|s| (s, format!("{} {}", needle(trace, s, v), self.rng.text(self.text_bytes)))).collect();
        Op::Put { trace, spans }
    }

    fn new_trace(&mut self) -> Op {
        let (t, n) = (self.next_trace, 2 + self.rng.below(4));
        self.next_trace += 1;
        self.live.insert(t, n);
        self.put(t, 0..n)
    }

    fn any_live(&mut self) -> Option<u64> {
        let i = self.rng.below(self.live.len() as u64) as usize;
        self.live.keys().nth(i).copied()
    }

    fn next(&mut self) -> Op {
        let roll = self.rng.below(100);
        match self.any_live() {
            Some(t) if roll < 25 => {
                // Span 1 again with a new text, and one more span.
                let n = self.live[&t];
                self.live.insert(t, n + 1);
                self.put(t, [1, n].into_iter())
            }
            Some(t) if roll < 33 => {
                self.live.remove(&t);
                Op::Delete { trace: t, records: DELETE_RECORDS }
            }
            Some(t) if roll < 43 => {
                self.version += 1;
                Op::Score { trace: t, name: format!("q{}", self.version), value: self.rng.below(100) as f64 / 100.0 }
            }
            _ => self.new_trace(),
        }
    }

    /// After a crash: the traces that exist are those of the writes that survived.
    fn reset(&mut self, st: &State) {
        self.live = st.iter().filter(|(_, t)| !t.spans.is_empty()).map(|(k, t)| (*k, t.spans.keys().max().map_or(0, |m| m + 1))).collect();
    }
}

fn count_of(srv: &Srv, filter: Value) -> Res<u64> {
    srv.post("/v1/count", &json!({"filter": filter}))?["count"].as_u64().ok_or_else(|| "count: no number".into())
}

/// The whole store of `srv` against the reference: both indexes and the saved sums give one span count (so they
/// are at one commit), every trace is there with its span count, no other trace is, and up to `deep` traces are
/// read whole: every span with its text (a replaced version must not come back), every score.
fn check(srv: &Srv, st: &State, deep: usize, what: &str) -> Res<Value> {
    let fail = |m: String| format!("{what}: {m}");
    let want_spans: u64 = st.values().map(|t| t.spans.len() as u64).sum();
    let with_spans: BTreeMap<String, u64> = st.iter().filter(|(_, t)| !t.spans.is_empty()).map(|(k, t)| (trace_id(*k), t.spans.len() as u64)).collect();
    let spans = count_of(srv, json!({})).map_err(fail)?;
    ensure!(spans == want_spans, "{what}: the span index has {spans} spans, the reference has {want_spans}");
    let found = srv.post("/v1/traces/find", &json!({"limit": 10000})).map_err(fail)?;
    let got: BTreeMap<String, u64> =
        found["traces"].as_array().into_iter().flatten().map(|t| (t["traceId"].as_str().unwrap_or("").to_string(), t["spanCount"].as_u64().unwrap_or(0))).collect();
    ensure!(found["count"].as_u64() == Some(with_spans.len() as u64), "{what}: the traces index has {} traces, the reference has {}", found["count"], with_spans.len());
    ensure!(got == with_spans, "{what}: the trace list differs from the reference: {} traces differ", got.iter().filter(|(k, v)| with_spans.get(*k) != Some(v)).count() + with_spans.keys().filter(|k| !got.contains_key(*k)).count());
    let sums = srv.post("/v1/aggregate", &json!({"groupBy": "all", "metrics": ["durationMs"]})).map_err(fail)?;
    let (rows, ms) = sums["rows"].as_array().map_or((0, 0), |r| (r.iter().map(|r| r["count"].as_u64().unwrap_or(0)).sum::<u64>(), r.iter().map(|r| r["sums"][0].as_u64().unwrap_or(0)).sum::<u64>()));
    ensure!(rows == want_spans && ms == 5 * want_spans, "{what}: the saved sums count {rows} spans and {ms} ms, the reference has {want_spans} spans of 5 ms each");
    // Whole traces: all of them, or `deep` of them spread over the store (the newest are always in).
    let step = (st.len() / deep.max(1)).max(1);
    let mut read = 0;
    for (i, (t, want)) in st.iter().enumerate() {
        if i % step != 0 && i + deep / 4 < st.len() {
            continue;
        }
        read += 1;
        let id = trace_id(*t);
        let (code, v) = http(srv.port, "GET", &format!("/v1/traces/{id}"), None).map_err(fail)?;
        let got: BTreeMap<u64, String> = v["spans"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| (u64::from_str_radix(s["spanId"].as_str().unwrap_or("0"), 16).unwrap_or(0).wrapping_sub(1), s["input"].as_str().unwrap_or("").to_string()))
            .collect();
        ensure!(code == if want.spans.is_empty() { 404 } else { 200 }, "{what}: trace {id}: status {code}");
        ensure!(got == want.spans, "{what}: trace {id} has spans {:?}, the reference has {:?} (texts may differ)", got.keys().collect::<Vec<_>>(), want.spans.keys().collect::<Vec<_>>());
        let scores = srv.get(&format!("/v1/traces/{id}/scores")).map_err(fail)?;
        let got: BTreeMap<String, f64> = scores["scores"].as_array().into_iter().flatten().map(|s| (s["name"].as_str().unwrap_or("").to_string(), s["value"].as_f64().unwrap_or(-1.0))).collect();
        ensure!(got == want.scores, "{what}: trace {id} has scores {got:?}, the reference has {:?}", want.scores);
    }
    Ok(json!({"spans": spans, "traces": with_spans.len(), "tracesReadWhole": read}))
}

/// Answers of the query API that a reader and its writer must give alike: counts, a search, the trace list, sums,
/// one whole trace, its scores. `t`: a trace that exists; `gone`: one that was deleted.
fn answers(srv: &Srv, t: u64, gone: u64, word: &str) -> Res<Value> {
    let (code, missing) = http(srv.port, "GET", &format!("/v1/traces/{}", trace_id(gone)), None)?;
    Ok(json!({
        "count": srv.post("/v1/count", &json!({}))?,
        "countWord": srv.post("/v1/count", &json!({"filter": {"text": {"words": word}}}))?,
        "search": srv.post("/v1/search", &json!({"filter": {"text": {"words": word}}, "limit": 10}))?,
        "newest": srv.post("/v1/search", &json!({"limit": 20}))?,
        "findTraces": srv.post("/v1/traces/find", &json!({"limit": 50}))?,
        "aggregate": srv.post("/v1/aggregate", &json!({"groupBy": {"field": "name"}, "metrics": ["inputTokens", "durationMs"]}))?,
        "aggregateAll": srv.post("/v1/aggregate", &json!({"groupBy": "all", "metrics": ["totalTokens"]}))?,
        "trace": srv.get(&format!("/v1/traces/{}", trace_id(t)))?,
        "scores": srv.get(&format!("/v1/traces/{}/scores", trace_id(t)))?,
        "spanList": srv.get(&format!("/v1/traces/{}/spans", trace_id(t)))?,
        "deletedTrace": [json!(code), missing],
    }))
}

/// Every object that the manifests in the bucket name is there, with its size. Returns (manifests, objects named,
/// objects that are delete files).
fn bucket_is_whole(b: &Bucket, only_newest: bool) -> Res<(u64, u64, u64)> {
    let e = |e: Box<dyn std::error::Error + Send + Sync>| e.to_string();
    let manifests = b.manifests().map_err(e)?;
    let have: BTreeMap<String, u64> = b.list("seg").map_err(e)?.into_iter().map(|o| (o.key, o.size)).collect();
    let (mut named, mut dels) = (BTreeSet::new(), 0);
    let from = if only_newest { manifests.len().saturating_sub(1) } else { 0 };
    for (n, _) in &manifests[from..] {
        for (name, at) in b.manifest(*n).map_err(e)?.files {
            ensure!(have.get(&at.key) == Some(&at.size), "manifest {n} names {name} at {} with {} bytes; the bucket has {:?}", at.key, at.size, have.get(&at.key));
            if named.insert(at.key) && name.ends_with(".del") {
                dels += 1;
            }
        }
    }
    Ok((manifests.len() as u64, named.len() as u64, dels))
}

fn dir_bytes(p: &Path) -> u64 {
    std::fs::read_dir(p).into_iter().flatten().flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum()
}

// ---------- the tests ----------

/// A writer server and a read-only server on its bucket: after a refresh, the read-only server gives the same
/// answers. The cleanup runs often with a grace time of one hour: it must delete nothing. The reader never meets
/// a missing object: a manifest never names an object that is not in the bucket yet.
fn writer_and_reader_agree(env: &Env) -> Res<Value> {
    let p = "agree";
    let w = Srv::writer(env, "agree-w", p, &env.dir("agree-w"), &["--s3-upload-interval", "100ms", "--s3-lease", "4s", "--s3-gc-grace", "1h", "--s3-gc-interval", "200ms"])?;
    let r = Srv::reader(env, "agree-r", p, &env.dir("agree-cache"), &["--s3-refresh", "50ms"])?;
    let bucket = env.bucket(p)?;
    // While the writes run: every manifest that shows up names only objects that are there already.
    let (stop, seen) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
    let audit = {
        let (bucket, stop, seen) = (bucket.clone(), stop.clone(), seen.clone());
        std::thread::spawn(move || -> Res<()> {
            let mut last = 0;
            while !stop.load(Relaxed) {
                // A list request per look: on a service that is far away (and bills each list), a look every
                // quarter second. On the local MinIO as fast as it goes, as before.
                if scale() > 1 {
                    std::thread::sleep(Duration::from_millis(250));
                }
                let Some(&(n, _)) = bucket.manifests().map_err(|e| e.to_string())?.last() else { continue };
                if n > last {
                    last = n;
                    let m = bucket.manifest(n).map_err(|e| e.to_string())?;
                    let have: BTreeMap<String, u64> = bucket.list("seg").map_err(|e| e.to_string())?.into_iter().map(|o| (o.key, o.size)).collect();
                    for (name, at) in &m.files {
                        ensure!(have.get(&at.key) == Some(&at.size), "manifest {n} was in the bucket before its file {name} ({})", at.key);
                    }
                    seen.fetch_add(1, Relaxed);
                }
            }
            Ok(())
        })
    };
    let mut writes = Writes::new(11, 300);
    let mut ops = Vec::new();
    let mut reader_states = BTreeSet::new();
    for i in 0..400 {
        let op = writes.next();
        send(w.port, &op)?;
        ops.push(op);
        if i % 20 == 19 {
            // What the reader shows while the writer goes on is some commit of the writer, whole: both indexes
            // and the saved sums give one span count.
            let spans = count_of(&r, json!({}))?;
            let found = r.post("/v1/traces/find", &json!({"limit": 10000}))?;
            let in_summaries: u64 = found["traces"].as_array().into_iter().flatten().map(|t| t["spanCount"].as_u64().unwrap_or(0)).sum();
            let again = count_of(&r, json!({}))?;
            if spans == again {
                ensure!(in_summaries == spans, "the reader shows {spans} spans, and its trace summaries count {in_summaries}: two commits at once");
                reader_states.insert(spans);
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }
    let st = state(&ops);
    w.uploaded(records(&ops))?;
    // The newest manifest holds exactly the records of the writes sent.
    ensure!(w.storage()?["walSeq"] == json!(records(&ops)), "{} writes were sent ({} records), the manifest holds record {}", ops.len(), records(&ops), w.storage()?["walSeq"]);
    wait_for("the reader to show the newest manifest", 30, || Ok(r.storage()?["walSeq"] == json!(records(&ops))))?;
    stop.store(true, Relaxed);
    audit.join().map_err(|_| "the audit thread panicked")??;
    let checked = check(&w, &st, usize::MAX, "writer")?;
    check(&r, &st, usize::MAX, "read-only server")?;
    let live = *st.iter().find(|(_, t)| t.spans.len() > 2 && !t.scores.is_empty()).ok_or("no trace with a score")?.0;
    let gone = ops.iter().find_map(|o| if let Op::Delete { trace, .. } = o { Some(*trace) } else { None }).ok_or("no delete was made")?;
    // A word of the first span of that trace: its needle.
    let word = st[&live].spans[&0].split(' ').next().unwrap_or("").to_string();
    let (a, b) = (answers(&w, live, gone, &word)?, answers(&r, live, gone, &word)?);
    ensure!(a == b, "the read-only server answers differ from the writer's:\nwriter: {a}\nreader: {b}");
    ensure!(a["countWord"]["count"] == json!(1) && a["deletedTrace"][0] == json!(404), "the answers are not what the test expects: {a}");
    // A list goes on from its cursor after the reader moved to a newer manifest: page 2 with the cursor of page 1
    // is the same before and after, because the new traces are all newer than the cursor. (A cursor is a place
    // in the order, not a copy of the data.)
    let mut pages = Vec::new();
    for (path, rows) in [("/v1/search", "spans"), ("/v1/traces/find", "traces")] {
        let page1 = r.post(path, &json!({"limit": 10}))?;
        let cursor = page1["nextCursor"].as_str().ok_or_else(|| format!("{path}: page 1 has no cursor"))?.to_string();
        let page2 = r.post(path, &json!({"limit": 10, "cursor": cursor}))?;
        ensure!(page2[rows].as_array().is_some_and(|a| a.len() == 10), "{path}: page 2 is not 10 rows");
        pages.push((path, rows, page1, cursor, page2));
    }
    let before = r.storage()?["manifest"].as_u64().unwrap_or(0);
    for _ in 0..25 {
        let op = writes.new_trace();
        send(w.port, &op)?;
        ops.push(op);
    }
    w.uploaded(records(&ops))?;
    wait_for("the reader to show the newest manifest", 30, || Ok(r.storage()?["walSeq"] == json!(records(&ops))))?;
    ensure!(r.storage()?["manifest"].as_u64() > Some(before), "the reader did not move to a newer manifest");
    for (path, rows, page1, cursor, page2) in &pages {
        let q = json!({"limit": 10, "cursor": cursor});
        let (again, at_writer) = (r.post(path, &q)?, w.post(path, &q)?);
        ensure!(again[*rows] == page2[*rows] && again["nextCursor"] == page2["nextCursor"], "{path}: page 2 changed after the reader moved to a newer manifest:\nbefore: {}\nafter: {}", page2[*rows], again[*rows]);
        ensure!(again == at_writer, "{path}: page 2 of the reader differs from the writer's");
        ensure!(again[*rows].as_array().into_iter().flatten().all(|row| !page1[*rows].as_array().is_some_and(|p| p.contains(row))), "{path}: a row of page 1 is on page 2");
        // Page 1 itself is new: the 25 new traces are in front.
        let (now, now_w) = (r.post(path, &json!({"limit": 10}))?, w.post(path, &json!({"limit": 10}))?);
        ensure!(now == now_w, "{path}: page 1 of the reader differs from the writer's after the refresh:\nreader: {}\nwriter: {}", now[*rows], now_w[*rows]);
        ensure!(now[*rows] != page1[*rows], "{path}: page 1 did not change after 25 new traces: {}", now[*rows]);
    }
    let st = state(&ops);
    check(&r, &st, usize::MAX, "read-only server after more writes")?;
    // Writes to the read-only server: refused, with the reason.
    for (path, body) in [("/v1/traces", json!({"resourceSpans": []})), ("/v1/scores", json!({"scores": []})), ("/v1/traces/delete", json!({"traceIds": ["x"]})), ("/v1/purge", json!({}))] {
        let (code, v) = http(r.port, "POST", path, Some(&body))?;
        ensure!(code == 405 && v.to_string().contains("read-only"), "the read-only server answered POST {path} with {code} {v}");
    }
    let (ws, rs) = (w.storage()?, r.storage()?);
    ensure!(rs["notFound"] == json!(0), "the reader met {} missing objects, and no object was deleted", rs["notFound"]);
    ensure!(ws["gc"]["runs"].as_u64() > Some(3) && ws["gc"]["deletedFiles"] == json!(0) && ws["gc"]["deletedManifests"] == json!(0), "the cleanup ran with a grace time of 1 h and must delete nothing: {}", ws["gc"]);
    let (manifests, objects, dels) = bucket_is_whole(&bucket, false)?;
    ensure!(manifests == ws["manifest"].as_u64().unwrap_or(0), "{manifests} manifests in the bucket, the writer made {}", ws["manifest"]);
    ensure!(dels > 0, "no manifest named a delete file: the test did not cover them");
    ensure!(seen.load(Relaxed) > 5 && reader_states.len() > 3, "the test saw too little: {} manifests, {} states of the reader", seen.load(Relaxed), reader_states.len());
    let out = w.stop()?;
    ensure!(out.contains("the last commit is in the bucket"), "the writer did not say that its last commit is in the bucket: {out}");
    Ok(json!({"writes": ops.len(), "cursorPagesChecked": pages.len(), "store": checked, "manifests": manifests, "objectsNamed": objects, "deleteFiles": dels, "manifestsAudited": seen.load(Relaxed), "readerStatesSeen": reader_states.len(), "uploads": ws["uploads"], "gcRuns": ws["gc"]["runs"]}))
}

/// The writer is killed (SIGKILL). A new writer on an empty folder has every write that was uploaded. The writes
/// that may be lost are exactly those after the last manifest: the store is the first S writes, where S is the
/// write number in the newest manifest, and S is at least the number the writer had reported as uploaded.
fn killed_writer_restarts_from_bucket(env: &Env) -> Res<Value> {
    let p = "killed";
    let w = Srv::writer(env, "killed-w1", p, &env.dir("killed-1"), &["--s3-upload-interval", "300ms", "--s3-lease", "4s"])?;
    let mut writes = Writes::new(23, 200);
    let mut ops = Vec::new();
    for _ in 0..150 {
        let op = writes.next();
        send(w.port, &op)?;
        ops.push(op);
    }
    let first = records(&ops);
    w.uploaded(first)?;
    // More writes, accepted (HTTP 200), then the kill before the next upload has them all.
    for _ in 0..40 {
        let op = writes.next();
        send(w.port, &op)?;
        ops.push(op);
    }
    let reported = w.storage()?["walSeq"].as_u64().unwrap_or(0);
    w.kill();
    // Without --s3-take-over the lease of the dead writer still holds.
    // (With flags that are right: before, this start had the default upload interval of 10 s, which a lease of
    // 4 s refuses. It ended on that flag, and the check below found its words in the usage text that a flag error
    // printed then: the lease was never asked. Seen when the usage text went out of flag errors, F90.)
    let refused = Srv::writer(env, "killed-w2", p, &env.dir("killed-2"), &["--s3-upload-interval", "300ms", "--s3-lease", "4s"]).err().ok_or("a new writer started while the lease was fresh")?;
    ensure!(refused.contains("another writer may hold") && refused.contains("the lease is") && !refused.contains("--s3-upload-interval must"), "the refusal does not say why: {refused}");
    let w2 = Srv::writer(env, "killed-w2", p, &env.dir("killed-2"), &["--s3-take-over", "--s3-upload-interval", "100ms", "--s3-lease", "4s"])?;
    ensure!(w2.output().contains("was empty: the store is downloaded"), "the new writer did not say that it downloaded the store: {}", w2.output());
    // The log record of the manifest that the new writer started from, and S, the writes up to it. (Not read from the
    // bucket right after the kill: a PUT that the dead writer had sent can still arrive in MinIO a moment later.)
    let at = w2.storage()?["walSeq"].as_u64().ok_or("no walSeq")?;
    ensure!(at >= first && at >= reported && at <= records(&ops), "the new writer starts at log record {at}; {reported} was reported as uploaded, the {} accepted writes end at {}", ops.len(), records(&ops));
    let s = writes_at(&ops, at).map_err(|e| format!("the new writer: {e}"))?;
    ensure!(s < ops.len(), "every write was uploaded before the kill: the test lost nothing, so it shows nothing. Make the kill earlier.");
    let bucket = env.bucket(p)?;
    // Exactly the first S writes: nothing after them, nothing less.
    let checked = check(&w2, &state(&ops[..s]), usize::MAX, "the new writer")?;
    // It goes on as the writer: new writes are uploaded.
    ops.truncate(s);
    writes.reset(&state(&ops));
    for _ in 0..30 {
        let op = writes.next();
        send(w2.port, &op)?;
        ops.push(op);
    }
    w2.uploaded(records(&ops))?;
    check(&w2, &state(&ops), usize::MAX, "the new writer after more writes")?;
    bucket_is_whole(&bucket, true)?;
    w2.stop()?;
    Ok(json!({"accepted": 190, "reportedUploadedBeforeKill": reported, "inNewestManifest": s, "logRecordOfTheNewestManifest": at, "lost": 190 - s, "store": checked}))
}

/// One writer at a time. A second writer is refused while the first holds the lease, also when the first is
/// idle (it renews the lease). With `--s3-take-over` the second starts, and the first is fenced: it answers
/// writes with 503 and says why, and its reads still work.
fn second_writer_is_refused_then_takes_over(env: &Env) -> Res<Value> {
    let p = "two";
    let lease = ["--s3-upload-interval", "200ms", "--s3-lease", "3s"];
    let w1 = Srv::writer(env, "two-w1", p, &env.dir("two-1"), &lease)?;
    let mut writes = Writes::new(31, 200);
    let mut ops = Vec::new();
    for _ in 0..60 {
        let op = writes.next();
        send(w1.port, &op)?;
        ops.push(op);
    }
    w1.uploaded(records(&ops))?;
    let refused = Srv::writer(env, "two-w2", p, &env.dir("two-2"), &lease).err().ok_or("a second writer started on the prefix of a live writer")?;
    ensure!(refused.contains("another writer may hold") && refused.contains("--s3-take-over"), "the refusal does not say why: {refused}");
    // Idle for longer than the lease: the first writer keeps its lease fresh.
    pause(4500);
    let renewals = w1.storage()?["leaseRenewals"].as_u64().unwrap_or(0);
    let refused = Srv::writer(env, "two-w2", p, &env.dir("two-2"), &lease).err().ok_or("a second writer started when the first was idle for longer than the lease")?;
    ensure!(refused.contains("another writer may hold"), "the refusal does not say why: {refused}");
    ensure!(renewals >= 2, "the idle writer renewed its lease {renewals} times in 4.5 s (lease 3 s)");
    ensure!(!env.dir("two-2").join("meta.json").exists(), "the refused writer left a store in its folder");
    // Take over.
    let w2 = Srv::writer(env, "two-w2", p, &env.dir("two-2"), &[&lease[..], &["--s3-take-over"]].concat())?;
    let (e1, e2) = (w1.storage()?["writerEpoch"].as_u64().unwrap_or(0), w2.storage()?["writerEpoch"].as_u64().unwrap_or(0));
    ensure!(e2 == e1 + 1, "writer epochs: the first has {e1}, the one that took over has {e2}");
    check(&w2, &state(&ops), usize::MAX, "the writer that took over")?;
    wait_for("the first writer to see that it is fenced", 20, || Ok(w1.storage()?["fenced"].is_string()))?;
    let why = w1.storage()?["fenced"].as_str().unwrap_or("").to_string();
    ensure!(why.contains("fenced") && why.contains(&format!("epoch {e2}")), "the fenced writer does not say who took the store: {why}");
    for (path, body) in [
        ("/v1/traces", json!({"resourceSpans": [{"scopeSpans": [{"spans": [{"traceId": trace_id(900_000), "spanId": span_id(0), "name": "x", "startTimeUnixNano": T0.to_string(), "endTimeUnixNano": T0.to_string()}]}]}]})),
        ("/v1/scores", json!({"scores": [{"traceId": "x", "name": "q", "value": 1.0, "at": 1}]})),
        ("/v1/traces/delete", json!({"traceIds": [trace_id(0)]})),
        ("/v1/purge", json!({})),
    ] {
        let (code, v) = http(w1.port, "POST", path, Some(&body))?;
        ensure!(code == 503 && v.to_string().contains("fenced"), "the fenced writer answered POST {path} with {code} {v}");
    }
    check(&w1, &state(&ops), 50, "reads of the fenced writer")?;
    // The new writer writes; the bucket follows it, not the fenced one.
    for _ in 0..40 {
        let op = writes.next();
        send(w2.port, &op)?;
        ops.push(op);
    }
    w2.uploaded(records(&ops))?;
    let bucket = env.bucket(p)?;
    let (m, _) = bucket.newest().map_err(|e| e.to_string())?.ok_or("no manifest")?;
    ensure!(m.writer_epoch == e2 && m.wal_seq == records(&ops), "the newest manifest is of epoch {} with record {}; expected epoch {e2} and record {}", m.writer_epoch, m.wal_seq, records(&ops));
    let manifest_of_fenced = w1.storage()?["manifest"].as_u64().unwrap_or(0);
    pause(2000);
    ensure!(w1.storage()?["manifest"].as_u64() == Some(manifest_of_fenced), "the fenced writer made another manifest");
    bucket_is_whole(&bucket, true)?;
    // The fenced writer's folder: it does not come back as the writer while the other one is alive, and the refusal
    // leaves it as it is.
    let fenced_out = w1.stop().err().unwrap_or_default();
    ensure!(fenced_out.contains("fenced"), "the fenced writer ended without saying that its last commit is not in the bucket: {fenced_out}");
    let was = tree(&env.dir("two-1"));
    let again = Srv::writer(env, "two-w1-again", p, &env.dir("two-1"), &lease).err().ok_or("the folder of the fenced writer became the writer again")?;
    ensure!(again.contains("another writer may hold"), "the refusal does not say why: {again}");
    ensure!(changes(&was, &tree(&env.dir("two-1"))).is_empty(), "the refused start changed the folder: {:?}", changes(&was, &tree(&env.dir("two-1"))));
    // After that one it does. Every write of the folder is in the bucket, so it catches up (ANU-145). With a write that
    // is not there it is refused: `a_folder_and_its_bucket`.
    w2.stop()?;
    let w1 = Srv::writer(env, "two-w1-again", p, &env.dir("two-1"), &[&lease[..], &["--s3-take-over"]].concat())?;
    ensure!(w1.output().contains("caught up to manifest"), "the start does not say that the folder caught up: {}", w1.output());
    check(&w1, &state(&ops), usize::MAX, "the folder that was fenced, after it caught up")?;
    w1.stop()?;
    Ok(json!({"leaseRenewalsWhileIdle": renewals, "epochs": [e1, e2], "writes": ops.len()}))
}

/// `traces` new traces. With long texts: a store that a reader with a small cache cannot hold. Returns the writes.
fn fill(w: &Srv, writes: &mut Writes, traces: usize) -> Res<Vec<Op>> {
    let mut ops = Vec::new();
    for _ in 0..traces {
        let op = writes.new_trace();
        send(w.port, &op)?;
        ops.push(op);
    }
    Ok(ops)
}

/// The cleanup and a slow reader. The reader holds an old manifest for longer than the grace time (it never
/// refreshes on its own here), and the writer's cleanup deletes the files of that manifest. The reader's next
/// queries then meet missing objects. Each answer must be right: the answer of the old manifest (when the cache
/// had all it needed) or the answer of the newest one (after the retry). Never an error, never another answer.
fn gc_and_a_slow_reader(env: &Env) -> Res<Value> {
    let p = "slow";
    // The reader starts under a writer with a grace time of two days: a refresh once a day keeps the rule (at
    // most half of the grace time; a reader that breaks it does not start, `a_reader_that_refreshes_too_slowly`).
    let w = Srv::writer(env, "slow-w0", p, &env.dir("slow-w"), &["--s3-upload-interval", "200ms", "--s3-lease", "2s", "--s3-gc-grace", "2d", "--s3-gc-interval", "300ms"])?;
    let mut writes = Writes::new(41, 2000);
    let mut ops = fill(&w, &mut writes, 500)?;
    w.uploaded(records(&ops))?;
    let old = state(&ops);
    // A cache of 1 MB and blocks of 16 KB: the reader cannot keep the store, so later queries must fetch.
    let r = Srv::reader(env, "slow-r", p, &env.dir("slow-cache"), &["--s3-refresh", "1d", "--cache-mb", "1", "--cache-block-kb", "16"])?;
    let held = r.storage()?["manifest"].as_u64().ok_or("the reader shows no manifest")?;
    // The writer comes back with a grace time of two seconds (an operator changed it): from now on the reader is
    // too slow for the cleanup, and does not know it.
    w.stop()?;
    let w = Srv::writer(env, "slow-w", p, &env.dir("slow-w"), &["--s3-upload-interval", "200ms", "--s3-lease", "2s", "--s3-gc-grace", "2s", "--s3-gc-interval", "300ms"])?;
    let bucket = env.bucket(p)?;
    let held_keys: BTreeSet<String> = bucket.manifest(held).map_err(|e| e.to_string())?.files.into_values().map(|at| at.key).collect();
    // The queries, and their answers on the old manifest.
    let probes: Vec<u64> = (0..500).step_by(7).collect();
    let word = |st: &State, t: u64| st.get(&t).and_then(|tr| tr.spans.get(&0)).map(|s| s.split(' ').nth(3).unwrap_or("").to_string());
    let words: Vec<String> = probes.iter().filter_map(|t| word(&old, *t)).collect();
    let ask = |srv: &Srv, w: &str| -> Res<Value> { Ok(json!([srv.post("/v1/count", &json!({"filter": {"text": {"words": w}}}))?, srv.post("/v1/search", &json!({"filter": {"text": {"words": w}}, "limit": 5}))?])) };
    let before: Vec<Value> = words.iter().map(|x| ask(&w, x)).collect::<Res<_>>()?;
    ensure!(r.storage()?["cache"]["evicted"].as_u64() > Some(0) || r.storage()?["cache"]["bytes"].as_u64() < Some(4 << 20), "the reader's cache is not small");
    // The writer moves on: every old trace is deleted, new ones come, and the bytes of the deleted ones go.
    for t in old.keys() {
        let op = Op::Delete { trace: *t, records: DELETE_RECORDS };
        send(w.port, &op)?;
        ops.push(op);
    }
    writes.live.clear();
    ops.extend(fill(&w, &mut writes, 150)?);
    w.post("/v1/purge", &json!({}))?;
    w.uploaded(records(&ops))?;
    let new = state(&ops);
    // Longer than the grace time: the cleanup deletes what only the old manifests name.
    wait_for("the cleanup to delete the files of the reader's manifest", 60, || {
        let have: BTreeSet<String> = bucket.list("seg").map_err(|e| e.to_string())?.into_iter().map(|o| o.key).collect();
        Ok(held_keys.iter().all(|k| !have.contains(k)))
    })?;
    ensure!(bucket.manifests().map_err(|e| e.to_string())?.iter().all(|m| m.0 != held), "the cleanup left manifest {held}, older than the grace time");
    let (manifests, _, _) = bucket_is_whole(&bucket, false)?; // what is left is whole
    let s = r.storage()?;
    ensure!(s["manifest"].as_u64() == Some(held) && s["refreshes"] == json!(0), "the reader moved on by itself: the test needs it on manifest {held}: {s}");
    let after: Vec<Value> = words.iter().map(|x| ask(&w, x)).collect::<Res<_>>()?;
    let (mut stale, mut fresh) = (0, 0);
    for (i, x) in words.iter().enumerate() {
        let got = ask(&r, x).map_err(|e| format!("the slow reader failed a query after the cleanup: {e}"))?;
        if got == after[i] {
            fresh += 1;
        } else if got == before[i] && r.storage()?["manifest"].as_u64() == Some(held) {
            stale += 1; // the cache had every block of this query: the answer of the manifest it holds
        } else {
            return Err(format!("the slow reader gave a wrong answer for {x:?}: {got}\nold manifest: {}\nnewest: {}", before[i], after[i]));
        }
    }
    let s = r.storage()?;
    ensure!(s["notFound"].as_u64() > Some(0) && s["retries"].as_u64() > Some(0), "no query of the reader met a deleted object: the test did not test the retry: {s}");
    ensure!(s["manifest"].as_u64() > Some(held), "the reader is still on manifest {held} after its retry");
    // From now on it is on the newest manifest: the whole store is right.
    check(&r, &new, 100, "the slow reader after its retry")?;
    let ws = w.storage()?;
    w.stop()?;
    Ok(json!({"heldManifest": held, "filesOfHeldManifest": held_keys.len(), "queries": words.len(), "answersOfHeldManifest": stale, "answersOfNewestManifest": fresh,
        "readerNotFound": s["notFound"], "readerRetries": s["retries"], "gcDeletedFiles": ws["gc"]["deletedFiles"], "gcDeletedManifests": ws["gc"]["deletedManifests"], "manifestsLeft": manifests}))
}

/// The cache dir of a read-only server stays under its limit (plus one block) while queries run, and the answers
/// stay right.
fn cache_stays_under_its_limit(env: &Env) -> Res<Value> {
    let p = "cache";
    let w = Srv::writer(env, "cache-w", p, &env.dir("cache-w"), &["--s3-upload-interval", "200ms", "--s3-lease", "4s"])?;
    let mut writes = Writes::new(53, 2000);
    let ops = fill(&w, &mut writes, 600)?;
    w.uploaded(records(&ops))?;
    let st = state(&ops);
    let (limit, block) = (1u64 << 20, 16u64 << 10);
    let cache = env.dir("cache-cache");
    let r = Srv::reader(env, "cache-r", p, &cache, &["--cache-mb", "1", "--cache-block-kb", "16", "--s3-refresh", "200ms"])?;
    // Looks at the folder all the time while the queries run.
    let (stop, max) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
    let watch = {
        let (stop, max, cache) = (stop.clone(), max.clone(), cache.clone());
        std::thread::spawn(move || {
            let mut looks = 0u64;
            while !stop.load(Relaxed) {
                max.fetch_max(dir_bytes(&cache), Relaxed);
                looks += 1;
            }
            looks
        })
    };
    let checked = check(&r, &st, usize::MAX, "the reader with a small cache");
    let mut same = 0;
    for t in (0..600).step_by(5) {
        let word = st[&t].spans[&0].split(' ').nth(2).unwrap_or("").to_string();
        let q = json!({"filter": {"text": {"words": word}}, "limit": 5});
        ensure!(r.post("/v1/search", &q)? == w.post("/v1/search", &q)?, "the reader with a small cache gave another answer for {word:?}");
        same += 1;
    }
    stop.store(true, Relaxed);
    let looks = watch.join().map_err(|_| "the watch thread panicked")?;
    let checked = checked?;
    let s = r.storage()?;
    let note = std::fs::metadata(cache.join("cache.json")).map_or(0, |m| m.len());
    let max = max.load(Relaxed);
    ensure!(s["fetchedBytes"].as_u64() > Some(3 * limit) && s["cache"]["evicted"].as_u64() > Some(0), "the queries fetched too little to fill a cache of {limit} bytes: {s}");
    ensure!(max <= limit + block + note, "the cache dir held {max} bytes; the limit is {limit}, a block is {block}");
    ensure!(looks > 100, "the folder was looked at only {looks} times");
    w.stop()?;
    Ok(json!({"limitBytes": limit, "blockBytes": block, "mostBytesInCacheDir": max, "fetchedBytes": s["fetchedBytes"], "evictedBlocks": s["cache"]["evicted"], "searchesCompared": same, "store": checked, "looksAtTheFolder": looks}))
}

/// The blocks in the cache dir of a reader: each file with the key of its object, as the reader writes it in the name.
fn cached_blocks(cache: &Path) -> Res<Vec<(PathBuf, String)>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(cache).map_err(s)? {
        let path = e.map_err(s)?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if let Some((key, _)) = name.split_once('@') {
            out.push((path, key.to_string()));
        }
    }
    Ok(out)
}

/// The files of `cache` that hold `word` as plain bytes (a block of a file that is not compressed there).
fn files_with(cache: &Path, word: &str) -> Res<Vec<String>> {
    // A block can go between the list and the read.
    let holds = |p: &Path| std::fs::read(p).is_ok_and(|b| b.windows(word.len()).any(|w| w == word.as_bytes()));
    Ok(std::fs::read_dir(cache).map_err(s)?.flatten().filter(|e| holds(&e.path())).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
}

/// Traces are deleted and purged, and the cleanup of the writer deleted their objects: no read-only server keeps a
/// block of them in its cache dir once it shows the new manifest. Three servers: one that runs all the time, one that
/// was stopped before the delete and starts after the cleanup, one that answers from a full copy.
fn a_reader_lets_go_of_purged_files(env: &Env) -> Res<Value> {
    let p = "let-go";
    let w = Srv::writer(env, "let-go-w", p, &env.dir("let-go-w"), &["--s3-upload-interval", "100ms", "--s3-lease", "2s", "--s3-gc-grace", "2s", "--s3-gc-interval", "200ms"])?;
    let mut writes = Writes::new(77, 600);
    let mut ops = fill(&w, &mut writes, 30)?;
    // The planted word is in the text and in the id of a score: the text of a block can be compressed.
    let word = "qzxplantedwordjvk";
    for t in 100..130 {
        for op in [Op::Put { trace: t, spans: vec![(0, format!("{word} {}", writes.rng.text(600)))] }, Op::Score { trace: t, name: format!("{word}{t}"), value: 0.5 }] {
            send(w.port, &op)?;
            ops.push(op);
        }
    }
    w.uploaded(records(&ops))?;
    let st = state(&ops);
    let bucket = env.bucket(p)?;
    let (caches, copy) = (["runs", "stopped", "copy"].map(|n| env.dir(&format!("let-go-cache-{n}"))), env.dir("let-go-copy"));
    let start = |i: usize, name: &str| Srv::reader(env, name, p, &caches[i], &["--s3-refresh", "200ms"]);
    let mut held = Vec::new();
    let mut read_all = |r: &Srv, i: usize| -> Res<()> {
        wait_for("the reader to show the writes", 60, || Ok(r.storage()?["walSeq"].as_u64() >= Some(records(&ops))))?;
        check(r, &st, usize::MAX, "the reader before the delete")?;
        ensure!(count_of(r, json!({"text": {"words": word}}))? == 30, "the planted word is not in 30 spans");
        held.push(files_with(&caches[i], word)?);
        Ok(())
    };
    let runs = start(0, "let-go-runs")?;
    read_all(&runs, 0)?;
    let stopped = start(1, "let-go-stopped")?;
    read_all(&stopped, 1)?;
    stopped.stop()?;
    // This one reads through the bucket first; then it starts again with a copy.
    let copies = start(2, "let-go-before-copy")?;
    read_all(&copies, 2)?;
    copies.stop()?;
    let copies = Srv::reader(env, "let-go-copies", p, &caches[2], &["--s3-refresh", "200ms", "--copy-dir", &copy.to_string_lossy()])?;
    wait_for("the copy to answer", 60, || Ok(copies.storage()?["copy"]["answers"] == true))?;
    ensure!(held.iter().all(|h| !h.is_empty()), "no cached block holds the planted word as plain bytes, so a search for it proves nothing: {held:?}");
    // Every object of now goes: the purge writes the segments again.
    for t in 100..130 {
        ops.push(w.write(Op::Delete { trace: t, records: DELETE_RECORDS })?);
    }
    w.uploaded(records(&ops))?;
    let had: BTreeSet<String> = bucket.list("seg").map_err(s)?.into_iter().map(|o| o.key).collect();
    w.post("/v1/purge", &json!({}))?;
    let keys = || -> Res<BTreeSet<String>> { Ok(bucket.newest().map_err(s)?.ok_or("no manifest")?.0.files.into_values().map(|at| at.key).collect()) };
    wait_for("the cleanup to delete what the newest manifest does not name", 60, || {
        let (named, there) = (keys()?, bucket.list("seg").map_err(s)?);
        Ok(there.iter().all(|o| named.contains(&o.key)) && had.iter().any(|k| !named.contains(k)))
    })?;
    let stopped = start(1, "let-go-again")?;
    let st = state(&ops);
    let mut blocks = Vec::new();
    for (r, cache, what) in [(&runs, &caches[0], "a server that runs"), (&stopped, &caches[1], "a server that starts again"), (&copies, &caches[2], "a server with a copy")] {
        let n = bucket.newest().map_err(s)?.ok_or("no manifest")?.0.n;
        // (A copy that has the files of a renewed lease keeps the number it shows: there the wait for the blocks is all.)
        wait_for(&format!("{what} to show manifest {n}"), 60, || r.storage().map(|s| s["copy"].is_object() || s["manifest"].as_u64() >= Some(n)))?;
        let named: BTreeSet<String> = keys()?.iter().map(|k| k.trim_start_matches("seg/").replace('/', "_")).collect();
        let left = || -> Res<Vec<String>> { Ok(cached_blocks(cache)?.into_iter().filter(|(_, key)| !named.contains(key)).map(|(p, _)| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect()) };
        // The last query of the old state can end a moment after the move, and a copy moves after a download.
        let gone = wait_for("the old blocks to go", 10, || Ok(left()?.is_empty()));
        let with_word = files_with(cache, word)?;
        ensure!(gone.is_ok() && with_word.is_empty(), "{what}: manifest {n} does not name the files of {} cached blocks: {:?}; the planted word is in {with_word:?}", left()?.len(), left()?);
        check(r, &st, usize::MAX, what)?;
        let c = r.storage()?;
        ensure!(c["notFound"] == json!(0), "{what} met a deleted object: {c}");
        let on_disk: u64 = cached_blocks(cache)?.iter().map(|(p, _)| std::fs::metadata(p).map_or(0, |m| m.len())).sum();
        ensure!(c["cache"]["bytes"] == json!(on_disk) && c["cache"]["blocks"] == json!(cached_blocks(cache)?.len()), "{what}: the cache counts {} and its folder holds {on_disk} bytes", c["cache"]);
        blocks.push(c["cache"]["blocks"].clone());
    }
    w.stop()?;
    Ok(json!({"plantedWordWasIn": held, "blocksAfter": blocks}))
}

/// What a cold query costs in requests: a new read-only server with an empty cache dir. For each query, the GETs
/// and the bytes it fetched the first time, and the second time (which must fetch nothing: the blocks are in the
/// cache). Counts only. The store is small (a few MB): a block of 256 KB is a large share of each file here, so
/// these counts say little about a large store. `S3_COLD_RESULT=<file>` writes them to a file.
fn cold_queries_count_requests(env: &Env) -> Res<Value> {
    let p = "cold";
    let w = Srv::writer(env, "cold-w", p, &env.dir("cold-w"), &["--s3-upload-interval", "200ms", "--s3-lease", "4s", "--s3-gc-grace", "30m"])?;
    let mut writes = Writes::new(97, 2000);
    let ops = fill(&w, &mut writes, 600)?;
    w.uploaded(records(&ops))?;
    let st = state(&ops);
    w.stop()?; // the last commit and its merges are in the bucket: the store does not change under the counts
    let bucket = env.bucket(p)?;
    let (m, _) = bucket.newest().map_err(|e| e.to_string())?.ok_or("no manifest")?;
    let w = Srv::writer(env, "cold-w2", p, &env.dir("cold-w"), &["--s3-lease", "30s", "--s3-gc-grace", "30m"])?; // the answers to compare with
    // No refresh by the timer while the test runs (a refresh is a LIST request): the longest time the writer's
    // grace time allows. The default blocks and limit.
    let r = Srv::reader(env, "cold-r", p, &env.dir("cold-cache"), &["--s3-refresh", "15m"])?;
    let counts = |s: &Value| (s["requests"].as_u64().unwrap_or(0), s["fetchedBytes"].as_u64().unwrap_or(0), s["cache"]["hits"].as_u64().unwrap_or(0), s["cache"]["misses"].as_u64().unwrap_or(0));
    let open = counts(&r.storage()?);
    let t = *st.keys().nth(300).ok_or("no trace")?;
    let word = st[&t].spans[&0].split(' ').nth(4).unwrap_or("").to_string();
    let phrase = st[&t].spans[&1].split(' ').skip(5).take(3).collect::<Vec<_>>().join(" ");
    let queries: Vec<(&str, &str, String, Value)> = vec![
        ("count of all spans", "POST", "/v1/count".into(), json!({})),
        ("count of the spans with one word", "POST", "/v1/count".into(), json!({"filter": {"text": {"words": word}}})),
        ("count of the spans with a phrase of 3 words", "POST", "/v1/count".into(), json!({"filter": {"text": {"phrase": phrase}}})),
        ("the 10 newest spans with one word", "POST", "/v1/search".into(), json!({"filter": {"text": {"words": word}}, "limit": 10})),
        ("the 20 newest spans", "POST", "/v1/search".into(), json!({"limit": 20})),
        ("the 50 newest traces", "POST", "/v1/traces/find".into(), json!({"limit": 50})),
        ("sums of all spans (the saved sums)", "POST", "/v1/aggregate".into(), json!({"groupBy": "all", "metrics": ["totalTokens", "durationMs"]})),
        ("sums by span name (reads columns of every span)", "POST", "/v1/aggregate".into(), json!({"groupBy": {"field": "name"}, "metrics": ["durationMs"]})),
        ("one trace, every span with its text", "GET", format!("/v1/traces/{}", trace_id(t)), Value::Null),
        ("the span list of one trace, no text", "GET", format!("/v1/traces/{}/spans", trace_id(t)), Value::Null),
    ];
    let ask = |srv: &Srv, method: &str, path: &str, body: &Value| if method == "GET" { srv.get(path) } else { srv.post(path, body) };
    let mut rows = Vec::new();
    for (what, method, path, body) in &queries {
        let c0 = counts(&r.storage()?);
        let first = ask(&r, method, path, body)?;
        let c1 = counts(&r.storage()?);
        let second = ask(&r, method, path, body)?;
        let c2 = counts(&r.storage()?);
        let want = ask(&w, method, path, body)?;
        ensure!(first == want && second == want, "{what}: the read-only server's answer differs from the writer's");
        ensure!(c2.0 == c1.0 && c2.1 == c1.1, "{what}: the second run sent {} requests; its blocks are in the cache", c2.0 - c1.0);
        rows.push(json!({"query": what, "first": {"requests": c1.0 - c0.0, "bytes": c1.1 - c0.1, "blocksFromCache": c1.2 - c0.2, "blocksFetched": c1.3 - c0.3},
            "second": {"requests": c2.0 - c1.0, "bytes": c2.1 - c1.1, "blocksFromCache": c2.2 - c1.2}}));
    }
    ensure!(rows[1]["first"]["requests"].as_u64() > Some(0), "the first word query fetched nothing: the store is too small for this test");
    let s = r.storage()?;
    let out = json!({
        "test": "cold_queries_count_requests", "what": "a new read-only magpie-server on a bucket, empty cache dir; requests (GET and LIST) and bytes per query, first and second run. Counts, no times",
        "service": env.service(), "limits": "one small store: with 256 KB blocks the open fetches a large share of it",
        "store": {"spans": st.values().map(|t| t.spans.len()).sum::<usize>(), "traces": st.len(), "files": m.files.len(), "bytes": m.bytes()},
        "blockBytes": s["cache"]["blockBytes"], "open": {"requests": open.0, "bytes": open.1},
        "queries": rows, "atTheEnd": {"requests": s["requests"], "fetchedBytes": s["fetchedBytes"], "cacheBytes": s["cache"]["bytes"], "cacheBlocks": s["cache"]["blocks"]},
    });
    if let Some(path) = std::env::var_os("S3_COLD_RESULT") {
        std::fs::write(&path, format!("{}\n", serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?)).map_err(|e| e.to_string())?;
    }
    w.stop()?;
    Ok(json!({"open": out["open"], "storeBytes": m.bytes(), "queries": rows.len(), "requestsOfAllFirstRuns": rows.iter().map(|q| q["first"]["requests"].as_u64().unwrap_or(0)).sum::<u64>(), "fetchedBytesAtTheEnd": s["fetchedBytes"]}))
}

/// What the list of one user cost a new reader before ANU-132: this test on the engine of commit 32da972b (D552, D553).
/// [block size, then the requests and the bytes of the first list, then of the same list again].
const LIST_OF_A_USER_BEFORE: [[u64; 5]; 3] = [[16 << 10, 42, 2_293_760, 0, 0], [64 << 10, 27, 3_407_872, 0, 0], [256 << 10, 16, 4_194_304, 0, 0]];

/// The traces of one user (the first page of 50), on a new reader with an empty cache: no more requests and no more
/// bytes than `LIST_OF_A_USER_BEFORE`, at every size of a block. 78,000 traces of 500 users in 6
/// segments: each has 26,000 documents (a trace and a session each), more than half of the least cap of a merge
/// (merge.rs `MIN_SHARE_DOCS`), so none is merged and the numbers are the same in every run.
fn the_list_of_one_user_costs_a_reader_no_more_than_before(env: &Env) -> Res<Value> {
    let dir = env.dir("list-of-a-user");
    let b = env.bucket("list-of-a-user")?;
    let p = prepare(&b, &dir, quick()).map_err(s)?;
    let st = magpiedb::Store::open(&dir, store_opts()).map_err(s)?;
    let up = p.attach(&st).map_err(s)?;
    let mut rng = Rng(11);
    for c in 0..6 {
        let spans = (0..13_000).map(|i| {
            let mut sp = magpiedb::Span::new(format!("{:016x}{:016x}", rng.next(), rng.next()), format!("{:016x}", rng.next()), "agent_run", 1_764_000_000_000 + c * 13_000 + i);
            sp.user_id = Some(format!("user-{}", rng.next() % 500));
            sp.session_id = Some(format!("session-{:016x}", rng.next()));
            sp.name = format!("agent {}", rng.next() % 40);
            sp
        });
        st.write(spans.collect::<Vec<_>>()).map_err(s)?;
        st.commit().map_err(s)?;
    }
    let q = magpiedb::TraceQuery { filter: magpiedb::TraceFilter { user_id: Some("user-7".into()), ..Default::default() }, ..Default::default() };
    let want = st.find_traces(&q).map_err(s)?;
    let segments = st.segments().map_err(s)?.iter().filter(|s| s.index == "traces").count();
    ensure!(want.traces.len() == 50 && want.next_cursor.is_some() && segments == 6, "{} traces of the user on the page, {segments} segments", want.traces.len());
    st.close().map_err(s)?;
    up.finish().map_err(s)?;
    let (mut rows, mut more) = (vec![], vec![]);
    for [block, before @ ..] in LIST_OF_A_USER_BEFORE {
        for ids_only in [false, true] {
            let opts = magpie_s3::ReaderOptions { block_bytes: block, ..Default::default() };
            let r = magpie_s3::Reader::open(&b, &env.dir(&format!("list-of-a-user-{block}-{ids_only}")), opts).map_err(s)?;
            let st = r.store().map_err(s)?;
            let open = r.counters();
            let mut now = [0; 4];
            let mut had = open;
            for call in 0..2 {
                if ids_only {
                    let got = st.find_trace_ids(&q).map_err(s)?;
                    ensure!(got.count == want.count && got.next_cursor == want.next_cursor && got.trace_ids.iter().eq(want.traces.iter().map(|t| &t.trace_id)), "block {block}: the ids of the reader are not those of the writer");
                } else {
                    ensure!(st.find_traces(&q).map_err(s)? == want, "block {block}: the list of the reader is not that of the writer");
                }
                let c = r.counters();
                (now[2 * call], now[2 * call + 1]) = (c.0 - had.0, c.1 - had.1);
                had = c;
            }
            if now.iter().zip(&before).any(|(n, b)| n > b) {
                more.push(format!("block {block}, ids only {ids_only}: {now:?}, before {before:?}"));
            }
            rows.push(json!({"block": block, "idsOnly": ids_only, "open": [open.0, open.1], "first": now[..2], "again": now[2..], "before": before}));
            st.close().map_err(s)?;
        }
    }
    ensure!(more.is_empty(), "the list of one user costs more than before ANU-132 (requests, bytes; first, again):\n{}", more.join("\n"));
    Ok(json!(rows))
}

/// The rules for a folder that has a store already (README "S3": "The folder and the bucket").
fn a_folder_and_its_bucket(env: &Env) -> Res<Value> {
    let p = "folder";
    let lease = ["--s3-upload-interval", "200ms", "--s3-lease", "30s"];
    let d1 = env.dir("folder-1");
    let w = Srv::writer(env, "folder-w", p, &d1, &lease)?;
    let mut writes = Writes::new(67, 200);
    let mut ops = Vec::new();
    for _ in 0..80 {
        let op = writes.next();
        send(w.port, &op)?;
        ops.push(op);
    }
    w.uploaded(records(&ops[..40]))?;
    w.kill();
    // The same folder again, at once, with no take-over: it owns the lease. Nothing is lost: the write log is
    // on the disk, and what was not uploaded is uploaded now.
    let w = Srv::writer(env, "folder-w-again", p, &d1, &lease)?;
    check(&w, &state(&ops), usize::MAX, "the same folder after a kill")?;
    w.uploaded(records(&ops))?;
    // A second process on the same folder is refused, and does not fence the first.
    let second = Srv::writer(env, "folder-w-twice", p, &d1, &lease).err().ok_or("two servers ran on one folder")?;
    ensure!(second.contains("another process"), "the refusal does not say why: {second}");
    for _ in 0..10 {
        let op = writes.next();
        send(w.port, &op)?;
        ops.push(op);
    }
    ensure!(w.storage()?["fenced"].is_null(), "the writer was fenced by a second process on its own folder");
    let out = w.stop()?;
    ensure!(out.contains("the last commit is in the bucket"), "no last upload at the stop: {out}");
    let bucket = env.bucket(p)?;
    let (m, _) = bucket.newest().map_err(|e| e.to_string())?.ok_or("no manifest")?;
    let stopped = records(&ops);
    ensure!(m.wal_seq == stopped, "the newest manifest holds log record {} after a clean stop; the {} accepted writes end at record {stopped}", m.wal_seq, ops.len());
    // A folder with a store that never was in this bucket: refused.
    let other = env.dir("folder-other");
    let o = Srv::writer(env, "folder-other", "folder-other-prefix", &other, &lease)?;
    send(o.port, &Op::Put { trace: 1, spans: vec![(0, "another store".into())] })?;
    o.stop()?;
    let refused = Srv::writer(env, "folder-other-2", p, &other, &[&lease[..], &["--s3-take-over"]].concat()).err().ok_or("a folder with another store became the writer of the prefix")?;
    ensure!(refused.contains("was not uploaded to") && refused.contains("empty --dir"), "the refusal does not say what to do: {refused}");
    // The disk is put back to an older state: a copy of the folder, made while the writer runs and is idle; the
    // same writer then writes more. On the copy, the newest manifest is by the folder's own writer, but newer.
    let w = Srv::writer(env, "folder-w-3", p, &d1, &lease)?;
    w.uploaded(stopped)?;
    std::thread::sleep(Duration::from_millis(700)); // the commit timer and merges are quiet
    let backup = env.dir("folder-1-backup");
    ensure!(Command::new("cp").arg("-R").arg(&d1).arg(&backup).status().is_ok_and(|s| s.success()), "cp failed");
    for _ in 0..20 {
        let op = writes.next();
        send(w.port, &op)?;
        ops.push(op);
    }
    w.stop()?;
    // With a write of its own, that the bucket does not have: refused, and nothing changed.
    let own_write = |d: &Path| -> Res<()> {
        let st = magpiedb::Store::open(d, store_opts()).map_err(s)?;
        st.write(vec![magpiedb::Span::new("plain-trace", "s", "k", 1)]).map_err(s)?;
        st.close().map_err(s)
    };
    let dirty = env.dir("folder-1-backup-dirty");
    ensure!(Command::new("cp").arg("-R").arg(&backup).arg(&dirty).status().is_ok_and(|s| s.success()), "cp failed");
    own_write(&dirty)?;
    let was = tree(&dirty);
    let old = Srv::writer(env, "folder-backup-dirty", p, &dirty, &[&lease[..], &["--s3-take-over"]].concat()).err().ok_or("a folder that is older than the bucket and has writes of its own became the writer")?;
    ensure!(old.contains("is older than") && old.contains(&format!("cannot catch up: it holds writes after write {stopped}")) && old.contains("empty --dir"), "the refusal does not say what to do: {old}");
    ensure!(changes(&was, &tree(&dirty)).is_empty(), "a refused folder changed: {:?}", changes(&was, &tree(&dirty)));
    // With nothing of its own: it waits for the lease as an empty folder does (the writer of the first folder could be
    // alive), and then downloads only what is missing.
    let soon = Srv::writer(env, "folder-backup-soon", p, &backup, &lease).err().ok_or("an older folder took the store during the lease of another writer")?;
    ensure!(soon.contains("another writer may hold"), "the refusal does not say why: {soon}");
    let w = Srv::writer(env, "folder-backup", p, &backup, &[&lease[..], &["--s3-take-over"]].concat())?;
    ensure!(w.output().contains("was behind") && w.output().contains("it caught up to manifest"), "the start does not say that the folder caught up: {}", w.output());
    check(&w, &state(&ops), usize::MAX, "an older folder that caught up")?;
    w.stop()?;
    // Another folder takes the store (empty folder: from the bucket) and writes. The first folder is then refused.
    let d2 = env.dir("folder-2");
    let w2 = Srv::writer(env, "folder-w2", p, &d2, &[&lease[..], &["--s3-take-over"]].concat())?;
    check(&w2, &state(&ops), usize::MAX, "an empty folder, from the bucket")?;
    for _ in 0..10 {
        let op = writes.next();
        send(w2.port, &op)?;
        ops.push(op);
    }
    w2.stop()?;
    let dirty = env.dir("folder-1-dirty");
    ensure!(Command::new("cp").arg("-R").arg(&d1).arg(&dirty).status().is_ok_and(|s| s.success()), "cp failed");
    own_write(&dirty)?;
    let refused = Srv::writer(env, "folder-w-4-dirty", p, &dirty, &[&lease[..], &["--s3-take-over"]].concat()).err().ok_or("a folder with writes of its own became the writer again after another folder wrote")?;
    ensure!(refused.contains("another writer") && refused.contains("cannot catch up: it holds writes") && refused.contains("empty --dir"), "the refusal does not say what to do: {refused}");
    // The first folder has nothing that the bucket does not have: it catches up, and is the writer again.
    let w = Srv::writer(env, "folder-w-4", p, &d1, &[&lease[..], &["--s3-take-over"]].concat())?;
    check(&w, &state(&ops), usize::MAX, "the first folder, after another folder wrote")?;
    w.stop()?;
    // A download that did not finish (the marker is left): the next start downloads again.
    let d3 = env.dir("folder-3");
    std::fs::create_dir_all(&d3).map_err(|e| e.to_string())?;
    std::fs::write(d3.join("s3-restoring"), b"").map_err(|e| e.to_string())?;
    std::fs::write(magpiedb::testing::live(&d3).join("meta.json"), b"half").map_err(|e| e.to_string())?;
    let w3 = Srv::writer(env, "folder-w3", p, &d3, &[&lease[..], &["--s3-take-over"]].concat())?;
    let checked = check(&w3, &state(&ops), usize::MAX, "a folder with a download that did not finish")?;
    w3.stop()?;
    Ok(json!({"writes": ops.len(), "store": checked}))
}

/// Kills the writer at a random moment while it takes writes and uploads, again and again. After each kill a new
/// writer starts on an empty folder, from the bucket. Its store must be exactly the first S writes, where S is the
/// write number in the newest manifest: both indexes at that one commit, every trace whole. And S is at least
/// what the dead writer had reported as uploaded, and at most what was sent.
fn crash_loop(env: &Env) -> Res<Value> {
    let p = "crash";
    let kills: usize = std::env::var("S3_CRASH_KILLS").ok().and_then(|v| v.parse().ok()).unwrap_or(20);
    let bucket = env.bucket(p)?;
    let args = ["--s3-take-over", "--s3-upload-interval", "100ms", "--s3-lease", "4s", "--s3-gc-grace", "3s", "--s3-gc-interval", "500ms"];
    let mut writes = Writes::new(79, 400);
    let mut ops: Vec<Op> = Vec::new();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut rounds = Vec::new();
    let (mut lost_total, mut in_flight_kept, mut moved) = (0usize, 0, 0);
    // What the last kill left open: the writes accepted since the round's start, the write with no answer, and
    // the write number that the dead writer had reported as uploaded.
    let mut open: Option<(Vec<Op>, Option<Op>, u64)> = None;
    for round in 0..=kills {
        let dir = env.dir(&format!("crash-{round}"));
        let w = Srv::writer(env, &format!("crash-w{round}"), p, &dir, &args).map_err(|e| format!("round {round}: the writer did not start from the bucket: {e}"))?;
        // The log record of the manifest that this writer started from, and S, the writes up to it. (Not read from the
        // bucket right after the kill: a PUT that the dead writer had sent can still arrive in MinIO a moment later.)
        let at = w.storage()?["walSeq"].as_u64().ok_or("no walSeq")?;
        if let Some((accepted, sent, reported)) = open.take() {
            let before = ops.len();
            ops.extend(accepted);
            ensure!(at >= reported, "round {round}: the dead writer reported log record {reported} as uploaded, the new writer starts at record {at}");
            // A write that was sent and has no answer may be in the store or not.
            let most = records(&ops) + sent.as_ref().map_or(0, Op::records);
            ensure!(at <= most, "round {round}: the new writer starts at log record {at}, but the writes sent end at record {most}");
            if at > records(&ops) {
                ops.extend(sent);
                in_flight_kept += 1;
            }
            let s = writes_at(&ops, at).map_err(|e| format!("round {round}: {e}"))?;
            let lost = ops.len() - s;
            ops.truncate(s);
            lost_total += lost;
            moved += usize::from(s > before);
            rounds.push(json!({"kill": round, "acceptedBeforeTheKill": s + lost - before, "inTheStoreAfter": s, "logRecord": at, "reportedUploaded": reported, "acceptedButNotUploaded": lost}));
        }
        ensure!(at == records(&ops), "round {round}: the store starts at log record {at}, the reference ends at record {}", records(&ops));
        let st = state(&ops);
        let checked = check(&w, &st, 300, &format!("round {round}, after {round} kills"))?;
        if let Some(last) = rounds.last_mut() {
            last["store"] = checked.clone();
        }
        if round == kills {
            bucket_is_whole(&bucket, true)?;
            w.stop()?;
            break;
        }
        writes.reset(&st);
        // One thread sends writes, one after another. `sent` is the write that has no answer yet.
        let acked: Arc<Mutex<(Vec<Op>, Option<Op>)>> = Arc::new(Mutex::new((Vec::new(), None)));
        let stop = Arc::new(AtomicBool::new(false));
        let sender = {
            let (acked, stop, port) = (acked.clone(), stop.clone(), w.port);
            let mut local = std::mem::replace(&mut writes, Writes::new(1, 1));
            std::thread::spawn(move || {
                while !stop.load(Relaxed) {
                    let op = local.next();
                    acked.lock().unwrap().1 = Some(op.clone());
                    if send(port, &op).is_err() {
                        break; // the server is dead: this write has no answer
                    }
                    let mut a = acked.lock().unwrap();
                    a.0.push(op);
                    a.1 = None;
                }
                local
            })
        };
        // The kill comes at a random time; until then, note what the writer says it has uploaded.
        // Not before some writes are accepted (10 to 70), however slow the machine is; not later than 10 s.
        let (life, at_least) = (Duration::from_millis((150 + rng.below(1400)) * scale()), 10 + rng.below(60) as usize);
        let (born, mut reported) = (Instant::now(), records(&ops));
        while (born.elapsed() < life || acked.lock().unwrap().0.len() < at_least) && born.elapsed() < Duration::from_secs(10 * scale()) {
            if let Ok(s) = w.storage() {
                reported = reported.max(s["walSeq"].as_u64().unwrap_or(0));
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        w.kill();
        stop.store(true, Relaxed);
        writes = sender.join().map_err(|_| "the sender thread panicked")?;
        let (accepted, sent) = std::mem::take(&mut *acked.lock().unwrap());
        open = Some((accepted, sent, reported));
    }
    ensure!(moved >= kills / 2, "the store grew in only {moved} of {kills} rounds: the kills came too early to test uploads");
    let out = json!({
        "test": "crash_loop", "what": "kill -9 of the writer server at a random moment, then a new writer on an empty folder from the bucket; its store is compared with the first S accepted writes (S: the writes up to the log record of the manifest it started from; a delete takes two records)",
        "service": env.service(), "kills": kills, "writesInTheStoreAtTheEnd": ops.len(),
        "acceptedWritesLostWithTheDisk": lost_total, "roundsWhereTheStoreGrew": moved, "writesWithNoAnswerThatWereInTheStore": in_flight_kept,
        "wrongStores": 0, "kills_detail": rounds,
    });
    if let Some(path) = std::env::var_os("S3_CRASH_RESULT") {
        std::fs::write(&path, format!("{}\n", serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?)).map_err(|e| e.to_string())?;
    }
    Ok(json!({"kills": kills, "writesInTheStoreAtTheEnd": ops.len(), "acceptedWritesLostWithTheDisk": lost_total, "roundsWhereTheStoreGrew": moved}))
}

type Test = fn(&Env) -> Res<Value>;

/// A download from the bucket (`magpie_s3::restore`, the function that a start on an empty folder uses) into a
/// folder that a store has open as a writer is refused and changes nothing. It once ran: it put the `meta.json` of
/// the manifest over the one of the live store, and a commit of that store was gone after a crash.
fn a_download_needs_the_folder(env: &Env) -> Res<Value> {
    let p = "download";
    let d = env.dir("download-1");
    let w = Srv::writer(env, "download-w", p, &d, &["--s3-upload-interval", "200ms", "--s3-lease", "30s"])?;
    let mut writes = Writes::new(71, 50);
    let ops: Vec<Op> = (0..20).map(|_| writes.next()).collect();
    for op in &ops {
        send(w.port, op)?;
    }
    w.uploaded(records(&ops))?;
    w.stop()?;
    let b = env.bucket(p)?;
    let (m, _) = b.newest().map_err(|e| e.to_string())?.ok_or("the writer left no manifest")?;
    // The folder as a plain store (no bucket), open as a writer, with one more commit.
    let opts = magpiedb::Options { commit_interval: None, durability: magpiedb::Durability::Os, ..Default::default() };
    let st = magpiedb::Store::open(&d, opts.clone()).map_err(|e| e.to_string())?;
    st.write(vec![magpiedb::Span::new("plain-trace", "s", "k", 1)]).map_err(|e| e.to_string())?;
    st.commit().map_err(|e| e.to_string())?;
    let metas = |d: &Path| [std::fs::read(magpiedb::testing::live(&d).join("meta.json")), std::fs::read(magpiedb::testing::live(&d).join("traces").join("meta.json"))].map(|r| r.unwrap_or_default());
    let before = metas(&d);
    let refused = magpie_s3::restore(&b, &d, &m).err().ok_or("a download ran into a folder that a store has open as a writer")?.to_string();
    ensure!(refused.contains("another writer"), "the refusal does not say why: {refused}");
    ensure!(metas(&d) == before && !d.join("s3-restoring").exists(), "a refused download changed the folder"); // no commit runs: no merge saves a meta.json in between
    ensure!(st.get_trace("plain-trace").map_err(|e| e.to_string())?.len() == 1, "the live store lost its commit");
    st.close().map_err(|e| e.to_string())?;
    // With no store open, the same call downloads into a new folder, and the folder opens as the store of the manifest.
    let d2 = env.dir("download-2");
    magpie_s3::restore(&b, &d2, &m).map_err(|e| e.to_string())?;
    // A folder that is a store is never written over, also when no store is open on it: the look at the folder and
    // the download are one step under the lock.
    let again = magpie_s3::restore(&b, &d, &m).err().ok_or("a download ran over a store")?.to_string();
    ensure!(again.contains("is not empty") && metas(&d) == before, "a download into a store: {again}");
    // A folder with a download that did not finish (its mark is there) is not a store: a plain open is refused,
    // so nothing can be committed into it that the next try of the download would write over. The download runs
    // again on it and ends it.
    std::fs::write(d2.join("s3-restoring"), b"").map_err(|e| e.to_string())?;
    let unfinished = magpiedb::Store::open(&d2, opts.clone()).err().ok_or("a store opened on a download that did not finish")?.to_string();
    ensure!(unfinished.contains("did not finish"), "the refusal does not say why: {unfinished}");
    magpie_s3::restore(&b, &d2, &m).map_err(|e| e.to_string())?;
    ensure!(!d2.join("s3-restoring").exists(), "the download that ran again left its mark");
    let copy = magpiedb::Store::open(&d2, opts).map_err(|e| e.to_string())?;
    let spans = copy.span_count();
    ensure!(spans > 0 && copy.get_trace("plain-trace").map_err(|e| e.to_string())?.is_empty(), "the download is not the store of the manifest: {spans} spans");
    copy.close().map_err(|e| e.to_string())?;
    Ok(json!({"spans_in_the_download": spans}))
}

/// `magpie-server backup` (ANU-114) of the folder of a writer, while it runs: the folder is a whole local store, so
/// the copy is its last commit, a plain store (no note of the bucket: it is not a writer of the bucket). The cache
/// folder of a reader is no store: the backup refuses it and makes nothing (back up the bucket, or the writer).
fn a_backup_of_the_folder_of_a_writer(env: &Env) -> Res<Value> {
    let p = "backup";
    let d = env.dir("backup-w");
    let w = Srv::writer(env, "backup-w", p, &d, &["--s3-upload-interval", "200ms", "--s3-lease", "30s"])?;
    let mut writes = Writes::new(73, 50);
    let ops: Vec<Op> = (0..30).map(|_| writes.next()).collect();
    for op in &ops {
        send(w.port, op)?;
    }
    // The newest manifest holds the last write: the commit on disk does too, and no write comes before the backup.
    w.uploaded(records(&ops))?;
    // Output in files, never pipes (docs/agents/lessons.md, the hang in `Command::output()`).
    let backup = |from: &Path, to: &Path, name: &str| -> Res<(std::process::ExitStatus, String, String)> {
        let (o, e) = (env.dir(&format!("{name}.out")), env.dir(&format!("{name}.err")));
        let status = Command::new(env!("CARGO_BIN_EXE_magpie-server"))
            .args(["backup", "--dir", &from.to_string_lossy(), "--to", &to.to_string_lossy()])
            .stdout(std::fs::File::create(&o).map_err(s)?)
            .stderr(std::fs::File::create(&e).map_err(s)?)
            .status()
            .map_err(s)?;
        Ok((status, std::fs::read_to_string(&o).unwrap_or_default(), std::fs::read_to_string(&e).unwrap_or_default()))
    };
    let copy = env.dir("backup-copy");
    let (status, out, err) = backup(&d, &copy, "backup-1")?;
    ensure!(status.success(), "the backup of the writer's folder failed ({status}): {err}");
    let r: Value = serde_json::from_str(out.trim()).map_err(s)?;
    ensure!(r["walSeq"] == records(&ops), "the copy is not at log record {}: {r}", records(&ops));
    // The writer goes on.
    for _ in 0..5 {
        send(w.port, &writes.next())?;
    }
    let st = state(&ops);
    let names: BTreeSet<String> = std::fs::read_dir(magpiedb::testing::live(&copy)).map_err(s)?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    ensure!(!names.iter().any(|n| n.starts_with("s3-")), "the copy has a file of the bucket: {names:?}");
    let c = magpiedb::Store::open(&copy, magpiedb::Options { read_only: true, ..Default::default() }).map_err(s)?;
    let want: u64 = st.values().map(|t| t.spans.len() as u64).sum();
    ensure!(c.span_count() == want && r["spans"] == want, "the copy has {} spans ({r}), the writes {want}", c.span_count());
    for (t, tr) in &st {
        let got: BTreeMap<u64, String> = c.get_trace(&trace_id(*t)).map_err(s)?.into_iter().map(|sp| (u64::from_str_radix(&sp.span_id, 16).unwrap() - 1, sp.input)).collect();
        ensure!(got == tr.spans, "trace {t} of the copy is not the trace of the writes");
    }
    drop(c);
    // A reader's cache folder.
    let cache = env.dir("backup-cache");
    let reader = Srv::reader(env, "backup-r", p, &cache, &[])?;
    let not = env.dir("backup-of-cache");
    let (status, _, err) = backup(&cache, &not, "backup-2")?;
    ensure!(status.code() == Some(1) && err.contains("the cache folder of a read-only server on a bucket (--cache-dir) is not a store"), "the backup of a reader's cache folder: {status}: {err}");
    ensure!(!not.exists(), "a refused backup made its folder");
    drop(reader);
    w.stop()?;
    Ok(json!({"spans": want, "files": r["files"]}))
}

// ---------- the door (gate D, docs/DESIGN-UPGRADE.md A3) ----------

fn s(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Every file and folder under `d`: the bytes of a file, None for a folder. Empty when `d` is not there.
fn tree(d: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![d.to_path_buf()];
    while let Some(p) = todo.pop() {
        let Ok(list) = std::fs::read_dir(&p) else { continue };
        for e in list.flatten() {
            let rel = e.path().strip_prefix(d).unwrap().to_path_buf();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                todo.push(e.path());
                out.insert(rel, None);
            } else if let Ok(b) = std::fs::read(e.path()) {
                out.insert(rel, Some(b));
            }
        }
    }
    out
}

/// What differs between two looks at a folder, but for the empty lock files that an open may make (A-I3).
fn changes(before: &BTreeMap<PathBuf, Option<Vec<u8>>>, after: &BTreeMap<PathBuf, Option<Vec<u8>>>) -> Vec<String> {
    let lock = |p: &PathBuf, v: &Option<Vec<u8>>| [".magpie-writer.lock", "s3-writer.lock"].iter().any(|l| p == Path::new(l)) && v.as_ref().is_some_and(|b| b.is_empty());
    let mut out: Vec<String> = before
        .iter()
        .filter_map(|(p, v)| match after.get(p) {
            None => Some(format!("{} is gone", p.display())),
            Some(w) if w != v => Some(format!("{} changed", p.display())),
            _ => None,
        })
        .collect();
    out.extend(after.iter().filter(|(p, v)| !before.contains_key(*p) && !lock(p, v)).map(|(p, _)| format!("{} is new", p.display())));
    out
}

/// The compatibility number in the payload of a `meta.json`.
fn number_of(meta: &str) -> u64 {
    let m: Value = serde_json::from_str(meta).unwrap();
    serde_json::from_str::<Value>(m["payload"].as_str().unwrap()).unwrap()["schema_version"].as_u64().unwrap()
}

/// The same `meta.json` with `n` as the number in its payload.
fn with_number(meta: &str, n: u64) -> String {
    let mut m: Value = serde_json::from_str(meta).unwrap();
    let mut p: Value = serde_json::from_str(m["payload"].as_str().unwrap()).unwrap();
    p["schema_version"] = n.into();
    m["payload"] = p.to_string().into();
    m.to_string()
}

fn store_opts() -> magpiedb::Options {
    magpiedb::Options { commit_interval: None, durability: magpiedb::Durability::Os, ..Default::default() }
}

/// How often the check that says `Ok` was asked: `S3_TEST_BEFORE_CLAIM=ok` gives it to every `prepare` of this
/// process that has no check of its own. The tests of today must pass with it as with none (ANU-130).
static OK_CHECKS: AtomicU64 = AtomicU64::new(0);

fn ok_check_on() -> bool {
    std::env::var("S3_TEST_BEFORE_CLAIM").is_ok_and(|v| v == "ok")
}

/// `magpie_s3::prepare`, with the check that says `Ok` when `S3_TEST_BEFORE_CLAIM=ok`.
fn prepare(b: &Arc<Bucket>, dir: &Path, mut opts: magpie_s3::WriterOptions) -> magpie_s3::Res<magpie_s3::Prepared> {
    if opts.before_claim.is_none() && ok_check_on() {
        opts.before_claim = Some(Arc::new(|_: &magpie_s3::Manifest| {
            OK_CHECKS.fetch_add(1, Relaxed);
            Ok(())
        }));
    }
    magpie_s3::prepare(b, dir, opts)
}

/// A store of three traces in the bucket under `prefix`, written and uploaded by a writer of this process on `dir`.
fn bucket_store(env: &Env, prefix: &str, dir: &Path) -> Res<magpie_s3::Manifest> {
    let b = env.bucket(prefix)?;
    let p = prepare(&b, dir, magpie_s3::WriterOptions { take_over: true, ..Default::default() }).map_err(s)?;
    let st = magpiedb::Store::open(dir, store_opts()).map_err(s)?;
    let up = p.attach(&st).map_err(s)?;
    st.write((1..=3).map(|i| magpiedb::Span::new(&format!("door-{i}"), "r", "agent_run", i))).map_err(s)?;
    st.close().map_err(s)?;
    up.finish().map_err(s)?;
    Ok(b.newest().map_err(s)?.ok_or("no manifest")?.0)
}

/// The manifest after `m` as a later build would make it: the same files, and the number `n` in both payloads.
fn later_manifest(b: &Bucket, m: &magpie_s3::Manifest, n: u64) -> Res<magpie_s3::Manifest> {
    let later = magpie_s3::Manifest {
        n: m.n + 1,
        writer_epoch: m.writer_epoch + 1,
        writer_id: "a-later-build".into(),
        spans_meta: with_number(&m.spans_meta, n),
        traces_meta: with_number(&m.traces_meta, n),
        ..m.clone()
    };
    ensure!(b.put_manifest(&later).map_err(s)?, "manifest {} is there already", later.n);
    Ok(later)
}

fn names_both(e: &str, later: u64, r: u64) -> bool {
    e.contains(&format!("format version {later}")) && e.contains(&format!("format version {r}"))
}

/// `prepare`, the start of the S3 writer, changes nothing for a store it refuses (finding 5 of the review of the
/// upgrade design): (a) a folder with a store of a later build: no note, no claim (the local door is its first
/// step); (b) an empty folder and a manifest of a later build: no download, no claim (the door on the manifest);
/// (c) the manifest of its SECOND round is of a later build: no claim either (the door in every round).
fn prepare_changes_nothing_for_a_store_it_refuses(env: &Env) -> Res<Value> {
    // (a) The folder made the store of the bucket; then a later build changed it (its record says so).
    let d = env.dir("door-a");
    let m = bucket_store(env, "door-a", &d)?;
    let r = number_of(&m.spans_meta);
    std::fs::write(d.join("store.json"), format!(r#"{{"format":"magpie-store","compat":{}}}"#, r + 1)).map_err(s)?;
    std::fs::create_dir_all(magpiedb::testing::live(&d).join("spool")).map_err(s)?;
    std::fs::write(magpiedb::testing::live(&d).join("spool").join("00000000000000000099.log"), b"spans of the run before").map_err(s)?;
    let b = env.bucket("door-a")?;
    let (before, listed) = (tree(&d), b.manifests().map_err(s)?);
    let e = Srv::writer(env, "door-a", "door-a", &d, &[]).err().ok_or("a writer started on a store of a later build")?;
    ensure!(names_both(&e, r + 1, r), "(a) the error does not name both versions: {e}");
    let changed = changes(&before, &tree(&d));
    ensure!(changed.is_empty(), "(a) the refused writer changed the folder: {changed:?}");
    ensure!(b.manifests().map_err(s)? == listed, "(a) the refused writer made a manifest");
    // The same folder and a prefix with no store: no note, no manifest.
    let b2 = env.bucket("door-a2")?;
    let e = prepare(&b2, &d, magpie_s3::WriterOptions::default()).err().ok_or("(a2) prepare took a store of a later build")?.to_string();
    ensure!(names_both(&e, r + 1, r), "(a2) the error does not name both versions: {e}");
    let changed = changes(&before, &tree(&d));
    ensure!(changed.is_empty(), "(a2) prepare changed the folder: {changed:?}");
    ensure!(b2.manifests().map_err(s)?.is_empty(), "(a2) prepare made a manifest");
    // (a3) The release fixture of a later build (testdata/stores/v14-newer, D255), on a prefix with no store.
    let d = env.dir("door-a3");
    ensure!(Command::new("cp").arg("-R").arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/stores/v14-newer")).arg(&d).status().is_ok_and(|x| x.success()), "cp failed");
    let before = tree(&d);
    let b3 = env.bucket("door-a3")?;
    let e = prepare(&b3, &d, magpie_s3::WriterOptions::default()).err().ok_or("(a3) prepare took the newer fixture")?.to_string();
    ensure!(names_both(&e, u64::from(u32::MAX), r), "(a3) the error does not name both versions: {e}");
    let changed = changes(&before, &tree(&d));
    ensure!(changed.is_empty(), "(a3) prepare changed the newer fixture: {changed:?}");
    ensure!(b3.manifests().map_err(s)?.is_empty(), "(a3) prepare made a manifest");
    // (b) An empty folder, and the newest manifest is of a later build.
    let m = bucket_store(env, "door-b", &env.dir("door-b0"))?;
    let b = env.bucket("door-b")?;
    later_manifest(&b, &m, r + 1)?;
    let listed = b.manifests().map_err(s)?;
    let d = env.dir("door-b");
    let e = Srv::writer(env, "door-b", "door-b", &d, &["--s3-take-over"]).err().ok_or("a writer took a store of a later build")?;
    ensure!(names_both(&e, r + 1, r), "(b) the error does not name both versions: {e}");
    let changed = changes(&BTreeMap::new(), &tree(&d));
    ensure!(changed.is_empty(), "(b) the refused writer changed the empty folder: {changed:?}");
    ensure!(b.manifests().map_err(s)? == listed, "(b) the refused writer made a manifest");
    // (c) The first round sees this build's manifest; a later build makes the next number before the claim.
    let m = bucket_store(env, "door-c", &env.dir("door-c0"))?;
    let b = env.bucket("door-c")?;
    let d = env.dir("door-c");
    {
        let (b, m) = (b.clone(), m.clone());
        *magpie_s3::testing::BEFORE_CLAIM.lock().unwrap() = Some(Box::new(move || {
            let _ = later_manifest(&b, &m, r + 1);
        }));
    }
    let res = prepare(&b, &d, magpie_s3::WriterOptions { take_over: true, ..Default::default() });
    *magpie_s3::testing::BEFORE_CLAIM.lock().unwrap() = None;
    let e = res.err().ok_or("(c) prepare took the store after a later build made the next manifest")?.to_string();
    ensure!(names_both(&e, r + 1, r), "(c) the error does not name both versions: {e}");
    let numbers: Vec<u64> = b.manifests().map_err(s)?.iter().map(|x| x.0).collect();
    ensure!(numbers.last() == Some(&(m.n + 1)), "(c) a claim was made after the manifest of a later build: {numbers:?}");
    let opened = magpiedb::Store::open(&d, store_opts()).err().map(|e| e.to_string());
    ensure!(opened.as_ref().is_some_and(|e| e.contains("did not finish")), "(c) the download of the first round opened as a store: {opened:?}");
    Ok(json!({"refused": 5}))
}

/// `magpie_s3::restore` on a manifest of a later build refuses before the first byte: the folder is not even made.
fn restore_refuses_before_the_first_byte(env: &Env) -> Res<Value> {
    let m = bucket_store(env, "door-d", &env.dir("door-d0"))?;
    let r = number_of(&m.spans_meta);
    let b = env.bucket("door-d")?;
    let later = later_manifest(&b, &m, r + 1)?;
    let d = env.dir("door-d");
    let e = magpie_s3::restore(&b, &d, &later).err().ok_or("a restore ran on a manifest of a later build")?.to_string();
    ensure!(names_both(&e, r + 1, r), "the error does not name both versions: {e}");
    let changed = changes(&BTreeMap::new(), &tree(&d));
    ensure!(changed.is_empty() && !d.exists(), "the refused restore changed the folder: {changed:?}");
    Ok(json!({}))
}

/// A reader that finds a manifest of a later build keeps the manifest it shows, answers from it, and its status
/// says why. A new reader of that bucket is refused, and makes no cache dir.
fn a_reader_keeps_its_manifest_and_says_why(env: &Env) -> Res<Value> {
    let m = bucket_store(env, "door-r", &env.dir("door-r0"))?;
    let r = number_of(&m.spans_meta);
    let b = env.bucket("door-r")?;
    let reader = magpie_s3::Reader::open(&b, &env.dir("door-r-cache"), magpie_s3::ReaderOptions::default()).map_err(s)?;
    let store = reader.store().map_err(s)?;
    let spans = store.span_count();
    later_manifest(&b, &m, r + 1)?;
    let e = reader.refresh(&store).err().ok_or("the reader moved to a manifest of a later build")?.to_string();
    ensure!(names_both(&e, r + 1, r), "the error does not name both versions: {e}");
    ensure!(reader.manifest() == m.n, "the reader shows manifest {}, not {}", reader.manifest(), m.n);
    let status = reader.json();
    ensure!(status["refused"].as_str().is_some_and(|why| names_both(why, r + 1, r)), "the status does not say why: {status}");
    ensure!(store.span_count() == spans && spans == 3, "the store has {} spans, not {spans}", store.span_count());
    let cache = env.dir("door-r-cache2");
    let e = magpie_s3::Reader::open(&b, &cache, magpie_s3::ReaderOptions::default()).err().ok_or("a new reader opened a store of a later build")?.to_string();
    ensure!(names_both(&e, r + 1, r), "the error of the new reader does not name both versions: {e}");
    ensure!(!cache.exists(), "the refused reader made its cache dir");
    Ok(json!({"spans": spans}))
}

/// ANU-129 (H3): a server that reads the store from a bucket stays `405` while the write door is closed (its own
/// reason comes first: the client must not try again), and its queries answer. (The other writes and the fenced
/// uploader: `tests/write_door.rs`.)
fn a_read_only_server_stays_405_with_the_write_door_closed(env: &Env) -> Res<Value> {
    use tower::ServiceExt;
    bucket_store(env, "write-door", &env.dir("write-door-0"))?;
    let reader = magpie_s3::Reader::open(&env.bucket("write-door")?, &env.dir("write-door-cache"), magpie_s3::ReaderOptions::default()).map_err(s)?;
    let store = Arc::new(reader.store().map_err(s)?);
    let door = magpie_server::WriteDoor::new();
    let app = magpie_server::Server::new(store, 1 << 20).with_s3_reader(reader).with_write_door(door.clone()).http();
    let rt = tokio::runtime::Runtime::new().map_err(s)?;
    let ask = |method: &str, path: &str, body: &str| -> Res<(u16, Value)> {
        let req = axum::http::Request::builder().method(method).uri(path).header("content-type", "application/json").body(axum::body::Body::from(body.to_string())).map_err(s)?;
        rt.block_on(async {
            let resp = app.clone().oneshot(req).await.map_err(s)?;
            let code = resp.status().as_u16();
            let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20).await.map_err(s)?;
            Ok((code, serde_json::from_slice(&bytes).map_err(s)?))
        })
    };
    let writes = [("/v1/traces", "{}"), ("/v1/scores", r#"{"scores": []}"#), ("/v1/traces/delete", r#"{"traceIds": ["door-1"]}"#), ("/v1/purge", "")];
    for closed in [false, true] {
        if closed {
            door.close("a planned stop");
        }
        for (path, body) in writes {
            let (code, v) = ask("POST", path, body)?;
            ensure!(code == 405 && v.to_string().contains("this server is read-only") && !v.to_string().contains("a planned stop"), "closed {closed}: POST {path} answered {code} {v}");
        }
        let (code, v) = ask("POST", "/v1/count", "{}")?;
        ensure!(code == 200 && v["count"] == 3, "closed {closed}: POST /v1/count answered {code} {v}");
        let (_, v) = ask("GET", "/v1/storage", "")?;
        ensure!(v["mode"] == "s3-reader" && v["writeDoor"]["open"] == !closed, "closed {closed}: GET /v1/storage answered {v}");
    }
    Ok(json!({"writes": writes.len()}))
}

/// The flush order of a restore (DESIGN-UPGRADE B9, built in gate D): the mark and its flush come before the first
/// download; `traces/` and the store folder are flushed before the record; the mark goes only after the record. A
/// download that fails in the middle leaves the mark and no record: every open refuses the folder, and a second
/// run finishes it. (The steps are noted by a hook: no power cut is made.)
fn a_restore_keeps_its_mark_until_the_store_is_whole(env: &Env) -> Res<Value> {
    let m = bucket_store(env, "door-m", &env.dir("door-m0"))?;
    let b = env.bucket("door-m")?;
    let d = env.dir("door-m");
    *magpie_s3::testing::STEPS.lock().unwrap() = Some(Vec::new());
    let res = magpie_s3::restore(&b, &d, &m);
    let mut steps = magpie_s3::testing::STEPS.lock().unwrap().take().unwrap_or_default();
    res.map_err(s)?;
    steps.retain(|s| *s != "a file");
    let want = [
        "make mark",
        "flush mark",
        "flush folder",
        "download files",
        "write traces/meta.json",
        "write meta.json",
        "flush traces/",
        "flush folder",
        "write note",
        "write record",
        "remove mark",
        "flush folder",
    ];
    ensure!(steps == want, "the steps of a restore: {steps:?}");
    let st = magpiedb::Store::open(&d, store_opts()).map_err(s)?;
    ensure!(st.span_count() == 3, "the restored store has {} spans", st.span_count());
    st.close().map_err(s)?;
    // A download that fails in the middle: one file of the manifest is not in the bucket.
    let mut broken = m.clone();
    let (_, at) = broken.files.iter_mut().find(|(n, _)| !n.ends_with(".del")).ok_or("no file")?;
    at.key = "seg/no-such-writer/no-such-file".into();
    let d = env.dir("door-m2");
    ensure!(magpie_s3::restore(&b, &d, &broken).is_err(), "a download of a missing object did not fail");
    ensure!(d.join("s3-restoring").exists() && !d.join("store.json").exists(), "a failed download: mark {}, record {}", d.join("s3-restoring").exists(), d.join("store.json").exists());
    for read_only in [false, true] {
        let e = magpiedb::Store::open(&d, magpiedb::Options { read_only, ..store_opts() }).err().map(|e| e.to_string());
        ensure!(e.as_ref().is_some_and(|e| e.contains("did not finish")), "read_only {read_only}: a failed download opened: {e:?}");
    }
    magpie_s3::restore(&b, &d, &m).map_err(s)?;
    ensure!(!d.join("s3-restoring").exists() && d.join("store.json").exists(), "the second run did not finish the download");
    let st = magpiedb::Store::open(&d, store_opts()).map_err(s)?;
    ensure!(st.span_count() == 3, "the finished download has {} spans", st.span_count());
    st.close().map_err(s)?;
    Ok(json!({"steps": steps.len()}))
}

// ---------- a check right before the claim (ANU-130, docs/S3.md "A check right before the claim") ----------

/// A check before the claim that refuses: no claim (the newest manifest keeps its number), the error holds the
/// reason, the folder keeps the mark of an unfinished download and has no note. A second `prepare` with no check
/// then downloads only what is new (its GETs counted with `wire`) and claims. On a folder that holds the store, a
/// refused check leaves the folder as it was.
fn a_refused_check_before_the_claim_keeps_the_download(env: &Env) -> Res<Value> {
    let p = "claim-refused";
    let mut w = Lib::start(env, env.endpoint.as_deref(), p, &env.dir("claim-refused-w"), quick())?;
    for _ in 0..3 {
        w.commit()?;
    }
    w.uploaded(3)?;
    let b = env.bucket(p)?;
    let listed = b.manifests().map_err(s)?;
    let newest = listed.last().ok_or("no manifest")?.0;
    let refuse: magpie_s3::BeforeClaim = Arc::new(|m: &magpie_s3::Manifest| Err(format!("refused by the test at manifest {}", m.n)));
    let d = env.dir("claim-refused");
    let e = prepare(&b, &d, magpie_s3::WriterOptions { before_claim: Some(refuse.clone()), ..quick() }).err().ok_or("a check that refuses: the start claimed the store")?.to_string();
    ensure!(e.contains(&format!("refused by the test at manifest {newest}")), "the error does not hold the reason: {e}");
    let after = b.manifests().map_err(s)?;
    ensure!(after == listed, "a refused check made a manifest: {listed:?} before, {after:?} after");
    ensure!(d.join("s3-restoring").exists(), "the refused start took the mark of its download away");
    ensure!(!d.join("s3-writer.json").exists() && !d.join("store.json").exists(), "the refused start wrote a note ({}) or a record ({})", d.join("s3-writer.json").exists(), d.join("store.json").exists());
    let opened = magpiedb::Store::open(&d, store_opts()).err().map(|e| e.to_string());
    ensure!(opened.as_ref().is_some_and(|e| e.contains("did not finish")), "the refused download opened as a store: {opened:?}");
    // New files in the bucket, then a start with no check.
    for _ in 0..3 {
        w.commit()?;
    }
    w.uploaded(6)?;
    let (m2, _) = b.newest().map_err(s)?.ok_or("no manifest")?;
    // What it must fetch: each file that is not in the folder with its size, and every delete file (never kept).
    let fetch = m2.files.iter().filter(|(name, at)| name.ends_with(".del") || std::fs::metadata(d.join(name)).map_or(true, |md| md.len() != at.size)).count() as u64;
    ensure!(fetch > 0 && fetch < m2.files.len() as u64, "the test needs old and new files: {fetch} of {} to fetch", m2.files.len());
    let b2 = env.bucket(p)?; // a count of its own
    let prepared = prepare(&b2, &d, quick()).map_err(s)?;
    // The newest manifest, the read-back of the start-up check (S08), and the files to fetch. Each once, and once more
    // for a try that failed: a busy MinIO resets a connection now and then. (The create that the check wants refused is
    // one that failed too.)
    let (gets, again) = (b2.wire().get.load(Relaxed), b2.wire().failed.load(Relaxed) - 1);
    ensure!((2 + fetch..=2 + fetch + again).contains(&gets), "the second start sent {gets} GETs; the newest manifest, the start-up check and {fetch} files are {}, and {again} tries failed", 2 + fetch);
    ensure!(prepared.restored == Some(m2.n) && !d.join("s3-restoring").exists(), "the second start did not finish the download: {:?}", prepared.restored);
    let st = magpiedb::Store::open(&d, store_opts()).map_err(s)?;
    let up = prepared.attach(&st).map_err(s)?;
    let spans = st.span_count();
    st.close().map_err(s)?;
    up.finish().map_err(s)?;
    ensure!(spans == 6, "the store of the second start has {spans} spans, not 6");
    let Lib { store, up, .. } = w;
    store.close().map_err(s)?;
    let _ = up.finish(); // fenced by the second start
    // A folder that holds the store: a refused check leaves it as it was, and the bucket too.
    let (before, listed) = (tree(&d), b.manifests().map_err(s)?);
    let e = prepare(&b, &d, magpie_s3::WriterOptions { before_claim: Some(refuse), ..quick() }).err().ok_or("a check that refuses: the start on its own folder claimed the store")?.to_string();
    ensure!(e.contains("refused by the test at manifest"), "the error does not hold the reason: {e}");
    let changed = changes(&before, &tree(&d));
    ensure!(changed.is_empty(), "a refused check changed the folder that holds the store: {changed:?}");
    ensure!(b.manifests().map_err(s)? == listed, "a refused check on its own folder made a manifest");
    let again = prepare(&b, &d, quick()).map_err(s)?;
    ensure!(again.restored.is_none(), "the next start on its own folder downloaded it again");
    Ok(json!({"filesInManifest": m2.files.len(), "fetchedAfterTheRefusal": fetch, "gets": gets}))
}

/// Two `prepare` with `take_over` on two empty folders at once. The proxy holds both claims until both are sent
/// (so both starts saw the same manifest, downloaded it and passed their checks), then lets them go together: one
/// gets the number, the other goes round again. `check`: each start refuses a manifest whose writer epoch is not
/// the first one it saw. Returns the writer epoch or the error of each start, the manifest before, the newest after.
fn two_takeovers_at_once(env: &Env, p: &str, check: bool) -> Res<(Vec<Result<u64, String>>, magpie_s3::Manifest, magpie_s3::Manifest)> {
    let m = bucket_store(env, p, &env.dir(&format!("{p}-0")))?;
    let proxy = env.proxy()?;
    let endpoint = proxy.endpoint();
    let hold = proxy.add(Rule::on("PUT", MANIFEST, Fault::Delay(Duration::from_secs(120))));
    let (results, held) = std::thread::scope(|scope| {
        let starts: Vec<_> = (1..=2)
            .map(|i| {
                let (endpoint, d) = (endpoint.clone(), env.dir(&format!("{p}-{i}")));
                scope.spawn(move || -> Result<u64, String> {
                    let before_claim = check.then(|| -> magpie_s3::BeforeClaim {
                        let first = Mutex::new(None);
                        Arc::new(move |m: &magpie_s3::Manifest| {
                            let seen = *first.lock().unwrap().get_or_insert(m.writer_epoch);
                            if m.writer_epoch == seen {
                                return Ok(());
                            }
                            Err(format!("start {i}: manifest {} has writer epoch {}, not {seen}, the epoch this start saw first", m.n, m.writer_epoch))
                        })
                    });
                    let b = env.bucket_at(p, Some(&endpoint))?;
                    Ok(prepare(&b, &d, magpie_s3::WriterOptions { before_claim, ..quick() }).map_err(s)?.writer_epoch())
                })
            })
            .collect();
        let held = wait_for("both claims at the proxy", 60, || Ok(proxy.fired_for(hold) >= 2));
        proxy.remove(hold);
        (starts.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("the start panicked".into()))).collect::<Vec<_>>(), held)
    });
    held.map_err(|e| format!("{e}: {results:?}"))?;
    let (newest, _) = env.bucket(p)?.newest().map_err(s)?.ok_or("no manifest")?;
    Ok((results, m, newest))
}

/// The claim of a server is on its way while the writer that is alive makes the next manifest. The server looks again,
/// says so in its log, and has the store at the second try.
fn a_start_that_loses_the_claim_says_so(env: &Env) -> Res<Value> {
    let p = "claim-log";
    let proxy = env.proxy()?;
    let args = ["--s3-take-over", "--s3-upload-interval", "100ms"];
    let old = Srv::writer(env, "claim-log-0", p, &env.dir("claim-log-0"), &args)?;
    let mut writes = Writes::new(71, 200);
    let mut ops = fill(&old, &mut writes, 2)?;
    old.uploaded(records(&ops))?;
    let held = proxy.add(Rule::on("PUT", MANIFEST, Fault::Delay(Duration::from_secs(120))));
    let new = std::thread::scope(|scope| -> Res<Srv> {
        let new = scope.spawn(|| Srv::writer_at(env, Some(&proxy.endpoint()), "claim-log-1", p, &env.dir("claim-log-1"), &args));
        let newer = wait_for("the claim at the proxy", 60, || Ok(proxy.fired(held) > 0)).and_then(|()| {
            ops.extend(fill(&old, &mut writes, 1)?);
            old.uploaded(records(&ops))
        });
        proxy.remove(held);
        let new = new.join().map_err(|_| "a panic")?;
        newer.and(new)
    })?;
    let line = "another writer made a manifest during this start, so it looks again (try 2 of 20)";
    ensure!(new.output().contains(line), "the log of the start does not say that it tries again: {}", new.output());
    check(&new, &state(&ops), usize::MAX, "the server after the second try")?;
    new.stop()?;
    Ok(json!({"writes": ops.len()}))
}

/// The race with no check: both starts claim, one after the other. The second takes the store from the first a
/// moment after it started (a second takeover, for nothing).
fn two_takeovers_at_once_with_no_check_before_the_claim(env: &Env) -> Res<Value> {
    let (results, m, newest) = two_takeovers_at_once(env, "claim-race-none", false)?;
    let mut epochs = results.iter().cloned().collect::<Result<Vec<u64>, String>>().map_err(|e| format!("a start failed: {e}"))?;
    epochs.sort_unstable();
    ensure!(epochs == [m.writer_epoch + 1, m.writer_epoch + 2], "writer epochs {epochs:?} after a manifest of epoch {}", m.writer_epoch);
    ensure!((newest.n, newest.writer_epoch) == (m.n + 2, m.writer_epoch + 2), "the newest manifest is {} of epoch {}", newest.n, newest.writer_epoch);
    Ok(json!({"epochs": epochs, "newest": newest.n}))
}

/// The race with the check: exactly one start claims; the other returns the reason, makes no manifest, and keeps
/// its download for the next start.
fn two_takeovers_at_once_with_the_check_before_the_claim(env: &Env) -> Res<Value> {
    let p = "claim-race-check";
    let (results, m, newest) = two_takeovers_at_once(env, p, true)?;
    let won: Vec<u64> = results.iter().filter_map(|r| r.as_ref().ok().copied()).collect();
    let lost: Vec<&String> = results.iter().filter_map(|r| r.as_ref().err()).collect();
    ensure!(won == [m.writer_epoch + 1] && lost.len() == 1, "exactly one start must claim (epoch {}): {results:?}", m.writer_epoch + 1);
    ensure!(lost[0].contains(&format!("not {}, the epoch this start saw first", m.writer_epoch)), "the error does not hold the reason: {}", lost[0]);
    ensure!((newest.n, newest.writer_epoch) == (m.n + 1, m.writer_epoch + 1), "the newest manifest is {} of epoch {}", newest.n, newest.writer_epoch);
    let loser = results.iter().position(Result::is_err).unwrap_or(0) + 1;
    ensure!(env.dir(&format!("{p}-{loser}")).join("s3-restoring").exists(), "the start that lost keeps no mark of its download");
    Ok(json!({"epoch": won[0], "newest": newest.n}))
}

/// The check is asked after the download of its round: both `meta.json` and every file of the manifest are in the
/// folder, with their bytes and sizes. Twice: right before the first claim, the writer uploads a new commit (new
/// files), so the start loses the number, downloads what is new and asks again.
fn the_check_before_the_claim_sees_the_whole_download(env: &Env) -> Res<Value> {
    let p = "claim-whole";
    let mut w = Lib::start(env, env.endpoint.as_deref(), p, &env.dir("claim-whole-w"), quick())?;
    for _ in 0..3 {
        w.commit()?;
    }
    w.uploaded(3)?;
    let b = env.bucket(p)?;
    let d = env.dir("claim-whole");
    // Each ask: the manifest, and what of it was not in the folder.
    let asked: Arc<Mutex<Vec<(u64, Vec<String>)>>> = Arc::default();
    let check: magpie_s3::BeforeClaim = {
        let (asked, d) = (asked.clone(), d.clone());
        Arc::new(move |m: &magpie_s3::Manifest| {
            let mut missing = Vec::new();
            for (sub, meta) in [("", &m.spans_meta), ("traces", &m.traces_meta)] {
                if std::fs::read_to_string(d.join(sub).join("meta.json")).ok().as_ref() != Some(meta) {
                    missing.push(format!("{sub}/meta.json"));
                }
            }
            missing.extend(m.files.iter().filter(|(name, at)| std::fs::metadata(d.join(name)).map_or(true, |md| md.len() != at.size)).map(|(name, _)| name.clone()));
            asked.lock().unwrap().push((m.n, missing));
            Ok(())
        })
    };
    let w = Arc::new(Mutex::new(w));
    {
        let w = w.clone();
        *magpie_s3::testing::BEFORE_CLAIM.lock().unwrap() = Some(Box::new(move || {
            let mut w = w.lock().unwrap();
            if let Err(e) = w.commit().and_then(|n| w.uploaded(n)) {
                eprintln!("the commit before the claim failed: {e}");
            }
        }));
    }
    let res = prepare(&b, &d, magpie_s3::WriterOptions { before_claim: Some(check), ..quick() });
    *magpie_s3::testing::BEFORE_CLAIM.lock().unwrap() = None;
    let prepared = res.map_err(s)?;
    let asked = asked.lock().unwrap().clone();
    ensure!(asked.len() == 2 && asked[1].0 > asked[0].0, "the check must be asked in both rounds, the second with a newer manifest: {asked:?}");
    ensure!(asked.iter().all(|(_, missing)| missing.is_empty()), "the check was asked before the download of its round was whole: {asked:?}");
    ensure!(prepared.restored == Some(asked[1].0), "the start downloaded manifest {:?}, the check saw {}", prepared.restored, asked[1].0);
    drop(prepared);
    let Lib { store, up, .. } = Arc::try_unwrap(w).map_err(|_| "the writer is still shared")?.into_inner().map_err(s)?;
    store.close().map_err(s)?;
    let _ = up.finish(); // fenced by the start
    Ok(json!({"asked": asked.iter().map(|a| a.0).collect::<Vec<_>>()}))
}

/// ANU-133. A start with no `take_over` on an empty folder, after the writer of the store was silent for longer than
/// its lease. The writer comes back and renews during the download: the start loses the number, looks again, and
/// must see the fresh lease. Then the same folder again (a stop between the note and the claim leaves the same
/// files): refused for the same lease. With `take_over` it starts, and fetches nothing twice.
fn a_writer_that_comes_back_during_a_download_keeps_the_store(env: &Env) -> Res<Value> {
    let p = "lease-back";
    let m = bucket_store(env, p, &env.dir("lease-back-0"))?;
    let b = env.bucket(p)?;
    let silent = magpie_s3::Manifest { n: m.n + 1, lease_ms: 1, ..m.clone() };
    ensure!(b.put_manifest(&silent).map_err(s)?, "the manifest of the silent writer: the number is taken");
    pause(2500); // the bucket says whole seconds
    let renewal = magpie_s3::Manifest { n: silent.n + 1, lease_ms: 600_000, made_at_ms: magpie_s3::now_ms(), ..silent.clone() };
    {
        let (b, renewal) = (b.clone(), renewal.clone());
        *magpie_s3::testing::BEFORE_CLAIM.lock().unwrap() = Some(Box::new(move || {
            let _ = b.put_manifest(&renewal);
        }));
    }
    let d = env.dir("lease-back");
    let start = |take_over: bool| prepare(&b, &d, magpie_s3::WriterOptions { take_over, before_claim: Some(magpie_s3::refuse_a_newer_epoch()), ..Default::default() });
    let first = start(false);
    *magpie_s3::testing::BEFORE_CLAIM.lock().unwrap() = None;
    let second = start(false);
    for (what, r) in [("the start", first), ("the next start on its folder", second)] {
        let e = r.err().ok_or(format!("{what} took the store from a writer with a fresh lease of 600 s"))?.to_string();
        ensure!(e.contains("another writer may hold") && e.contains("the lease is 600 s"), "{what} was refused for another reason: {e}");
    }
    let (newest, _) = b.newest().map_err(s)?.ok_or("no manifest")?;
    ensure!((newest.n, newest.writer_epoch) == (renewal.n, m.writer_epoch), "the newest manifest is {} of epoch {}", newest.n, newest.writer_epoch);
    ensure!(d.join("s3-restoring").exists(), "the refused start took the mark of its download away");
    let taken = start(true).map_err(s)?;
    ensure!(taken.writer_epoch() == m.writer_epoch + 1 && taken.restored == Some(renewal.n), "epoch {}, restored {:?}", taken.writer_epoch(), taken.restored);
    let epoch = taken.writer_epoch();
    drop(taken);
    // A start that claimed and stopped before the mark of its download was gone: the next one finishes the download
    // with no wait for its own lease, and its note still names the claim before, so a second stop changes nothing.
    let (claim, _) = b.newest().map_err(s)?.ok_or("no manifest")?;
    std::fs::write(d.join("s3-restoring"), "").map_err(s)?;
    drop(start(false).map_err(|e| format!("a start that stopped after its own claim was refused: {e}"))?);
    let note: Value = serde_json::from_str(&std::fs::read_to_string(d.join("s3-writer.json")).map_err(s)?).map_err(s)?;
    ensure!(note["ids"].as_array().is_some_and(|ids| ids.len() == 2 && ids[0] == claim.writer_id.as_str()), "the note does not name the claim before, {}: {note}", claim.writer_id);
    Ok(json!({"renewal": renewal.n, "epoch": epoch}))
}

/// A check that says `Ok` changes nothing: on a prefix with no manifest it is not asked; on an empty folder it is
/// asked once, after the download, and the start downloads and claims as with no check; on its own folder it is
/// asked once, and the start claims with no download. (`S3_TEST_BEFORE_CLAIM=ok` runs every other test with it.)
fn a_check_before_the_claim_that_says_ok_changes_nothing(env: &Env) -> Res<Value> {
    let p = "claim-ok";
    let asked = Arc::new(AtomicU64::new(0));
    let ok = || -> magpie_s3::BeforeClaim {
        let asked = asked.clone();
        Arc::new(move |_: &magpie_s3::Manifest| {
            asked.fetch_add(1, Relaxed);
            Ok(())
        })
    };
    let opts = || magpie_s3::WriterOptions { before_claim: Some(ok()), ..quick() };
    let b = env.bucket(p)?;
    let one = |dir: &Path, want_restored: bool, want_epoch: u64, spans: usize| -> Res<u64> {
        let before = asked.load(Relaxed);
        let prepared = prepare(&b, dir, opts()).map_err(s)?;
        let restored = prepared.restored;
        let epoch = prepared.writer_epoch();
        let st = magpiedb::Store::open(dir, store_opts()).map_err(s)?;
        let up = prepared.attach(&st).map_err(s)?;
        st.write((0..spans).map(|i| magpiedb::Span::new(&format!("ok-{want_epoch}-{i}"), "r", "agent_run", i as i64))).map_err(s)?;
        st.close().map_err(s)?;
        up.finish().map_err(s)?;
        ensure!(restored.is_some() == want_restored && epoch == want_epoch, "{}: restored {restored:?}, epoch {epoch}; expected a download {want_restored}, epoch {want_epoch}", dir.display());
        Ok(asked.load(Relaxed) - before)
    };
    let first = one(&env.dir("claim-ok-1"), false, 1, 2)?;
    ensure!(first == 0, "the check was asked {first} times on a prefix with no manifest");
    let second = one(&env.dir("claim-ok-2"), true, 2, 3)?;
    ensure!(second == 1, "the check was asked {second} times on an empty folder");
    let third = one(&env.dir("claim-ok-2"), false, 3, 1)?;
    ensure!(third == 1, "the check was asked {third} times on its own folder");
    let (newest, _) = b.newest().map_err(s)?.ok_or("no manifest")?;
    let st = magpiedb::Store::open(&env.dir("claim-ok-2"), magpiedb::Options { read_only: true, ..store_opts() }).map_err(s)?;
    let spans = st.span_count();
    ensure!(newest.writer_epoch == 3 && spans == 6, "the newest manifest has epoch {}, the store {spans} spans; expected 3 and 6", newest.writer_epoch);
    Ok(json!({"asked": [first, second, third]}))
}

/// Two `magpie-server --s3-take-over` on two empty folders at once, through the proxy that holds both claims until
/// both are sent. The binary passes `refuse_a_newer_epoch` to every start: exactly one server starts; the other
/// says that another writer took the store during its start, and keeps its download for the next start.
fn two_servers_take_over_at_once_with_the_check_before_the_claim(env: &Env) -> Res<Value> {
    let p = "claim-race-servers";
    let m = bucket_store(env, p, &env.dir(&format!("{p}-0")))?;
    let proxy = env.proxy()?;
    let endpoint = proxy.endpoint();
    let hold = proxy.add(Rule::on("PUT", MANIFEST, Fault::Delay(Duration::from_secs(120))));
    let (results, held) = std::thread::scope(|scope| {
        let starts: Vec<_> = (1..=2)
            .map(|i| {
                let endpoint = endpoint.clone();
                scope.spawn(move || Srv::writer_at(env, Some(&endpoint), &format!("{p}-{i}"), p, &env.dir(&format!("{p}-{i}")), &["--s3-take-over"]))
            })
            .collect();
        let held = wait_for("both claims at the proxy", 60, || Ok(proxy.fired_for(hold) >= 2));
        proxy.remove(hold);
        (starts.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("the start panicked".into()))).collect::<Vec<Res<Srv>>>(), held)
    });
    let shown: Vec<String> = results.iter().map(|r| r.as_ref().map_or_else(|e| format!("refused: {e}"), |_| "started".into())).collect();
    held.map_err(|e| format!("{e}: {shown:?}"))?;
    ensure!(results.iter().filter(|r| r.is_ok()).count() == 1, "exactly one server must start: {shown:?}");
    let loser = results.iter().position(Result::is_err).unwrap_or(0) + 1;
    let e = results.iter().find_map(|r| r.as_ref().err()).cloned().unwrap_or_default();
    ensure!(e.contains("another writer took the store during this start") && e.contains(&format!("saw epoch {} first", m.writer_epoch)), "the refusal does not say why: {e}");
    ensure!(env.dir(&format!("{p}-{loser}")).join("s3-restoring").exists(), "the server that lost keeps no mark of its download");
    let w = results.into_iter().find_map(Result::ok).ok_or("no server started")?;
    let epoch = w.storage()?["writerEpoch"].as_u64();
    ensure!(epoch == Some(m.writer_epoch + 1), "the server that started has writer epoch {epoch:?}, not {}", m.writer_epoch + 1);
    pause(500);
    let st = w.storage()?;
    ensure!(st["fenced"].is_null(), "the server that started was fenced: {}", st["fenced"]);
    let (newest, _) = env.bucket(p)?.newest().map_err(s)?.ok_or("no manifest")?;
    ensure!(newest.writer_epoch == m.writer_epoch + 1, "the newest manifest has writer epoch {}, not {}", newest.writer_epoch, m.writer_epoch + 1);
    w.stop()?;
    Ok(json!({"epoch": m.writer_epoch + 1, "newest": newest.n}))
}

// ---------- faults of the S3 service (docs/S3.md section 6, F88) ----------
//
// MinIO on localhost never loses an answer and never says SlowDown. Real S3 does. These tests put the fault proxy
// (`crates/s3-fault`) between Magpie and the service and make each fault on purpose.

/// The top-level `wal_seq` of a manifest, as it is in the body of its PUT. (The two `meta.json` inside a manifest
/// hold the same words, but as text in a string: with a backslash before each quote.)
fn seq(n: u64) -> String {
    format!("\"wal_seq\":{n},")
}

const MANIFEST: &str = "/manifest/";

/// How many PUTs of a manifest with write `n` the proxy saw that `f` says yes to.
fn manifest_puts(proxy: &Proxy, n: u64, f: impl Fn(&magpie_s3_fault::Seen) -> bool) -> usize {
    let mark = seq(n);
    proxy.count(|s| s.method == "PUT" && s.target.contains(MANIFEST) && s.body.windows(mark.len()).any(|w| w == mark.as_bytes()) && f(s))
}

/// Waits until the fault of `rule` is made: for a lost answer, until the service has done the request (so the
/// test can read what the service holds now).
fn fired(proxy: &Proxy, rule: RuleId, what: &str) -> Res<()> {
    wait_for(what, 60, || Ok(proxy.done(rule) >= 1))
}

/// The write number of the newest manifest in the bucket, read by the test itself (not through the proxy), and
/// the number of that manifest.
fn in_bucket(b: &Bucket) -> Res<(u64, u64)> {
    let (m, _) = b.newest().map_err(s)?.ok_or("the bucket has no manifest")?;
    Ok((m.wal_seq, m.n))
}

/// The control of the tests below: the answer to a manifest is lost, and NO newer commit comes. The writer sends
/// the same manifest again, finds its own one under that number, and goes on. Nothing is reported that is not in
/// the bucket, and no number is used twice. (Right before the fix of S01 too.) Twice: the connection breaks after
/// the service made the manifest; and the service answers 500 after it made it.
fn a_lost_answer_of_the_same_manifest_is_found(env: &Env) -> Res<Value> {
    let p = "lost-same";
    let proxy = env.proxy()?;
    let w = Srv::writer_at(env, Some(&proxy.endpoint()), "lost-same-w", p, &env.dir("lost-same"), &["--s3-upload-interval", "100ms", "--s3-lease", "10m"])?;
    let direct = env.bucket(p)?;
    let mut writes = Writes::new(83, 200);
    let mut ops = Vec::new();
    for fault in [Fault::Lose, Fault::done_then_internal_error()] {
        for _ in 0..10 {
            let op = writes.next();
            send(w.port, &op)?;
            ops.push(op);
        }
        w.uploaded(records(&ops))?;
        let before = direct.manifests().map_err(s)?.len();
        // The first manifest with the next write: made by the service, and its answer is lost.
        let op = writes.next();
        let sent = records(&ops) + op.records();
        let rule = proxy.add(Rule::on("PUT", MANIFEST, fault).body_has(&seq(sent)).times(1));
        send(w.port, &op)?;
        ops.push(op);
        fired(&proxy, rule, "the manifest whose answer is lost")?;
        w.uploaded(sent)?;
        let (stored, n) = in_bucket(&direct)?;
        ensure!(stored == sent, "the writer reports write {sent} as uploaded, the newest manifest ({n}) holds write {stored}");
        // The manifest of the lost answer is the one that counts: the second try made no second manifest of it.
        let with_it = direct.manifests().map_err(s)?.iter().filter(|(k, _)| direct.manifest(*k).is_ok_and(|m| m.wal_seq == sent)).count();
        ensure!(with_it >= 1 && direct.manifests().map_err(s)?.len() > before, "write {sent} is in {with_it} manifests");
        ensure!(w.storage()?["fenced"].is_null(), "the writer took its own manifest for another writer's: {}", w.storage()?["fenced"]);
        proxy.clear();
    }
    check(&w, &state(&ops), usize::MAX, "the writer after two lost answers")?;
    w.stop()?;
    Ok(json!({"writes": ops.len(), "lostAnswers": 2}))
}

/// S01, as a user meets it (the seven steps of the review). The answer to manifest n with commit A is lost; a
/// newer commit B comes before A is tried again; B's manifest gets "that number is taken". The writer must not
/// take that as "B is uploaded": what the bucket holds under n is A. Whatever the writer reports as uploaded
/// (`GET /v1/storage`) must be in the newest manifest of the bucket, at every moment: a new writer that starts
/// from the bucket then has every reported write.
fn a_lost_answer_is_not_an_upload(env: &Env) -> Res<Value> {
    let p = "lost";
    let proxy = env.proxy()?;
    // A long lease: no renewal comes in between (that path: `a_lost_renewal_is_not_an_upload`).
    let args = ["--s3-upload-interval", "100ms", "--s3-lease", "10m"];
    let w = Srv::writer_at(env, Some(&proxy.endpoint()), "lost-w", p, &env.dir("lost-1"), &args)?;
    let direct = env.bucket(p)?;
    let mut writes = Writes::new(89, 200);
    let mut ops = Vec::new();
    for _ in 0..30 {
        let op = writes.next();
        send(w.port, &op)?;
        ops.push(op);
    }
    let base = records(&ops);
    w.uploaded(base)?;
    // Commit A and commit B: the log records of the next two writes.
    let (op_a, op_b) = (writes.next(), writes.next());
    let (a, b) = (base + op_a.records(), base + op_a.records() + op_b.records());
    // 1, 2: the manifest with commit A (write 31) is made by the service, and its answer is lost.
    let lost = proxy.add(Rule::on("PUT", MANIFEST, Fault::Lose).body_has(&seq(a)).times(1));
    // Until commit B is on its way, no other manifest gets through: not A again (the writer would find its own
    // manifest: the control above), and no merge of an older commit.
    proxy.add(Rule::on("PUT", MANIFEST, Fault::Cut).body_lacks(&seq(b)));
    // 4: the first manifest with commit B reaches the service (which says "taken"). Every later one is cut: no
    // later manifest can put B into the bucket and hide a wrong report.
    proxy.add(Rule::on("PUT", MANIFEST, Fault::Cut).body_has(&seq(b)).skip(1));
    send(w.port, &op_a)?;
    ops.push(op_a);
    fired(&proxy, lost, "manifest n with commit A, whose answer is lost")?;
    let n = in_bucket(&direct)?.1;
    ensure!(in_bucket(&direct)?.0 == a, "the manifest with commit A is not in the bucket");
    ensure!(w.storage()?["walSeq"] == json!(base), "the writer reports log record {} as uploaded; it has no answer for commit A (record {a}) yet", w.storage()?["walSeq"]);
    // 3: commit B.
    send(w.port, &op_b)?;
    ops.push(op_b);
    // 5, 6: the writer learns that number n is taken, and says what it holds for uploaded.
    wait_for("the writer to find out what manifest n holds", 60, || Ok(w.storage()?["walSeq"].as_u64() >= Some(a)))?;
    ensure!(manifest_puts(&proxy, b, |s| s.passed_on) == 1, "the test needs exactly one manifest with commit B at the service");
    let reported = w.storage()?["walSeq"].as_u64().unwrap_or(0);
    let (stored, newest) = in_bucket(&direct)?;
    // 7: a new writer on an empty folder starts from the newest manifest.
    ensure!(
        reported <= stored,
        "the writer reports write {reported} as uploaded, but the newest manifest in the bucket ({newest}) holds write {stored}: a writer that starts from the bucket now is {} log record(s) behind the report",
        reported - stored
    );
    ensure!(reported == a && newest == n && w.storage()?["manifest"] == json!(n), "the writer must hold manifest {n} with write {a} for its own: {}", w.storage()?);
    // The network is whole again: B goes into the NEXT manifest.
    proxy.clear();
    w.uploaded(b)?;
    let (stored, newest) = in_bucket(&direct)?;
    ensure!(stored == b && newest > n && direct.manifest(n + 1).map_err(s)?.wal_seq == b, "after the fault: the newest manifest is {newest} with write {stored}; expected write {b} from manifest {} on", n + 1);
    ensure!(direct.manifest(n).map_err(s)?.wal_seq == a, "manifest {n} changed");
    ensure!(w.storage()?["fenced"].is_null() && w.storage()?["manifest"].as_u64() > Some(n), "the writer: {}", w.storage()?);
    // The disk of the writer is lost: a new writer starts from the bucket and has every reported write.
    let reported = w.storage()?["walSeq"].as_u64().unwrap_or(0);
    w.kill();
    let w2 = Srv::writer(env, "lost-w2", p, &env.dir("lost-2"), &["--s3-take-over", "--s3-lease", "10m"])?;
    let from = w2.storage()?["walSeq"].as_u64().unwrap_or(0);
    ensure!(from >= reported && from == b, "the new writer starts at write {from}; {reported} was reported as uploaded");
    let checked = check(&w2, &state(&ops), usize::MAX, "the writer that started from the bucket")?;
    w2.stop()?;
    Ok(json!({"writes": ops.len(), "manifestOfTheLostAnswer": n, "store": checked}))
}

/// A writer of this process on `dir`, through `endpoint`: commits only when the test says so.
struct Lib {
    store: magpiedb::Store,
    up: magpie_s3::Uploader,
    status: Arc<magpie_s3::Status>,
    writes: u64,
}

impl Lib {
    fn start(env: &Env, endpoint: Option<&str>, prefix: &str, dir: &Path, opts: magpie_s3::WriterOptions) -> Res<Lib> {
        let b = env.bucket_at(prefix, endpoint)?;
        let prepared = prepare(&b, dir, opts).map_err(s)?;
        let store = magpiedb::Store::open(dir, store_opts()).map_err(s)?;
        let up = prepared.attach(&store).map_err(s)?;
        let status = up.status();
        Ok(Lib { store, up, status, writes: 0 })
    }

    /// One more write (log record `self.writes`), not committed.
    fn write(&mut self) -> Res<u64> {
        self.writes += 1;
        self.store.write(vec![magpiedb::Span::new(&format!("lib-{}", self.writes), "r", "agent_run", self.writes as i64)]).map_err(s)?;
        Ok(self.writes)
    }

    fn commit(&mut self) -> Res<u64> {
        let n = self.write()?;
        self.store.commit().map_err(s)?;
        Ok(n)
    }

    fn seq(&self) -> u64 {
        self.status.wal_seq.load(Relaxed)
    }

    fn manifest(&self) -> u64 {
        self.status.manifest.load(Relaxed)
    }

    fn uploaded(&self, seq: u64) -> Res<()> {
        wait_for(&format!("the upload of write {seq}"), 60, || Ok(self.seq() >= seq))
    }
}

fn quick() -> magpie_s3::WriterOptions {
    magpie_s3::WriterOptions { upload_interval: Duration::from_millis(50), lease: Duration::from_secs(600), take_over: true, gc_interval: Duration::from_secs(3600), ..Default::default() }
}

/// S01 on the path of an idle writer: the answer to a manifest that only renews the lease is lost, then a commit
/// comes. Its manifest gets "that number is taken", and under that number is the renewal, with the commit before.
fn a_lost_renewal_is_not_an_upload(env: &Env) -> Res<Value> {
    let p = "lost-renewal";
    let proxy = env.proxy()?;
    let direct = env.bucket(p)?;
    // A lease of one second: an idle writer makes a manifest every half second.
    let mut w = Lib::start(env, Some(&proxy.endpoint()), p, &env.dir("lost-renewal"), magpie_s3::WriterOptions { lease: Duration::from_millis(1000 * scale()), ..quick() })?;
    let a = w.commit()?;
    w.uploaded(a)?;
    let b = a + 1;
    // The next manifest holds write `a` again (a renewal, or a merge of it): made by the service, answer lost.
    let lost = proxy.add(Rule::on("PUT", MANIFEST, Fault::Lose).body_has(&seq(a)).times(1));
    proxy.add(Rule::on("PUT", MANIFEST, Fault::Cut).body_lacks(&seq(b)));
    proxy.add(Rule::on("PUT", MANIFEST, Fault::Cut).body_has(&seq(b)).skip(1));
    fired(&proxy, lost, "a renewal whose answer is lost")?;
    let n = in_bucket(&direct)?.1;
    ensure!(w.manifest() == n - 1 && w.seq() == a, "the writer holds manifest {} for its newest; the lost renewal is {n}", w.manifest());
    ensure!(w.commit()? == b, "the test counts its writes wrong");
    wait_for("the writer to find out what manifest n holds", 60, || Ok(w.manifest() >= n))?;
    let (stored, newest) = in_bucket(&direct)?;
    ensure!(w.seq() <= stored, "the writer reports write {} as uploaded, but the newest manifest in the bucket ({newest}) holds write {stored}", w.seq());
    ensure!(w.seq() == a && w.manifest() == n, "the writer must hold manifest {n} with write {a} for its own: it says manifest {} with write {}", w.manifest(), w.seq());
    proxy.clear();
    w.uploaded(b)?;
    let (stored, newest) = in_bucket(&direct)?;
    ensure!(stored == b && newest > n, "after the fault: the newest manifest is {newest} with write {stored}");
    w.store.close().map_err(s)?;
    w.up.finish().map_err(s)?;
    ensure!(in_bucket(&direct)?.0 == b, "the last commit is not in the bucket after a stop with no error");
    Ok(json!({"manifestOfTheLostRenewal": n}))
}

/// S01 on the path of a stop. The answer to the manifest with commit A is lost; the server stops with one more
/// write, B, which its last commit holds. The last upload gets "that number is taken". `finish` may say "the last
/// commit is in the bucket" only when it is. `gate`: after the first manifest with B, no other one gets through,
/// so no later manifest can make a wrong report right again.
fn a_stop_after_a_lost_answer(env: &Env, gate: bool) -> Res<Value> {
    let p = if gate { "lost-stop-gate" } else { "lost-stop" };
    let proxy = env.proxy()?;
    let direct = env.bucket(p)?;
    let mut w = Lib::start(env, Some(&proxy.endpoint()), p, &env.dir(p), quick())?;
    let first = w.commit()?;
    w.uploaded(first)?;
    let (a, b) = (first + 1, first + 2);
    let lost = proxy.add(Rule::on("PUT", MANIFEST, Fault::Lose).body_has(&seq(a)).times(1));
    proxy.add(Rule::on("PUT", MANIFEST, Fault::Cut).body_lacks(&seq(b)));
    if gate {
        proxy.add(Rule::on("PUT", MANIFEST, Fault::Cut).body_has(&seq(b)).skip(1));
    }
    ensure!(w.commit()? == a, "the test counts its writes wrong");
    fired(&proxy, lost, "the manifest with commit A, whose answer is lost")?;
    let n = in_bucket(&direct)?.1;
    // One more write; the close of the store commits it. Then the last upload.
    ensure!(w.write()? == b, "the test counts its writes wrong");
    let Lib { store, up, status, .. } = w;
    store.close().map_err(s)?;
    let finished = up.finish();
    let (stored, newest) = in_bucket(&direct)?;
    let reported = status.wal_seq.load(Relaxed);
    ensure!(reported <= stored, "after the stop the writer reports write {reported} as uploaded, but the newest manifest in the bucket ({newest}) holds write {stored}");
    match (&finished, gate) {
        // With the gate, B cannot get into the bucket: the stop must say so.
        (Ok(()), true) => return Err(format!("the stop said that the last commit is in the bucket; the newest manifest ({newest}) holds write {stored}, the last commit is write {b}")),
        (Err(e), false) => return Err(format!("the last upload failed with the network whole again: {e}")),
        _ => {}
    }
    if !gate {
        ensure!(stored == b && newest > n && direct.manifest(n + 1).map_err(s)?.wal_seq == b && direct.manifest(n).map_err(s)?.wal_seq == a, "the stop said that the last commit is in the bucket; the newest manifest ({newest}) holds write {stored}, the last commit is write {b}");
    }
    Ok(json!({"gate": gate, "finish": finished.is_ok(), "reported": reported, "inTheBucket": stored}))
}

fn a_stop_after_a_lost_answer_says_what_is_in_the_bucket(env: &Env) -> Res<Value> {
    Ok(json!([a_stop_after_a_lost_answer(env, true)?, a_stop_after_a_lost_answer(env, false)?]))
}

/// S08: the answer to the start-up check is lost after the service made the test object. The writer must find out
/// what the service holds and start; before the fix it did not start at all. Four cases, each with a writer that
/// must start: the answer to the first create is lost (a broken connection; a 500 after the service made it), the
/// answer to the second create is lost, and the delete of the test object fails. The test object is gone at the
/// end, but for the case where its delete was the fault.
fn a_lost_answer_of_the_start_check(env: &Env) -> Res<Value> {
    let proxy = env.proxy()?;
    let probe = "/probe/";
    let cases: [(&str, Rule, bool); 4] = [
        ("first-lost", Rule::on("PUT", probe, Fault::Lose).times(1), true),
        ("first-500", Rule::on("PUT", probe, Fault::done_then_internal_error()).times(1), true),
        ("second-lost", Rule::on("PUT", probe, Fault::Lose).skip(1).times(1), true),
        // The delete of the test object is not allowed (a role with no s3:DeleteObject on probe/): the start goes
        // on, and the test object stays for the writer's cleanup.
        // (`object_store` deletes with the request for many keys: a POST with `?delete`, the key in its body.)
        ("delete-refused", Rule::on("POST", "?delete", Fault::Refuse { status: 403, body: magpie_s3_fault::aws_error("AccessDenied", "Access Denied") }).body_has(probe), false),
    ];
    let mut out = Vec::new();
    for (i, (name, rule, cleaned)) in cases.into_iter().enumerate() {
        let p = format!("probe-{name}");
        let rule = proxy.add(rule);
        let dir = env.dir(&p);
        // The first case as a user meets it: the server itself. The others: its start code, in this process.
        let spans = if i == 0 {
            let w = Srv::writer_at(env, Some(&proxy.endpoint()), &p, &p, &dir, &["--s3-upload-interval", "100ms", "--s3-lease", "10m"]).map_err(|e| format!("{name}: the writer did not start after a lost answer of its start-up check: {e}"))?;
            send(w.port, &Op::Put { trace: 1, spans: vec![(0, "after the start".into())] })?;
            w.uploaded(1)?;
            w.stop()?;
            1
        } else {
            let mut w = Lib::start(env, Some(&proxy.endpoint()), &p, &dir, quick()).map_err(|e| format!("{name}: the writer did not start: {e}"))?;
            let n = w.commit()?;
            w.uploaded(n)?;
            w.store.close().map_err(s)?;
            w.up.finish().map_err(s)?;
            n
        };
        ensure!(proxy.fired(rule) >= 1, "{name}: the fault was not made: the test tested nothing");
        proxy.clear();
        let direct = env.bucket(&p)?;
        ensure!(in_bucket(&direct)?.0 == spans, "{name}: the store is not in the bucket");
        let left = direct.list("probe").map_err(s)?.len();
        ensure!(left == usize::from(!cleaned), "{name}: {left} test objects are left under probe/");
        out.push(json!({"case": name, "testObjectsLeft": left}));
    }
    // The same for the manifest that takes a store that is in the bucket already (the claim of a start): its
    // answer is lost, once by a broken connection and once by a 500 after the service made it. The writer finds
    // its own manifest under that number and starts: one claim, the next writer epoch, and not a second round.
    let p = "probe-claim";
    bucket_store(env, p, &env.dir("probe-claim-0"))?;
    for (i, fault) in [Fault::Lose, Fault::done_then_internal_error()].into_iter().enumerate() {
        let direct = env.bucket(p)?;
        let (before, _) = direct.newest().map_err(s)?.ok_or("no manifest")?;
        let rule = proxy.add(Rule::on("PUT", MANIFEST, fault).times(1));
        let name = format!("probe-claim-{}", i + 1);
        let w = Srv::writer_at(env, Some(&proxy.endpoint()), &name, p, &env.dir(&name), &["--s3-take-over", "--s3-upload-interval", "100ms", "--s3-lease", "10m"]).map_err(|e| format!("the writer did not start after a lost answer of the manifest that takes the store: {e}"))?;
        ensure!(proxy.fired(rule) == 1, "claim {i}: the fault was not made: the test tested nothing");
        proxy.clear();
        let st = w.storage()?;
        ensure!(st["writerEpoch"] == json!(before.writer_epoch + 1) && st["manifest"].as_u64() >= Some(before.n + 1), "claim {i}: the store was at manifest {} of epoch {}; the writer says {st}", before.n, before.writer_epoch);
        ensure!(direct.manifest(before.n + 1).map_err(s)?.writer_epoch == before.writer_epoch + 1 && count_of(&w, json!({}))? == 3, "claim {i}: the claim is not manifest {}, or the store is not the one of the bucket", before.n + 1);
        w.stop()?;
        out.push(json!({"case": format!("claim-{i}"), "epoch": before.writer_epoch + 1}));
    }
    // A service that DOES take a second create is still refused, also when an answer is lost on the way: the
    // check must never say "refused" from a lost answer alone. (The proxy cannot make MinIO take a second
    // create; what it can show: with every answer to the second create lost, the writer does not start.)
    let rule = proxy.add(Rule::on("PUT", probe, Fault::Lose).skip(1));
    let refused = Lib::start(env, Some(&proxy.endpoint()), "probe-never", &env.dir("probe-never"), quick()).err().ok_or("a writer started although no answer to the second create ever came")?;
    ensure!(proxy.fired(rule) >= 2, "the second create was not tried again: {refused}");
    proxy.clear();
    ensure!(env.bucket("probe-never")?.manifests().map_err(s)?.is_empty(), "the refused writer made a manifest");
    Ok(json!(out))
}

/// S02: a prefix with characters that `object_store` would write in another way (`%`, a letter that is not
/// ASCII, `#`, `?`, a space ...). The store must work as with any prefix: a writer uploads, stops, and starts
/// again on its folder; a read-only server answers from the bucket; a new writer on an empty folder downloads the
/// store. Before the fix the manifests of such a prefix could not be seen: a reader said "no manifest", and the
/// writer did not start again. And the objects are under exactly the prefix that was given (looked at in the data
/// folder of the MinIO of the tests).
fn a_prefix_with_special_characters(env: &Env) -> Res<Value> {
    // As a user meets it: the servers, on a prefix with a percent sign.
    let p = "s02/team%prod";
    let lease = ["--s3-upload-interval", "100ms", "--s3-lease", "10m"];
    let dir = env.dir("s02-w");
    let w = Srv::writer(env, "s02-w", p, &dir, &lease)?;
    let mut writes = Writes::new(97, 200);
    let mut ops = Vec::new();
    for _ in 0..40 {
        let op = writes.next();
        send(w.port, &op)?;
        ops.push(op);
    }
    w.uploaded(records(&ops))?;
    let r = Srv::reader(env, "s02-r", p, &env.dir("s02-cache"), &["--s3-refresh", "50ms"]).map_err(|e| format!("a read-only server on {p:?}: {e}"))?;
    check(&r, &state(&ops), usize::MAX, "the read-only server on a prefix with a percent sign")?;
    drop(r);
    w.stop()?;
    let w = Srv::writer(env, "s02-w-again", p, &dir, &lease).map_err(|e| format!("the writer did not start again on its own folder: {e}"))?;
    for _ in 0..10 {
        let op = writes.next();
        send(w.port, &op)?;
        ops.push(op);
    }
    w.uploaded(records(&ops))?;
    w.stop()?;
    let w2 = Srv::writer(env, "s02-w2", p, &env.dir("s02-w2"), &[&lease[..], &["--s3-take-over"]].concat())?;
    ensure!(w2.output().contains("was empty: the store is downloaded"), "a new writer on an empty folder did not download the store of {p:?}: {}", w2.output());
    check(&w2, &state(&ops), usize::MAX, "a new writer from the bucket on a prefix with a percent sign")?;
    w2.stop()?;
    let b = env.bucket(p)?;
    let manifests = b.manifests().map_err(s)?.len();
    ensure!(manifests >= 3, "{manifests} manifests can be seen under {p:?}");
    bucket_is_whole(&b, false)?;
    if env.minio.is_some() {
        // MinIO keeps an object in a folder with the name of its key.
        let at = env.work.join("minio").join(BUCKET).join(p).join("manifest");
        ensure!(at.is_dir(), "the manifests are not under the prefix that was given: {} is no folder", at.display());
    }
    // Other characters, with the start code in this process: upload, list, read, download.
    let mut seen = vec![json!(p)];
    for (i, prefix) in ["s02/with space", "s02/caf\u{e9}-\u{4e16}\u{754c}", "s02/a#b?c&d=e+f", "s02/q[1]{2}~^`|\"<>*\\x", "s02/100%25", "s02/..x/.y"].into_iter().enumerate() {
        let m = bucket_store(env, prefix, &env.dir(&format!("s02-{i}"))).map_err(|e| format!("{prefix:?}: {e}"))?;
        let b = env.bucket(prefix)?;
        ensure!(b.manifests().map_err(s)?.last().map(|x| x.0) == Some(m.n), "{prefix:?}: the newest manifest cannot be seen");
        // Every file of the manifest is in the listing with its size (the listing can hold more: files of
        // commits before the last one), and every listed key is a key under the prefix, as the store made it.
        bucket_is_whole(&b, true).map_err(|e| format!("{prefix:?}: {e}"))?;
        let listed = b.list("seg").map_err(s)?;
        ensure!(listed.len() >= m.files.len() && listed.iter().all(|o| o.key.starts_with(&format!("seg/{}/", m.writer_id))), "{prefix:?}: the listed keys are not `seg/<writer id>/<file>`: {:?}", listed.iter().map(|o| &o.key).take(3).collect::<Vec<_>>());
        let reader = magpie_s3::Reader::open(&b, &env.dir(&format!("s02-{i}-cache")), magpie_s3::ReaderOptions::default()).map_err(|e| format!("{prefix:?}: {e}"))?;
        ensure!(reader.store().map_err(s)?.span_count() == 3, "{prefix:?}: the reader does not have the 3 spans");
        let copy = env.dir(&format!("s02-{i}-copy"));
        magpie_s3::restore(&b, &copy, &m).map_err(|e| format!("{prefix:?}: {e}"))?;
        let st = magpiedb::Store::open(&copy, store_opts()).map_err(s)?;
        ensure!(st.span_count() == 3, "{prefix:?}: the download has {} spans", st.span_count());
        st.close().map_err(s)?;
        if env.minio.is_some() {
            let at = env.work.join("minio").join(BUCKET).join(prefix).join("manifest");
            ensure!(at.is_dir(), "{prefix:?}: the manifests are not under the prefix that was given: {} is no folder", at.display());
        }
        seen.push(json!(prefix));
    }
    // A store under a prefix never sees the objects of a prefix that only starts with the same letters.
    let near = bucket_store(env, "s02/team", &env.dir("s02-near"))?;
    ensure!(env.bucket("s02/team")?.manifests().map_err(s)?.last().map(|x| x.0) == Some(near.n), "the store under s02/team sees other manifests than its own");
    Ok(json!({"prefixes": seen, "manifestsOfTheFirst": manifests}))
}

/// How many files this process has open.
fn open_files() -> usize {
    std::fs::read_dir("/dev/fd").map_or(0, |d| d.count())
}

/// S06: the S3 service is slow (every upload of a file waits in the proxy until the test lets it go), and the store goes on
/// committing. The commits that wait for the uploader must not pile up: only the newest one waits, and the files
/// of the ones before it are closed. Before the fix every commit stayed in a queue with every file it had opened.
fn a_slow_bucket_does_not_pile_up_open_files(env: &Env) -> Res<Value> {
    let p = "slow-bucket";
    let proxy = env.proxy()?;
    let dir = env.dir(p);
    let mut w = Lib::start(env, Some(&proxy.endpoint()), p, &dir, quick())?;
    let first = w.commit()?;
    w.uploaded(first)?;
    let slow = proxy.add(Rule::on("PUT", "/seg/", Fault::Delay(Duration::from_secs(120))));
    let before = open_files();
    let commits = 40;
    let mut last = first;
    for _ in 0..commits {
        last = w.commit()?;
    }
    ensure!(proxy.fired(slow) >= 1 && w.seq() == first, "the uploads were not slow: the test tested nothing (write {} is uploaded)", w.seq());
    let after = open_files();
    // The files of the store now: a commit that waits holds at most these open.
    let files = [dir.clone(), magpiedb::testing::live(&dir).join("traces")].iter().map(|d| std::fs::read_dir(magpiedb::testing::live(&d)).map_or(0, |d| d.count())).sum::<usize>();
    let grew = after.saturating_sub(before);
    ensure!(grew <= 2 * files + 32, "{commits} commits while the bucket was slow left {grew} more files open; the store has {files} files (two commits that wait may hold them: {})", 2 * files + 32);
    proxy.clear();
    w.uploaded(last)?;
    let direct = env.bucket(p)?;
    ensure!(in_bucket(&direct)?.0 == last, "the newest commit is not in the bucket");
    bucket_is_whole(&direct, true)?;
    w.store.close().map_err(s)?;
    w.up.finish().map_err(s)?;
    Ok(json!({"commitsWhileSlow": commits, "moreOpenFiles": grew, "filesOfTheStore": files}))
}

/// S07: the rule of the help text holds at a start. A read-only server that looks for a newer manifest less often
/// than half of the writer's cleanup grace time does not start, says both times and what to give, and makes no
/// cache dir. At exactly half it starts. When the writer comes back with a shorter grace time, a reader that runs
/// goes on, and its status says that it is too slow now.
fn a_reader_that_refreshes_too_slowly_does_not_start(env: &Env) -> Res<Value> {
    let p = "refresh-rule";
    let dir = env.dir("refresh-rule-w");
    let w = Srv::writer(env, "refresh-rule-w", p, &dir, &["--s3-upload-interval", "100ms", "--s3-lease", "10m", "--s3-gc-grace", "20s"])?;
    send(w.port, &Op::Put { trace: 1, spans: vec![(0, "one span".into())] })?;
    w.uploaded(1)?;
    let cache = env.dir("refresh-rule-cache");
    let refused = Srv::reader(env, "refresh-rule-r0", p, &cache, &["--s3-refresh", "11s"]).err().ok_or("a read-only server started with a refresh time above half of the writer's grace time")?;
    ensure!(refused.contains("--s3-refresh") && refused.contains("--s3-gc-grace") && refused.contains(&scaled("11s")) && refused.contains(&format!("--s3-refresh {} or less", scaled("10s"))), "the refusal does not say both times and what to give: {refused}");
    ensure!(!cache.exists(), "the refused reader made its cache dir");
    let r = Srv::reader(env, "refresh-rule-r", p, &cache, &["--s3-refresh", "10s"])?;
    ensure!(r.storage()?["refreshTooSlow"].is_null(), "a reader at exactly half of the grace time: {}", r.storage()?["refreshTooSlow"]);
    drop(r);
    // A reader that refreshes often, and a writer that comes back with a far shorter grace time.
    let r = Srv::reader(env, "refresh-rule-r2", p, &env.dir("refresh-rule-cache2"), &["--s3-refresh", "200ms"])?;
    w.stop()?;
    let w = Srv::writer(env, "refresh-rule-w2", p, &dir, &["--s3-upload-interval", "100ms", "--s3-lease", "10m", "--s3-gc-grace", "300ms"])?;
    wait_for("the reader to say that it is too slow now", 30, || Ok(r.storage()?["refreshTooSlow"].is_string()))?;
    let why = r.storage()?["refreshTooSlow"].as_str().unwrap_or_default().to_string();
    ensure!(why.contains("--s3-refresh") && why.contains(&scaled("150ms")), "the status does not say what to give: {why}");
    ensure!(count_of(&r, json!({}))? == 1 && r.output().contains("--s3-gc-grace"), "the reader must go on and say it once in its log: {}", r.output());
    w.stop()?;
    Ok(json!({"refused": 1, "saidTooSlow": 1}))
}

/// S05: a writer that cannot reach the bucket (every request is cut). It goes on taking writes: they are on its
/// disk. Its status says how far the bucket is behind (`walSeq` against `localWalSeq`, `notUploadedForMs`), how
/// old its newest manifest is, and why the uploads fail. After the lease, another writer starts with NO take-over
/// flag, from what is in the bucket: the writes that the first one took since its last upload are not in the
/// store (they are in its folder). When the network is back, the first writer is fenced.
fn a_writer_cut_off_from_the_bucket(env: &Env) -> Res<Value> {
    let p = "cut-off";
    let proxy = env.proxy()?;
    let lease = ["--s3-upload-interval", "200ms", "--s3-lease", "3s"];
    let w1 = Srv::writer_at(env, Some(&proxy.endpoint()), "cut-off-w1", p, &env.dir("cut-off-1"), &lease)?;
    let mut writes = Writes::new(101, 200);
    let mut ops = Vec::new();
    for _ in 0..20 {
        let op = writes.next();
        send(w1.port, &op)?;
        ops.push(op);
    }
    let up = records(&ops);
    w1.uploaded(up)?;
    let s = w1.storage()?;
    ensure!(s["notUploadedForMs"].is_null() && s["localWalSeq"] == json!(up) && s["lastManifestAgeMs"].as_u64().is_some_and(|ms| ms < 3000 * scale()), "a writer with everything uploaded: {s}");
    // The network to the bucket is gone.
    let cut = proxy.add(Rule::on("", "", Fault::Cut));
    let mut local = ops.clone();
    for _ in 0..10 {
        let op = writes.next();
        send(w1.port, &op)?; // accepted: 200
        local.push(op);
    }
    pause(4000); // longer than the lease
    // The writer sends a request again for about 3 s before it calls it failed (`Bucket::until_clear`): more on a busy
    // machine. And the commit of the ten writes, from which the status counts, comes after up to a second and a disk flush.
    wait_for("the status to say why, and for how long", 10, || {
        let s = w1.storage()?;
        Ok(s["lastError"].is_string() && s["notUploadedForMs"].as_u64().is_some_and(|ms| ms >= 2000 * scale()))
    })?;
    let s = w1.storage()?;
    ensure!(proxy.fired(cut) > 0, "no request was cut: the test tested nothing");
    let disk = records(&local);
    ensure!(s["walSeq"] == json!(up) && s["localWalSeq"] == json!(disk), "the status must say what is in the bucket (log record {up}) and what is on the disk (record {disk}): {s}");
    ensure!(s["notUploadedForMs"].as_u64().is_some_and(|ms| ms >= 2000 * scale()) && s["lastManifestAgeMs"].as_u64().is_some_and(|ms| ms >= 3000 * scale()), "the status must say for how long the bucket is behind: {s}");
    ensure!(s["lastError"].as_str().is_some_and(|e| e.contains("S3 request failed")) && s["fenced"].is_null(), "the status must say why: {s}");
    // The lease ended: another writer starts from the bucket, with no take-over flag.
    let w2 = Srv::writer(env, "cut-off-w2", p, &env.dir("cut-off-2"), &lease)?;
    ensure!(w2.storage()?["walSeq"] == json!(up), "the new writer starts at log record {}, not {up}", w2.storage()?["walSeq"]);
    check(&w2, &state(&ops), usize::MAX, "the writer that started after the lease")?;
    // The network is back: the first writer finds the next number taken by the other writer.
    proxy.clear();
    wait_for("the first writer to see that it is fenced", 30, || Ok(w1.storage()?["fenced"].is_string()))?;
    let (code, _) = http(w1.port, "POST", "/v1/purge", Some(&json!({})))?;
    ensure!(code == 503, "the fenced writer answered a write with {code}");
    // Its ten writes are in its folder, and only there.
    check(&w1, &state(&local), usize::MAX, "the local store of the fenced writer")?;
    let direct = env.bucket(p)?;
    ensure!(in_bucket(&direct)?.0 == up, "a write of the fenced writer got into the bucket");
    let s = w1.storage()?;
    w2.stop()?;
    Ok(json!({"acceptedWhileCutOff": 10, "notUploadedForMs": s["notUploadedForMs"], "logRecordInTheBucket": up}))
}

/// A bucket that cannot be used for a long time does not fill the log: one line for a trouble, not one per try, and one
/// when it is over. The status says why all the time.
fn a_long_trouble_does_not_fill_the_log(env: &Env) -> Res<Value> {
    let p = "long-trouble";
    let proxy = env.proxy()?;
    let endpoint = proxy.endpoint();
    let dir = env.dir("long-trouble-w");
    let args = ["--s3-upload-interval", "100ms", "--s3-lease", "10m"];
    let w = Srv::writer_at(env, Some(&endpoint), "long-trouble-w", p, &dir, &args)?;
    let put = |w: &Srv, trace: u64| send(w.port, &Op::Put { trace, spans: vec![(0, format!("span {trace}"))] });
    put(&w, 1)?;
    w.uploaded(1)?;
    let r = Srv::reader_at(env, Some(&endpoint), "long-trouble-r", p, &env.dir("long-trouble-cache"), &["--s3-refresh", "100ms"])?;
    let lines = |srv: &Srv, part: &str| srv.output().lines().filter(|l| l.contains(part)).count();
    const NO_UPLOAD: &str = "s3 upload failed (it is tried again): S3 request failed (PUT seg): no permission, HTTP 403 AccessDenied";
    const NO_REFRESH: &str = "the newest manifest could not be loaded (the store stays as it is; tried again in ";
    let denied = || Fault::Refuse { status: 403, body: magpie_s3_fault::aws_error("AccessDenied", "Access Denied") };
    // A refusal is not sent again by the client: one request of the reader, and at most `PARALLEL` (8) of the writer, are
    // one try. The rules see only these two servers.
    let puts = proxy.add(Rule::on("PUT", "/seg/", denied()));
    let lists = proxy.add(Rule::on("GET", "list-type=2", denied()));
    put(&w, 2)?;
    wait_for("many tries of both that fail", 60, || Ok(proxy.fired(puts) >= 48 && proxy.fired(lists) >= 10))?;
    ensure!(w.storage()?["lastError"].as_str().is_some_and(|e| e.contains("HTTP 403 AccessDenied")), "the status of the writer does not say why: {}", w.storage()?);
    ensure!(r.storage()?["lastRefreshError"].as_str().is_some_and(|e| e.contains("HTTP 403 AccessDenied")), "the status of the reader does not say why: {}", r.storage()?);
    let (of_w, of_r) = (lines(&w, NO_UPLOAD), lines(&r, NO_REFRESH));
    ensure!((of_w, of_r) == (1, 1), "after {} refused PUT and {} refused lists the writer printed {of_w} lines and the reader {of_r}, not one each", proxy.fired(puts), proxy.fired(lists));
    let refused = json!({"puts": proxy.fired(puts), "lists": proxy.fired(lists)});
    // It works again: one line of each.
    proxy.clear();
    w.uploaded(2)?;
    wait_for("both to say that it works again", 30, || Ok(lines(&w, "s3 upload works again (it failed for ") == 1 && lines(&r, "the newest manifest is loaded again (it failed for ") == 1))?;
    // A server that stops says each of its last tries, also when the trouble is an old one.
    proxy.add(Rule::on("PUT", "/seg/", denied()));
    put(&w, 3)?;
    wait_for("the second trouble in the log", 30, || Ok(lines(&w, NO_UPLOAD) == 2))?;
    let e = w.stop().err().ok_or("a writer whose last commit is not in the bucket ended with no error")?;
    let said = e.lines().filter(|l| l.contains(NO_UPLOAD)).count();
    ensure!(said == 5, "the second trouble must have its first line and the three last tries: {said} lines in all, not 5: {e}");
    ensure!(e.contains("the last upload failed: "), "the end does not say that the last commit is not in the bucket: {e}");
    proxy.clear();
    // Manifests of a newer format, one after the other: one trouble, whatever their numbers.
    let direct = env.bucket(p)?;
    let (mut m, _) = direct.newest().map_err(s)?.ok_or("no manifest")?;
    let (first, format) = (m.n + 1, number_of(&m.spans_meta) + 1);
    let seen = |n: u64| -> Res<bool> { Ok(r.storage()?["lastRefreshError"].as_str().is_some_and(|e| e.contains(&format!("manifest {n},")))) };
    for _ in 0..4 {
        m = later_manifest(&direct, &m, format)?;
        wait_for("the reader to refuse the manifest", 30, || seen(m.n))?;
    }
    let of_r = lines(&r, &format!("format version {format}"));
    ensure!(of_r == 1, "the reader printed {of_r} lines for the manifests {first} to {} of one newer format: {}", m.n, r.output());
    Ok(json!({"refused": refused, "newerManifests": m.n + 1 - first}))
}

/// S15: what an error of the S3 service may say. The proxy answers with errors in the shape of AWS that hold an
/// access key id, the text that was signed and a session token (AWS puts these into some error bodies), and the
/// URL of a request holds the bucket, the key and a query. None of it may be in `GET /v1/storage`, in a server's
/// log, or in an answer of the query API: only the kind of the request, the status and the error code.
fn an_error_of_the_service_shows_no_url_and_no_key_id(env: &Env) -> Res<Value> {
    let p = "redact";
    let proxy = env.proxy()?;
    // The address of the S3 service as the servers of this test reach it.
    let address = proxy.endpoint().trim_start_matches("http://").to_string();
    let body = |code: &str| {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Error><Code>{code}</Code><Message>The request signature we calculated does not match canary-message</Message>\
             <AWSAccessKeyId>AKIACANARYCANARY0001</AWSAccessKeyId><StringToSign>AWS4-HMAC-SHA256 canary-string-to-sign</StringToSign>\
             <Token-0>canary-session-token</Token-0><RequestId>CANARYREQUEST</RequestId><HostId>canary-host-id</HostId></Error>"
        )
    };
    let refuse = |status: u16, code: &str| Fault::Refuse { status, body: body(code) };
    // What must never be shown. (The `s3://` URL of the store is part of the status by design.)
    let secrets = ["AKIACANARY", "canary-", "CANARYREQUEST", address.as_str(), "list-type", "uploadId", "<Error>", "<Code>", "X-Amz", "x-amz", "Authorization"];
    let clean = |what: &str, text: &str| -> Res<()> {
        for s in secrets {
            ensure!(!text.contains(s), "{what} shows {s:?}: {}", text.chars().take(1500).collect::<String>());
        }
        Ok(())
    };
    // The writer: an upload of a file is refused, then the manifest, then the cleanup's list.
    let w = Srv::writer_at(env, Some(&proxy.endpoint()), "redact-w", p, &env.dir("redact-w"), &["--s3-upload-interval", "100ms", "--s3-lease", "10m", "--s3-gc-interval", "200ms"])?;
    send(w.port, &Op::Put { trace: 1, spans: vec![(0, "the first span".into())] })?;
    w.uploaded(1)?;
    let mut shown = Vec::new();
    for (method, part, status, code, want) in [
        ("PUT", "/seg/", 403, "SignatureDoesNotMatch", "S3 request failed (PUT seg): no permission, HTTP 403 SignatureDoesNotMatch"),
        ("PUT", MANIFEST, 400, "ExpiredToken", "S3 request failed (PUT manifest): an error answer, HTTP 400 ExpiredToken"),
        // The cleanup lists three folders; the fault can meet any of them first.
        ("GET", "list-type=2", 403, "InvalidAccessKeyId", "): no permission, HTTP 403 InvalidAccessKeyId"),
    ] {
        let rule = proxy.add(Rule::on(method, part, refuse(status, code)));
        let before = w.storage()?["walSeq"].as_u64().unwrap_or(0);
        send(w.port, &Op::Put { trace: 10 + before, spans: vec![(0, format!("span after write {before}"))] })?;
        wait_for(&format!("the status to show the {code} error"), 60, || Ok(w.storage()?["lastError"].as_str().is_some_and(|e| e.contains(code))))?;
        let s = w.storage()?;
        let e = s["lastError"].as_str().unwrap_or_default().to_string();
        ensure!(e.contains(want) && e.contains(&format!("S3 request failed ({} ", if part == "list-type=2" { "LIST" } else { method })), "lastError is {e:?}; expected it to hold {want:?}");
        clean("the status of the writer", &s.to_string())?;
        ensure!(proxy.fired(rule) > 0, "the fault was not made");
        proxy.clear();
        w.uploaded(before + 1)?;
        shown.push(e);
    }
    clean("the log of the writer", &w.output())?;
    ensure!(w.output().contains("S3 request failed (PUT seg)"), "the log of the writer does not say what failed: {}", w.output());
    // A trace that is larger than a reader keeps from its start: a query for it must fetch.
    let mut rng = Rng(0xB16);
    let big = Op::Put { trace: 500, spans: (0..20).map(|i| (i, rng.text(8000))).collect() };
    send(w.port, &big)?;
    w.uploaded(w.storage()?["localWalSeq"].as_u64().unwrap_or(0).max(5))?;
    // A read-only server: its refresh fails, then a query has to fetch a block and is refused.
    let r = Srv::reader_at(env, Some(&proxy.endpoint()), "redact-r", p, &env.dir("redact-cache"), &["--s3-refresh", "100ms", "--cache-block-kb", "1"])?;
    proxy.add(Rule::on("GET", "list-type=2", refuse(403, "AccessDenied")));
    wait_for("the reader's status to show the failed refresh", 60, || Ok(r.storage()?["lastRefreshError"].is_string()))?;
    let s = r.storage()?;
    ensure!(s["lastRefreshError"].as_str().is_some_and(|e| e.contains("S3 request failed (LIST manifest): no permission, HTTP 403 AccessDenied")) && s["lastRefreshAgeMs"].is_u64(), "the status of the reader: {s}");
    clean("the status of the reader", &s.to_string())?;
    proxy.add(Rule::on("GET", "/seg/", refuse(403, "AccessDenied")));
    let (code, answer) = http(r.port, "GET", &format!("/v1/traces/{}", trace_id(500)), None)?;
    ensure!(code >= 500, "a query whose block the service refuses answered {code} {answer}");
    clean("the answer to a query", &answer.to_string())?;
    clean("the log of the reader", &r.output())?;
    proxy.clear();
    drop(r);
    // A server that cannot start: its first request is refused.
    proxy.add(Rule::on("GET", "list-type=2", refuse(403, "InvalidAccessKeyId")));
    let no_reader = Srv::reader_at(env, Some(&proxy.endpoint()), "redact-r2", p, &env.dir("redact-cache2"), &[]).err().ok_or("a reader started although its list was refused")?;
    let no_writer = Srv::writer_at(env, Some(&proxy.endpoint()), "redact-w2", p, &env.dir("redact-w2"), &["--s3-take-over"]).err().ok_or("a writer started although its list was refused")?;
    for (what, text) in [("the output of a reader that did not start", &no_reader), ("the output of a writer that did not start", &no_writer)] {
        clean(what, text)?;
        ensure!(text.contains("HTTP 403 InvalidAccessKeyId"), "{what} does not say why: {text}");
    }
    proxy.clear();
    w.stop()?;
    Ok(json!({"shown": shown}))
}

/// The count of requests (`wire`, in `GET /v1/storage` and in a server's last lines) is every try on the wire:
/// the proxy sees exactly the same requests. With two uploads answered 503 (the client tries them again by
/// itself) and a list, a get and a delete of each kind in between.
fn every_request_is_counted(env: &Env) -> Res<Value> {
    let p = "wire";
    let proxy = env.proxy()?;
    let slow_down = proxy.add(Rule::on("PUT", "/seg/", Fault::slow_down()).times(2));
    let mut w = Lib::start(env, Some(&proxy.endpoint()), p, &env.dir("wire"), magpie_s3::WriterOptions { gc_interval: Duration::from_millis(50), gc_grace: Duration::ZERO, ..quick() })?;
    for _ in 0..5 {
        let n = w.commit()?;
        w.uploaded(n)?;
        std::thread::sleep(Duration::from_millis(120)); // a cleanup in between: lists, gets, deletes
    }
    let Lib { store, up, status, .. } = w;
    store.close().map_err(s)?;
    up.finish().map_err(s)?;
    ensure!(proxy.fired(slow_down) == 2, "the two 503 answers were not made");
    let mut wire = status.json()["wire"].clone();
    // On a busy machine the writer gives up a try after 2 s and sends it again. The proxy notes the first one when its
    // answer comes: wait for it. That try failed for the writer, and not for the proxy.
    let sent = wire.as_object().into_iter().flatten().filter(|(kind, _)| *kind != "failed").filter_map(|(_, n)| n.as_u64()).sum::<u64>();
    let _ = wait_for("the proxy to note each request", 30, || Ok(proxy.seen().len() as u64 >= sent));
    let seen = proxy.seen();
    let n = |f: &dyn Fn(&magpie_s3_fault::Seen) -> bool| seen.iter().filter(|x| f(x)).count() as u64;
    let list = |x: &magpie_s3_fault::Seen| x.target.contains("list-type=");
    let want = json!({
        "get": n(&|x| x.method == "GET" && !list(x)), "head": n(&|x| x.method == "HEAD"), "list": n(&|x| x.method == "GET" && list(x)),
        "put": n(&|x| x.method == "PUT" && !x.target.contains("partNumber=")), "multipartParts": n(&|x| x.method == "PUT" && x.target.contains("partNumber=")),
        "multipartCalls": n(&|x| x.method == "POST" && !x.target.contains("delete")), "deleteBatches": n(&|x| x.method == "POST" && x.target.contains("delete")),
        "delete": n(&|x| x.method == "DELETE"), "other": 0, "failed": n(&|x| x.status.is_none_or(|c| c >= 400)),
    });
    ensure!(wire["failed"].as_u64() >= want["failed"].as_u64(), "the writer counted {wire}; the proxy saw {want}");
    wire["failed"] = want["failed"].clone();
    ensure!(wire == want, "the writer counted {wire}; the proxy saw {want}");
    ensure!(want["failed"].as_u64() >= Some(2) && want["list"].as_u64() > Some(0) && want["deleteBatches"].as_u64() > Some(0) && want["put"].as_u64() > Some(10), "the test saw too little: {want}");
    Ok(want)
}

/// The load of a run on a real bucket, with a limit: `S3_LOAD_MB` (default 32) MB of text go into ONE commit, so
/// that one file of the store is above 10 MiB and goes up as a multipart upload (parts of 10 MiB). Checked: the
/// writer's count shows the start, the parts and the end of a multipart upload; the object in the bucket has the
/// size the manifest says; a reader that fetches by range gives back a text byte for byte; a download into a
/// new folder opens with every span. Uploaded and downloaded bytes: about the store's size each, a few times.
fn a_big_file_goes_up_in_parts(env: &Env) -> Res<Value> {
    let p = "big";
    let mb: usize = std::env::var("S3_LOAD_MB").ok().and_then(|v| v.parse().ok()).filter(|n| (16..=512).contains(n)).unwrap_or(32);
    let dir = env.dir("big");
    let b = env.bucket(p)?;
    let prepared = prepare(&b, &dir, quick()).map_err(s)?;
    let store = magpiedb::Store::open(&dir, store_opts()).map_err(s)?;
    let up = prepared.attach(&store).map_err(s)?;
    let status = up.status();
    // Texts of random words: they do not compress much.
    let (mut rng, text_bytes) = (Rng(0x5EED_B16F_11E5), 64 << 10);
    let spans = mb * (1 << 20) / text_bytes;
    let mut one = String::new();
    for i in 0..spans {
        let mut span = magpiedb::Span::new(format!("big-{i}"), "r", "agent_run", 1 + i as i64);
        span.input = rng.text(text_bytes);
        if i == spans / 2 {
            one = span.input.clone();
        }
        store.write(vec![span]).map_err(s)?;
    }
    store.commit().map_err(s)?;
    wait_for("the upload of the big commit", 600, || Ok(status.wal_seq.load(Relaxed) >= spans as u64))?;
    let (m, _) = b.newest().map_err(s)?.ok_or("no manifest")?;
    let part = 10u64 << 20;
    let big: Vec<&magpie_s3::FileAt> = m.files.values().filter(|at| at.size > part).collect();
    ensure!(!big.is_empty(), "no file of the store is above 10 MiB (the largest has {} bytes): the load made no multipart upload. Give a larger S3_LOAD_MB.", m.files.values().map(|at| at.size).max().unwrap_or(0));
    let wire = status.json()["wire"].clone();
    let parts: u64 = big.iter().map(|at| at.size.div_ceil(part)).sum();
    ensure!(wire["multipartCalls"].as_u64() >= Some(2 * big.len() as u64) && wire["multipartParts"].as_u64() >= Some(parts), "{} files above 10 MiB need {} multipart starts and ends and {parts} parts; the writer counted {wire}", big.len(), 2 * big.len());
    bucket_is_whole(&b, true)?; // every object has the size its manifest says
    // By range, through the block cache.
    let reader = magpie_s3::Reader::open(&b, &env.dir("big-cache"), magpie_s3::ReaderOptions::default()).map_err(s)?;
    let remote = reader.store().map_err(s)?;
    ensure!(remote.span_count() == spans as u64, "the reader has {} spans of {spans}", remote.span_count());
    let got = remote.get_trace(&format!("big-{}", spans / 2)).map_err(s)?;
    ensure!(got.len() == 1 && got[0].input == one, "the reader gave back another text for a span of the big file");
    drop(remote);
    store.close().map_err(s)?;
    up.finish().map_err(s)?;
    // Whole files, into a new folder.
    let (m, _) = b.newest().map_err(s)?.ok_or("no manifest")?;
    let copy = env.dir("big-copy");
    magpie_s3::restore(&b, &copy, &m).map_err(s)?;
    let st = magpiedb::Store::open(&copy, store_opts()).map_err(s)?;
    let again = st.get_trace(&format!("big-{}", spans / 2)).map_err(s)?;
    ensure!(st.span_count() == spans as u64 && again.len() == 1 && again[0].input == one, "the download of the big store is not the store");
    st.close().map_err(s)?;
    Ok(json!({"textMb": mb, "spans": spans, "filesAbove10MiB": big.len(), "largestFileBytes": big.iter().map(|at| at.size).max(), "storeBytes": m.bytes(), "writerRequests": wire}))
}

// H5 (ANU-126): `Uploader::wait_uploaded`, "is my commit (my delete, my purge, my import) in the bucket?". It
// returns when the commit point that was current at the call, or a later one, is in a manifest in the bucket, or
// with the reason why not.

type Waiter = std::thread::JoinHandle<Result<InBucket, NotInBucket>>;

/// A wait on another thread, as a second caller of the writer makes it.
fn waiter(status: &Arc<magpie_s3::Status>, secs: u64) -> Waiter {
    let (st, t) = (status.clone(), Duration::from_secs(secs * scale()));
    std::thread::spawn(move || st.wait_uploaded(t))
}

fn joined(h: Waiter, what: &str) -> Res<InBucket> {
    h.join().map_err(|_| format!("{what}: the waiter panicked"))?.map_err(|e| format!("{what}: {e}"))
}

/// The manifest of the answer of a wait, read by the test itself (not through the proxy, not by the writer): it
/// is in the bucket and holds the write that the answer names.
fn readable(direct: &Bucket, ib: &InBucket) -> Res<magpie_s3::Manifest> {
    let m = direct.manifest(ib.manifest).map_err(|e| format!("the wait answered with manifest {}, and the bucket does not give it: {e}", ib.manifest))?;
    ensure!(m.wal_seq == ib.wal_seq, "the wait answered with manifest {} and write {}; that manifest holds write {}", ib.manifest, ib.wal_seq, m.wal_seq);
    Ok(m)
}

/// The segments of a `meta.json` that hold deleted documents (their bytes are still in the files).
fn with_deleted(meta: &str) -> Res<usize> {
    let m: Value = serde_json::from_str(meta).map_err(s)?;
    let segments = m["segments"].as_array().ok_or("a meta.json with no list of segments")?;
    Ok(segments.iter().filter(|seg| seg["deletes"]["num_deleted_docs"].as_u64().unwrap_or(0) > 0).count())
}

/// A wait returns only when the manifest is in the bucket. The bucket is held (each manifest PUT waits in the
/// proxy, not passed on yet): a short wait times out, a long one waits. When the proxy lets the manifest go, the
/// wait returns, and at that moment two readers that are not the writer have the commit: the test's own look at
/// the bucket, and a read-only server (another process) that starts then.
fn a_wait_returns_when_the_bucket_has_the_commit(env: &Env) -> Res<Value> {
    let p = "wait-held";
    let proxy = env.proxy()?;
    let direct = env.bucket(p)?;
    let mut w = Lib::start(env, Some(&proxy.endpoint()), p, &env.dir(p), quick())?;
    let first = w.commit()?;
    let ib = w.up.wait_uploaded(Duration::from_secs(60 * scale())).map_err(s)?;
    ensure!(ib.wal_seq == first && readable(&direct, &ib)?.wal_seq == first, "the first wait: {ib:?}");
    let held = proxy.add(Rule::on("PUT", MANIFEST, Fault::Delay(Duration::from_secs(600))));
    let a = w.commit()?;
    let (t, most) = (Instant::now(), Duration::from_millis(1500 * scale()));
    let short = w.up.wait_uploaded(most);
    ensure!(matches!(short, Err(NotInBucket::TimedOut(_))) && t.elapsed() >= most, "a wait of {most:?} while the manifest of write {a} is held: {short:?} after {:?}", t.elapsed());
    ensure!(proxy.fired(held) >= 1, "no manifest was held: the test tested nothing");
    ensure!(in_bucket(&direct)?.0 < a, "write {a} is in the bucket while its manifest is held");
    let h = waiter(&w.status, 120);
    pause(500);
    ensure!(!h.is_finished(), "a wait returned while the manifest of write {a} was held: {:?}", h.join());
    proxy.remove(held);
    let ib = joined(h, "the wait after the bucket came back")?;
    // At once: the test's own look (no proxy), and a read-only server that starts now.
    let m = readable(&direct, &ib)?;
    ensure!(ib.wal_seq == a && m.wal_seq == a, "the wait answered with write {}; the commit was write {a}", ib.wal_seq);
    let r = Srv::reader(env, "wait-held-r", p, &env.dir("wait-held-cache"), &[])?;
    let (shown, count) = (r.storage()?["manifest"].as_u64().unwrap_or(0), count_of(&r, json!({}))?);
    ensure!(shown >= ib.manifest && count == a, "a read-only server that started after the wait shows manifest {shown} with {count} traces; the wait said manifest {} with write {a}", ib.manifest);
    drop(r);
    w.store.close().map_err(s)?;
    w.up.finish().map_err(s)?;
    Ok(json!({"timedOutWhileHeld": 1, "answer": ib.manifest, "readerShows": shown}))
}

/// A purge makes a commit point with NO new write: its record number is the one of the delete before it. A wait
/// after the purge must wait for the manifest of the purge, whose files hold no deleted document, and not take the
/// manifest of the delete (which has the same record number) for it. The manifests are held while the purge runs,
/// so the manifest of the delete is the newest one in the bucket when the wait begins.
fn a_wait_after_a_purge_waits_for_the_purge(env: &Env) -> Res<Value> {
    let p = "wait-purge";
    let proxy = env.proxy()?;
    let direct = env.bucket(p)?;
    let mut w = Lib::start(env, Some(&proxy.endpoint()), p, &env.dir(p), quick())?;
    // Five segments (fewer than a merge of the merge rule needs), two traces each: a segment whose only document
    // is deleted goes whole at the commit, with nothing to purge.
    for _ in 0..5 {
        w.write()?;
        w.commit()?;
    }
    // A delete for privacy: a commit of its own.
    w.store.delete_traces(&magpiedb::DeleteTraces::TraceIds(vec!["lib-3".into()])).map_err(s)?;
    w.writes += DELETE_RECORDS;
    let d = w.writes;
    w.uploaded(d)?;
    let (_, before) = in_bucket(&direct)?;
    let dead = with_deleted(&direct.manifest(before).map_err(s)?.spans_meta)?;
    ensure!(dead >= 1, "manifest {before} of the delete names no segment with a deleted span: the test tests nothing");
    let held = proxy.add(Rule::on("PUT", MANIFEST, Fault::Delay(Duration::from_secs(600))));
    let report = w.store.purge_deleted().map_err(s)?;
    ensure!(report.docs_removed >= 1 && report.segments_with_deleted == 0, "the purge: {report:?}");
    ensure!(w.status.json()["localWalSeq"] == json!(d), "the purge made a new record: {}, the delete and its outcome end at {d}", w.status.json()["localWalSeq"]);
    let h = waiter(&w.status, 120);
    pause(500);
    ensure!(!h.is_finished(), "the wait after the purge returned while the manifest of the purge was held (manifest {before} of the delete, with write {d} too, has {dead} segments with deleted spans): {:?}", h.join());
    proxy.remove(held);
    let ib = joined(h, "the wait after the purge")?;
    let m = readable(&direct, &ib)?;
    let left = with_deleted(&m.spans_meta)?;
    ensure!(ib.wal_seq == d && ib.manifest > before && left == 0, "the wait after the purge answered with manifest {} (write {}), which names {left} segments with deleted spans; the purge left none", ib.manifest, ib.wal_seq);
    let r = Srv::reader(env, "wait-purge-r", p, &env.dir("wait-purge-cache"), &[])?;
    ensure!(count_of(&r, json!({"traceId": "lib-3"}))? == 0 && count_of(&r, json!({}))? == 9, "a read-only server after the wait: {}", r.storage()?);
    drop(r);
    w.store.close().map_err(s)?;
    w.up.finish().map_err(s)?;
    Ok(json!({"deleteManifest": before, "segmentsWithDeletedSpans": dead, "purgeManifest": ib.manifest}))
}

/// A writer that another writer took the store from: the wait returns at once with the reason, and so does every
/// wait after it.
fn a_fenced_writer_says_why_it_cannot_wait(env: &Env) -> Res<Value> {
    let p = "wait-fenced";
    let direct = env.bucket(p)?;
    let mut w = Lib::start(env, env.endpoint.as_deref(), p, &env.dir("wait-fenced-1"), quick())?;
    let a = w.commit()?;
    ensure!(w.up.wait_uploaded(Duration::from_secs(60 * scale())).map_err(s)?.wal_seq == a, "the first wait");
    // A second writer takes the store (as `--s3-take-over` does).
    let other = prepare(&direct, &env.dir("wait-fenced-2"), magpie_s3::WriterOptions { take_over: true, ..quick() }).map_err(s)?;
    let b = w.commit()?;
    let r = w.up.wait_uploaded(Duration::from_secs(60 * scale()));
    let Err(NotInBucket::Fenced(why)) = &r else { return Err(format!("the wait of a writer whose store another writer took: {r:?}")) };
    ensure!(why.contains("fenced: another writer (epoch") && why.contains("accepts no more writes"), "the reason: {why}");
    let t = Instant::now();
    let again = w.up.wait_uploaded(Duration::from_secs(60 * scale()));
    ensure!(matches!(again, Err(NotInBucket::Fenced(_))) && t.elapsed() < Duration::from_secs(1), "a second wait: {again:?} after {:?}", t.elapsed());
    ensure!(in_bucket(&direct)?.0 < b, "a write of the fenced writer is in the bucket");
    drop(other);
    w.store.close().map_err(s)?;
    ensure!(w.up.finish().is_err(), "the stop of a fenced writer said that its last commit is in the bucket");
    Ok(json!({"fenced": 1}))
}

/// The F88 rule for a wait (S01). The answer to the manifest with commit A is lost (the service made it): a wait
/// after A does not return Ok while the writer has no answer and no read-back, though manifest n is in the bucket.
/// Then commit B: its manifest finds number n taken by A. The writer then holds manifest n for its own, but that
/// manifest holds A, not B: a wait after B must not return with it, only with the manifest of B after it.
fn a_lost_answer_is_not_in_the_bucket_for_a_wait(env: &Env) -> Res<Value> {
    let p = "wait-lost";
    let proxy = env.proxy()?;
    let direct = env.bucket(p)?;
    let mut w = Lib::start(env, Some(&proxy.endpoint()), p, &env.dir(p), quick())?;
    let first = w.commit()?;
    w.uploaded(first)?;
    let (a, b) = (first + 1, first + 2);
    let lost = proxy.add(Rule::on("PUT", MANIFEST, Fault::Lose).body_has(&seq(a)).times(1));
    proxy.add(Rule::on("PUT", MANIFEST, Fault::Cut).body_lacks(&seq(b)));
    proxy.add(Rule::on("PUT", MANIFEST, Fault::Cut).body_has(&seq(b)).skip(1));
    ensure!(w.commit()? == a, "the test counts its writes wrong");
    fired(&proxy, lost, "the manifest with commit A, whose answer is lost")?;
    let (stored, n) = in_bucket(&direct)?;
    ensure!(stored == a, "the manifest with commit A is not in the bucket");
    wait_for("the writer to say that the manifest got no answer", 60, || Ok(!w.status.json()["lastError"].is_null()))?;
    let r = w.up.wait_uploaded(Duration::from_millis(500 * scale()));
    ensure!(matches!(&r, Err(NotInBucket::TimedOut(Some(_)))), "a wait after commit A, whose manifest {n} is in the bucket with no answer: {r:?}");
    ensure!(w.commit()? == b, "the test counts its writes wrong");
    let h = waiter(&w.status, 120);
    wait_for("the writer to find out what manifest n holds", 60, || Ok(w.manifest() >= n))?;
    pause(500);
    ensure!(!h.is_finished(), "the wait after commit B returned when the writer found manifest {n}, which holds commit A: {:?}", h.join());
    ensure!(manifest_puts(&proxy, b, |s| s.passed_on) == 1, "the test needs exactly one manifest with commit B at the service");
    // The network is whole again: B goes into the next manifest, and only that one answers the wait.
    proxy.clear();
    let ib = joined(h, "the wait after commit B")?;
    ensure!(ib.wal_seq == b && ib.manifest > n && readable(&direct, &ib)?.wal_seq == b, "the wait after commit B answered with {ib:?}; manifest {n} holds commit A");
    w.store.close().map_err(s)?;
    w.up.finish().map_err(s)?;
    Ok(json!({"manifestOfTheLostAnswer": n, "answer": ib.manifest}))
}

/// The uploader skips a point: only the newest one waits, and a newer commit takes its place. A wait after the
/// skipped point is answered by the manifest of the next one, never by a manifest that was made before the call,
/// and never waits for the skipped point itself (no manifest is ever made of it).
fn a_wait_after_a_skipped_point_is_answered_by_the_next_one(env: &Env) -> Res<Value> {
    let p = "wait-skip";
    let proxy = env.proxy()?;
    let direct = env.bucket(p)?;
    let mut w = Lib::start(env, Some(&proxy.endpoint()), p, &env.dir(p), quick())?;
    let c0 = w.commit()?;
    w.uploaded(c0)?;
    let before = w.manifest();
    // The uploader is held in the upload of commit c1: its files wait in the proxy.
    let slow = proxy.add(Rule::on("PUT", "/seg/", Fault::Delay(Duration::from_secs(600))));
    let c1 = w.commit()?;
    wait_for("the uploader to be in the upload of commit c1", 60, || Ok(proxy.fired(slow) >= 1))?;
    let c2 = w.commit()?; // waits for the uploader
    let h = waiter(&w.status, 120);
    pause(200);
    let c3 = w.commit()?; // takes the place of c2: c2 is never uploaded
    ensure!(!h.is_finished(), "a wait after commit {c2} returned while the uploader was held: {:?}", h.join());
    proxy.remove(slow);
    let ib = joined(h, &format!("the wait after commit {c2}, which the uploader skips"))?;
    readable(&direct, &ib)?;
    ensure!(ib.manifest > before && ib.wal_seq == c3, "the wait after commit {c2} answered with {ib:?}; manifest {before} (write {c0}) was the newest at the call, commit {c3} took the place of {c2}");
    let mut seqs = BTreeSet::new();
    for (k, _) in direct.manifests().map_err(s)? {
        seqs.insert(direct.manifest(k).map_err(s)?.wal_seq);
    }
    ensure!(seqs.contains(&c1) && !seqs.contains(&c2), "the test needs a manifest of commit {c1} and none of commit {c2}: the manifests hold writes {seqs:?}");
    w.store.close().map_err(s)?;
    w.up.finish().map_err(s)?;
    Ok(json!({"skipped": c2, "answeredBy": ib.manifest}))
}

/// Many waits at once, each after its own commit, while every manifest is held; then waits during a stop: one after
/// the close of the store (its last commit), one while `finish` runs, one after it. Each returns with a manifest
/// that the bucket gives and that holds its commit. A stop whose last upload cannot go: a wait returns with the
/// reason when the uploader ends, not at the end of its time.
fn many_waits_and_waits_during_a_stop(env: &Env) -> Res<Value> {
    let p = "wait-many";
    let proxy = env.proxy()?;
    let direct = env.bucket(p)?;
    let mut w = Lib::start(env, Some(&proxy.endpoint()), p, &env.dir(p), quick())?;
    let c0 = w.commit()?;
    w.uploaded(c0)?;
    let held = proxy.add(Rule::on("PUT", MANIFEST, Fault::Delay(Duration::from_secs(600))));
    let mut waits = Vec::new();
    for _ in 0..8 {
        let c = w.commit()?;
        for _ in 0..4 {
            waits.push((c, waiter(&w.status, 120)));
        }
    }
    pause(500);
    ensure!(waits.iter().all(|(_, h)| !h.is_finished()), "a wait returned while every manifest was held");
    // One more write that no commit holds: the close of the store commits it.
    let last = w.write()?;
    let Lib { store, up, status, .. } = w;
    store.close().map_err(s)?;
    let after_close = waiter(&status, 120);
    let (during, finished) = std::thread::scope(|sc| {
        let st = status.clone();
        let during = sc.spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            st.wait_uploaded(Duration::from_secs(120 * scale()))
        });
        sc.spawn(|| {
            std::thread::sleep(Duration::from_millis(600));
            proxy.remove(held);
        });
        let finished = up.finish();
        (during.join(), finished)
    });
    finished.map_err(|e| format!("the stop: {e}"))?;
    let mut answers = BTreeSet::new();
    for (c, h) in waits {
        let ib = joined(h, &format!("a wait after commit {c}"))?;
        ensure!(ib.wal_seq >= c && readable(&direct, &ib)?.wal_seq >= c, "a wait after commit {c} answered with {ib:?}");
        answers.insert(ib.manifest);
    }
    let close = joined(after_close, "the wait after the close")?;
    let during = during.map_err(|_| "the wait during the stop panicked")?.map_err(|e| format!("the wait during the stop: {e}"))?;
    let after = status.wait_uploaded(Duration::from_secs(1)).map_err(|e| format!("a wait after the stop: {e}"))?;
    for (what, ib) in [("after the close", close), ("during the stop", during), ("after the stop", after)] {
        ensure!(ib.wal_seq == last && readable(&direct, &ib)?.wal_seq == last, "the wait {what} answered with {ib:?}; the last commit holds write {last}");
    }
    // The last upload of a stop cannot go: every manifest is cut.
    proxy.clear();
    let p2 = "wait-many-stop";
    let mut w = Lib::start(env, Some(&proxy.endpoint()), p2, &env.dir(p2), quick())?;
    let c = w.commit()?;
    w.uploaded(c)?;
    proxy.add(Rule::on("PUT", MANIFEST, Fault::Cut));
    w.write()?;
    let Lib { store, up, status, .. } = w;
    store.close().map_err(s)?;
    let h = waiter(&status, 60);
    let t = Instant::now();
    ensure!(up.finish().is_err(), "the stop said that its last commit is in the bucket; every manifest was cut");
    let r = h.join().map_err(|_| "the wait panicked")?;
    ensure!(matches!(&r, Err(NotInBucket::Stopped(Some(_)))) && t.elapsed() < Duration::from_secs(30 * scale()), "a wait during a stop whose last upload failed: {r:?} after {:?}", t.elapsed());
    proxy.clear();
    Ok(json!({"waits": 32, "manifestsThatAnswered": answers.len(), "stopped": 1}))
}

// ---------- how long a lost answer costs (ANU-143, docs/S3.md "A small request waits 2 s") ----------

/// Longer than any test waits: an answer that does not come.
const NEVER: Duration = Duration::from_secs(120);

/// `f` in at most 10 s: one lost answer costs 2 s and the next try, never the 30 s of the S3 client.
fn soon<T>(what: &str, f: impl FnOnce() -> Res<T>) -> Res<(T, f64)> {
    let t = Instant::now();
    let got = f().map_err(|e| format!("{what}: {e}"))?;
    let took = t.elapsed();
    ensure!(took < Duration::from_secs(10 * scale()), "{what}: took {took:?} after ONE answer that did not come");
    Ok((got, took.as_secs_f64()))
}

/// Takes the rules away, and waits until the service has done every request that a `Delay` held: the try that the
/// writer had given up lands now, after the later ones.
fn land_late(proxy: &Proxy, held: u64) -> Res<()> {
    proxy.clear();
    wait_for("the held request to reach the service", 30, || Ok(proxy.count(|x| x.fault == Some("delay") && x.passed_on) as u64 >= held))
}

/// The store was at manifest `before`, and one start took it since, with one claim: the next number holds the next
/// epoch, and the newest manifest is by the same writer.
fn one_claim(direct: &Bucket, before: &magpie_s3::Manifest) -> Res<()> {
    let claim = direct.manifest(before.n + 1).map_err(s)?;
    let (newest, _) = direct.newest().map_err(s)?.ok_or("no manifest")?;
    ensure!(
        claim.writer_epoch == before.writer_epoch + 1 && newest.writer_epoch == claim.writer_epoch && newest.writer_id == claim.writer_id,
        "the store was at manifest {} of epoch {}; the next one has epoch {}, and the newest ({}) has epoch {}",
        before.n,
        before.writer_epoch,
        claim.writer_epoch,
        newest.n,
        newest.writer_epoch
    );
    Ok(())
}

/// Every manifest in the bucket, read whole: the numbers have no gap.
fn all_manifests(direct: &Bucket) -> Res<Vec<magpie_s3::Manifest>> {
    let all: Vec<_> = direct.manifests().map_err(s)?.into_iter().map(|(n, _)| direct.manifest(n)).collect::<Result<_, _>>().map_err(s)?;
    ensure!(all.iter().enumerate().all(|(i, m)| m.n == i as u64 + 1), "the manifests have the numbers {:?}", all.iter().map(|m| m.n).collect::<Vec<_>>());
    Ok(all)
}

/// The requests with the same method, target and body as the one that got a fault: how many, on how many
/// connections.
fn tries_of_the_faulty(proxy: &Proxy) -> Res<(usize, usize)> {
    let seen = proxy.seen();
    let first = seen.iter().find(|x| x.fault.is_some()).ok_or("no request got the fault: the test tested nothing")?;
    let same: Vec<_> = seen.iter().filter(|x| (&x.method, &x.target, &x.body) == (&first.method, &first.target, &first.body)).collect();
    Ok((same.len(), same.iter().map(|x| x.connection).collect::<BTreeSet<_>>().len()))
}

/// One answer does not come, once for each small request of a start: the list, the manifest, the test object, a
/// file of the download, the claim. The start is done in 10 s, with ONE claim. Then the try that was given up
/// reaches the service, after the later one: nothing changes, and the writer goes on with its store.
fn a_start_waits_seconds_for_a_lost_answer(env: &Env) -> Res<Value> {
    let p = "patience-start";
    bucket_store(env, p, &env.dir("patience-start-0"))?;
    let direct = env.bucket(p)?;
    let mut out = serde_json::Map::new();
    for (i, (name, method, part)) in [("list", "GET", "list-type=2"), ("manifest", "GET", MANIFEST), ("testObject", "PUT", "/probe/"), ("file", "GET", "/seg/"), ("claim", "PUT", MANIFEST)].into_iter().enumerate() {
        let proxy = env.proxy()?;
        let (before, _) = direct.newest().map_err(s)?.ok_or("no manifest")?;
        let rule = proxy.add(Rule::on(method, part, Fault::Delay(NEVER)).times(1));
        let (mut w, took) = soon(&format!("a start whose {name} gets no answer"), || Lib::start(env, Some(&proxy.endpoint()), p, &env.dir(&format!("patience-start-{}", i + 1)), quick()))?;
        ensure!(proxy.fired(rule) == 1, "{name}: the fault was not made");
        one_claim(&direct, &before).map_err(|e| format!("{name}, after the start: {e}"))?;
        land_late(&proxy, 1)?;
        one_claim(&direct, &before).map_err(|e| format!("{name}, after the late try: {e}"))?;
        w.writes = before.wal_seq;
        let n = w.commit()?;
        w.uploaded(n)?;
        ensure!(w.status.fenced().is_none(), "{name}: the writer took its own late claim for another writer's: {:?}", w.status.fenced());
        let (tries, connections) = tries_of_the_faulty(&proxy)?;
        ensure!(tries == connections && tries >= 2, "{name}: {tries} tries came on {connections} connections");
        w.store.close().map_err(s)?;
        w.up.finish().map_err(s)?;
        out.insert(name.into(), json!(took));
    }
    Ok(json!({"seconds": out}))
}

/// The same for an upload: a file of the commit, then its manifest. The manifest that lands late changes nothing, also
/// when the writer has made the next ones meanwhile. And for the cleanup: a delete.
fn an_upload_waits_seconds_for_a_lost_answer(env: &Env) -> Res<Value> {
    let p = "patience-upload";
    let direct = env.bucket(p)?;
    let mut out = serde_json::Map::new();
    let proxy = env.proxy()?;
    let mut w = Lib::start(env, Some(&proxy.endpoint()), p, &env.dir(p), quick())?;
    for (name, part) in [("file", "/seg/"), ("manifest", MANIFEST)] {
        let rule = proxy.add(Rule::on("PUT", part, Fault::Delay(NEVER)).times(1));
        let n = w.commit()?;
        let ((), took) = soon(&format!("an upload whose {name} gets no answer"), || w.uploaded(n))?;
        ensure!(proxy.fired(rule) == 1, "{name}: the fault was not made");
        out.insert(name.into(), json!(took));
        // Two more commits, then the late one.
        for _ in 0..2 {
            let n = w.commit()?;
            w.uploaded(n)?;
        }
        let before = all_manifests(&direct)?;
        land_late(&proxy, out.len() as u64)?;
        ensure!(all_manifests(&direct)?.starts_with(&before), "{name}: the late try changed a manifest");
        ensure!(w.status.fenced().is_none(), "{name}: the writer was fenced: {:?}", w.status.fenced());
        bucket_is_whole(&direct, true)?;
    }
    w.store.close().map_err(s)?;
    w.up.finish().map_err(s)?;
    // The cleanup: the delete of the old manifests.
    let mut w = Lib::start(env, Some(&proxy.endpoint()), p, &env.dir(p), magpie_s3::WriterOptions { gc_interval: Duration::from_millis(50), gc_grace: Duration::ZERO, ..quick() })?;
    w.writes = in_bucket(&direct)?.0;
    let rule = proxy.add(Rule::on("POST", "?delete", Fault::Delay(NEVER)).body_has(MANIFEST).times(1));
    // The uploads and the cleanup have one thread: an upload after the delete was sent waits for it.
    let ((), took) = soon("a cleanup whose delete gets no answer", || loop {
        let sent = proxy.fired(rule) == 1;
        let n = w.commit()?;
        w.uploaded(n)?;
        if sent {
            return Ok(());
        }
    })?;
    out.insert("delete".into(), json!(took));
    w.store.close().map_err(s)?;
    w.up.finish().map_err(s)?;
    bucket_is_whole(&direct, true)?;
    Ok(json!({"seconds": out}))
}

/// The same for a reader: the list and the manifest of a refresh, and a block of a query.
fn a_reader_waits_seconds_for_a_lost_answer(env: &Env) -> Res<Value> {
    let p = "patience-reader";
    let mut w = Lib::start(env, env.endpoint.as_deref(), p, &env.dir(p), quick())?;
    let n = w.commit()?;
    w.uploaded(n)?;
    let proxy = env.proxy()?;
    let mut out = serde_json::Map::new();
    let lose = |part: &str| proxy.add(Rule::on("GET", part, Fault::Delay(NEVER)).times(1));
    let b = env.bucket_at(p, Some(&proxy.endpoint()))?;
    let r = magpie_s3::Reader::open(&b, &env.dir("patience-reader-cache"), magpie_s3::ReaderOptions::default()).map_err(s)?;
    let rule = lose("/seg/");
    let (store, took) = soon("a read whose block gets no answer", || r.store().map_err(s))?;
    ensure!(proxy.fired(rule) == 1 && store.span_count() == 1, "the open of the reader");
    out.insert("block".into(), json!(took));
    for (name, part) in [("list", "list-type=2"), ("manifest", MANIFEST)] {
        let n = w.commit()?;
        w.uploaded(n)?;
        let rule = lose(part);
        let (moved, took) = soon(&format!("a refresh whose {name} gets no answer"), || r.refresh(&store).map_err(s))?;
        ensure!(proxy.fired(rule) == 1 && moved && store.span_count() == n, "the refresh moved: {moved}, {} spans of {n}", store.span_count());
        out.insert(name.into(), json!(took));
    }
    w.store.close().map_err(s)?;
    w.up.finish().map_err(s)?;
    Ok(json!({"seconds": out}))
}

/// A refresh of a reader asks only for the manifests after the one it knows (docs/S3.md, "A read-only process on the
/// bucket"): the list of an idle store does not grow with the manifests that the bucket still has. The start lists all.
/// Also right: the manifest that the reader knows was deleted by the cleanup, and a service that does not know
/// `start-after` and answers with every manifest.
fn a_refresh_lists_only_newer_manifests(env: &Env) -> Res<Value> {
    // A prefix with letters that a query must escape: the name after which the service starts must be the real one.
    let p = "refresh a%b+c/list";
    let direct = env.bucket(p)?;
    let mut w = Lib::start(env, env.endpoint.as_deref(), p, &env.dir("refresh-list"), quick())?;
    for _ in 0..3 {
        let n = w.commit()?;
        w.uploaded(n)?;
    }
    let proxy = env.proxy()?;
    let lists = || -> Vec<String> { proxy.seen().into_iter().filter(|x| x.target.contains("list-type=2")).map(|x| x.target).collect() };
    let r = magpie_s3::Reader::open(&env.bucket_at(p, Some(&proxy.endpoint()))?, &env.dir("refresh-list-cache"), magpie_s3::ReaderOptions::default()).map_err(s)?;
    let store = r.store().map_err(s)?;
    // The proxy notes a request after its answer is sent.
    wait_for("the proxy to note the list of the start", 30, || Ok(!lists().is_empty()))?;
    ensure!(lists().iter().all(|t| !t.contains("start-after=")), "the start did not list every manifest: {:?}", lists());
    // One refresh. The list it sends names manifest `known`, and it moves to the newest one, if there is one.
    let refresh = |known: u64| -> Res<bool> {
        let before = lists().len();
        let moved = r.refresh(&store).map_err(s)?;
        wait_for("the proxy to note the list of a refresh", 30, || Ok(lists().len() > before))?;
        let sent = lists().split_off(before);
        ensure!(sent.iter().all(|t| t.contains("start-after=") && t.contains(&format!("{known:020}.json"))), "a refresh of a reader at manifest {known} sent {sent:?}");
        Ok(moved)
    };
    let known = r.manifest();
    ensure!(!refresh(known)? && r.manifest() == known, "an idle refresh moved the reader");
    // Two newer manifests: the newest one is taken.
    for _ in 0..2 {
        let n = w.commit()?;
        w.uploaded(n)?;
    }
    let newest = direct.newest().map_err(s)?.ok_or("no manifest")?.0.n;
    ensure!(newest >= known + 2 && refresh(known)? && r.manifest() == newest && store.span_count() == w.writes, "the reader went from {known} to {}, not to {newest}", r.manifest());
    // A service that does not know `start-after`: every manifest again. Nothing is newer, and the reader stays.
    let all: String = direct.manifests().map_err(s)?.iter().map(|(n, _)| format!("<Contents><Key>{}{p}/manifest/{n:020}.json</Key><LastModified>2026-12-26T00:00:00.000Z</LastModified><ETag>e</ETag><Size>1</Size></Contents>", env.root)).collect();
    let body = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><ListBucketResult><IsTruncated>false</IsTruncated>{all}</ListBucketResult>");
    let rule = proxy.add(Rule::on("GET", "list-type=2", Fault::Refuse { status: 200, body }));
    ensure!(!refresh(newest)? && proxy.fired(rule) == 1 && r.manifest() == newest, "a list of every manifest moved the reader from {newest} to {}", r.manifest());
    proxy.remove(rule);
    // The cleanup deletes the manifest that the reader knows.
    w.store.close().map_err(s)?;
    w.up.finish().map_err(s)?;
    let known = r.manifest();
    let mut w2 = Lib::start(env, env.endpoint.as_deref(), p, &env.dir("refresh-list-2"), cleans_at_once())?;
    w2.writes = direct.newest().map_err(s)?.ok_or("no manifest")?.0.wal_seq;
    clean_up_to(&direct, &mut w2, known)?;
    ensure!(refresh(known)? && r.manifest() > known, "the reader stayed at the deleted manifest {known}");
    w2.store.close().map_err(s)?;
    w2.up.finish().map_err(s)?;
    let known = r.manifest();
    refresh(known)?;
    let newest = direct.newest().map_err(s)?.ok_or("no manifest")?.0.n;
    ensure!(r.manifest() == newest && store.span_count() == w2.writes, "the reader is at manifest {} with {} spans, not at {newest} with {}", r.manifest(), store.span_count(), w2.writes);
    Ok(json!({"lists": lists().len(), "newest": newest}))
}

/// The service makes the claim at once, and its answer comes when nobody waits for it any more. The writer finds its
/// own claim: one manifest, one writer, and it goes on.
fn a_claim_whose_answer_comes_late_is_one_claim(env: &Env) -> Res<Value> {
    let p = "patience-hold";
    let before = bucket_store(env, p, &env.dir("patience-hold-0"))?;
    let proxy = env.proxy()?;
    let direct = env.bucket(p)?;
    let hold = proxy.add(Rule::on("PUT", MANIFEST, Fault::Hold(NEVER)).times(1));
    let (mut w, took) = soon("a start whose claim is made and not answered", || Lib::start(env, Some(&proxy.endpoint()), p, &env.dir(p), quick()))?;
    ensure!(proxy.fired(hold) == 1, "the fault was not made");
    one_claim(&direct, &before)?;
    proxy.clear(); // the answer goes out now
    pause(200);
    one_claim(&direct, &before).map_err(|e| format!("after the late answer: {e}"))?;
    w.writes = before.wal_seq;
    let n = w.commit()?;
    w.uploaded(n)?;
    ensure!(w.status.fenced().is_none(), "the writer was fenced: {:?}", w.status.fenced());
    w.store.close().map_err(s)?;
    w.up.finish().map_err(s)?;
    Ok(json!({"seconds": took}))
}

/// Runs `f` while the first try of its next manifest is slow on its way, and the service answers the later ones `409`
/// as long as it is (S3 does: `ConditionalRequestConflict`). Nothing is under the number meanwhile. Then it lands.
fn meets_its_first_try<T>(proxy: &Proxy, what: &str, f: impl FnOnce() -> Res<T>) -> Res<(T, f64)> {
    let landed = || proxy.count(|x| x.fault == Some("delay") && x.passed_on);
    let before = landed();
    let late = proxy.add(Rule::on("PUT", MANIFEST, Fault::Delay(NEVER)).times(1));
    let conflict = proxy.add(Rule::on("PUT", MANIFEST, Fault::conflict()));
    std::thread::scope(|scope| {
        let service = scope.spawn(|| {
            wait_for("a try that meets the first one", 30, || Ok(proxy.fired(conflict) >= 1))?;
            proxy.remove(late);
            wait_for("the first try to land", 30, || Ok(landed() > before))?;
            proxy.remove(conflict);
            Res::Ok(())
        });
        let got = soon(what, f);
        service.join().map_err(|_| "the service panicked")??;
        got
    })
}

/// A writer whose try is refused by a `409` sends it again until its own first try is there, and knows it: one claim,
/// and one manifest for an upload. Before, a start took a `409` for another writer's claim and looked again: then its
/// own first try landed, and it claimed the store a second time.
fn a_conflict_with_its_own_first_try_is_one_claim(env: &Env) -> Res<Value> {
    let p = "patience-409";
    let before = bucket_store(env, p, &env.dir("patience-409-0"))?;
    let proxy = env.proxy()?;
    let direct = env.bucket(p)?;
    let (mut w, start) = meets_its_first_try(&proxy, "a start whose claim meets its own first try", || Lib::start(env, Some(&proxy.endpoint()), p, &env.dir(p), quick()))?;
    one_claim(&direct, &before)?;
    w.writes = before.wal_seq;
    let n = w.commit()?;
    w.uploaded(n)?;
    let numbers = all_manifests(&direct)?.len();
    let n = w.commit()?;
    let ((), upload) = meets_its_first_try(&proxy, "an upload whose manifest meets its own first try", || w.uploaded(n))?;
    let after = all_manifests(&direct)?.len();
    ensure!(after == numbers + 1, "{after} manifests after one more commit, {numbers} before");
    ensure!(w.status.fenced().is_none(), "the writer was fenced: {:?}", w.status.fenced());
    w.store.close().map_err(s)?;
    w.up.finish().map_err(s)?;
    Ok(json!({"seconds": {"start": start, "upload": upload}}))
}

/// Two starts at once, each as `magpie-server` makes it, and the first try of each claim gets no answer: both were
/// made or refused by the service (`Lose`), or both wait on their way and land when the starts are over (`Delay`).
/// Exactly one is the writer, and its claim is the only one. The late tries change nothing.
fn two_starts_at_once_with_lost_answers_have_one_writer(env: &Env) -> Res<Value> {
    let mut won = Vec::new();
    for (case, fault) in [("lose", Fault::Lose), ("delay", Fault::Delay(NEVER))] {
        let p = format!("patience-two-{case}");
        let m = bucket_store(env, &p, &env.dir(&format!("{p}-0")))?;
        let direct = env.bucket(&p)?;
        let proxy = env.proxy()?;
        let rule = proxy.add(Rule::on("PUT", MANIFEST, fault).times(2));
        let endpoint = proxy.endpoint();
        let there = Arc::new(AtomicU64::new(0));
        let results: Vec<Result<u64, String>> = std::thread::scope(|scope| {
            let starts: Vec<_> = (1..=2)
                .map(|i| {
                    let (endpoint, d, p, there) = (&endpoint, env.dir(&format!("{p}-{i}")), &p, there.clone());
                    scope.spawn(move || -> Result<u64, String> {
                        let refuse = magpie_s3::refuse_a_newer_epoch();
                        // No claim before both starts have passed their check.
                        let before_claim: magpie_s3::BeforeClaim = Arc::new(move |m: &magpie_s3::Manifest| {
                            refuse(m)?;
                            there.fetch_add(1, Relaxed);
                            wait_for("the other start", 60, || Ok(there.load(Relaxed) >= 2))
                        });
                        let b = env.bucket_at(p, Some(endpoint))?;
                        Ok(prepare(&b, &d, magpie_s3::WriterOptions { before_claim: Some(before_claim), ..quick() }).map_err(s)?.writer_epoch())
                    })
                })
                .collect();
            starts.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("the start panicked".into()))).collect()
        });
        ensure!(proxy.fired(rule) == 2, "{case}: the two faults were not made: {results:?}");
        if case == "delay" {
            land_late(&proxy, 2)?;
        }
        ensure!(results.iter().filter(|r| r.is_ok()).count() == 1, "{case}: exactly one start must be the writer: {results:?}");
        let (newest, _) = direct.newest().map_err(s)?.ok_or("no manifest")?;
        ensure!((newest.n, newest.writer_epoch) == (m.n + 1, m.writer_epoch + 1), "{case}: the newest manifest is {} of epoch {}; the store was at {} of epoch {}", newest.n, newest.writer_epoch, m.n, m.writer_epoch);
        won.push(json!({"case": case, "refused": results.iter().find_map(|r| r.as_ref().err())}));
    }
    Ok(json!(won))
}

/// A service that takes 3 s for EVERY request: more than the first wait of a small one. A start on an empty prefix, a
/// start from the bucket with an upload and a stop, and a reader that opens and refreshes: slower than with one long
/// wait, and nothing fails. The three run at the same time. Only the first requests are given up and sent again: the reader
/// knows by its refresh how long this service takes.
fn a_slow_service_still_works(env: &Env) -> Res<Value> {
    let (p, empty) = ("patience-slow", "patience-slow-empty");
    let before = bucket_store(env, p, &env.dir("patience-slow-0"))?;
    let proxy = env.proxy()?;
    proxy.add(Rule::on("", "", Fault::Delay(Duration::from_secs(3))));
    let at = proxy.endpoint();
    let step = |t: &mut Instant| std::mem::replace(t, Instant::now()).elapsed().as_secs_f64();
    let first = || -> Res<Value> {
        let mut t = Instant::now();
        let w = Lib::start(env, Some(&at), empty, &env.dir(empty), quick())?;
        let start = step(&mut t);
        w.store.close().map_err(s)?;
        w.up.finish().map_err(|e| format!("the stop of the first writer: {e}"))?;
        Ok(json!({"startOnAnEmptyPrefix": start}))
    };
    let writer = || -> Res<Value> {
        let mut t = Instant::now();
        let mut w = Lib::start(env, Some(&at), p, &env.dir("patience-slow-1"), quick())?;
        let start = step(&mut t);
        w.writes = before.wal_seq;
        let n = w.commit()?;
        w.uploaded(n)?;
        let upload = step(&mut t);
        w.store.close().map_err(s)?;
        w.up.finish().map_err(|e| format!("the stop: {e}"))?;
        ensure!(w.status.fenced().is_none(), "the writer was fenced: {:?}", w.status.fenced());
        Ok(json!({"startFromTheBucket": start, "upload": upload, "stop": step(&mut t)}))
    };
    let b = env.bucket_at(p, Some(&at))?;
    let reader = || -> Res<_> {
        let t = Instant::now();
        let r = magpie_s3::Reader::open(&b, &env.dir("patience-slow-cache"), magpie_s3::ReaderOptions::default()).map_err(s)?;
        let store = r.store().map_err(s)?;
        ensure!(store.span_count() == 3, "the reader has {} spans of 3", store.span_count());
        Ok((r, store, t.elapsed().as_secs_f64()))
    };
    let (first, writer, (r, store, open)) = std::thread::scope(|scope| {
        let (first, writer, reader) = (scope.spawn(first), scope.spawn(writer), scope.spawn(reader));
        let gone = |_| "a part of the test panicked".to_string();
        Res::Ok((first.join().map_err(gone)??, writer.join().map_err(gone)??, reader.join().map_err(gone)??))
    })?;
    let (t, given_up) = (Instant::now(), b.wire().failed.load(Relaxed));
    ensure!(r.refresh(&store).map_err(s)? && store.span_count() == 4, "the refresh: {} spans of 4", store.span_count());
    let refresh = t.elapsed().as_secs_f64();
    let again = b.wire().failed.load(Relaxed) - given_up;
    ensure!(again == 0, "the refresh gave up {again} requests to a service that answered all the ones before in 3 s");
    proxy.clear();
    for p in [p, empty] {
        bucket_is_whole(&*env.bucket(p)?, true)?;
    }
    Ok(json!({"seconds": {"first": first, "writer": writer, "reader": {"open": open, "refresh": refresh}}}))
}

/// A whole file keeps the 30 s of the client: every part of an upload, and the download of the big file, take 5 s, and
/// each is sent once. A small answer that comes slowly, a piece at a time, is not cut either: a block that takes 4 s
/// is one request.
fn a_thin_line_is_not_cut(env: &Env) -> Res<Value> {
    let p = "patience-thin";
    let proxy = env.proxy()?;
    let slow = proxy.add(Rule::on("PUT", "partNumber=", Fault::Delay(Duration::from_secs(5))));
    let mut w = Lib::start(env, Some(&proxy.endpoint()), p, &env.dir(p), quick())?;
    let mut rng = Rng(0x7418_A113);
    let spans = 24 * 16; // 24 MiB of random words in one commit: one file above 10 MiB, in two parts
    for i in 0..spans {
        let mut span = magpiedb::Span::new(format!("thin-{i}"), "r", "agent_run", 1 + i as i64);
        span.input = rng.text(64 << 10);
        w.store.write(vec![span]).map_err(s)?;
    }
    w.writes = spans;
    w.store.commit().map_err(s)?;
    wait_for("the upload of the big commit", 120, || Ok(w.seq() >= spans))?;
    let parts = proxy.fired(slow);
    let sent: BTreeSet<String> = proxy.seen().into_iter().filter(|x| x.target.contains("partNumber=")).map(|x| x.target).collect();
    // A busy MinIO resets a connection now and then, and the client sends that request again. So here and below: fewer
    // than two requests for each part or block, not exactly one. A request that its wait cuts is sent three times.
    ensure!(sent.len() >= 2 && parts < 2 * sent.len() as u64, "{parts} requests for {} parts of an upload: a part was cut and sent again", sent.len());
    let (m, _) = env.bucket(p)?.newest().map_err(s)?.ok_or("no manifest")?;
    let big = m.files.values().max_by_key(|at| at.size).ok_or("no file")?;
    let down = proxy.add(Rule::on("GET", &big.key, Fault::Trickle(Duration::from_secs(5))));
    let b = env.bucket_at(p, Some(&proxy.endpoint()))?;
    magpie_s3::restore(&b, &env.dir("patience-thin-copy"), &m).map_err(s)?;
    ensure!(proxy.fired(down) < 3, "the download of the big file was sent {} times", proxy.fired(down));
    proxy.clear();
    let before = proxy.seen().len();
    proxy.add(Rule::on("GET", "/seg/", Fault::Trickle(Duration::from_secs(4))));
    let r = magpie_s3::Reader::open(&b, &env.dir("patience-thin-cache"), magpie_s3::ReaderOptions::default()).map_err(s)?;
    let t = Instant::now();
    let store = r.store().map_err(s)?;
    let took = t.elapsed();
    let gets = proxy.seen()[before..].iter().filter(|x| x.method == "GET" && x.target.contains("/seg/")).count() as u64;
    proxy.clear();
    ensure!(store.span_count() == spans && took >= Duration::from_secs(3), "the reader: {} spans after {took:?}", store.span_count());
    // `requests`: one for each block, however often it was sent. The LIST and the manifest are two of them.
    ensure!(gets < 2 * (r.counters().0 - 2), "{gets} GETs for {} reads of the reader: an answer on its way was cut", r.counters().0 - 2);
    w.store.close().map_err(s)?;
    w.up.finish().map_err(s)?;
    Ok(json!({"parts": parts, "bigFileBytes": big.size, "blocks": gets, "openSeconds": took.as_secs_f64()}))
}

/// A bucket that answers 503 gets the tries of the S3 client and no more: 11 for a request (its 10 second tries),
/// with a longer pause before each, as before ANU-143. The waits of a small request count only tries with NO answer.
fn a_bucket_that_says_slow_down_gets_no_storm(env: &Env) -> Res<Value> {
    let p = "patience-503";
    bucket_store(env, p, &env.dir("patience-503-0"))?;
    let proxy = env.proxy()?;
    let b = env.bucket_at(p, Some(&proxy.endpoint()))?;
    let mut out = serde_json::Map::new();
    for (name, method, part) in [("list", "GET", "list-type=2"), ("claim", "PUT", MANIFEST)] {
        let rule = proxy.add(Rule::on(method, part, Fault::slow_down()));
        let t = Instant::now();
        let e = prepare(&b, &env.dir("patience-503-1"), quick()).err().ok_or("a start whose every request is answered 503 started")?.to_string();
        ensure!(e.contains("HTTP 503 SlowDown"), "{name}: the error: {e}");
        ensure!(proxy.fired(rule) == 11, "{name}: {} requests to a bucket that says SlowDown", proxy.fired(rule));
        out.insert(name.into(), json!(t.elapsed().as_secs_f64()));
        proxy.clear();
    }
    Ok(json!({"secondsUntilTheError": out}))
}

/// F192: the connection of one file of a commit breaks on every try, for several tries of the upload. The other files
/// go up once: before, each try sent all of them again.
fn a_file_that_fails_does_not_send_the_others_again(env: &Env) -> Res<Value> {
    let p = "one-file-fails";
    let proxy = env.proxy()?;
    let dir = env.dir("one-file-fails");
    let mut w = Lib::start(env, Some(&proxy.endpoint()), p, &dir, quick())?;
    let first = w.commit()?;
    w.uploaded(first)?;
    let before = proxy.seen().len();
    let cut = proxy.add(Rule::on("PUT", ".pos", Fault::Cut));
    let n = w.commit()?;
    wait_for("the first try to fail", 120, || Ok(w.status.last_error.lock().unwrap().is_some()))?;
    let tries = proxy.fired(cut);
    wait_for("the second try to fail on its files", 120, || Ok(proxy.fired(cut) > tries))?;
    pause(1000);
    ensure!(w.seq() == first, "the status says write {n} is in the bucket, and a file of it is not");
    let cuts = proxy.fired(cut);
    proxy.remove(cut);
    w.uploaded(n)?;
    let mut took: BTreeMap<String, u64> = BTreeMap::new();
    for x in proxy.seen().iter().skip(before).filter(|x| x.method == "PUT" && x.target.contains("/seg/") && x.status == Some(200)) {
        *took.entry(x.target.clone()).or_default() += 1;
    }
    ensure!(took.len() > 8, "the commit sent {} files only", took.len());
    let again: Vec<_> = took.iter().filter(|(file, n)| **n > 1 && !file.ends_with(".del")).collect(); // a delete file always goes again (D62)
    ensure!(again.is_empty(), "the service had these files already, and got them again: {again:?}");
    let direct = env.bucket(p)?;
    bucket_is_whole(&direct, true)?;
    let (m, _) = direct.newest().map_err(s)?.ok_or("no manifest")?;
    ensure!(m.wal_seq == n, "the newest manifest holds write {}, not {n}", m.wal_seq);
    w.store.close().map_err(s)?;
    w.up.finish().map_err(s)?;
    Ok(json!({"files": took.len(), "cutRequests": cuts}))
}

/// The options of a writer whose cleanup deletes every older manifest at once.
fn cleans_at_once() -> magpie_s3::WriterOptions {
    magpie_s3::WriterOptions { gc_interval: Duration::from_millis(50), gc_grace: Duration::ZERO, ..quick() }
}

/// Commits until the cleanup of `w` has deleted every manifest up to number `n`.
fn clean_up_to(direct: &Bucket, w: &mut Lib, n: u64) -> Res<()> {
    for _ in 0..50 {
        let seq = w.commit()?;
        w.uploaded(seq)?;
        if direct.manifests().map_err(s)?.first().is_some_and(|m| m.0 > n) {
            return Ok(());
        }
    }
    Err(format!("50 uploads, and the cleanup did not delete manifest {n}"))
}

/// A writer was cut off, and another one took the store. The number that the first one makes next was made by the
/// second one, and its cleanup has deleted it since, so it is free. Before, the first writer made that manifest, under
/// the newest one, was not fenced, and said that its writes were in the bucket.
fn a_writer_that_comes_back_after_the_cleanup_is_fenced(env: &Env) -> Res<Value> {
    let p = "back-late";
    let proxy = env.proxy()?;
    let direct = env.bucket(p)?;
    let lease = Duration::from_millis(1000 * scale());
    let mut w1 = Lib::start(env, Some(&proxy.endpoint()), p, &env.dir("back-late-1"), magpie_s3::WriterOptions { lease, ..quick() })?;
    let uploaded = w1.commit()?;
    w1.uploaded(uploaded)?;
    proxy.add(Rule::on("", "", Fault::Cut));
    let mut w2 = Lib::start(env, env.endpoint.as_deref(), p, &env.dir("back-late-2"), cleans_at_once())?;
    let (claim, _) = direct.newest().map_err(s)?.ok_or("no manifest")?;
    w2.writes = claim.wal_seq;
    clean_up_to(&direct, &mut w2, claim.n)?;
    pause(1000);
    let (newest, _) = direct.newest().map_err(s)?.ok_or("no manifest")?;
    w1.commit()?;
    proxy.clear();
    wait_for("the writer that comes back to be fenced", 60, || Ok(w1.status.fenced().is_some()))?;
    let says = w1.status.wal_seq.load(Relaxed);
    ensure!(says == uploaded, "the fenced writer says write {says} is in the bucket, and only write {uploaded} is");
    let numbers: Vec<u64> = direct.manifests().map_err(s)?.iter().map(|m| m.0).collect();
    ensure!(numbers.last() == Some(&newest.n), "manifest {} was the newest, and now the bucket has {numbers:?}", newest.n);
    let n = w2.commit()?;
    w2.uploaded(n)?;
    Ok(json!({"itsNextNumber": claim.n, "newest": newest.n, "manifests": numbers}))
}

/// The same for a start: a writer is alive, and while the start downloads, its cleanup deletes the number that the
/// start would claim.
fn a_start_slower_than_the_cleanup_looks_again(env: &Env) -> Res<Value> {
    let p = "claim-late";
    let direct = env.bucket(p)?;
    let mut w1 = Lib::start(env, env.endpoint.as_deref(), p, &env.dir("claim-late-1"), cleans_at_once())?;
    let n = w1.commit()?;
    w1.uploaded(n)?;
    let (seen, _) = direct.newest().map_err(s)?.ok_or("no manifest")?;
    let (at_its_claim, cleaned) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    let check: magpie_s3::BeforeClaim = {
        let (at_its_claim, cleaned) = (at_its_claim.clone(), cleaned.clone());
        Arc::new(move |_| {
            at_its_claim.fetch_add(1, Relaxed);
            Ok(wait_for("the cleanup", 120, || Ok(cleaned.load(Relaxed) > 0))?)
        })
    };
    let epoch = std::thread::scope(|scope| {
        let start = scope.spawn(|| -> Res<u64> {
            let b = env.bucket(p)?;
            Ok(prepare(&b, &env.dir("claim-late-2"), magpie_s3::WriterOptions { before_claim: Some(check), ..quick() }).map_err(s)?.writer_epoch())
        });
        wait_for("the start to be at its claim", 60, || Ok(at_its_claim.load(Relaxed) > 0))?;
        let done = clean_up_to(&direct, &mut w1, seen.n + 1);
        cleaned.fetch_add(1, Relaxed);
        let epoch = start.join().map_err(|_| "the start panicked".to_string())?;
        done.and(epoch)
    })?;
    let (newest, _) = direct.newest().map_err(s)?.ok_or("no manifest")?;
    ensure!(newest.writer_epoch == epoch, "a start claimed epoch {epoch}, and the newest manifest ({}) is of epoch {}", newest.n, newest.writer_epoch);
    w1.commit()?;
    wait_for("the writer before to be fenced", 60, || Ok(w1.status.fenced().is_some()))?;
    Ok(json!({"saw": seen.n, "claimed": newest.n, "rounds": at_its_claim.load(Relaxed)}))
}

/// Where a test can run.
#[derive(Clone, Copy, PartialEq)]
enum Needs {
    /// Any S3 service.
    Bucket,
    /// A plain `http://` endpoint: the fault proxy stands in front of it.
    Proxy,
    /// `Proxy`, a build with the test format, and a server of format 14 (`MAGPIE_OLD_BIN`).
    OldBuild,
    /// `Proxy`, and the server of release 0.4.0 (`MAGPIE_RELEASE_BIN`).
    Release,
    /// `Proxy`, and a build with the test format, which alone makes packs.
    Packs,
}

const TESTS: &[(&str, Test, Needs)] = &[
    ("prepare_changes_nothing_for_a_store_it_refuses", prepare_changes_nothing_for_a_store_it_refuses, Needs::Bucket),
    ("restore_refuses_before_the_first_byte", restore_refuses_before_the_first_byte, Needs::Bucket),
    ("a_reader_keeps_its_manifest_and_says_why", a_reader_keeps_its_manifest_and_says_why, Needs::Bucket),
    ("a_read_only_server_stays_405_with_the_write_door_closed", a_read_only_server_stays_405_with_the_write_door_closed, Needs::Bucket),
    ("a_restore_keeps_its_mark_until_the_store_is_whole", a_restore_keeps_its_mark_until_the_store_is_whole, Needs::Bucket),
    ("a_refused_check_before_the_claim_keeps_the_download", a_refused_check_before_the_claim_keeps_the_download, Needs::Bucket),
    ("the_check_before_the_claim_sees_the_whole_download", the_check_before_the_claim_sees_the_whole_download, Needs::Bucket),
    ("a_check_before_the_claim_that_says_ok_changes_nothing", a_check_before_the_claim_that_says_ok_changes_nothing, Needs::Bucket),
    ("a_writer_that_comes_back_during_a_download_keeps_the_store", a_writer_that_comes_back_during_a_download_keeps_the_store, Needs::Bucket),
    ("a_start_that_loses_the_claim_says_so", a_start_that_loses_the_claim_says_so, Needs::Proxy),
    ("two_takeovers_at_once_with_no_check_before_the_claim", two_takeovers_at_once_with_no_check_before_the_claim, Needs::Proxy),
    ("two_takeovers_at_once_with_the_check_before_the_claim", two_takeovers_at_once_with_the_check_before_the_claim, Needs::Proxy),
    ("two_servers_take_over_at_once_with_the_check_before_the_claim", two_servers_take_over_at_once_with_the_check_before_the_claim, Needs::Proxy),
    ("a_download_needs_the_folder", a_download_needs_the_folder, Needs::Bucket),
    ("a_backup_of_the_folder_of_a_writer", a_backup_of_the_folder_of_a_writer, Needs::Bucket),
    ("writer_and_reader_agree", writer_and_reader_agree, Needs::Bucket),
    ("killed_writer_restarts_from_bucket", killed_writer_restarts_from_bucket, Needs::Bucket),
    ("second_writer_is_refused_then_takes_over", second_writer_is_refused_then_takes_over, Needs::Bucket),
    ("a_folder_and_its_bucket", a_folder_and_its_bucket, Needs::Bucket),
    ("gc_and_a_slow_reader", gc_and_a_slow_reader, Needs::Bucket),
    ("cache_stays_under_its_limit", cache_stays_under_its_limit, Needs::Bucket),
    ("a_reader_lets_go_of_purged_files", a_reader_lets_go_of_purged_files, Needs::Bucket),
    ("cold_queries_count_requests", cold_queries_count_requests, Needs::Bucket),
    ("the_list_of_one_user_costs_a_reader_no_more_than_before", the_list_of_one_user_costs_a_reader_no_more_than_before, Needs::Bucket),
    ("crash_loop", crash_loop, Needs::Bucket),
    ("a_prefix_with_special_characters", a_prefix_with_special_characters, Needs::Bucket),
    ("a_reader_that_refreshes_too_slowly_does_not_start", a_reader_that_refreshes_too_slowly_does_not_start, Needs::Bucket),
    ("a_big_file_goes_up_in_parts", a_big_file_goes_up_in_parts, Needs::Bucket),
    ("a_lost_answer_of_the_same_manifest_is_found", a_lost_answer_of_the_same_manifest_is_found, Needs::Proxy),
    ("a_lost_answer_is_not_an_upload", a_lost_answer_is_not_an_upload, Needs::Proxy),
    ("a_lost_renewal_is_not_an_upload", a_lost_renewal_is_not_an_upload, Needs::Proxy),
    ("a_stop_after_a_lost_answer_says_what_is_in_the_bucket", a_stop_after_a_lost_answer_says_what_is_in_the_bucket, Needs::Proxy),
    ("a_lost_answer_of_the_start_check", a_lost_answer_of_the_start_check, Needs::Proxy),
    ("a_slow_bucket_does_not_pile_up_open_files", a_slow_bucket_does_not_pile_up_open_files, Needs::Proxy),
    ("a_writer_cut_off_from_the_bucket", a_writer_cut_off_from_the_bucket, Needs::Proxy),
    ("a_long_trouble_does_not_fill_the_log", a_long_trouble_does_not_fill_the_log, Needs::Proxy),
    ("an_error_of_the_service_shows_no_url_and_no_key_id", an_error_of_the_service_shows_no_url_and_no_key_id, Needs::Proxy),
    ("every_request_is_counted", every_request_is_counted, Needs::Proxy),
    ("a_wait_returns_when_the_bucket_has_the_commit", a_wait_returns_when_the_bucket_has_the_commit, Needs::Proxy),
    ("a_wait_after_a_purge_waits_for_the_purge", a_wait_after_a_purge_waits_for_the_purge, Needs::Proxy),
    ("a_fenced_writer_says_why_it_cannot_wait", a_fenced_writer_says_why_it_cannot_wait, Needs::Bucket),
    ("a_lost_answer_is_not_in_the_bucket_for_a_wait", a_lost_answer_is_not_in_the_bucket_for_a_wait, Needs::Proxy),
    ("a_wait_after_a_skipped_point_is_answered_by_the_next_one", a_wait_after_a_skipped_point_is_answered_by_the_next_one, Needs::Proxy),
    ("many_waits_and_waits_during_a_stop", many_waits_and_waits_during_a_stop, Needs::Proxy),
    ("a_start_waits_seconds_for_a_lost_answer", a_start_waits_seconds_for_a_lost_answer, Needs::Proxy),
    ("an_upload_waits_seconds_for_a_lost_answer", an_upload_waits_seconds_for_a_lost_answer, Needs::Proxy),
    ("a_reader_waits_seconds_for_a_lost_answer", a_reader_waits_seconds_for_a_lost_answer, Needs::Proxy),
    ("a_refresh_lists_only_newer_manifests", a_refresh_lists_only_newer_manifests, Needs::Proxy),
    ("a_claim_whose_answer_comes_late_is_one_claim", a_claim_whose_answer_comes_late_is_one_claim, Needs::Proxy),
    ("a_conflict_with_its_own_first_try_is_one_claim", a_conflict_with_its_own_first_try_is_one_claim, Needs::Proxy),
    ("two_starts_at_once_with_lost_answers_have_one_writer", two_starts_at_once_with_lost_answers_have_one_writer, Needs::Proxy),
    ("a_slow_service_still_works", a_slow_service_still_works, Needs::Proxy),
    ("a_thin_line_is_not_cut", a_thin_line_is_not_cut, Needs::Proxy),
    ("a_bucket_that_says_slow_down_gets_no_storm", a_bucket_that_says_slow_down_gets_no_storm, Needs::Proxy),
    ("a_file_that_fails_does_not_send_the_others_again", a_file_that_fails_does_not_send_the_others_again, Needs::Proxy),
    ("a_writer_that_comes_back_after_the_cleanup_is_fenced", a_writer_that_comes_back_after_the_cleanup_is_fenced, Needs::Proxy),
    ("a_start_slower_than_the_cleanup_looks_again", a_start_slower_than_the_cleanup_looks_again, Needs::Bucket),
    ("sync_takes_only_what_is_missing", sync::takes_only_what_is_missing, Needs::Bucket),
    ("sync_never_drops_local_writes", sync::never_drops_local_writes, Needs::Bucket),
    ("sync_refuses_another_format", sync::refuses_another_format, Needs::Bucket),
    ("sync_takes_a_delete_file_by_its_object", sync::takes_a_delete_file_by_its_object, Needs::Bucket),
    ("sync_finds_lost_and_cut_files", sync::finds_lost_and_cut_files, Needs::Bucket),
    ("sync_needs_room", sync::needs_room, Needs::Proxy),
    ("sync_starts_again_after_a_cleanup", sync::starts_again_after_a_cleanup, Needs::Bucket),
    ("sync_keeps_the_generation_of_a_folder", sync::keeps_the_generation_of_a_folder, Needs::Bucket),
    ("sync_a_start_of_a_writer_catches_up", sync::a_start_of_a_writer_catches_up, Needs::Bucket),
    ("sync_killed_at_each_step", sync::killed_at_each_step, Needs::Bucket),
    ("sync_killed_at_any_moment", sync::killed_at_any_moment, Needs::Proxy),
    ("sync_an_open_reader_sees_one_manifest", sync::an_open_reader_sees_one_manifest, Needs::Bucket),
    ("copy_a_server_answers_from_its_copy", copy::a_server_answers_from_its_copy, Needs::Proxy),
    ("copy_a_disk_that_is_too_small", copy::a_disk_that_is_too_small_for_the_copy, Needs::Bucket),
    ("copy_that_cannot_follow_gives_the_questions_back", copy::a_copy_that_cannot_follow_gives_the_questions_back, Needs::Bucket),
    ("copy_that_is_damaged_is_repaired", copy::a_damaged_copy_is_repaired, Needs::Bucket),
    ("copy_goes_to_the_store_that_is_there", copy::a_copy_goes_to_the_store_that_is_there, Needs::Bucket),
    ("copy_answers_never_go_back", copy::answers_never_go_back, Needs::Proxy),
    ("copy_that_is_one_step_behind_keeps_the_questions", copy::a_copy_that_is_one_step_behind_keeps_the_questions, Needs::Proxy),
    ("sync_a_name_never_leaves_the_folder", sync::a_name_never_leaves_the_folder, Needs::Bucket),
    ("copy_first_questions_with_and_without_a_copy", copy::first_questions_with_and_without_a_copy, Needs::Bucket),
    ("ack_lost_disks_lose_no_answered_write", ack::lost_disks_lose_no_answered_write, Needs::Proxy),
    ("ack_the_same_kills_with_the_option_off_lose_writes", ack::the_same_kills_with_the_option_off_lose_writes, Needs::Bucket),
    ("ack_a_start_killed_at_each_step", ack::a_start_killed_at_each_step, Needs::Bucket),
    ("ack_servers_that_take_the_store_from_each_other", ack::servers_that_take_the_store_from_each_other, Needs::Bucket),
    ("ack_a_bucket_that_is_away", ack::a_bucket_that_is_away, Needs::Proxy),
    ("ack_lost_answers_of_the_log", ack::lost_answers_of_the_log, Needs::Proxy),
    ("ack_deletes_and_purges_wait_for_the_manifest", ack::deletes_and_purges_wait_for_the_manifest, Needs::Proxy),
    ("ack_a_retention_drop_is_in_the_log", ack::a_retention_drop_is_in_the_log, Needs::Bucket),
    ("ack_the_log_in_the_bucket_is_masked", ack::the_log_in_the_bucket_is_masked, Needs::Bucket),
    ("ack_flags_that_cannot_keep_the_promise", ack::flags_that_cannot_keep_the_promise, Needs::Bucket),
    ("ack_on_off_and_on_again", ack::on_off_and_on_again, Needs::Bucket),
    ("ack_a_lifecycle_rule_stops_the_start", ack::a_lifecycle_rule_stops_the_start, Needs::Proxy),
    ("ack_a_damaged_log_stops_the_start", ack::a_damaged_log_stops_the_start, Needs::Bucket),
    ("ack_a_read_back_that_fails", ack::a_read_back_that_fails, Needs::Proxy),
    ("ack_the_folder_of_a_replaced_server", ack::the_folder_of_a_replaced_server, Needs::Bucket),
    ("ack_an_older_server_is_refused", ack::an_older_server_is_refused, Needs::Release),
    ("ack_off_is_as_the_release_before", ack::off_is_as_the_release_before, Needs::Release),
    ("ack_requests_per_second", ack::requests_per_second, Needs::Bucket),
    ("pack_a_lost_disk_loses_no_text", packs::a_lost_disk_loses_no_text, Needs::Packs),
    ("pack_a_question_makes_the_same_requests", packs::a_question_makes_the_same_requests, Needs::Packs),
    ("pack_a_purge_leaves_no_text_in_the_bucket", packs::a_purge_leaves_no_text_in_the_bucket, Needs::Packs),
    ("pack_made_again_during_an_upload", packs::made_again_during_an_upload, Needs::Packs),
    ("pack_a_catch_up_killed_at_each_step", packs::a_catch_up_killed_at_each_step, Needs::Packs),
    ("pack_traffic_a_reader_and_a_purge", packs::traffic_a_reader_and_a_purge, Needs::Packs),
    ("pack_many_packs_and_a_large_one", packs::many_packs_and_a_large_one, Needs::Packs),
    ("a_long_upload_keeps_the_lease", upgrade::a_long_upload_keeps_the_lease, Needs::Proxy),
    ("an_upload_that_begins_late_keeps_the_lease", upgrade::an_upload_that_begins_late_keeps_the_lease, Needs::Proxy),
    ("uploads_that_fail_keep_the_lease", upgrade::uploads_that_fail_keep_the_lease, Needs::Proxy),
    ("upgrade_of_a_writer_and_its_readers", upgrade::of_a_writer_and_its_readers, Needs::OldBuild),
    ("upgrade_and_the_copy_of_a_reader", upgrade::and_the_copy_of_a_reader, Needs::OldBuild),
    ("upgrade_of_an_empty_folder", upgrade::of_an_empty_folder, Needs::OldBuild),
    ("upgrade_of_a_store_with_a_log_in_the_bucket", upgrade::of_a_store_with_a_log_in_the_bucket, Needs::OldBuild),
    ("upgrade_by_the_command_and_back", upgrade::by_the_command_and_back, Needs::OldBuild),
    ("upgrade_while_another_writer_takes_the_bucket", upgrade::while_another_writer_takes_the_bucket, Needs::OldBuild),
    ("upgrade_and_a_lost_answer", upgrade::and_a_lost_answer, Needs::OldBuild),
    ("upgrade_killed_after_each_step", upgrade::killed_after_each_step, Needs::OldBuild),
    ("upgrade_killed_at_any_moment", upgrade::killed_at_any_moment, Needs::OldBuild),
];

/// Tests that mostly wait for an answer that the fault proxy holds back. Each has its own prefix, folders and proxy, and
/// none uses the hooks of `magpie_s3::testing`, so on the MinIO of the tests they run at the same time, before the
/// others: they take as long as the longest one, not as long as all of them.
const MOSTLY_WAITING: &[&str] = &[
    "a_slow_service_still_works",
    "a_long_upload_keeps_the_lease",
    "an_upload_that_begins_late_keeps_the_lease",
    "uploads_that_fail_keep_the_lease",
    "a_thin_line_is_not_cut",
    "a_start_waits_seconds_for_a_lost_answer",
    "an_upload_waits_seconds_for_a_lost_answer",
    "a_reader_waits_seconds_for_a_lost_answer",
    "a_stop_after_a_lost_answer_says_what_is_in_the_bucket",
];

/// The result of a test and its seconds. A panic is a failure of its test (its message is printed above), and the tests
/// after it still run.
fn run(test: Test, env: &Env) -> (Res<Value>, u64) {
    let t = Instant::now();
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| test(env))).unwrap_or_else(|_| Err("the test panicked (its message is above)".into()));
    (res, t.elapsed().as_secs())
}

fn main() {
    if std::env::var_os("MAGPIE_S3_SYNC_CHILD").is_some() {
        sync::child_main();
    }
    if std::env::var_os("MAGPIE_S3_ACK_CHILD").is_some() {
        ack::child_main();
    }
    // As in the harness of Rust: `<part of a name>` ... are the tests to run, `--skip <part of a name>` ... the ones not to.
    let (mut filters, mut skips, mut args) = (Vec::new(), Vec::new(), std::env::args().skip(1));
    while let Some(a) = args.next() {
        if a == "--skip" {
            skips.push(args.next().expect("--skip needs a part of a test name"));
        } else if !a.starts_with('-') {
            filters.push(a);
        }
    }
    let named = |of: &[String], name: &str| of.iter().any(|f| name.contains(f.as_str()));
    let tests: Vec<&(&str, Test, Needs)> = TESTS.iter().filter(|(name, _, _)| (filters.is_empty() || named(&filters, name)) && !named(&skips, name)).collect();
    let external = std::env::var("S3_TEST_BUCKET").ok().filter(|b| !b.is_empty());
    println!("\nrunning {} tests (magpie-server --s3 against {})", tests.len(), if external.is_some() { "the bucket of S3_TEST_BUCKET" } else { "a local MinIO" });
    let planted = std::env::var("MAGPIE_S3_PLANT").ok().filter(|b| !b.is_empty());
    // SAFETY: before any other thread of this process starts.
    unsafe { std::env::remove_var("MAGPIE_S3_PLANT") };
    let env = if let Some(bucket) = external {
        // A service that is far away: longer leases, grace times and waits. No key is set, and none is printed.
        SCALE.store(std::env::var("S3_TEST_TIME_SCALE").ok().and_then(|v| v.parse().ok()).filter(|n| *n >= 1).unwrap_or(4), Relaxed);
        Env::external(bucket, planted.clone())
    } else {
        let Some(minio) = find_minio() else {
            for (name, _, _) in &tests {
                println!("test {name} ... SKIPPED");
            }
            println!("\ntest result: SKIPPED. 0 passed; 0 failed; {} skipped: no MinIO binary. Set MINIO_BIN=<path> (how to get it: crates/server/docs/reference.md, \"S3\").\n", tests.len());
            std::process::exit(i32::from(std::env::var("S3_TESTS").is_ok_and(|v| v == "require")));
        };
        SCALE.store(std::env::var("S3_TEST_TIME_SCALE").ok().and_then(|v| v.parse().ok()).filter(|n| *n >= 1).unwrap_or(1), Relaxed);
        // For the test's own view of the bucket. No thread runs yet.
        // SAFETY: before any other thread of this process starts.
        unsafe {
            for (k, v) in [("AWS_ACCESS_KEY_ID", USER), ("AWS_SECRET_ACCESS_KEY", PASS), ("AWS_REGION", "us-east-1")] {
                std::env::set_var(k, v);
            }
        }
        Env::start(&minio, planted.clone()).map_err(|e| format!("cannot start MinIO ({}): {e}", minio.display()))
    };
    if let Some(bug) = &planted {
        println!("PLANTED BUG in the servers: {bug}. The tests must fail.");
    }
    let env = match env {
        Ok(e) => e,
        Err(e) => {
            println!("{e}");
            std::process::exit(1);
        }
    };
    let can_proxy = env.endpoint.as_deref().is_some_and(|e| e.starts_with("http://"));
    // The most requests that the run may send (each one that the service bills: every kind but the deletes).
    // Looked at before each test: the run stops at the first test that starts above it.
    let limit: Option<u64> = std::env::var("S3_TEST_MAX_REQUESTS").ok().and_then(|v| v.parse().ok());
    let (mut failed, mut not_run, mut results) = (Vec::new(), Vec::new(), Vec::new());
    let mut old_build_unknown = false;
    // Not on a bucket that was there before: its request limit is looked at before each test.
    let mut done: BTreeMap<&str, (Res<Value>, u64)> = BTreeMap::new();
    if env.minio.is_some() && limit.is_none() {
        std::thread::scope(|scope| {
            let env = &env;
            let waiting = tests.iter().filter(|(name, _, _)| MOSTLY_WAITING.contains(name));
            let started: Vec<_> = waiting.map(|&&(name, test, _)| (name, scope.spawn(move || run(test, env)))).collect();
            done.extend(started.into_iter().map(|(name, t)| (name, t.join().unwrap_or_else(|_| (Err("the test panicked".into()), 0)))));
        });
    }
    for (name, test, needs) in &tests {
        if *needs == Needs::OldBuild {
            if let Err(why) = upgrade::can_run(can_proxy) {
                println!("test {name} ... NOT RUN ({why})");
                not_run.push(*name);
                results.push(json!({"test": name, "result": format!("not run: {why}")}));
                continue;
            }
            // Once in a run: the log records of a delete in the older build. An answer that is not 1 or 2 fails the
            // first test that needs it; the later ones are NOT RUN (never counted as passed).
            if old_build_unknown {
                println!("test {name} ... NOT RUN (the older build could not be asked how it counts a delete)");
                not_run.push(*name);
                results.push(json!({"test": name, "result": "not run: the older build could not be asked"}));
                continue;
            }
            if let Err(e) = upgrade::old_delete_records(&env) {
                println!("test {name} ... FAILED\n---- {name} ----\n{e}\nThe writes of the older build cannot be counted: the other tests that need it are NOT RUN.\n");
                failed.push(*name);
                results.push(json!({"test": name, "result": "FAILED: the older build could not be asked"}));
                old_build_unknown = true;
                continue;
            }
        }
        if let (Needs::Release, Err(why)) = (needs, ack::release()) {
            println!("test {name} ... NOT RUN ({why})");
            not_run.push(*name);
            results.push(json!({"test": name, "result": format!("not run: {why}")}));
            continue;
        }
        if *needs == Needs::Packs && !magpiedb::testing::NEXT_FORMAT {
            let why = "this build makes no packs: --features magpiedb/test-next-format";
            println!("test {name} ... NOT RUN ({why})");
            not_run.push(*name);
            results.push(json!({"test": name, "result": format!("not run: {why}")}));
            continue;
        }
        if [Needs::Proxy, Needs::Release, Needs::Packs].contains(needs) && !can_proxy {
            println!("test {name} ... NOT RUN (a fault test: the proxy needs a plain http:// endpoint)");
            not_run.push(*name);
            results.push(json!({"test": name, "result": "not run: a fault test needs a plain http endpoint"}));
            continue;
        }
        let sent = billed(&wire_total());
        if limit.is_some_and(|most| sent > most) {
            println!("test {name} ... FAILED\n---- {name} ----\nnot started: the run has sent {sent} requests, above its limit (S3_TEST_MAX_REQUESTS)\n");
            failed.push(*name);
            results.push(json!({"test": name, "result": "FAILED: not started, the request limit of the run was used up"}));
            continue;
        }
        let (res, seconds) = done.remove(name).unwrap_or_else(|| run(*test, &env));
        results.push(json!({"test": name, "result": if res.is_ok() { "ok" } else { "FAILED" }, "seconds": seconds, "counts": res.as_ref().ok()}));
        match res {
            Ok(counts) => println!("test {name} ... ok {counts}"),
            Err(e) => {
                println!("test {name} ... FAILED\n---- {name} ----\n{e}\n");
                failed.push(*name);
            }
        }
    }
    if ok_check_on() {
        println!("\nS3_TEST_BEFORE_CLAIM=ok: the check that says Ok was asked {} times", OK_CHECKS.load(Relaxed));
    }
    let wire = wire_total();
    println!("\nrequests to the S3 service, each try counted (a killed server: up to the last look at its status): {} billed; {}", billed(&wire), json!(wire));
    if let Some(path) = std::env::var_os("S3_TEST_RESULT") {
        let out = json!({"what": "crates/server/tests/s3.rs", "service": env.service(), "timeScale": scale(), "tests": results, "wire": wire, "billedRequests": billed(&wire), "okChecks": ok_check_on().then(|| OK_CHECKS.load(Relaxed)),
            "passed": tests.len() - failed.len() - not_run.len(), "failed": failed.len(), "notRun": not_run.len()});
        if let Err(e) = std::fs::write(&path, format!("{}\n", serde_json::to_string_pretty(&out).unwrap_or_default())) {
            println!("cannot write the result file: {e}");
        }
    }
    // A bucket that was there before: what this run made goes. (`S3_TEST_KEEP=1`: the caller looks at the bucket
    // first and deletes then: scripts/s3-real-run.sh.)
    let mut swept = true;
    if env.minio.is_none() && std::env::var_os("S3_TEST_KEEP").is_none() {
        match env.sweep() {
            Ok(n) => println!("\ncleanup: {n} objects deleted under the prefix of the run"),
            Err(e) => {
                println!("\ncleanup FAILED: {e}");
                swept = false;
            }
        }
    }
    drop(env);
    let ok = failed.is_empty() && swept;
    println!(
        "\ntest result: {}. {} passed; {} failed{}{}\n",
        if ok { "ok" } else { "FAILED" },
        tests.len() - failed.len() - not_run.len(),
        failed.len(),
        if failed.is_empty() { String::new() } else { format!(": {}", failed.join(", ")) },
        if not_run.is_empty() { String::new() } else { format!("; {} not run here (the lines NOT RUN say why): {}", not_run.len(), not_run.join(", ")) }
    );
    std::process::exit(i32::from(!ok));
}
