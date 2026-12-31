//! `magpie-server upgrade` (ANU-118, gate C; docs/DESIGN-UPGRADE.md B8, B10, B14): the upgrade in place of a store
//! of an older file format, or of every store of a tenants folder, to the format of this build. The work itself is
//! the engine's (`magpiedb::upgrade`).
//!
//! As `backup`, it reads and changes the folder, not the API: it runs where the files of the store are, as a user
//! who can write them, and needs no API key.
//!
//! Every answer has two parts. On stderr: one line first, in plain words, that says what happened and what to do
//! now (a person reads it at night). On stdout: one JSON object with the numbers (a script reads it). While the
//! upgrade runs, a person at a terminal sees how far it is in a line that goes away at the end (`Run`).

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use magpiedb::upgrade::{UpgradeCheck, UpgradeProgress, UpgradeReport};
use magpiedb::{Durability, Options};
use serde_json::{json, Value};

pub const USAGE: &str = "usage: magpie-server upgrade --check    (--dir <store directory> | --tenants-dir <directory> [--tenant <id>])
   or: magpie-server upgrade            (--dir <store directory> | --tenants-dir <directory> [--tenant <id>])
   or: magpie-server upgrade --finalize (--dir <store directory> | --tenants-dir <directory> [--tenant <id>])
   or: magpie-server upgrade --undo [--lose-writes] (--dir ... | --tenants-dir ... [--tenant <id>])
The upgrade in place of a store that an older release of Magpie wrote, to the file format of this build. A server
of this build does not start on such a store: it names this command. Stop the server on the store first (the
upgrade takes the writer lock of the store, and is refused while a server holds it).
  --check       What the upgrade would do: the format numbers, the bytes of the store and of its write log, the
                room it needs and the room that is free, an old copy or a leftover of an earlier upgrade. It only
                reads: no lock, no file, also while a server runs on the store.
  (no flag)     The upgrade. Every span and score is read and written again into a new folder inside the store
                folder (gen-<number>), then the store moves to it in one step. Until that step the store is as it
                was: a failure, Ctrl-C or a kill changes nothing (run the command again). After it the old files
                stay in the store folder as the old copy, and an older release of Magpie refuses the store. On a
                terminal a line shows how far it is. It works also as root: the new files get the owner of the
                store. The store of a server with --s3: the same command, with that server stopped; the server
                uploads the new files at its next start.
  --finalize    Removes the old copy. Do it when you are sure: after it there is no way back but your own backup.
  --undo        Goes back to the old copy and removes the new files. Writes that the store took after the upgrade
                are lost: the command counts them and refuses when there is one, unless --lose-writes.
The first line on stderr says what happened and what to do now. The JSON on stdout has the numbers.
Exit 0: done (--check: the check ran); 1: a store failed, and the line says where it is now (with --tenants-dir the
other tenants are done; \"failed\" names the ones that are not); 2: wrong flags.
  [--dir <store directory>]   the store (default: the default store of magpie-server, as without --dir)
  --tenants-dir <directory>   every tenant, one after another. A tenant that fails does not stop the others
  [--tenant <id>]             with --tenants-dir: that tenant only
  [--min-free-mb N]           the free space that the store keeps on its volume (give the --min-free-mb of the
                              server; default: 5% of the volume, at least 16 MiB, at most 1 GiB). The upgrade
                              asks for room before it writes the first byte: 2 times the files of the store, 3
                              times its write log, and this reserve
  [--pieces on|off]           taken as the server's flag, and changes nothing here. A store that ever had pieces is
                              written with pieces again, also with off, and may share other texts than before. A
                              store that never had them gets none
  [--durability disk|os]      how the upgrade flushes what it applies from the write log (default disk, as the server)";

/// What to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Check,
    Upgrade,
    Finalize,
    Undo { lose_writes: bool },
}

/// Where.
#[derive(Debug)]
pub enum Target {
    Store(PathBuf),
    Tenants(PathBuf),
}

