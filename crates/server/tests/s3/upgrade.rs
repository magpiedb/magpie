//! The upgrade in place of a store in a bucket (ANU-118, gate S; docs/DESIGN-UPGRADE.md B9). The old side is always a
//! real server of format 14 (`MAGPIE_OLD_BIN`: a release from 0.2.1 to 0.4.0), never this build pretending.
//! Its writes are counted by its own rule (`old_delete_records`). The new side is the server of this build: the
//! normal build (format 15, the step of release 0.5.0, a relink), or a build with the test format 16 (a rebuild).

use super::*;

/// The flags of a writer in these tests: it uploads often, and its cleanup deletes nothing.
const WRITER: [&str; 8] = ["--s3-upload-interval", "100ms", "--s3-lease", "4s", "--s3-gc-grace", "1h", "--s3-gc-interval", "10m"];
const OLD: u32 = 14;
const NEW: u32 = magpiedb::internals::SCHEMA_VERSION;
/// The upgrade of this build from format 14 is a relink (the normal build); with the test format it is a rebuild.
const RELINK: bool = !magpiedb::testing::NEXT_FORMAT;

fn old_bin() -> Option<PathBuf> {
    std::env::var_os("MAGPIE_OLD_BIN").map(PathBuf::from).filter(|p| p.is_file())
}

/// Err: why these tests cannot run here. (With `S3_TESTS=require` in a build with the test format: an end of the run.)
pub fn can_run(can_proxy: bool) -> Result<(), String> {
    let why = match () {
        () if !can_proxy => return Err("the fault proxy needs a plain http:// endpoint".into()),
        () if old_bin().is_none() => "MAGPIE_OLD_BIN names no server of format 14 (a release from 0.2.1 to 0.4.0)",
        () => return Ok(()),
    };
    if std::env::var("S3_TESTS").is_ok_and(|v| v == "require") {
        println!("{why} (S3_TESTS=require)");
        std::process::exit(1);
    }
    Err(why.into())
}

fn text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// A server of the old build, up and serving. `at`: `["--dir", ..]` of a writer, or `["--read-only", "--cache-dir", ..]`.
fn old_server(env: &Env, name: &str, prefix: &str, at: &[&str]) -> Res<Srv> {
    let bin = old_bin().ok_or("no old build")?;
    let mut srv = Srv::start_bin(env, &bin, env.endpoint.as_deref(), name, prefix, at, &[])?.served(name)?;
    srv.delete_records = old_delete_records(env)?;
    Ok(srv)
}

/// The log records of one delete in the older build: two since D699 (ANU-149), one in a release before it (0.2.1).
/// Its version text does not tell (this build says 0.2.1 too), so the server is asked, once in a run (ANU-153): a put
/// and a delete on a prefix of their own, a clean stop (it uploads its last commit), and the log record of the newest
/// manifest. Err: an answer that is neither 1 nor 2.
pub fn old_delete_records(env: &Env) -> Res<u64> {
    static ASKED: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    if let Some(n) = ASKED.get() {
        return Ok(*n);
    }
    let (p, bin) = ("old-delete-records", old_bin().ok_or("no old build")?);
    let w = Srv::start_bin(env, &bin, env.endpoint.as_deref(), p, p, &["--dir", &text(&env.dir(p)), "--durability", "os"], &[])?.served(p)?;
    send(w.port, &Op::Put { trace: 0, spans: vec![(0, "one span".into())] })?;
    send(w.port, &Op::Delete { trace: 0, records: 0 })?; // `records` is what this asks
    w.stop()?;
    let at = in_bucket(&*env.bucket(p)?)?.0;
    ensure!(at == 2 || at == 3, "the older build ({}) ends a put and a delete at log record {at}: a delete takes neither 1 nor 2 records", text(&bin));
    println!("the older build takes {} log record(s) for a delete", at - 1);
    Ok(*ASKED.get_or_init(|| at - 1))
}

fn old_writer(env: &Env, name: &str, prefix: &str, dir: &Path, more: &[&str]) -> Res<Srv> {
    old_server(env, name, prefix, &[&["--dir", &text(dir), "--durability", "os"], &WRITER[..], more].concat())
}

fn old_reader(env: &Env, name: &str, prefix: &str, more: &[&str]) -> Res<Srv> {
    old_server(env, name, prefix, &[&["--read-only", "--cache-dir", &text(&env.dir(&format!("{name}-cache"))), "--s3-refresh", "50ms"], more].concat())
}

/// The new server as a writer with `--upgrade auto`. It is not waited for.
fn new_auto(env: &Env, endpoint: Option<&str>, name: &str, prefix: &str, dir: &Path, more: &[&str], envs: &[(&str, &str)]) -> Res<Srv> {
    let dir = text(dir);
    let args = [&["--dir", &dir, "--durability", "os", "--upgrade", "auto"], &WRITER[..], more].concat();
    Srv::start_bin(env, Path::new(env!("CARGO_BIN_EXE_magpie-server")), endpoint, name, prefix, &args, envs)
}

/// Waits until the new server says that its upgrade runs: the HTTP port where it answers 503 meanwhile.
fn desk(srv: &mut Srv) -> Res<u16> {
    let mut port = 0;
    wait_for("the upgrade to start", 60, || {
        let out = srv.output();
        if let Some(p) = out.split_once("every request gets 503 (http://127.0.0.1:").and_then(|(_, t)| t.split(' ').next()?.parse().ok()) {
            port = p;
            return Ok(true);
        }
        match srv.child.try_wait() {
            Ok(Some(status)) => Err(format!("the server ended ({status}) before its upgrade: {out}")),
            _ => Ok(false),
        }
    })?;
    Ok(port)
}

/// Waits for the end of a server that must stop by itself with an error. Returns its output.
fn refused(mut srv: Srv) -> Res<String> {
    let mut code = None;
    wait_for("the server to refuse its start", 60, || {
        code = srv.child.try_wait().map_err(|e| e.to_string())?;
        ensure!(code.is_some() || srv.output().lines().find_map(common::ports).is_none(), "the server started: {}", srv.output());
        Ok(code.is_some())
    })?;
    ensure!(code.and_then(|c| c.code()) == Some(1), "the server ended with {code:?}: {}", srv.output());
    Ok(srv.output())
}

