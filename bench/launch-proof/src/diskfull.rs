//! `diskfull`: the disk of the store fills up while the server takes load. What does the server answer, does it
//! stay up, is any accepted span lost, and does it take writes again when there is room (with no restart)?
//!
//! magpie-proof diskfull --server <magpie-server> --work <new dir> --out <file.json> [--image-mb 1024]
//!   [--filler-mb 200] [--clients 8] [--span-bytes 1000] [--batch-traces 5] [--spans-per-trace 10] [--proto http|grpc]
//!   [--server-args ""] [--fill-max-secs 600] [--recover-secs 60] [--retries 1] [--seed 1] [--plant none|lost|wrong]
//!   [--label TEXT]
//!
//! macOS only: the store is on a small APFS disk image that this tool makes (`hdiutil`), with a filler file on it.
//! Steps: load until the server's disk answers hold for 2 s (the first one is recorded with its class and time; or
//! the image is full, or --fill-max-secs); 10 s more load (the server must stay up and refuse clearly); every
//! accepted span read back; the filler is deleted; load
//! for --recover-secs (writes must pass again with no restart); every accepted span read back; a clean stop, a
//! restart, the same count, and every accepted span read back once more. The image is detached (only the device
//! that this run attached) and deleted at the end.
//!
//! A probe (one trace over OTLP/HTTP protobuf, every 250 ms, next to the load) keeps a finer class of each disk
//! answer than `client::word` ("503 io" for every disk error): `503 io:DISK_FULL`, `503 io:WRITER_FAILED`,
//! `503 io:ENOSPC`, `503 io:other`. Only the class is kept, never the server's text.

use crate::client::{word, Http};
use crate::common::*;
use crate::gen::{to_proto, Gen, Shape};
use crate::load::{self, LoadCfg, Proto, Target};
use crate::readback::{read_back, Ledger, State};
use crate::server::{dir_bytes, version, Server};
use prost::Message;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long the load goes on after the disk is full: the server must stay up and refuse clearly.
const HOLD_SECS: f64 = 10.0;
const PROBE_EVERY: Duration = Duration::from_millis(250);
/// The fill ends when this many probes in a row (about 2 s) got a disk answer: the refusal holds, it is not one
/// refused write while a commit is pending (branch t3/disk-full-recovery refuses early by its reserve, then takes
/// writes again when the commit is done, long before the volume is full).
const SUSTAIN: u32 = 8;

/// A disk answer as `client::word` classes it: the server's text starts with `io:` for every disk error (main) and
/// for `DISK_FULL` too (branch `t3/disk-full-recovery`: "io: DISK_FULL: ..."). `DISK_FULL` alone is accepted in
/// case a later build drops the `io:`.
pub fn disk_class(c: &str) -> bool {
    matches!(c, "503 io" | "Unavailable io" | "503 DISK_FULL" | "Unavailable DISK_FULL" | "507 io" | "507 DISK_FULL")
}

/// A clear answer: OK, a documented refusal of a loaded server (`ingest::CLEAR`), or a disk answer.
pub fn clear(c: &str) -> bool {
    c == "OK" || crate::ingest::CLEAR.contains(&c) || disk_class(c)
}

/// The probe's class of a refused export: `client::word`, and for `io` the case it names. The text is read only to
/// choose the class; it is never kept.
pub fn fine_class(status: u16, msg: &str) -> String {
    let w = word(msg);
    if w != "io" {
        return format!("{status} {w}");
    }
    let rest = msg.split_once(':').map(|x| x.1).unwrap_or("").trim_start();
    let sub = if rest.starts_with("DISK_FULL") {
        "DISK_FULL"
    } else if rest.contains("writer failed earlier") {
        "WRITER_FAILED"
    } else if rest.contains("No space left on device") || rest.contains("os error 28") {
        "ENOSPC"
    } else {
        "other"
    };
    format!("{status} io:{sub}")
}