#[derive(Debug)]
pub struct Args {
    pub action: Action,
    pub target: Target,
    /// The options of the store: `min_free_bytes`, `pieces`, `durability`. (`pieces` is for the command line of a server
    /// that a person copies: an upgrade makes pieces when the store ever had them, whatever this says.)
    pub opts: Options,
}

/// The flags of `upgrade`. `default_store`: the store of the server with no `--dir`. Err: a message for a wrong
/// flag (`USAGE` for `--help`).
pub fn args(it: impl Iterator<Item = String>, default_store: Option<PathBuf>) -> Result<Args, String> {
    let mut it = it.peekable();
    let (mut dir, mut tenants, mut tenant) = (None::<PathBuf>, None::<PathBuf>, None::<String>);
    let (mut check, mut finalize, mut undo, mut lose) = (false, false, false, false);
    let mut opts = Options { durability: Durability::Disk, ..Options::default() };
    while let Some(arg) = it.next() {
        if arg == "--help" || arg == "-h" {
            return Err(USAGE.into());
        }
        let switch = |on: &mut bool| -> Result<(), String> {
            if std::mem::replace(on, true) {
                return Err(format!("upgrade: {arg} is given twice"));
            }
            Ok(())
        };
        match arg.as_str() {
            "--check" => switch(&mut check)?,
            "--finalize" => switch(&mut finalize)?,
            "--undo" => switch(&mut undo)?,
            "--lose-writes" => switch(&mut lose)?,
            _ => {
                let (flag, value) = match arg.split_once('=') {
                    Some((f, v)) if f.starts_with("--") => (f.to_owned(), v.to_owned()),
                    _ if arg == "--pieces" => (arg.clone(), crate::pieces_word(&mut it)),
                    _ => {
                        if !arg.starts_with("--") {
                            return Err(format!("upgrade: {arg:?} is not a flag"));
                        }
                        let v = it.next().ok_or_else(|| format!("upgrade: {arg} needs a value"))?;
                        (arg.clone(), v)
                    }
                };
                match flag.as_str() {
                    "--dir" => dir = Some(value.into()),
                    "--tenants-dir" => tenants = Some(value.into()),
                    "--tenant" => tenant = Some(value),
                    // As the server's flags (main.rs).
                    "--min-free-mb" => {
                        opts.min_free_bytes = Some(value.parse::<u64>().ok().filter(|m| *m < 1 << 40).ok_or("upgrade: --min-free-mb needs a whole number of megabytes (0: no reserve)")? << 20)
                    }
                    "--pieces" => opts.pieces = crate::pieces(&value).map_err(|e| format!("upgrade: --pieces {value:?}: {e}"))?,
                    "--durability" => {
                        opts.durability = match value.as_str() {
                            "disk" => Durability::Disk,
                            "os" => Durability::Os,
                            _ => return Err("upgrade: --durability must be disk or os".into()),
                        }
                    }
                    _ => return Err(format!("upgrade: unknown flag {flag}")),
                }
            }
        }
    }
    let action = match (check, finalize, undo) {
        (false, false, false) => Action::Upgrade,
        (true, false, false) => Action::Check,
        (false, true, false) => Action::Finalize,
        (false, false, true) => Action::Undo { lose_writes: lose },
        _ => return Err("upgrade: give one of --check, --finalize and --undo (or none: the upgrade)".into()),
    };
    if lose && !undo {
        return Err("upgrade: --lose-writes is for --undo".into());
    }
    let target = match (dir, tenants, tenant) {
        (Some(d), None, None) => Target::Store(d),
        (None, Some(t), None) => Target::Tenants(t),
        (None, Some(t), Some(id)) => {
            crate::tenants::check_id(&id)?;
            Target::Store(t.join(id))
        }
        (None, None, None) => Target::Store(default_store.ok_or("upgrade: --dir or --tenants-dir is required: no home folder is known for the default store (HOME is not set)")?),
        (_, None, Some(_)) => return Err("upgrade: --tenant is for --tenants-dir".into()),
        _ => return Err("upgrade: give --dir <store directory>, or --tenants-dir <directory> (with --tenant <id> for one tenant)".into()),
    };
    Ok(Args { action, target, opts })
}