/// A file that holds the upgrade of a server before its step `step`, until it is deleted.
struct Hold(PathBuf, String);

impl Hold {
    fn at(env: &Env, step: u32) -> Res<Hold> {
        let f = env.dir(&format!("hold-{step}-{}", magpie_s3::now_ms()));
        std::fs::write(&f, b"").map_err(s)?;
        Ok(Hold(f.clone(), format!("{step}:{}", text(&f))))
    }
    fn env(&self) -> (&str, &str) {
        ("MAGPIE_UPGRADE_HOLD", &self.1)
    }
    fn go(self) -> Res<()> {
        std::fs::remove_file(&self.0).map_err(s)
    }
}

/// Every request that came through this proxy only read: no test object of the probe, no claim, no file, no delete. (The
/// probe deletes its object, so a look at the bucket after it does not show it.)
fn only_reads(proxy: &magpie_s3_fault::Proxy) -> Res<()> {
    let seen = proxy.seen();
    let wrote: Vec<String> = seen.iter().filter(|r| r.method != "GET" && r.method != "HEAD").map(|r| format!("{} {}", r.method, r.target)).collect();
    ensure!(!seen.is_empty() && wrote.is_empty(), "{} requests before the upgrade was done, and these write: {wrote:?}", seen.len());
    Ok(())
}

/// Every object of a store in the bucket but the short-lived ones of the start check: key, time, size.
fn objects(b: &Bucket) -> Res<BTreeMap<String, (i64, u64)>> {
    Ok(b.list("").map_err(s)?.into_iter().map(|o| (o.key, (o.modified_ms, o.size))).collect())
}

/// The newest manifest: (its number, the format of its store).
fn newest(b: &Bucket) -> Res<(u64, u32)> {
    let (m, _) = b.newest().map_err(s)?.ok_or("no manifest")?;
    Ok((m.n, m.number("the bucket").map_err(s)?))
}

/// A store in the bucket that the old build wrote: `writes` writes, the old writer stopped. Returns the writes.
fn old_store(env: &Env, prefix: &str, dir: &Path, seed: u64, writes: usize, text_bytes: usize) -> Res<(Vec<Op>, Writes)> {
    let w = old_writer(env, &format!("{prefix}-old"), prefix, dir, &[])?;
    let (mut made, mut ops) = (Writes::new(seed, text_bytes), Vec::new());
    more(&w, &mut made, &mut ops, writes)?;
    w.stop()?;
    Ok((ops, made))
}

/// A trace that is there with a score, a deleted one, and a word of the first one: the arguments of `answers`.
fn questions(ops: &[Op], st: &State) -> Res<(u64, u64, String)> {
    let live = *st.iter().find(|(_, t)| t.spans.len() > 1 && !t.scores.is_empty()).ok_or("no trace with a score")?.0;
    let gone = ops.iter().find_map(|o| if let Op::Delete { trace, .. } = o { Some(*trace) } else { None }).ok_or("no delete was made")?;
    Ok((live, gone, st[&live].spans[&0].split(' ').next().unwrap_or("").to_string()))
}

/// `n` more writes to `srv`, each counted by the rule of its build (`Srv::write`).
fn more(srv: &Srv, made: &mut Writes, ops: &mut Vec<Op>, n: usize) -> Res<()> {
    for _ in 0..n {
        ops.push(srv.write(made.next())?);
    }
    Ok(())
}