/// The probe's class as the load's class (`client::word`): `503 io:DISK_FULL` -> `503 io`.
fn coarse(fine: &str) -> &str {
    fine.split_once(':').map(|x| x.0).unwrap_or(fine)
}

/// The whole-disk device that `hdiutil attach` made: the first word of its first `/dev/diskN` line (the image;
/// its APFS container and volume are other devices that go with it).
pub fn attached_device(stdout: &str) -> Option<String> {
    let dev = stdout.lines().find_map(|l| l.split_whitespace().next().filter(|w| w.starts_with("/dev/disk")))?;
    let n = dev.strip_prefix("/dev/disk")?;
    (!n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).then(|| dev.to_string())
}

/// The disk image of this run: made, attached at `<work>/mnt`, and at the end detached by the device it attached
/// (never by name, never another volume) and deleted.
struct Image {
    dev: String,
    dmg: PathBuf,
    mnt: PathBuf,
    done: Option<Value>,
}

impl Image {
    fn make(work: &Path, mb: u64) -> Res<Image> {
        let dmg = work.join("disk.dmg");
        let mnt = work.join("mnt");
        let vol = format!("mpdf{:08x}", mix(now_ms() ^ ((std::process::id() as u64) << 32)) as u32);
        let o = Command::new("hdiutil").args(["create", "-size", &format!("{mb}m"), "-fs", "APFS", "-volname", &vol]).arg(&dmg).output()?;
        if !o.status.success() {
            let _ = std::fs::remove_file(&dmg);
            return setup(format!("hdiutil create failed (exit {:?})", o.status.code()));
        }
        std::fs::create_dir_all(&mnt)?;
        let o = Command::new("hdiutil").args(["attach", "-nobrowse", "-noautoopen", "-mountpoint"]).arg(&mnt).arg(&dmg).output()?;
        let out = String::from_utf8_lossy(&o.stdout).to_string();
        let Some(dev) = attached_device(&out) else {
            let _ = std::fs::remove_file(&dmg);
            return setup(format!("hdiutil attach failed or named no device (exit {:?})", o.status.code()));
        };
        let mut img = Image { dev, dmg, mnt, done: None };
        // the mount point must be another volume than the work folder
        use std::os::unix::fs::MetadataExt;
        let (a, b) = (std::fs::metadata(work)?.dev(), std::fs::metadata(&img.mnt)?.dev());
        if !o.status.success() || a == b || !out.lines().any(|l| l.trim_end().ends_with(&*img.mnt.to_string_lossy())) {
            let d = img.detach();
            return setup(format!("the image did not mount at {} (detach: {d})", img.mnt.display()));
        }
        Ok(img)
    }

    /// `hdiutil detach <device>`; `-force` only when the plain one fails (recorded). Then the image is deleted.
    fn detach(&mut self) -> Value {
        if let Some(d) = &self.done {
            return d.clone();
        }
        let plain = Command::new("hdiutil").args(["detach", &self.dev]).output().map(|o| o.status.success()).unwrap_or(false);
        let forced = if plain {
            None
        } else {
            std::thread::sleep(Duration::from_secs(2));
            Some(Command::new("hdiutil").args(["detach", &self.dev, "-force"]).output().map(|o| o.status.success()).unwrap_or(false))
        };
        let detached = plain || forced == Some(true);
        let deleted = detached && std::fs::remove_file(&self.dmg).is_ok();
        if detached {
            let _ = std::fs::remove_dir(&self.mnt);
        }
        let v = json!({"device": self.dev, "plain_detach_ok": plain, "force_detach": forced, "detached": detached, "image_deleted": deleted});
        if !detached {
            eprintln!("magpie-proof diskfull: could not detach {}: detach it by hand (hdiutil detach {} -force)", self.dev, self.dev);
        }
        self.done = Some(v.clone());
        v
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        self.detach();
    }
}