fn mb(bytes: u64) -> u64 {
    bytes.div_ceil(1 << 20)
}

fn round(s: f64) -> f64 {
    (s * 1000.0).round() / 1000.0
}

fn leftovers(c: &UpgradeCheck) -> Vec<String> {
    c.leftovers.iter().map(|p| p.display().to_string()).collect()
}

fn check_json(c: &UpgradeCheck) -> Value {
    json!({
        "action": "check", "from": c.from, "to": c.to, "needed": c.needed, "kind": c.kind, "generation": c.generation,
        "sourceBytes": c.source_bytes, "tailBytes": c.tail_bytes, "tailRecords": c.tail_records, "deletesByFilter": c.deletes_by_filter,
        "queriesChange": c.queries_change, "needBytes": c.need_bytes, "freeBytes": c.free_bytes, "enoughRoom": c.enough_room, "needBytesWithCopies": c.need_bytes_with_copies,
        "oldCopyBytes": c.old_copy_bytes, "oldCopySinceMs": c.old_copy_since_ms, "canUndo": c.can_undo, "leftovers": leftovers(c),
    })
}

fn report_json(action: &str, r: &UpgradeReport) -> Value {
    match action {
        "finalize" => json!({"action": action, "format": r.to, "generation": r.generation, "freedBytes": r.old_copy_bytes}),
        "undo" => json!({"action": action, "from": r.from, "to": r.to, "generation": r.generation, "writesLost": r.writes_lost, "removedBytes": r.old_copy_bytes}),
        _ => json!({
            "action": action, "from": r.from, "to": r.to, "kind": r.kind, "generation": r.generation, "spans": r.spans, "scores": r.scores, "traces": r.traces,
            "sourceBytes": r.source_bytes, "tailBytes": r.tail_bytes, "tailRecords": r.tail_records, "deletesByFilter": r.deletes_by_filter,
            "deletesNotRun": r.deletes_not_run, "walSeq": r.wal_seq, "oldCopyBytes": r.old_copy_bytes,
        }),
    }
}

/// The command for this store, for the lines that say what to do now.
fn cmd(flags: &str, dir: &Path) -> String {
    format!("`{}`", magpiedb::upgrade::command(flags, dir))
}

