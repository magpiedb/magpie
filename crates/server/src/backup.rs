//! `magpie-server backup` (ANU-114; docs/PLAN.md D425 to D431): a copy of a store, or of every store of a
//! tenants folder, while a server runs on it and takes writes. The copy itself is the engine's
//! (`magpiedb::backup`): the last commit, from the files it opened; nothing in the store folder is changed.
//!
//! It reads the folder, not the API: it runs where the store's files are, with the rights of a user who can read
//! them (that user can read every trace already). So it needs no API key, and a key gives no way to make files on
//! the server's disk (D: D428).

use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{json, Value};

pub const USAGE: &str = "usage: magpie-server backup [--dir <store directory>] --to <new folder>
   or: magpie-server backup --tenants-dir <directory> [--tenant <id>] --to <new folder>
Copies a store into a new folder while a server runs on it and takes writes (also when none runs). The copy is the
store's last commit (the server commits every 0.5 s while writes come): a store of its own, that opens with
`magpie-server --dir <copy>`. Nothing in the store folder is changed. Run it on the machine of the store, as a user
who can read its folder; it needs no API key. The JSON on stdout: the commit (walSeq), spans, traces, files, bytes.
A store whose server was killed with writes not yet committed is refused: start the server on it once (with
--tenants-dir: send one request for that tenant, which opens its store), then back up.
On a busy server it waits for a whole commit, at most 10 minutes, and says so on stderr.
Exit 0: the copy is whole; 1: no copy (a half copy is deleted; after a kill the folder holds the file
backup-unfinished, and no store opens it); 2: wrong flags.
  [--dir <store directory>]   the store (default: the default store of magpie-server, as without --dir)
  --tenants-dir <directory>   every tenant: <to>/<tenant> for each, each at its own last commit. The folder <to>
                              holds the file backup-unfinished until every tenant is copied (a server does not start
                              on it as --tenants-dir)
  [--tenant <id>]             with --tenants-dir: that tenant only, into <to>
  --to <new folder>           a folder that is not there, or is empty; not inside the store
  [--min-free-mb N]           when <to> is on the volume of the store: the free space that the store keeps there
                              (give the --min-free-mb of the server; default: 5% of the volume, at least
                              16 MiB, at most 1 GiB)";

/// Where the copy comes from.
#[derive(Debug)]
pub enum Source {
    Store(PathBuf),
    Tenants(PathBuf),
}

/// What `backup` was asked.
#[derive(Debug)]
pub struct Args {
    pub from: Source,
    pub to: PathBuf,
    /// `--min-free-mb` in bytes: the reserve of the store's volume. None: the default of a store.
    pub min_free: Option<u64>,
    /// With `--tenant`: the tenants folder, which `to` must not be in (a copy there is a new tenant of the server).
    pub tenants_dir: Option<PathBuf>,
}