/// The whole way of a company: an old writer with a reader, the new build refused with no flag, the upgrade by itself.
/// While it runs nothing of the bucket changes and the old reader gives its answers. After it the new files are in the
/// bucket as one step: the old reader keeps its manifest and says why, a new reader answers as the writer.
pub fn of_a_writer_and_its_readers(env: &Env) -> Res<Value> {
    let (p, dir) = ("up", env.dir("up"));
    let proxy = env.proxy()?;
    let direct = env.bucket(p)?;
    let (mut ops, mut made) = old_store(env, p, &dir, 31, 160, 300)?;
    let st = state(&ops);
    let r = old_reader(env, "up-old-r", p, &[])?;
    check(&r, &st, usize::MAX, "the old reader")?;
    let (live, gone, word) = questions(&ops, &st)?;
    let before = answers(&r, live, gone, &word)?;
    let (bucket0, folder0) = (objects(&direct)?, tree(&dir));
    // The new build with no flag: refused, with the commands. A new reader: refused, with the order of the steps.
    let e = Srv::writer_at(env, Some(&proxy.endpoint()), "up-never", p, &dir, &WRITER).err().ok_or("the new build started on a store of the old format")?;
    ensure!(e.contains("needs an upgrade") && e.contains("magpie-server upgrade --dir") && e.contains("--upgrade auto") && e.contains("Nothing was changed"), "the refusal lacks a part: {e}");
    let cache = env.dir("up-new-r-early");
    let e = Srv::reader(env, "up-early", p, &cache, &[]).err().ok_or("a new reader opened a store of the old format")?;
    ensure!(e.contains("format version 14") && e.contains("Upgrade the writer first") && !cache.exists(), "the refusal of the reader: {e}");
    ensure!(objects(&direct)? == bucket0 && changes(&folder0, &tree(&dir)).is_empty(), "a refused start changed the bucket or the folder: {:?}", changes(&folder0, &tree(&dir)));
    // The upgrade, held before the check of the copy.
    let hold = Hold::at(env, 4)?;
    let mut n = new_auto(env, Some(&proxy.endpoint()), "up-new", p, &dir, &[], &[hold.env()])?;
    let port = desk(&mut n)?;
    only_reads(&proxy)?;
    let (code, v) = http(port, "POST", "/v1/count", Some(&json!({})))?;
    ensure!(code == 503 && v["error"].as_str().is_some_and(|e| e.starts_with("UPGRADE: the store is being upgraded")), "a query during the upgrade: {code} {v}");
    ensure!(n.output().contains("The read-only servers of the bucket go on with the old files."), "{}", n.output());
    ensure!(objects(&direct)? == bucket0, "the upgrade changed the bucket before it was done");
    ensure!(answers(&r, live, gone, &word)? == before, "the old reader answers differ during the upgrade");
    hold.go()?;
    let n = n.served("up-new")?;
    check(&n, &st, usize::MAX, "the new writer after the upgrade")?;
    more(&n, &mut made, &mut ops, 40)?;
    n.uploaded(records(&ops))?;
    ensure!(newest(&direct)?.1 == NEW, "the newest manifest has format {}", newest(&direct)?.1);
    // Every manifest is whole, and each is of one format: a reader never meets half a store.
    let (manifests, _, _) = bucket_is_whole(&direct, false)?;
    let formats: Vec<u32> = direct.manifests().map_err(s)?.iter().map(|(k, _)| direct.manifest(*k).map_err(s)?.number("the bucket").map_err(s)).collect::<Res<_>>()?;
    // What the first uploads after the upgrade sent. A relink (the normal build) keeps every file of the old store
    // under its name, so the new manifests name the OBJECTS of the old writer for them, and only what is new goes up.
    // A rebuild (the test format) makes every file new: no object is shared.
    let keys_of = |format: u32| -> Res<std::collections::BTreeSet<String>> {
        let mut keys = std::collections::BTreeSet::new();
        for (k, _) in direct.manifests().map_err(s)? {
            let m = direct.manifest(k).map_err(s)?;
            if m.number("the bucket").map_err(s)? == format {
                keys.extend(m.files.values().map(|f| f.key.clone()));
            }
        }
        Ok(keys)
    };
    let shared = keys_of(OLD)?.intersection(&keys_of(NEW)?).count();
    ensure!((shared > 0) == RELINK, "{shared} objects of the old store are named by a manifest of the new format (a relink shares them, a rebuild shares none)");
    ensure!(formats.windows(2).all(|w| w[0] <= w[1]) && formats.contains(&OLD), "the formats of the manifests in order: {formats:?}");
    // The old reader: its answers are those of before, and its status says why.
    wait_for("the old reader to look at the new manifest", 30, || Ok(r.storage()?["refused"].as_str().is_some_and(|w| w.contains(&format!("format version {NEW}")))))?;
    ensure!(answers(&r, live, gone, &word)? == before, "the old reader answers differ after the upgrade");
    wait_for("the line that says what to do next", 30, || Ok(n.output().contains("the upgraded store is in s3://")))?;
    ensure!(n.output().contains("still holds the store with format version 14") && n.output().contains("Now upgrade and restart the read-only servers"), "{}", n.output());
    // A new reader.
    let r2 = Srv::reader(env, "up-new-r", p, &env.dir("up-new-r"), &["--s3-refresh", "50ms"])?;
    wait_for("the new reader to show the newest manifest", 30, || Ok(r2.storage()?["walSeq"] == json!(records(&ops))))?;
    let st = state(&ops);
    check(&r2, &st, usize::MAX, "the new reader")?;
    let (live, gone, word) = questions(&ops, &st)?;
    ensure!(answers(&r2, live, gone, &word)? == answers(&n, live, gone, &word)?, "the new reader and the new writer answer differently");
    r.stop()?;
    r2.stop()?;
    n.stop()?;
    // The cleanup with a short grace time deletes the old files. An old reader that is still there answers from its
    // cache, or with an error: never with a wrong answer.
    let (p, dir) = ("up-gc", env.dir("up-gc"));
    let (ops, _) = old_store(env, p, &dir, 37, 120, 4000)?;
    let st = state(&ops);
    let r = old_reader(env, "up-gc-old-r", p, &["--cache-mb", "1", "--cache-block-kb", "16"])?;
    let args = ["--s3-gc-grace", "1s", "--s3-gc-interval", "200ms", "--s3-take-over"];
    let n = new_auto(env, env.endpoint.as_deref(), "up-gc-new", p, &dir, &args, &[])?.served("up-gc-new")?;
    wait_for("the cleanup to delete the old files", 60, || {
        Ok(n.storage()?["gc"]["deletedFiles"].as_u64() > Some(0) && env.bucket(p)?.list("manifest").map_err(s)?.len() <= 6)
    })?;
    let (mut right, mut errors) = (0, 0);
    for (t, want) in &st {
        let (code, v) = http(r.port, "GET", &format!("/v1/traces/{}", trace_id(*t)), None)?;
        let got: BTreeMap<u64, String> = v["spans"].as_array().into_iter().flatten().map(|s| (u64::from_str_radix(s["spanId"].as_str().unwrap_or("0"), 16).unwrap_or(0).wrapping_sub(1), s["input"].as_str().unwrap_or("").to_string())).collect();
        match code {
            500.. => errors += 1,
            _ if got == want.spans => right += 1,
            _ => return Err(format!("the old reader gave a wrong answer after the cleanup: trace {t}: {code}, {} spans of {}", got.len(), want.spans.len())),
        }
    }
    // After a rebuild every old object goes, and the old reader meets a deleted one. After a relink the new store
    // still names the old objects, so the old reader can go on right for as long as no merge replaces them: both are
    // fine, and a wrong answer (above) never is.
    ensure!(errors > 0 || RELINK, "the cleanup deleted nothing that the old reader needed: the test shows nothing ({right} right answers)");
    check(&n, &st, usize::MAX, "the new writer after the cleanup")?;
    n.stop()?;
    Ok(json!({"writes": ops.len(), "manifests": manifests, "formats": formats, "objectsSharedWithTheOldStore": shared, "oldReaderAfterTheCleanup": {"right": right, "errors": errors, "wrong": 0}}))
}