/// The plain line of a check: what the store is, and what to do now.
pub fn check_line(dir: &Path, c: &UpgradeCheck) -> String {
    let mut line = if c.needed {
        let room = match (c.need_bytes, c.free_bytes) {
            (Some(need), Some(free)) if c.enough_room => {
                // A relink on a volume that may make no hard link (`UpgradeCheck::need_bytes_with_copies`).
                let copies = c.need_bytes_with_copies.filter(|n| *n > free).map_or(String::new(), |n| format!(" if the volume makes hard links, as most do. Where it makes none, the upgrade copies the files and needs {} MB", mb(n)));
                format!("It needs {} MB free on the volume of the store, and {} MB are free: enough room{copies}.", mb(need), mb(free))
            }
            (Some(need), Some(free)) => format!("NOT ENOUGH ROOM: it needs {} MB free on the volume of the store, and {} MB are free. Free {} MB first.", mb(need), mb(free), mb(need - free)),
            _ => "The volume gives no numbers of free space: the room was not checked.".to_string(),
        };
        let next = if c.old_copy_bytes > 0 {
            let back = if c.can_undo { format!(" (or {})", cmd("--undo", dir)) } else { String::new() };
            format!("Now: the old copy of an earlier upgrade is still there ({} MB), and a store keeps one at most. Run {} first{back}.", mb(c.old_copy_bytes), cmd("--finalize", dir))
        } else if c.enough_room {
            format!("Now: stop the server on this store, then run {}.", cmd("", dir))
        } else {
            format!("Then: stop the server on this store, and run {}.", cmd("", dir))
        };
        let deletes = if c.queries_change && c.tail_records > 0 {
            " This upgrade changes what a query means: a delete by a filter, a user id, a session id or a list of trace ids that is still in the write log is not run (the answer of the upgrade counts them). Start the old server once and stop it cleanly to apply them first."
        } else {
            ""
        };
        format!(
            "needs an upgrade: {} has format version {}, and this build works with {} (a {}: {} MB of files, {} MB of write log with {} records to apply). {room} {next}{deletes} Nothing was changed.",
            dir.display(),
            c.from,
            c.to,
            c.kind,
            mb(c.source_bytes),
            mb(c.tail_bytes),
            c.tail_records
        )
    } else if c.old_copy_bytes > 0 && !c.can_undo {
        format!(
            "no upgrade needed: {} has format version {}, the format of this build. A finalize began to remove the old copy of its upgrade and did not end ({} MB are left; there is no undo any more): run {} again. Nothing was changed.",
            dir.display(),
            c.from,
            mb(c.old_copy_bytes),
            cmd("--finalize", dir)
        )
    } else if c.old_copy_bytes > 0 {
        format!(
            "no upgrade needed: {} has format version {}, the format of this build. The old copy of its upgrade is still there ({} MB): when you are sure, free it with {}; to go back, run {}. Nothing was changed.",
            dir.display(),
            c.from,
            mb(c.old_copy_bytes),
            cmd("--finalize", dir),
            cmd("--undo", dir)
        )
    } else {
        format!("no upgrade needed: {} has format version {}, the format of this build. Nothing to do. Nothing was changed.", dir.display(), c.from)
    };
    if !c.leftovers.is_empty() {
        line.push_str(&format!(
            " ALSO: {} holds a copy of text of the store from an upgrade that did not finish. The next upgrade, --finalize, --undo or start of a server of this build removes it. Before you go back to an older release, run {} (or delete that folder by hand).",
            leftovers(c).join(", "),
            cmd("--finalize", dir)
        ));
    }
    line
}

/// The plain line of a finished action.
fn done_line(action: Action, dir: &Path, r: &UpgradeReport) -> String {
    match action {
        Action::Upgrade if r.kind == "none" => format!("nothing to do: {} has format version {} already, the format of this build. Nothing was changed.", dir.display(), r.to),
        Action::Upgrade => {
            let not_run = if r.deletes_not_run > 0 {
                format!(" {} deletes of the write log were NOT run (this upgrade changes what a query means): send them again.", r.deletes_not_run)
            } else {
                String::new()
            };
            // A relink copies no span: the new store has the files of the old one under a second name.
            let (work, copy) = if r.kind == "relink" {
                ("are in the files of before, which were kept as they are", ", the same files on the disk under their old names: it takes no room of its own until the store writes them again")
            } else {
                ("of the old files were written again and checked against them", "")
            };
            format!(
                "upgraded: {} now has format version {} (it had {}): {} spans and {} scores {work}, then {} records of the write log were applied.{not_run} Now: start the server of this build. The old files are kept as the old copy ({} MB{copy}): when you are sure, free them with {}; to go back, run {}. An older release of Magpie now refuses this store.",
                dir.display(),
                r.to,
                r.from,
                r.spans,
                r.scores,
                r.tail_records,
                mb(r.old_copy_bytes),
                cmd("--finalize", dir),
                cmd("--undo", dir)
            )
        }
        Action::Finalize if r.old_copy_bytes == 0 => format!("nothing to do: {} has no old copy. Nothing was changed.", dir.display()),
        Action::Finalize => format!("finalized: the old copy of {} is removed ({} MB of files; a file that the store uses too, under its new name, frees no room). There is no undo any more. Nothing more to do.", dir.display(), mb(r.old_copy_bytes)),
        Action::Undo { .. } => format!(
            "undone: {} has format version {} again (the files as they were before the upgrade), and the new files are removed ({} MB). {} Now: start the release of Magpie that wrote the store.",
            dir.display(),
            r.to,
            mb(r.old_copy_bytes),
            if r.writes_lost > 0 { format!("{} writes that came after the upgrade are LOST.", r.writes_lost) } else { "No write was lost.".to_string() }
        ),
        Action::Check => String::new(),
    }
}