/// The flags of `backup`. `default_store`: the store of the server with no `--dir`. Err: a message for a wrong flag
/// (`USAGE` for `--help`).
pub fn args(mut it: impl Iterator<Item = String>, default_store: Option<PathBuf>) -> Result<Args, String> {
    let (mut dir, mut tenants, mut tenant, mut to) = (None::<PathBuf>, None::<PathBuf>, None::<String>, None::<PathBuf>);
    let mut min_free = None;
    while let Some(arg) = it.next() {
        if arg == "--help" || arg == "-h" {
            return Err(USAGE.into());
        }
        let (flag, value) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_owned(), v.to_owned()),
            _ => {
                if !arg.starts_with("--") {
                    return Err(format!("backup: {arg:?} is not a flag"));
                }
                let v = it.next().ok_or_else(|| format!("backup: {arg} needs a value"))?;
                (arg, v)
            }
        };
        match flag.as_str() {
            "--dir" => dir = Some(value.into()),
            "--tenants-dir" => tenants = Some(value.into()),
            "--tenant" => tenant = Some(value),
            "--to" => to = Some(value.into()),
            // As the server's flag (main.rs).
            "--min-free-mb" => {
                min_free = Some(value.parse::<u64>().ok().filter(|m| *m < 1 << 40).ok_or("backup: --min-free-mb needs a whole number of megabytes (0: no reserve)")? << 20)
            }
            _ => return Err(format!("backup: unknown flag {flag}")),
        }
    }
    let to = to.ok_or("backup: --to <new folder> is required")?;
    let tenants_dir = tenants.clone().filter(|_| tenant.is_some());
    let from = match (dir, tenants, tenant) {
        (Some(d), None, None) => Source::Store(d),
        (None, Some(t), None) => Source::Tenants(t),
        (None, Some(t), Some(id)) => {
            crate::tenants::check_id(&id)?;
            Source::Store(t.join(id))
        }
        (None, None, None) => Source::Store(default_store.ok_or("backup: --dir or --tenants-dir is required: no home folder is known for the default store (HOME is not set)")?),
        (_, None, Some(_)) => return Err("backup: --tenant is for --tenants-dir".into()),
        _ => return Err("backup: give --dir <store directory>, or --tenants-dir <directory> (with --tenant <id> for one tenant)".into()),
    };
    Ok(Args { from, to, min_free, tenants_dir })
}

/// Raises the soft limit of open files of this process to its hard limit (on macOS at most 10240, `OPEN_MAX`, the
/// most that `setrlimit` takes there): a backup holds every file of the commit open at once, and the soft limit of a
/// shell is often 256 (macOS) or 1024 (Linux). Go does the same for every program since 1.19. A failure leaves the
/// limit as it was (the backup then names the limit if it is too low).
#[cfg(unix)]
pub fn raise_open_files() {
    let mut lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: `getrlimit` writes one `rlimit`.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) } != 0 {
        return;
    }
    let now = lim.rlim_cur;
    for want in [lim.rlim_max, lim.rlim_max.min(10240)] {
        if want <= now {
            return;
        }
        lim.rlim_cur = want;
        // SAFETY: `setrlimit` reads one `rlimit`.
        if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &lim) } == 0 {
            return;
        }
    }
}

#[cfg(not(unix))]
pub fn raise_open_files() {}

fn report(r: &magpiedb::BackupReport) -> Value {
    json!({"walSeq": r.wal_seq, "spans": r.spans, "traces": r.traces, "files": r.files, "bytes": r.bytes})
}

/// Runs the backup. Ok: the JSON of a whole copy. Err: the message, and the JSON of what was done (tenants).
pub fn run(a: &Args) -> Result<Value, (String, Option<Value>)> {
    let started = Instant::now();
    match &a.from {
        Source::Store(dir) => {
            // The cache folder of a read-only server on a bucket holds blocks of the bucket, not a store.
            if dir.join(magpie_s3::CACHE_NOTE).exists() && !dir.join("store.json").exists() {
                return Err((format!("{}: the cache folder of a read-only server on a bucket (--cache-dir) is not a store. Back up the --dir of the writer, or the bucket. Nothing was copied", dir.display()), None));
            }
            if let Some(root) = &a.tenants_dir {
                let fail = |e: std::io::Error| (e.to_string(), None);
                if absolute(&a.to).map_err(fail)?.starts_with(absolute(root).map_err(fail)?) {
                    return Err((format!("{}: the backup folder is inside the tenants folder {}: the copy would be a tenant of the server. Give a folder outside it", a.to.display(), root.display()), None));
                }
            }
            let r = magpiedb::backup_keeping(dir, &a.to, a.min_free, &mut waits).map_err(|e| (e.to_string(), None))?;
            let mut out = json!({"from": dir.display().to_string(), "to": a.to.display().to_string()});
            out.as_object_mut().unwrap().extend(report(&r).as_object().unwrap().clone());
            out["seconds"] = round(started.elapsed().as_secs_f64()).into();
            Ok(out)
        }
        Source::Tenants(root) => tenants(root, &a.to, a.min_free, started),
    }
}