/// The full copy of a read-only server (`--copy-dir`) over an upgrade of the bucket. The old reader goes on with every
/// answer of its copy, also when the cleanup has deleted the old files. A reader of the new build on the same folder
/// cannot read that copy: it fills the folder again, because the bucket has all of it. A folder with writes stays.
pub fn and_the_copy_of_a_reader(env: &Env) -> Res<Value> {
    let (p, dir, copy) = ("up-copy", env.dir("up-copy"), env.dir("up-copy-copy"));
    let copy_dir = text(&copy);
    let (mut ops, mut made) = old_store(env, p, &dir, 41, 120, 2000)?;
    let st = state(&ops);
    let r = old_reader(env, "up-copy-old-r", p, &["--copy-dir", &copy_dir])?;
    wait_for("the copy of the old reader", 60, || Ok(r.storage()?["copy"]["answers"] == true))?;
    let args = ["--s3-gc-grace", "1s", "--s3-gc-interval", "200ms", "--s3-take-over"];
    let n = new_auto(env, env.endpoint.as_deref(), "up-copy-new", p, &dir, &args, &[])?.served("up-copy-new")?;
    wait_for("the cleanup to delete the old files", 60, || Ok(n.storage()?["gc"]["deletedFiles"].as_u64() > Some(0) && env.bucket(p)?.list("manifest").map_err(s)?.len() <= 6))?;
    wait_for("the old reader to look at the new manifest", 30, || Ok(r.storage()?["refused"].as_str().is_some_and(|w| w.contains(&format!("format version {NEW}")))))?;
    check(&r, &st, usize::MAX, "the copy of the old reader after the cleanup")?;
    ensure!(r.storage()?["copy"]["answers"] == true, "{}", r.storage()?["copy"]);
    r.stop()?;
    // A folder of the old format with a write of its own is no copy: it stays as it is.
    let own = env.dir("up-copy-own");
    let w = old_server(env, "up-copy-own", "up-copy-own", &["--dir", &text(&own), "--durability", "os"])?;
    send(w.port, &Op::Put { trace: 1, spans: vec![(0, "a store".into())] })?;
    w.stop()?;
    let was = tree(&own);
    let e = Srv::reader(env, "up-copy-own-r", p, &env.dir("up-copy-own-cache"), &["--s3-refresh", "50ms", "--copy-dir", &text(&own)]).err().ok_or("a store was taken as a copy")?;
    ensure!(e.contains("cannot keep a copy") && changes(&was, &tree(&own)).is_empty(), "{e}: {:?}", changes(&was, &tree(&own)));
    // The reader of the new build, on the copy of the old one.
    ensure!(folder_format(&copy) == Some(OLD), "the copy has format {:?}", folder_format(&copy));
    let r = Srv::reader(env, "up-copy-new-r", p, &env.dir("up-copy-new-cache"), &["--s3-refresh", "50ms", "--copy-dir", &copy_dir])?;
    more(&n, &mut made, &mut ops, 20)?;
    n.uploaded(records(&ops))?;
    wait_for("the copy of the new reader", 60, || {
        let s = r.storage()?;
        Ok(s["copy"]["answers"] == true && s["walSeq"] == json!(records(&ops)))
    })?;
    check(&r, &state(&ops), usize::MAX, "the copy of the new reader")?;
    ensure!(folder_format(&copy) == Some(NEW), "the copy has format {:?} after it", folder_format(&copy));
    let errors = r.storage()?["copy"]["errors"].clone();
    r.stop()?;
    n.stop()?;
    Ok(json!({"errorsOfTheNewReader": errors}))
}

/// An empty folder and a bucket that the old build wrote. With no flag: refused before the first byte, in the folder
/// and in the bucket. With `--upgrade auto`: the download is a store of the old format, its upgrade runs, and only then
/// the bucket changes. A kill in the middle of the upgrade: the next start knows the folder and goes on.
pub fn of_an_empty_folder(env: &Env) -> Res<Value> {
    let p = "down";
    let proxy = env.proxy()?;
    let (mut ops, mut made) = old_store(env, p, &env.dir("down-old"), 41, 120, 300)?;
    let (direct, d) = (env.bucket(p)?, env.dir("down"));
    let before = objects(&direct)?;
    let e = Srv::writer_at(env, Some(&proxy.endpoint()), "down-never", p, &d, &[&WRITER[..], &["--s3-take-over"]].concat()).err().ok_or("the new build took a store of the old format with no flag")?;
    ensure!(e.contains("format version 14") && e.contains("--upgrade auto") && e.contains("Nothing was changed"), "the refusal lacks a part: {e}");
    let names: Vec<String> = tree(&d).keys().map(|k| text(k)).filter(|n| !n.ends_with(".lock")).collect();
    ensure!(names.is_empty() && objects(&direct)? == before, "a refused start made {names:?} or changed the bucket");
    only_reads(&proxy)?;
    // The download, held at the start of its upgrade. (A lease of 4 s: the old writer is gone, the flag saves the wait.)
    let hold = Hold::at(env, 3)?;
    let mut n = new_auto(env, env.endpoint.as_deref(), "down-1", p, &d, &["--s3-take-over"], &[hold.env()])?;
    desk(&mut n)?;
    let record: Value = serde_json::from_slice(&std::fs::read(d.join("store.json")).map_err(s)?).map_err(s)?;
    ensure!(record["compat"] == json!(OLD) && !d.join("s3-restoring").exists(), "the download has the record {record}");
    ensure!(direct.manifests().map_err(s)?.len() == before.keys().filter(|k| k.starts_with("manifest/")).count(), "a manifest was made before the upgrade was done");
    ensure!(n.output().contains("was empty: the store is downloaded from"), "{}", n.output());
    n.kill();
    hold.go()?;
    // With no flag now: the folder holds a store that needs an upgrade.
    let e = Srv::writer(env, "down-2", p, &d, &[&WRITER[..], &["--s3-take-over"]].concat()).err().ok_or("started with no flag")?;
    ensure!(e.contains("needs an upgrade"), "{e}");
    let n = new_auto(env, env.endpoint.as_deref(), "down-3", p, &d, &["--s3-take-over"], &[])?.served("down-3")?;
    check(&n, &state(&ops), usize::MAX, "the new writer on a download")?;
    more(&n, &mut made, &mut ops, 20)?;
    n.uploaded(records(&ops))?;
    ensure!(newest(&direct)?.1 == NEW, "the newest manifest is not of the new format");
    n.stop()?;
    // The folder is the writer's own from now on: no flag, no lease.
    let n = Srv::writer(env, "down-4", p, &d, &WRITER)?;
    check(&n, &state(&ops), usize::MAX, "the next start")?;
    n.stop()?;
    Ok(json!({"writes": ops.len()}))
}