/// A file of `mb` MiB on the image (bytes that are not zero), flushed.
fn filler(path: &Path, mb: u64) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::File::create(path)?;
    let mut block = vec![0u8; 1 << 20];
    for (i, b) in block.iter_mut().enumerate() {
        *b = (mix(i as u64) as u8) | 1;
    }
    for _ in 0..mb {
        f.write_all(&block)?;
    }
    f.sync_all()
}

#[derive(Clone, PartialEq, prost::Message)]
struct Status {
    #[prost(int32, tag = "1")]
    code: i32,
    #[prost(string, tag = "2")]
    message: String,
}

/// One trace over OTLP/HTTP protobuf: its fine class. The trace goes into the ledger like the load's.
async fn probe(http: &Http, g: &Gen, next: &AtomicU64, ledger: &Mutex<Ledger>) -> String {
    let t = next.fetch_add(1, Ordering::Relaxed);
    let body = to_proto(g, &g.traces(t, 1)).encode_to_vec();
    ledger.lock().unwrap().set(t, 1, g.spans_per_trace, State::Unknown);
    let r = http.c.post(format!("{}/v1/traces", http.base)).header("content-type", "application/x-protobuf").body(body).send().await;
    let (class, st) = match r {
        Err(_) => ("NO_ANSWER".to_string(), State::Unknown),
        Ok(resp) => {
            let s = resp.status().as_u16();
            if (200..300).contains(&s) {
                ("OK".to_string(), State::Acked)
            } else {
                match resp.bytes().await {
                    Ok(b) => (fine_class(s, &Status::decode(b.as_ref()).map(|x| x.message).unwrap_or_default()), State::Refused),
                    // a refusal status with a body that broke off: still a refusal, nothing written
                    Err(_) => (format!("{s} -"), State::Refused),
                }
            }
        }
    };
    ledger.lock().unwrap().set(t, 1, g.spans_per_trace, st);
    class
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// stop the load when the disk answers hold (SUSTAIN probes in a row), the image is full, or the server stopped
    /// answering
    Fill,
    Hold,
    /// note the first OK after the space was freed
    Recover,
}

#[derive(Default)]
struct Mon {
    probes: BTreeMap<String, u64>,
    healthz: BTreeMap<String, u64>,
    first_disk: Option<Value>,
    first_ok_ms: Option<u64>,
    first_refused_ms: Option<u64>,
    last_refused_ms: Option<u64>,
    free_min: Option<u64>,
    ended_by: Option<&'static str>,
    /// when the disk answers had held for SUSTAIN probes
    sustained_ms: Option<u64>,
    /// disk answers in a row at the end of the phase, and the last probe's class
    disk_run_at_end: u32,
    last_probe: Option<String>,
}