/// A line of a backup that waits for a whole commit of a busy server: on stderr, for the person who waits (stdout has
/// the JSON only).
fn waits(line: &str) {
    eprintln!("magpie-server backup: {line}");
}

fn round(s: f64) -> f64 {
    (s * 1000.0).round() / 1000.0
}

/// Every tenant of `root` into `to/<tenant>`. `to` gets the mark of an unfinished backup first; it goes when every
/// tenant is copied. A tenant that fails does not stop the others: the answer names it, and the mark stays.
fn tenants(root: &Path, to: &Path, min_free: Option<u64>, started: Instant) -> Result<Value, (String, Option<Value>)> {
    let fail = |m: String| (m, None);
    if !root.is_dir() {
        return Err(fail(format!("{}: no tenants folder", root.display())));
    }
    let (root_abs, to_abs) = (absolute(root).map_err(|e| fail(e.to_string()))?, absolute(to).map_err(|e| fail(e.to_string()))?);
    if to_abs.starts_with(&root_abs) {
        return Err(fail(format!("{}: the backup folder is inside the tenants folder {}: its copies would be tenants of the server. Give a folder outside it", to.display(), root.display())));
    }
    let mut ids: Vec<String> = std::fs::read_dir(root)
        .map_err(|e| fail(format!("{}: {e}", root.display())))?
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|id| crate::tenants::check_id(id).is_ok())
        .collect();
    ids.sort();
    claim(to).map_err(fail)?;
    let (mut done, mut failed, mut no_store) = (vec![], vec![], vec![]);
    for id in &ids {
        match magpiedb::backup_keeping(root.join(id), to.join(id), min_free, &mut waits) {
            Ok(r) => {
                let mut one = json!({"tenant": id});
                one.as_object_mut().unwrap().extend(report(&r).as_object().unwrap().clone());
                done.push(one);
            }
            // A tenant folder with no store yet (an empty folder): nothing to copy.
            Err(magpiedb::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound && e.to_string().starts_with("no store at") => no_store.push(id.clone()),
            Err(e) => failed.push(json!({"tenant": id, "error": e.to_string()})),
        }
    }
    let out = json!({
        "from": root.display().to_string(), "to": to.display().to_string(), "tenants": done, "failed": failed, "noStore": no_store,
        "seconds": round(started.elapsed().as_secs_f64()),
    });
    if !failed.is_empty() {
        return Err((
            format!(
                "{} of {} tenants were not copied (see \"failed\"). {} keeps the file {}: it is not a whole backup of the tenants. The tenant folders that were copied are whole",
                failed.len(),
                ids.len(),
                to.display(),
                magpiedb::UNFINISHED_BACKUP
            ),
            Some(out),
        ));
    }
    let done = (|| -> std::io::Result<()> {
        std::fs::remove_file(to.join(magpiedb::UNFINISHED_BACKUP))?;
        std::fs::File::open(to)?.sync_all()
    })();
    done.map_err(|e| (format!("{}: {e}", to.join(magpiedb::UNFINISHED_BACKUP).display()), Some(out.clone())))?;
    Ok(out)
}