/// A store of the older format with `--s3-ack bucket`: its log in the bucket holds answered writes that no manifest has.
/// The upgrade takes them along, on the folder of the writer and on an empty one. A stop after the download and before
/// the upgrade: the folder alone is refused, because it lacks them.
pub fn of_a_store_with_a_log_in_the_bucket(env: &Env) -> Res<Value> {
    let help = Command::new(old_bin().ok_or("no old build")?).arg("--help").output().map_err(s)?;
    if !String::from_utf8_lossy(&[help.stdout, help.stderr].concat()).contains("--s3-ack") {
        return Ok(json!({"notTested": "the older build has no --s3-ack: no store of it has a log in the bucket"}));
    }
    let ack = ["--s3-take-over", "--s3-ack", "bucket", "--s3-upload-interval", "1h", "--s3-lease", "4h"];
    let mut writes = 0;
    for own in [true, false] {
        let p = if own { "up-log-own" } else { "up-log-empty" };
        let (b, dir, other) = (env.bucket(p)?, env.dir(p), env.dir(&format!("{p}-other")));
        let mut made = Writes::new(61, 200);
        let old = old_writer(env, &format!("{p}-old"), p, &dir, &ack)?;
        let mut ops = Vec::new();
        ack::in_the_log_alone(&old, &b, &mut made, &mut ops, 5)?;
        old.kill();
        let d = if own { &dir } else { &other };
        if !own {
            let hold = Hold::at(env, 3)?;
            let mut n = new_auto(env, env.endpoint.as_deref(), &format!("{p}-held"), p, d, &ack, &[hold.env()])?;
            desk(&mut n)?;
            n.kill();
            hold.go()?;
            let (code, why) = ack::refused(env, Path::new(env!("CARGO_BIN_EXE_magpie-server")), &["--dir", &text(d), "--upgrade", "auto"])?;
            ensure!(code != 0 && why.contains("can hold answered writes that this folder lacks"), "the download with no bucket: {code} {why}");
        }
        let n = new_auto(env, env.endpoint.as_deref(), &format!("{p}-new"), p, d, &ack, &[])?.served(p)?;
        check(&n, &state(&ops), 10, "after the upgrade")?;
        if own {
            wait_for("the upgraded store to be in the bucket", 30, || Ok(newest(&b)?.1 == NEW))?;
        } // else: killed at once, so the last start may find a manifest of the older format under a log of both builds
        ops.push(n.write(made.new_trace())?);
        n.kill();
        let n = new_auto(env, env.endpoint.as_deref(), &format!("{p}-last"), p, &env.dir(&format!("{p}-last")), &ack, &[])?.served(p)?;
        check(&n, &state(&ops), 10, "a new folder after the upgrade")?;
        writes += ops.len();
    }
    Ok(json!({"writes": writes}))
}

/// `magpie-server upgrade` of this build with these arguments: (exit code 0, stderr).
fn command(args: &[&str]) -> Res<(bool, String)> {
    let out = Command::new(env!("CARGO_BIN_EXE_magpie-server")).arg("upgrade").args(args).output().map_err(s)?;
    Ok((out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned()))
}

/// The command on the folder of a writer (point 4 of the last review), and the way back. The bucket does not change
/// by the command; an old server is then refused before it changes anything; the new server uploads the new files. After
/// an undo the old server takes the folder with a new prefix, and has every write of before the upgrade.
pub fn by_the_command_and_back(env: &Env) -> Res<Value> {
    let (p, dir) = ("cmd", env.dir("cmd"));
    let (ops, _) = old_store(env, p, &dir, 43, 120, 300)?;
    let st = state(&ops);
    let direct = env.bucket(p)?;
    let before = objects(&direct)?;
    let d = text(&dir);
    let (ok, said) = command(&["--dir", &d])?;
    ensure!(ok && said.contains("upgraded:") && said.contains("The store is also in a bucket") && said.contains("start that server of this build now"), "the command on the folder of a writer: {said}");
    ensure!(objects(&direct)? == before, "the command changed the bucket");
    // The old build, after a local upgrade with no upload.
    let folder = tree(&dir);
    let e = old_writer(env, "cmd-old-2", p, &dir, &[]).err().ok_or("the old build took the upgraded folder")?;
    ensure!(e.contains(&format!("format version {NEW}")) || e.contains("this build cannot read it"), "the refusal of the old build: {e}");
    ensure!(objects(&direct)? == before && changes(&folder, &tree(&dir)).is_empty(), "the refused old build changed something");
    // The new build needs no flag: the store has its format.
    let n = Srv::writer(env, "cmd-new", p, &dir, &WRITER)?;
    check(&n, &st, usize::MAX, "the new writer")?;
    wait_for("the new files in the bucket", 60, || Ok(newest(&direct)?.1 == NEW))?;
    wait_for("the line that says what to do next", 30, || Ok(n.output().contains("the upgraded store is in s3://")))?;
    n.stop()?;
    // The way back. No write came after the upgrade.
    let (ok, said) = command(&["--undo", "--dir", &d])?;
    ensure!(ok && said.contains("No write was lost") && said.contains("Go back after an upgrade"), "the undo: {said}");
    let before = objects(&direct)?;
    let e = old_writer(env, "cmd-old-3", p, &dir, &[]).err().ok_or("the old build took a bucket of the new format")?;
    ensure!(e.contains(&format!("format version {NEW}")) && objects(&direct)? == before, "the old build on the old prefix: {e}");
    let w = old_writer(env, "cmd-old-4", "cmd-back", &dir, &[])?;
    check(&w, &st, usize::MAX, "the old writer after the undo")?;
    let r = old_reader(env, "cmd-old-r", "cmd-back", &[])?;
    check(&r, &st, usize::MAX, "an old reader of the new prefix")?;
    r.stop()?;
    w.stop()?;
    // And forward again, from that prefix.
    let n = new_auto(env, env.endpoint.as_deref(), "cmd-again", "cmd-back", &dir, &[], &[])?.served("cmd-again")?;
    check(&n, &st, usize::MAX, "the second upgrade")?;
    n.stop()?;
    Ok(json!({"writes": ops.len()}))
}