/// The plain line of a failure: the error of the engine says what it found; this says where the store is now. It
/// looks at the store for that (a finalize can stop in the middle, and so can the last step of an upgrade): what it
/// says must be true.
fn failed_line(action: Action, dir: &Path, e: &magpiedb::Error) -> String {
    let what = match action {
        Action::Check => "the check did not run",
        Action::Upgrade => "NOT upgraded",
        Action::Finalize => "NOT finalized",
        Action::Undo { .. } => "NOT undone",
    };
    let c = magpiedb::upgrade::check(dir, &Options::default()).ok();
    let now = match (action, c) {
        (Action::Check, _) => "Nothing was changed.".to_string(),
        (Action::Upgrade, Some(c)) if c.needed => "The store is as it was before the command: the release that wrote it still opens it. Fix the cause and run the command again.".into(),
        (Action::Upgrade, Some(c)) => format!("The store has format version {} now: the failure came after the store moved to its new files. Run {} to see what to do.", c.from, cmd("--check", dir)),
        (Action::Finalize, Some(c)) if c.old_copy_bytes > 0 && c.can_undo => "Nothing of the old copy was removed, and the store opens as before. Fix the cause and run the command again.".into(),
        (Action::Finalize, Some(c)) if c.old_copy_bytes > 0 => {
            format!("The store opens as before, but a part of the old copy is gone: there is no undo any more. {} MB are left: fix the cause and run the command again.", mb(c.old_copy_bytes))
        }
        (Action::Finalize, _) => "Fix the cause and run the command again.".into(),
        _ => format!("Run {} to see where the store is now.", cmd("--check", dir)),
    };
    format!("{what}: {}. {now}", crate::upgrading::why(e))
}

/// A run of the command, for `main`: Ctrl-C ends it (`stop`).
#[derive(Default)]
pub struct Run {
    /// The upgrade that runs now.
    now: Mutex<Arc<UpgradeProgress>>,
    stopped: AtomicBool,
}

impl Run {
    /// Ends the upgrade that runs: the store stays as it was. Tenants after it are not begun.
    pub fn stop(&self) {
        self.stopped.store(true, Relaxed);
        self.now.lock().unwrap_or_else(|e| e.into_inner()).stop();
    }

    /// One upgrade, with the old copy kept. A person at a terminal sees how far it is; a file or a script sees only
    /// the lines at the end.
    fn upgrade(&self, dir: &Path, opts: &Options) -> Result<UpgradeReport, magpiedb::Error> {
        let progress = Arc::new(UpgradeProgress::new());
        *self.now.lock().unwrap_or_else(|e| e.into_inner()) = progress.clone();
        if self.stopped.load(Relaxed) {
            progress.stop();
        }
        if !std::io::stderr().is_terminal() {
            return magpiedb::upgrade::run_with(dir, opts, true, &progress);
        }
        let (end, ended) = mpsc::channel::<()>();
        let started = Instant::now();
        std::thread::scope(|s| {
            let p = progress.clone();
            let _ = std::thread::Builder::new().name("magpie-upgrade-line".into()).spawn_scoped(s, move || {
                // The line is written over itself, and it is gone before the first line of the answer.
                let line = |text: &str| drop(write!(std::io::stderr(), "\r\x1b[2K{text}").and_then(|()| std::io::stderr().flush()));
                while let Err(mpsc::RecvTimeoutError::Timeout) = ended.recv_timeout(Duration::from_millis(500)) {
                    let stops = if p.stopped() { "stopping: " } else { "" };
                    line(&format!("{stops}{}, {} so far. Ctrl-C stops it and leaves the store as it was.", crate::upgrading::far(&p), crate::say::took(started.elapsed())));
                }
                line("");
            });
            let _end = end; // dropped here, also by a panic: the thread ends
            magpiedb::upgrade::run_with(dir, opts, true, &progress)
        })
    }
}