/// Makes the folder of a tenants backup (or takes an empty one) and its mark, both flushed.
fn claim(to: &Path) -> Result<(), String> {
    match std::fs::read_dir(to) {
        Ok(list) => {
            let names: Vec<String> = list.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            if names.iter().any(|n| n == magpiedb::UNFINISHED_BACKUP) {
                return Err(format!("{}: holds a backup that did not finish (the file {} is there): delete the folder, or give another one", to.display(), magpiedb::UNFINISHED_BACKUP));
            }
            if let Some(n) = names.iter().find(|n| !n.starts_with('.')) {
                return Err(format!("{}: the folder is not empty ({n:?} is there): a backup goes into a new folder or an empty one", to.display()));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(to).map_err(|e| format!("{}: cannot make the folder of the backup: {e}", to.display()))?;
        }
        Err(e) => return Err(format!("{}: {e}", to.display())),
    }
    let mark = to.join(magpiedb::UNFINISHED_BACKUP);
    let made = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&mark)?;
        std::io::Write::write_all(&mut f, b"A backup of the tenants of a Magpie server into this folder did not finish: some tenants may be missing. Delete the folder, and make the backup again.\n")?;
        f.sync_all()?;
        std::fs::File::open(to)?.sync_all()
    })();
    made.map_err(|e| format!("{}: {e}", mark.display()))
}

/// The path with its nearest folder that is there made canonical, and the rest added as it is.
fn absolute(p: &Path) -> std::io::Result<PathBuf> {
    let p = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir()?.join(p) };
    let mut rest = vec![];
    let mut at = p.as_path();
    loop {
        if let Ok(mut real) = std::fs::canonicalize(at) {
            for c in rest.iter().rev() {
                real.push(c);
            }
            return Ok(real);
        }
        match (at.parent(), at.file_name()) {
            (Some(up), Some(name)) => {
                rest.push(name.to_os_string());
                at = up;
            }
            _ => return Ok(p),
        }
    }
}

/// A tenants folder that a tenants backup did not finish is refused as `--tenants-dir`: tenants may be missing in it.
pub fn refuse_unfinished(root: &Path) -> std::io::Result<()> {
    if root.join(magpiedb::UNFINISHED_BACKUP).exists() {
        return Err(std::io::Error::other(format!(
            "{}: a backup of tenants into this folder did not finish (the file {} is there): tenants may be missing. Delete the folder and make the backup again; a tenant folder in it that has no {} of its own is a whole store",
            root.display(),
            magpiedb::UNFINISHED_BACKUP,
            magpiedb::UNFINISHED_BACKUP
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(a: &[&str]) -> Result<Args, String> {
        args(a.iter().map(|s| s.to_string()), Some("/default".into()))
    }

    #[test]
    fn the_flags() {
        let a = parse(&["--to", "b"]).unwrap();
        assert!(matches!(a.from, Source::Store(ref d) if d == Path::new("/default")) && a.to == Path::new("b"));
        let a = parse(&["--tenants-dir=t", "--tenant", "acme", "--to", "b"]).unwrap();
        assert!(matches!(a.from, Source::Store(ref d) if d == Path::new("t/acme")) && a.tenants_dir.as_deref() == Some(Path::new("t")));
        assert_eq!(parse(&["--to", "b", "--min-free-mb", "5"]).unwrap().min_free, Some(5 << 20));
        assert!(parse(&["--to", "b", "--min-free-mb", "-1"]).unwrap_err().contains("--min-free-mb"));
        assert!(matches!(parse(&["--tenants-dir", "t", "--to", "b"]).unwrap().from, Source::Tenants(_)));
        assert_eq!(parse(&["--dir", "s"]).err().unwrap(), "backup: --to <new folder> is required");
        assert!(parse(&["--dir", "s", "--tenants-dir", "t", "--to", "b"]).is_err());
        assert!(parse(&["--tenant", "acme", "--to", "b"]).unwrap_err().contains("--tenant is for --tenants-dir"));
        assert!(parse(&["--tenants-dir", "t", "--tenant", "Acme", "--to", "b"]).unwrap_err().contains("tenant id"));
        assert!(parse(&["--dir", "s", "--to", "b", "--x", "1"]).unwrap_err().contains("unknown flag --x"));
        assert_eq!(parse(&["--help"]).err().unwrap(), USAGE);
        assert!(args(["--to", "b"].iter().map(|s| s.to_string()), None).unwrap_err().contains("no home folder"));
    }
}