/// No lease is held while the upgrade runs (it is local). Another writer that takes the bucket in that time has it: the
/// upgraded folder is refused and nothing of it goes up, for the folder of the writer and for a fresh download.
pub fn while_another_writer_takes_the_bucket(env: &Env) -> Res<Value> {
    for (i, empty) in [false, true].into_iter().enumerate() {
        let p = format!("race-{i}");
        let old = env.dir(&format!("{p}-old"));
        let (mut ops, mut made) = old_store(env, &p, &old, 47, 60, 300)?;
        let direct = env.bucket(&p)?;
        let dir = if empty { env.dir(&format!("{p}-new")) } else { old };
        let hold = Hold::at(env, 4)?;
        let mut n = new_auto(env, env.endpoint.as_deref(), &format!("{p}-n"), &p, &dir, &["--s3-take-over"], &[hold.env()])?;
        desk(&mut n)?;
        // The other writer, of the old build.
        let w = old_writer(env, &format!("{p}-w2"), &p, &env.dir(&format!("{p}-w2")), &["--s3-take-over"])?;
        more(&w, &mut made, &mut ops, 10)?;
        w.uploaded(records(&ops))?;
        let ids: BTreeSet<String> = direct.manifests().map_err(s)?.iter().map(|(k, _)| Ok(direct.manifest(*k).map_err(s)?.writer_id)).collect::<Res<_>>()?;
        hold.go()?;
        let e = refused(n)?;
        ensure!(e.contains("another writer (epoch") && e.contains(if empty { "the folder holds only what the bucket had" } else { "cannot catch up: the folder and the bucket do not both have the format" }), "empty {empty}: {e}");
        let now: BTreeSet<String> = direct.manifests().map_err(s)?.iter().map(|(k, _)| Ok(direct.manifest(*k).map_err(s)?.writer_id)).collect::<Res<_>>()?;
        ensure!(now == ids, "empty {empty}: the refused writer made a manifest");
        ensure!(w.storage()?["fenced"].is_null(), "empty {empty}: the other writer was fenced");
        check(&w, &state(&ops), usize::MAX, "the writer that has the bucket")?;
        w.stop()?;
        if empty {
            // The way on that the message gives: without the folder, and with the other writer stopped.
            std::fs::remove_dir_all(&dir).map_err(s)?;
            let n = new_auto(env, env.endpoint.as_deref(), &format!("{p}-n2"), &p, &dir, &["--s3-take-over"], &[])?.served("again")?;
            check(&n, &state(&ops), usize::MAX, "the start that the message names")?;
            n.stop()?;
        }
    }
    Ok(json!({"races": 2}))
}

/// The answer to the claim, or to the first manifest of the new files, is lost. The writer finds out what is in the
/// bucket and goes on; what it reports as uploaded is there.
pub fn and_a_lost_answer(env: &Env) -> Res<Value> {
    let proxy = env.proxy()?;
    for (i, skip) in [0, 1].into_iter().enumerate() {
        for (j, fault) in [Fault::Lose, Fault::done_then_internal_error()].into_iter().enumerate() {
            let (p, dir) = (format!("lost-up-{i}{j}"), env.dir(&format!("lost-up-{i}{j}")));
            let (mut ops, mut made) = old_store(env, &p, &dir, 53, 40, 300)?;
            let direct = env.bucket(&p)?;
            let n0 = newest(&direct)?.0;
            let rule = proxy.add(Rule::on("PUT", MANIFEST, fault).skip(skip).times(1));
            let n = new_auto(env, Some(&proxy.endpoint()), &format!("{p}-n"), &p, &dir, &[], &[])?.served(&p)?;
            fired(&proxy, rule, "the manifest whose answer is lost")?;
            wait_for("the new files in the bucket", 60, || Ok(newest(&direct)?.1 == NEW))?;
            more(&n, &mut made, &mut ops, 5)?;
            n.uploaded(records(&ops))?;
            ensure!(in_bucket(&direct)?.0 == records(&ops) && n.storage()?["fenced"].is_null(), "{p}: the report and the bucket differ: {}", n.storage()?);
            ensure!(direct.manifest(n0 + 1).map_err(s)?.number(&p).map_err(s)? == OLD, "{p}: the claim is not the old store");
            bucket_is_whole(&direct, false)?;
            check(&n, &state(&ops), usize::MAX, &p)?;
            n.stop()?;
            proxy.clear();
        }
    }
    Ok(json!({"lostAnswers": 4}))
}

/// The format of the store in a folder, from its record. None: no record.
fn folder_format(dir: &Path) -> Option<u32> {
    serde_json::from_slice::<Value>(&std::fs::read(dir.join("store.json")).ok()?).ok()?["compat"].as_u64().map(|n| n as u32)
}