#[allow(clippy::too_many_arguments)]
async fn monitor(http: &Http, g: &Gen, next: &AtomicU64, ledger: &Mutex<Ledger>, stop: &AtomicBool, done: &AtomicBool, mode: Mode, mnt: &Path, store: &Path, image_bytes: u64) -> Mon {
    let t0 = Instant::now();
    let mut m = Mon::default();
    let mut no_answer_run = 0;
    let mut disk_run = 0u32;
    let mut full_since: Option<Instant> = None;
    // "full": free space at most 1% of the image or 4 MiB (a full APFS image still shows some MB free that no
    // larger write gets: F-FULL of branch t3/disk-full-recovery)
    let full_at = (image_bytes / 100).max(4 << 20);
    while !done.load(Ordering::Relaxed) && !stop.load(Ordering::Relaxed) {
        let ms = t0.elapsed().as_millis() as u64;
        let free = free_disk_bytes(mnt);
        if let Some(f) = free {
            m.free_min = Some(m.free_min.map_or(f, |x| x.min(f)));
        }
        let c = probe(http, g, next, ledger).await;
        *m.probes.entry(c.clone()).or_default() += 1;
        let h = match http.get("/healthz").await {
            Ok((s, _)) => format!("{s}"),
            Err(_) => "NO_ANSWER".into(),
        };
        *m.healthz.entry(h.clone()).or_default() += 1;
        if c == "OK" {
            m.first_ok_ms.get_or_insert(ms);
        } else {
            m.first_refused_ms.get_or_insert(ms);
            m.last_refused_ms = Some(ms);
        }
        if disk_class(coarse(&c)) && m.first_disk.is_none() {
            m.first_disk = Some(json!({"class": coarse(&c), "fine_class": c, "ms_since_phase_start": ms, "free_bytes": free, "store_bytes": dir_bytes(store), "healthz": h}));
        }
        no_answer_run = if c == "NO_ANSWER" { no_answer_run + 1 } else { 0 };
        disk_run = if disk_class(coarse(&c)) { disk_run + 1 } else { 0 };
        if disk_run >= SUSTAIN {
            m.sustained_ms.get_or_insert(ms);
        }
        m.disk_run_at_end = disk_run;
        m.last_probe = Some(c.clone());
        if mode == Mode::Fill {
            full_since = match (free, full_since) {
                (Some(f), None) if f <= full_at => Some(Instant::now()),
                (Some(f), s) if f <= full_at => s,
                _ => None,
            };
            let why = if disk_run >= SUSTAIN {
                Some("disk refusals on every probe for 2 s")
            } else if full_since.is_some_and(|s| s.elapsed() >= Duration::from_secs(3)) {
                Some("the image is full (free space at most 1% or 4 MiB for 3 s)")
            } else if no_answer_run >= 3 {
                Some("the server stopped answering")
            } else {
                None
            };
            if let Some(w) = why {
                m.ended_by = Some(w);
                stop.store(true, Ordering::Relaxed);
                break;
            }
        }
        tokio::time::sleep(PROBE_EVERY).await;
    }
    m
}

impl Mon {
    fn value(&self) -> Value {
        json!({"probe_answers": self.probes, "healthz": self.healthz, "first_disk_refusal": self.first_disk,
               "first_ok_probe_ms": self.first_ok_ms, "first_refused_probe_ms": self.first_refused_ms,
               "last_refused_probe_ms": self.last_refused_ms, "free_bytes_min": self.free_min, "ended_by": self.ended_by,
               "disk_refusals_held_from_ms": self.sustained_ms, "disk_refusals_in_a_row_at_end": self.disk_run_at_end, "last_probe": self.last_probe})
    }
}