/// What the writer of a bucket must do after the command: the bucket still has the store as it was.
fn in_a_bucket(action: Action, dir: &Path) -> &'static str {
    if !dir.join("s3-writer.json").exists() {
        return "";
    }
    match action {
        Action::Upgrade => " The store is also in a bucket (a server with --s3 writes it there), and the bucket still has the old files: start that server of this build now, and it uploads the new files. Then update the read-only servers on the bucket: until then they go on with the old files and name this step.",
        Action::Undo { .. } => " The store is also in a bucket (a server with --s3 writes it there). If a server of the newer build already uploaded the new files, an older server refuses that bucket: see docs/S3.md, \"Go back after an upgrade\".",
        _ => "",
    }
}

/// One store. Ok: the JSON and the plain line. Err: the error.
fn one(action: Action, dir: &Path, opts: &Options, run: &Run) -> Result<(Value, String), magpiedb::Error> {
    // The cache folder of a read-only server on a bucket holds blocks of the bucket, not a store.
    if dir.join(magpie_s3::CACHE_NOTE).exists() && !dir.join("store.json").exists() {
        return Err(magpiedb::Error::Io(std::io::Error::other(format!("{}: the cache folder of a read-only server on a bucket (--cache-dir) is not a store", dir.display()))));
    }
    match action {
        Action::Check => {
            let c = magpiedb::upgrade::check(dir, opts)?;
            Ok((check_json(&c), check_line(dir, &c)))
        }
        Action::Upgrade => {
            let r = run.upgrade(dir, opts)?;
            Ok((report_json("upgrade", &r), done_line(action, dir, &r) + if r.kind == "none" { "" } else { in_a_bucket(action, dir) }))
        }
        Action::Finalize => {
            let r = magpiedb::upgrade::finalize(dir)?;
            Ok((report_json("finalize", &r), done_line(action, dir, &r)))
        }
        Action::Undo { lose_writes } => {
            let r = magpiedb::upgrade::undo(dir, lose_writes)?;
            Ok((report_json("undo", &r), done_line(action, dir, &r) + in_a_bucket(action, dir)))
        }
    }
}

/// What a run gives back: the plain lines for stderr (the first says what happened and what to do now), the JSON
/// for stdout, and whether every store was done.
pub struct Outcome {
    pub lines: Vec<String>,
    pub json: Option<Value>,
    pub ok: bool,
}

/// Runs the command.
pub fn run(a: &Args, how: &Run) -> Outcome {
    let started = Instant::now();
    match &a.target {
        Target::Store(dir) => match one(a.action, dir, &a.opts, how) {
            Ok((mut out, line)) => {
                out["dir"] = dir.display().to_string().into();
                out["seconds"] = round(started.elapsed().as_secs_f64()).into();
                Outcome { lines: vec![line], json: Some(out), ok: true }
            }
            Err(e) => Outcome { lines: vec![failed_line(a.action, dir, &e)], json: None, ok: false },
        },
        Target::Tenants(root) => tenants(a.action, root, &a.opts, started, how),
    }
}