/// A kill after each step of the upgrade, for the folder of a writer and for an empty one. The bucket is as it was; an
/// old server still takes the folder before the publish; the next start of the new one has every write.
pub fn killed_after_each_step(env: &Env) -> Res<Value> {
    let (mut kills, mut back) = (0, 0);
    for empty in [false, true] {
        for step in 1..40 {
            let p = format!("step-{empty}-{step}");
            let old = env.dir(&format!("{p}-old"));
            let (ops, _) = old_store(env, &p, &old, 59 + step, 12, 200)?;
            let st = state(&ops);
            let direct = env.bucket(&p)?;
            let dir = if empty { env.dir(&format!("{p}-new")) } else { old };
            let before: Vec<u64> = direct.manifests().map_err(s)?.iter().map(|m| m.0).collect();
            let mut n = new_auto(env, env.endpoint.as_deref(), &format!("{p}-k"), &p, &dir, &["--s3-take-over"], &[("MAGPIE_UPGRADE_ABORT_AT_STEP", &step.to_string())])?;
            let mut ended = None;
            wait_for("the kill, or the start", 60, || {
                ended = n.child.try_wait().map_err(s)?;
                Ok(ended.is_some() || n.output().lines().any(|l| common::ports(l).is_some()))
            })?;
            if ended.is_none() {
                ensure!(step > 13, "the upgrade has only {step} steps");
                n.served(&p)?.stop()?;
                break;
            }
            kills += 1;
            ensure!(direct.manifests().map_err(s)?.iter().map(|m| m.0).collect::<Vec<_>>() == before, "{p}: the bucket changed before the upgrade was done");
            if folder_format(&dir) == Some(OLD) && !empty {
                // Before the publish the way back is free: the old server starts, and is the writer again.
                let w = old_writer(env, &format!("{p}-back"), &p, &dir, &[])?;
                check(&w, &st, usize::MAX, &format!("{p}: the old server after the kill"))?;
                w.stop()?;
                back += 1;
            }
            let n = new_auto(env, env.endpoint.as_deref(), &format!("{p}-n"), &p, &dir, &["--s3-take-over"], &[])?.served(&p)?;
            check(&n, &st, usize::MAX, &p)?;
            wait_for("the new files in the bucket", 60, || Ok(newest(&direct)?.1 == NEW))?;
            bucket_is_whole(&direct, false)?;
            n.stop()?;
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
    ensure!(kills >= 26 && back >= 10, "{kills} kills, {back} starts of the old server after one");
    Ok(json!({"kills": kills, "startsOfTheOldServerAfterAKill": back}))
}

/// SIGKILL at a random moment of the start with `--upgrade auto`: in the download, the upgrade, the claim, the first
/// upload (the proxy makes the bucket slow, so each part is hit). An old reader asks all the time: its answer is the
/// old store, whole, or an error. Then the next start has every write, and every manifest in the bucket is whole.
pub fn killed_at_any_moment(env: &Env) -> Res<Value> {
    let kills: u64 = std::env::var("S3_UPGRADE_KILLS").ok().and_then(|v| v.parse().ok()).unwrap_or(40);
    let proxy = env.proxy()?;
    let mut rng = Rng(0x51_7CC1_B727_2202);
    let mut hit: BTreeMap<&str, u64> = BTreeMap::new();
    let mut asked = 0;
    for k in 0..kills {
        let empty = k % 2 == 1;
        let p = format!("any-{k}");
        let old = env.dir(&format!("{p}-old"));
        let (mut ops, mut made) = old_store(env, &p, &old, 61 + k, 30, 300)?;
        let st = state(&ops);
        let direct = env.bucket(&p)?;
        let (n0, _) = newest(&direct)?;
        let dir = if empty { env.dir(&format!("{p}-new")) } else { old.clone() };
        let r = old_reader(env, &format!("{p}-r"), &p, &[])?;
        let want = count_of(&r, json!({}))?;
        proxy.add(Rule::on("PUT", "", Fault::Delay(Duration::from_millis(40))));
        proxy.add(Rule::on("GET", "/seg/", Fault::Delay(Duration::from_millis(5))));
        let n = new_auto(env, Some(&proxy.endpoint()), &format!("{p}-k"), &p, &dir, &["--s3-take-over"], &[])?;
        // Until a random moment: half of them in the first 250 ms, where the download and the upgrade are.
        let most = if rng.below(2) == 0 { 250 } else { 700 };
        let end = Instant::now() + Duration::from_millis(5 + rng.below(most));
        while Instant::now() < end {
            if let Ok(got) = count_of(&r, json!({})) {
                ensure!(got == want, "{p}: the old reader counts {got} spans, the old store has {want}");
                asked += 1;
            }
        }
        n.kill();
        proxy.clear();
        pause(50); // a PUT that the dead server had sent can still arrive
        let (n1, format) = newest(&direct)?;
        *hit.entry(match (folder_format(&dir), n1 > n0, format) {
            (_, _, NEW) => "after the first upload",
            (_, true, _) => "between the claim and the first upload",
            (Some(NEW), false, _) => "between the switch to the new files and the claim",
            (Some(_), false, _) => "in the upgrade",
            (None, false, _) => "before the store was in the folder",
        })
        .or_default() += 1;
        bucket_is_whole(&direct, false)?;
        check(&r, &st, usize::MAX, &format!("{p}: the old reader after the kill"))?;
        let n = new_auto(env, env.endpoint.as_deref(), &format!("{p}-n"), &p, &dir, &["--s3-take-over"], &[])?.served(&p)?;
        check(&n, &st, usize::MAX, &format!("{p}: the start after the kill"))?;
        more(&n, &mut made, &mut ops, 3)?;
        n.uploaded(records(&ops))?;
        ensure!(newest(&direct)?.1 == NEW, "{p}: the newest manifest is not of the new format");
        bucket_is_whole(&direct, false)?;
        check(&n, &state(&ops), usize::MAX, &format!("{p}: after more writes"))?;
        r.stop()?;
        n.stop()?;
        for d in [&dir, &old] {
            let _ = std::fs::remove_dir_all(d);
        }
    }
    ensure!(kills < 100 || hit.len() == 5, "some part of the start was never hit: {hit:?}");
    Ok(json!({"kills": kills, "hit": hit, "answersOfTheOldReader": asked, "wrongStores": 0}))
}

/// A long upload (after an upgrade the whole store goes up again) keeps the lease of its writer: another writer cannot
/// take the bucket in the middle of it. (In every build: the files go up slowly here.)
///
/// The lease is 6 s, so a renewal may come 3 s late: this test runs with others at the same time (`MOSTLY_WAITING`). With a
/// lease of 2 s a renewal may come only 1 s late, whatever the writer does.
pub fn a_long_upload_keeps_the_lease(env: &Env) -> Res<Value> {
    let p = "long-upload";
    let proxy = env.proxy()?;
    let args = ["--s3-upload-interval", "100ms", "--s3-lease", "6s"];
    let w = Srv::writer_at(env, Some(&proxy.endpoint()), "long-w", p, &env.dir("long-w"), &args)?;
    let mut writes = Writes::new(67, 200);
    let mut ops = fill(&w, &mut writes, 5)?;
    w.uploaded(records(&ops))?;
    let n0 = w.storage()?["manifest"].as_u64().unwrap_or(0);
    let slow = proxy.add(Rule::on("PUT", "/seg/", Fault::Delay(Duration::from_secs(8 * scale()))));
    ops.extend(fill(&w, &mut writes, 1)?);
    wait_for("the upload to start", 30, || Ok(proxy.fired(slow) > 0))?;
    pause(8000); // longer than the lease
    let e = Srv::writer(env, "long-w2", p, &env.dir("long-w2"), &args).err().ok_or_else(|| taken("another writer took the store in the middle of an upload", &w, env, p))?;
    ensure!(e.contains("another writer may hold"), "{e}");
    let renewed = w.storage()?["manifest"].as_u64().unwrap_or(0) - n0;
    ensure!(renewed > 0, "no manifest kept the lease during the upload");
    w.uploaded(records(&ops))?;
    ensure!(w.storage()?["fenced"].is_null(), "the writer lost the store: {}", w.storage()?);
    check(&w, &state(&ops), usize::MAX, "the writer after the long upload")?;
    w.stop()?;
    Ok(json!({"writes": ops.len(), "manifestsDuringTheUpload": renewed}))
}

/// F227, with a lease of 10 s for the 60 s of a real server. A long upload begins when the newest manifest is 4 s old, and the
/// one renewal in it comes 1.9 s late. 0.4.0 counted half a lease from the begin of the upload: no manifest came before
/// 10.9 s, and a second writer took the store of this one. Now one is due at 5 s.
pub fn an_upload_that_begins_late_keeps_the_lease(env: &Env) -> Res<Value> {
    let p = "late-upload";
    let proxy = env.proxy()?;
    let args = ["--s3-upload-interval", "100ms", "--s3-lease", "10s"];
    let w = Srv::writer_at(env, Some(&proxy.endpoint()), "late-w", p, &env.dir("late-w"), &args)?;
    let mut writes = Writes::new(69, 200);
    let mut ops = fill(&w, &mut writes, 5)?;
    w.uploaded(records(&ops))?;
    pause(1000); // no other manifest of these writes comes after this
    let b = env.bucket(p)?;
    let first = b.newest().map_err(s)?.ok_or("no manifest")?.1;
    // Waits until the manifest of the last upload is `ms` old.
    let until = |ms: u64| {
        let old = magpie_s3::now_ms().saturating_sub(first).max(0) as u64;
        std::thread::sleep(Duration::from_millis((ms * scale()).saturating_sub(old)));
    };
    until(4000);
    let slow = proxy.add(Rule::on("PUT", "/seg/", Fault::Delay(Duration::from_secs(60 * scale()))));
    let late = proxy.add(Rule::on("PUT", "/manifest/", Fault::Delay(Duration::from_millis(1900 * scale()))).times(1));
    ops.extend(fill(&w, &mut writes, 1)?);
    until(10_100);
    ensure!(proxy.fired(slow) > 0 && proxy.fired(late) > 0, "no upload, or no renewal in it: this run tests nothing");
    let e = Srv::writer(env, "late-w2", p, &env.dir("late-w2"), &args).err().ok_or_else(|| taken("another writer took the store in the middle of an upload that began late", &w, env, p))?;
    ensure!(e.contains("another writer may hold"), "{e}");
    proxy.remove(slow);
    w.uploaded(records(&ops))?;
    ensure!(w.storage()?["fenced"].is_null(), "the writer lost the store: {}", w.storage()?);
    check(&w, &state(&ops), usize::MAX, "the writer after the late upload")?;
    w.stop()?;
    Ok(json!({"writes": ops.len()}))
}

/// Why a second writer could start: what the first one says, and when each manifest came to the bucket.
fn taken(what: &str, w: &Srv, env: &Env, p: &str) -> String {
    let manifests = env.bucket(p).and_then(|b| b.list("manifest").map_err(s)).map(|l| l.into_iter().map(|o| (o.key, o.modified_ms)).collect::<Vec<_>>());
    format!("{what}: {:?}, manifests {manifests:?}", w.storage())
}

/// The bucket takes manifests and refuses files (a policy, a service that says no): every upload fails at once and is tried
/// again. The writer is alive and answers writes, so it keeps its lease: another writer cannot take the store.
pub fn uploads_that_fail_keep_the_lease(env: &Env) -> Res<Value> {
    let p = "failing-upload";
    let proxy = env.proxy()?;
    let args = ["--s3-upload-interval", "100ms", "--s3-lease", "6s"];
    let w = Srv::writer_at(env, Some(&proxy.endpoint()), "failing-w", p, &env.dir("failing-w"), &args)?;
    let mut writes = Writes::new(68, 200);
    let mut ops = fill(&w, &mut writes, 5)?;
    w.uploaded(records(&ops))?;
    let n0 = w.storage()?["manifest"].as_u64().unwrap_or(0);
    let no = proxy.add(Rule::on("PUT", "/seg/", Fault::Refuse { status: 403, body: magpie_s3_fault::aws_error("AccessDenied", "Access Denied") }));
    ops.extend(fill(&w, &mut writes, 1)?);
    wait_for("the upload to fail", 30, || Ok(w.storage()?["lastError"].is_string()))?;
    pause(8000); // longer than the lease
    let e = Srv::writer(env, "failing-w2", p, &env.dir("failing-w2"), &args).err().ok_or_else(|| taken("another writer took the store of a writer that is alive", &w, env, p))?;
    ensure!(e.contains("another writer may hold"), "{e}");
    let renewed = w.storage()?["manifest"].as_u64().unwrap_or(0) - n0;
    ensure!(renewed > 0, "no manifest kept the lease while the uploads failed");
    let tries = proxy.fired(no);
    proxy.remove(no);
    w.uploaded(records(&ops))?;
    ensure!(w.storage()?["fenced"].is_null(), "the writer lost the store: {}", w.storage()?);
    check(&w, &state(&ops), usize::MAX, "the writer after the uploads work again")?;
    w.stop()?;
    Ok(json!({"writes": ops.len(), "filesRefused": tries, "manifestsWhileTheUploadsFailed": renewed}))
}