/// Waits until the store shows at least `min` spans and the count held still 2 s; or the count did not move for
/// `stall` (a store that commits nothing more: a writer that failed); or `max`. The shared `wait_committed` has no
/// stall exit: on a store that never commits again it waits its whole `max`.
async fn settle(http: &Http, min: u64, stall: Duration, max: Duration) -> Value {
    let t = Instant::now();
    let mut last = None;
    let mut still_since = Instant::now();
    loop {
        let n = http.get("/v1/storage").await.ok().and_then(|(_, v)| v["spans"].as_u64());
        if n != last {
            still_since = Instant::now();
            last = n;
        }
        let how = if n.is_some_and(|n| n >= min) && still_since.elapsed() >= Duration::from_secs(2) {
            Some("reached")
        } else if still_since.elapsed() >= stall {
            Some("stalled")
        } else if t.elapsed() > max {
            Some("max wait")
        } else {
            None
        };
        if let Some(how) = how {
            return json!({"spans": last, "min": min, "how": how, "ms": t.elapsed().as_millis() as u64});
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn answers_of(rec: &Value) -> BTreeMap<String, u64> {
    rec["answers"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), v.as_u64().unwrap_or(0))).collect()
}

pub fn run(a: Args) -> Res<bool> {
    let bin = a.path("server")?;
    let work = a.path("work")?;
    let out = a.path("out")?;
    let image_mb = a.u64("image-mb", 1024)?;
    let filler_mb = a.u64("filler-mb", 200)?;
    let clients = a.u64("clients", 8)?;
    let span_bytes = a.u64("span-bytes", 1000)? as usize;
    let batch_traces = a.u64("batch-traces", 5)?;
    let spt = a.u64("spans-per-trace", 10)? as u32;
    let proto = Proto::parse(&a.str("proto", "http"))?;
    let server_args = crate::ingest::split_args(&a.str("server-args", ""))?;
    let fill_max = a.f64("fill-max-secs", 600.0)?;
    let recover_secs = a.f64("recover-secs", 60.0)?;
    let retries = a.u64("retries", 1)? as u32;
    let seed = a.u64("seed", 1)?;
    let plant = Plant::parse(&a.str("plant", "none"))?;
    let label = a.str("label", "");
    a.finish()?;
    if !cfg!(target_os = "macos") {
        return usage("diskfull runs on macOS only: it makes its disk with hdiutil (an APFS disk image). Nothing was started.");
    }
    if plant == Plant::Refused {
        return usage("--plant refused is not a fault of diskfull: none, lost or wrong");
    }
    if clients == 0 || batch_traces == 0 || spt == 0 || span_bytes == 0 {
        return usage("--clients, --batch-traces, --spans-per-trace and --span-bytes must not be 0");
    }
    if filler_mb + 32 > image_mb {
        return usage(format!("--filler-mb {filler_mb} leaves no room on an image of --image-mb {image_mb} (needs 32 MB more at least)"));
    }
    if fill_max <= 0.0 || recover_secs <= 0.0 {
        return usage("--fill-max-secs and --recover-secs must be above 0");
    }
    fresh_dir(&work)?;
    let need = (2 * image_mb << 20) + (2u64 << 30);
    if free_disk_bytes(&work).unwrap_or(0) < need {
        return usage(format!("less than {} MB free at {}: nothing started", need >> 20, work.display()));
    }
    let mut head = Map::new();
    head.insert("server_version".into(), json!(version(&bin)));
    head.insert("plant".into(), json!(plant.name()));
    head.insert("load1_at_start".into(), json!(load1()));
    head.insert("probe".into(), json!("one trace over OTLP/HTTP protobuf every 250 ms next to the load; its classes are finer for io (DISK_FULL, WRITER_FAILED, ENOSPC, other)"));

    let mut img = Image::make(&work, image_mb)?;
    let mnt = img.mnt.clone();
    let image_bytes = image_mb << 20;
    let free_empty = free_disk_bytes(&mnt);
    if let Err(e) = filler(&mnt.join("filler"), filler_mb) {
        let d = img.detach();
        return usage(format!("the filler of {filler_mb} MB did not fit on the image ({}); detach: {d}", e.kind()));
    }
    let free_after_filler = free_disk_bytes(&mnt);
    let store = mnt.join("store");
    let mut args = vec!["--dir".to_string(), store.display().to_string(), "--pieces".into(), "on".into()]; // the default, said
    args.extend(server_args.iter().cloned());
    head.insert("server_args".into(), json!(args));
    let log = work.join("server.log");

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let g = Gen::new(seed, span_bytes, spt, 1_700_000_000_000, Shape::Plain);
    let next = Arc::new(AtomicU64::new(0));
    let ledger = Arc::new(Mutex::new(Ledger::default()));
    let mut checks = Checks::default();
    let srv = Server::start(&bin, &args, &log, Duration::from_secs(120))?;
    let mut crashes: Vec<&str> = Vec::new();

    // one phase: the load and the probe side by side
    let phase = |srv: &Server, secs: f64, mode: Mode| -> (Value, Mon) {
        let http = Http::new(srv.http, Duration::from_secs(60));
        let target = Target { http: Http::new(srv.http, Duration::from_secs(300)), grpc_port: srv.grpc };
        let cfg = LoadCfg { proto, clients: clients as usize, batch_traces, secs, rate: None, retries, tenant: None };
        let stop = Arc::new(AtomicBool::new(false));
        let done = AtomicBool::new(false);
        rt.block_on(async {
            let l = async {
                let r = load::run(&target, &g, next.clone(), ledger.clone(), &cfg, stop.clone(), Some(srv.pid)).await;
                done.store(true, Ordering::Relaxed);
                r
            };
            let m = monitor(&http, &g, &next, &ledger, &stop, &done, mode, &mnt, &store, image_bytes);
            tokio::join!(l, m)
        })
    };

    let filler_path = mnt.join("filler");
    let mut restarts: Vec<Value> = Vec::new();
    // A server that ended is started again. On a full disk that start can fail (F3 of F-FULL, branch
    // t3/disk-full-recovery): then room is made first (the filler goes) and it is tried once more. A run that
    // needed this fails "the server never stopped"; the rest still runs, for the read-back of what was accepted.
    let revive = |restarts: &mut Vec<Value>, after: &str| -> Option<Server> {
        if let Ok(s) = Server::start(&bin, &args, &log, Duration::from_secs(600)) {
            restarts.push(json!({"after": after, "started": true}));
            return Some(s);
        }
        let freed = std::fs::remove_file(&filler_path).is_ok();
        let s = Server::start(&bin, &args, &log, Duration::from_secs(600)).ok();
        restarts.push(json!({"after": after, "started": s.is_some(), "first_start_failed": true, "filler_deleted_then": freed}));
        s
    };
    let mut srv = Some(srv);
    let dead = |srv: &mut Option<Server>| srv.as_mut().is_some_and(|s| !s.alive());

    // 1. fill
    let t_fill = Instant::now();
    let (fill, fill_mon) = phase(srv.as_ref().expect("started"), fill_max, Mode::Fill);
    let fill_ms = t_fill.elapsed().as_millis() as u64;
    eprintln!("magpie-proof diskfull: fill {} ms, ended by {:?}; first disk refusal {}", fill_ms, fill_mon.ended_by, fill_mon.first_disk.as_ref().map(|d| d["fine_class"].clone()).unwrap_or(Value::Null));
    if dead(&mut srv) {
        crashes.push("fill");
        srv = revive(&mut restarts, "fill");
    }
    checks.add(
        "the load reached a full disk within --fill-max-secs (disk refusals held for 2 s, or a full image)",
        matches!(fill_mon.ended_by, Some(w) if w != "the server stopped answering"),
        json!({"ended_by": fill_mon.ended_by, "first_disk_refusal": fill_mon.first_disk, "disk_refusals_held_from_ms": fill_mon.sustained_ms, "fill_ms": fill_ms}),
    );

    // 2. hold: 10 s more on the full disk
    let (hold, hold_mon) = match &srv {
        Some(s) => phase(s, HOLD_SECS, Mode::Hold),
        None => (Value::Null, Mon::default()),
    };
    if dead(&mut srv) {
        crashes.push("hold");
        srv = revive(&mut restarts, "hold");
    }

    // 3. read back on the full disk
    if plant == Plant::Lost {
        // planted: one trace counted as accepted that was never sent
        let n = next.fetch_add(1, Ordering::Relaxed);
        ledger.lock().unwrap().set(n, 1, spt, State::Acked);
    }
    let expect = |t: u64, s: u32| g.expected(&g.span(t, s));
    let live_read_back = |srv: &Option<Server>| -> (Value, Value) {
        let Some(s) = srv else { return (Value::Null, json!({"ok": false, "why": "no server: it did not start again"})) };
        let http = Http::new(s.http, Duration::from_secs(3600));
        let l = ledger.lock().unwrap();
        let (_, acked) = l.count(State::Acked);
        rt.block_on(async { (settle(&http, acked, Duration::from_secs(30), Duration::from_secs(300)).await, read_back(&http, &g, &l, &expect, plant == Plant::Wrong).await) })
    };
    let (settle1, rb1) = live_read_back(&srv);
    checks.add("every accepted span read back whole and once while the disk is full (live server)", rb1["ok"] == json!(true), rb1.clone());

    // 4. room again: the filler goes; load; writes must pass again with no restart
    let freed_at = Instant::now();
    let filler_gone = std::fs::remove_file(&filler_path).is_ok();
    let free_after_delete = free_disk_bytes(&mnt);
    let (rec, rec_mon) = match &srv {
        Some(s) => phase(s, recover_secs, Mode::Recover),
        None => (Value::Null, Mon::default()),
    };
    let recover_wall_ms = freed_at.elapsed().as_millis() as u64;
    let died = dead(&mut srv);
    checks.add(
        "writes are accepted again within --recover-secs after the space is freed, with no restart",
        filler_gone && restarts.is_empty() && !died && rec_mon.first_ok_ms.is_some() && rec["accepted_spans"].as_u64().unwrap_or(0) > 0,
        json!({"first_ok_probe_ms_after_free": rec_mon.first_ok_ms, "accepted_spans_in_recovery": rec["accepted_spans"], "recover_secs": recover_secs, "filler_deleted_here": filler_gone, "restarts_before": restarts.len(), "free_bytes_after_delete": free_after_delete,
               "hold_last_probe": hold_mon.last_probe, "hold_disk_refusals_in_a_row_at_end": hold_mon.disk_run_at_end}),
    );
    if died {
        crashes.push("recovery");
        srv = revive(&mut restarts, "recovery");
    }
    checks.add("the server never stopped (fill, hold, recovery)", crashes.is_empty(), json!({"ended_in": crashes, "restarts": restarts}));

    // every answer of the run: the load's and the probe's
    let mut all: BTreeMap<String, u64> = BTreeMap::new();
    for r in [&fill, &hold, &rec] {
        for (k, v) in answers_of(r) {
            *all.entry(k).or_default() += v;
        }
    }
    for m in [&fill_mon, &hold_mon, &rec_mon] {
        for (k, v) in &m.probes {
            *all.entry(coarse(k).to_string()).or_default() += v;
        }
    }
    let unclear: BTreeMap<&String, &u64> = all.iter().filter(|(k, _)| !clear(k)).collect();
    let hold_disk: u64 = answers_of(&hold).iter().filter(|(k, _)| disk_class(k)).map(|(_, v)| v).sum::<u64>() + hold_mon.probes.iter().filter(|(k, _)| disk_class(coarse(k))).map(|(_, v)| v).sum::<u64>();
    checks.add("every refusal is a clear, documented one (fill, hold, recovery)", unclear.is_empty(), json!({"other_answers": unclear, "disk_answers_in_hold": hold_disk}));

    // 5. read back after the recovery (live, no restart)
    let (settle2, rb2) = live_read_back(&srv);
    checks.add("every accepted span read back whole and once after the space is freed (live server, no restart)", rb2["ok"] == json!(true), rb2.clone());
    let exported = rb2["export"].as_u64();

    // 6. a clean stop, a restart, the same count, and the read-back once more
    let stop1 = srv.as_mut().map(|s| s.stop(Duration::from_secs(300))).unwrap_or(json!({"how": "no server"}));
    checks.add("the server stops cleanly (exit 0)", stop1["clean"] == json!(true), stop1.clone());
    let (restart, rb3, stop2) = match Server::start(&bin, &args, &log, Duration::from_secs(600)) {
        Ok(mut s2) => {
            let h2 = Http::new(s2.http, Duration::from_secs(3600));
            let l = ledger.lock().unwrap();
            let (after, rb3) = rt.block_on(async { (h2.get("/v1/storage").await.ok().and_then(|(_, v)| v["spans"].as_u64()), read_back(&h2, &g, &l, &expect, plant == Plant::Wrong).await) });
            drop(l);
            let st = s2.stop(Duration::from_secs(300));
            (json!({"started": true, "spans_after_restart": after}), rb3, st)
        }
        Err(e) => (json!({"started": false, "why": match e { Stop::Setup(m) | Stop::Usage(m) => m }}), Value::Null, Value::Null),
    };
    let after = restart["spans_after_restart"].as_u64();
    checks.add("after a restart the store has the same spans as the live server before the stop", after.is_some() && after == exported, json!({"after_restart": after, "before_stop": exported, "restart": restart}));
    checks.add("after a restart every accepted span read back whole and once", rb3["ok"] == json!(true), rb3.clone());
    checks.add(
        "no span of a refused request is in the store (after the restart)",
        rb3["refused_or_unsent_but_present"] == json!(0),
        json!({"refused_or_unsent_but_present": rb3["refused_or_unsent_but_present"]}),
    );
    let (refused_traces, refused_spans) = ledger.lock().unwrap().count(State::Refused);
    let (unknown_traces, _) = ledger.lock().unwrap().count(State::Unknown);

    drop(srv);
    let detach = img.detach();
    head.insert("image".into(), json!({"mb": image_mb, "filler_mb": filler_mb, "free_bytes_empty": free_empty, "free_bytes_after_filler": free_after_filler, "detach": detach}));
    let measured = json!({
        "fill": {"load": fill, "probe": fill_mon.value(), "wall_ms": fill_ms},
        "hold": {"load": hold, "probe": hold_mon.value()},
        "read_back_full": {"wait": settle1, "read_back": rb1},
        "recovery": {"load": rec, "probe": rec_mon.value(), "wall_ms": recover_wall_ms, "free_bytes_after_delete": free_after_delete,
                     "first_ok_probe_ms_after_free": rec_mon.first_ok_ms},
        "read_back_recovered": {"wait": settle2, "read_back": rb2},
        "restart": {"stop_before": stop1, "restart": restart, "read_back": rb3, "stop_after": stop2},
        "restarts_after_a_crash": restarts,
        "answers_all_phases": all,
        "refused_traces": refused_traces, "refused_spans": refused_spans, "unknown_traces": unknown_traces,
    });
    finish(&out, "diskfull", &a, &label, head, &checks, measured)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fine_classes_of_disk_answers() {
        assert_eq!(fine_class(503, "io: DISK_FULL: the volume of the store has 1 bytes free"), "503 io:DISK_FULL");
        assert_eq!(fine_class(503, "io: the store's writer failed earlier: index: x"), "503 io:WRITER_FAILED");
        assert_eq!(fine_class(503, "io: an append to /x/wal/1.log failed (No space left on device (os error 28)); a part"), "503 io:ENOSPC");
        assert_eq!(fine_class(503, "io: something else"), "503 io:other");
        assert_eq!(fine_class(429, "BUSY: 16 writes run"), "429 BUSY");
        assert_eq!(fine_class(503, ""), "503 -");
        assert_eq!(coarse("503 io:DISK_FULL"), "503 io");
        assert_eq!(coarse("429 BUSY"), "429 BUSY");
    }

    #[test]
    fn clear_and_disk_classes() {
        assert!(disk_class("503 io") && disk_class("Unavailable io") && disk_class("503 DISK_FULL"));
        assert!(!disk_class("429 BUSY") && !disk_class("500 io"));
        assert!(clear("OK") && clear("429 BUSY") && clear("503 io") && clear("Unavailable BUSY"));
        assert!(!clear("NO_ANSWER") && !clear("500 refused") && !clear("Unknown transport"));
    }

    #[test]
    fn the_device_of_an_attach() {
        let out = "/dev/disk6          \tGUID_partition_scheme          \t\n/dev/disk6s1        \tApple_APFS                     \t\n/dev/disk7          \tEF57347C-0000-11AA-AA11-0030654\t\n/dev/disk7s1        \t41504653-0000-11AA-AA11-0030654\t/Users/x/mnt\n";
        assert_eq!(attached_device(out).as_deref(), Some("/dev/disk6"));
        assert_eq!(attached_device("hdiutil: attach failed - no such file\n"), None);
        assert_eq!(attached_device("/dev/disk6s1 Apple_APFS\n"), None);
    }
}