/// Every tenant of `root`, one after another (never two at a time: one rebuild uses the disk and the memory of a
/// writer). A tenant that fails does not stop the others: the answer names it, and the run is not ok. The room is
/// asked for each tenant right before its build: the old copies of the tenants before it use the volume.
fn tenants(action: Action, root: &Path, opts: &Options, started: Instant, how: &Run) -> Outcome {
    if !root.is_dir() {
        return Outcome { lines: vec![format!("nothing was done: {}: no tenants folder. Nothing was changed.", root.display())], json: None, ok: false };
    }
    let mut ids: Vec<String> = match std::fs::read_dir(root) {
        Ok(list) => list.flatten().filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().into_string().ok()).filter(|id| crate::tenants::check_id(id).is_ok()).collect(),
        Err(e) => return Outcome { lines: vec![format!("nothing was done: {}: {e}. Nothing was changed.", root.display())], json: None, ok: false },
    };
    ids.sort();
    let (mut done, mut failed, mut no_store, mut lines) = (vec![], vec![], vec![], vec![]);
    // For `--check`: what the volume must hold when every tenant keeps its old copy.
    let (mut need_upgrade, mut old_copies, mut largest_need, mut free) = (0u64, 0u64, 0u64, None::<u64>);
    // Ctrl-C: the tenants that were not begun.
    let mut not_begun = Vec::<String>::new();
    for id in &ids {
        if how.stopped.load(Relaxed) {
            not_begun.push(id.clone());
            continue;
        }
        let dir = root.join(id);
        match one(action, &dir, opts, how) {
            Ok((mut out, line)) => {
                if action == Action::Check && out["needed"] == true {
                    need_upgrade += 1;
                    old_copies += out["sourceBytes"].as_u64().unwrap_or(0) + out["tailBytes"].as_u64().unwrap_or(0);
                    largest_need = largest_need.max(out["needBytes"].as_u64().unwrap_or(0));
                    free = out["freeBytes"].as_u64().or(free);
                }
                out["tenant"] = id.clone().into();
                done.push(out);
                lines.push(format!("tenant {id}: {line}"));
            }
            // A tenant folder with no store yet (an empty folder): nothing to do.
            Err(magpiedb::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound && e.to_string().starts_with("no store at") => no_store.push(id.clone()),
            Err(e) => {
                lines.push(format!("tenant {id}: {}", failed_line(action, &dir, &e)));
                failed.push(json!({"tenant": id, "error": e.to_string()}));
            }
        }
    }
    let name = match action {
        Action::Check => "check",
        Action::Upgrade => "upgrade",
        Action::Finalize => "finalize",
        Action::Undo { .. } => "undo",
    };
    let mut out = json!({
        "action": name, "tenantsDir": root.display().to_string(), "tenants": done, "failed": failed, "noStore": no_store,
        "seconds": round(started.elapsed().as_secs_f64()),
    });
    if !not_begun.is_empty() {
        out["notBegun"] = json!(not_begun);
    }
    let ok = failed.is_empty() && not_begun.is_empty();
    let all = ids.len() - no_store.len();
    let command = |flags| format!("`{}`", crate::tenants::command(root, flags, None));
    let first = match action {
        Action::Check => {
            // Every old copy at once, and the build of the last tenant on top.
            let need_all = old_copies.saturating_add(largest_need);
            out["needUpgrade"] = need_upgrade.into();
            out["oldCopiesBytes"] = old_copies.into();
            out["needBytesWithOldCopies"] = need_all.into();
            let room = match free {
                Some(free) if need_upgrade > 0 && free >= need_all => format!(" With every old copy kept, the volume needs {} MB free, and {} MB are free: enough room for all at once.", mb(need_all), mb(free)),
                Some(free) if need_upgrade > 0 => format!(
                    " With every old copy kept, the volume needs {} MB free, and {} MB are free: NOT enough for all at once. Upgrade and finalize tenant by tenant (`--tenant <id>`, then `--finalize --tenant <id>`), or free room.",
                    mb(need_all),
                    mb(free)
                ),
                _ => String::new(),
            };
            let next = if need_upgrade > 0 { format!(" Now: stop the server, then run {}.", command("")) } else { " Nothing to do.".to_string() };
            format!("checked {all} tenants of {}: {need_upgrade} need an upgrade, {} could not be read.{room}{next} Nothing was changed.", root.display(), failed.len())
        }
        _ if ok => format!(
            "done: {name} of {all} tenants of {}, none failed.{}",
            root.display(),
            if action == Action::Upgrade { format!(" Now: start the server of this build. When you are sure, free the old copies with {}.", command("--finalize")) } else { String::new() }
        ),
        _ => format!(
            "{} of {all} tenants FAILED ({name}){}. The line of each failed tenant below says where its store is now (and \"failed\" in the JSON why). Fix the cause and run the command again: it passes over the tenants that are done.",
            failed.len(),
            match not_begun.len() {
                0 => "; the others are done".to_string(),
                n => format!(", and {n} were not begun (the command was stopped); the others are done"),
            }
        ),
    };
    lines.insert(0, first);
    Outcome { lines, json: Some(out), ok }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(a: &[&str]) -> Result<Args, String> {
        args(a.iter().map(|s| s.to_string()), Some("/default".into()))
    }

    #[test]
    fn the_flags() {
        let a = parse(&[]).unwrap();
        assert!(matches!(a.target, Target::Store(ref d) if d == Path::new("/default")) && a.action == Action::Upgrade);
        assert_eq!(parse(&["--check", "--dir", "s"]).unwrap().action, Action::Check);
        assert_eq!(parse(&["--dir=s", "--finalize"]).unwrap().action, Action::Finalize);
        assert_eq!(parse(&["--undo", "--dir", "s"]).unwrap().action, Action::Undo { lose_writes: false });
        assert_eq!(parse(&["--undo", "--lose-writes", "--dir", "s"]).unwrap().action, Action::Undo { lose_writes: true });
        assert!(parse(&["--lose-writes", "--dir", "s"]).unwrap_err().contains("--lose-writes is for --undo"));
        assert!(parse(&["--check", "--undo", "--dir", "s"]).unwrap_err().contains("give one of"));
        assert!(parse(&["--check", "--check"]).unwrap_err().contains("twice"));
        let a = parse(&["--tenants-dir=t", "--tenant", "acme", "--min-free-mb", "5", "--pieces", "--durability", "os"]).unwrap();
        assert!(matches!(a.target, Target::Store(ref d) if d == Path::new("t/acme")));
        assert!(a.opts.min_free_bytes == Some(5 << 20) && a.opts.pieces && a.opts.durability == Durability::Os);
        let pieces = |a: &[&str]| parse(a).map(|a| a.opts.pieces);
        assert_eq!(pieces(&["--dir", "s"]), Ok(Options::default().pieces));
        for on in [["--dir=s", "--pieces"].as_slice(), &["--pieces", "--dir", "s"], &["--pieces", "on", "--dir=s"], &["--pieces=on", "--dir=s"], &["--pieces=true", "--dir=s"]] {
            assert_eq!(pieces(on), Ok(true), "{on:?}");
        }
        for off in [["--pieces", "off", "--dir=s"].as_slice(), &["--pieces=off", "--dir=s"], &["--pieces=false", "--dir=s"]] {
            assert_eq!(pieces(off), Ok(false), "{off:?}");
        }
        assert!(pieces(&["--pieces=no"]).unwrap_err().contains("must be on or off"));
        assert!(matches!(parse(&["--tenants-dir", "t"]).unwrap().target, Target::Tenants(_)));
        assert!(parse(&["--dir", "s", "--tenants-dir", "t"]).is_err());
        assert!(parse(&["--tenant", "acme"]).unwrap_err().contains("--tenant is for --tenants-dir"));
        assert!(parse(&["--tenants-dir", "t", "--tenant", "Acme"]).unwrap_err().contains("tenant id"));
        assert!(parse(&["--dir", "s", "--x", "1"]).unwrap_err().contains("unknown flag --x"));
        assert!(parse(&["--durability", "none"]).unwrap_err().contains("disk or os"));
        assert_eq!(parse(&["--help"]).err().unwrap(), USAGE);
        assert!(args(std::iter::empty(), None).unwrap_err().contains("no home folder"));
    }
}
