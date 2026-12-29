//! The door (docs/DESIGN-UPGRADE.md A3, gate D; D250 to D254): the first thing of every open. It reads the
//! compatibility number of a store and decides. It changes nothing.
//!
//! The number is `SCHEMA_VERSION`. It is in two places: the record `store.json` in the store folder, and the payload
//! of the last commit of each index (`meta.json`, `traces/meta.json`). A build opens a store only when every number
//! it finds is its own, and refuses every other value, higher or lower, before it makes, deletes, truncates or writes
//! a file. The one thing an open may make first is the empty lock file of a writer (A-I3).
//!
//! Why a record, when the payloads have the number: a later layout may have no `meta.json` in the store folder
//! (part B: generations). This build must still find a number there and refuse, and not make a new store in the
//! folder. So a folder with files and no record is not a store of this build.

use std::fs;
use std::io::Write as _;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::span::SCHEMA_VERSION;
use crate::store::UNFINISHED_DOWNLOAD;
use crate::{Error, Result};

/// The record of a store, in its folder. Written once, before anything else of a new store; never changed (D251).
pub const RECORD: &str = "store.json";
const FORMAT: &str = "magpie-store";
/// The temporary file of the record while it is written. A name with a dot: a folder that holds only it is empty.
const RECORD_TMP: &str = ".store.json.tmp";

/// `{"format":"magpie-store","compat":14}`. A field that this build does not know is refused: a later build that
/// needs one raises the number too.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    format: String,
    compat: u32,
    /// The generation whose folder holds the live files of the store (docs/DESIGN-UPGRADE.md B3): `gen-<10 digits>`
    /// in the store folder. Not there: the files are in the store folder itself (generation 1, the layout of every
    /// new store). A build before this field refuses a record that has it (unknown field), which is the point: it
    /// would read the store folder, where the old files of an upgraded store are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    generation: Option<u64>,
}

/// The name of the folder of generation `n` (2 or more) in a store folder.
pub(crate) fn gen_name(n: u64) -> String {
    format!("gen-{n:010}")
}

/// The generation in a name of the form `gen-<10 digits>`.
pub(crate) fn gen_number(name: &str) -> Option<u64> {
    let digits = name.strip_prefix("gen-")?;
    (digits.len() == 10 && digits.bytes().all(|b| b.is_ascii_digit())).then(|| digits.parse().ok()).flatten()
}

/// Refuses a path that is a generation folder of a store (U10): `<store>/gen-<10 digits>` under a folder with a
/// record. A generation folder is not a store folder: the lock and the record of the store are in the folder above,
/// and a writer that opened the generation by itself would be a second writer of the store. Asked before the writer
/// lock (which makes a file), and by the door.
pub(crate) fn not_a_generation(path: &Path) -> Result<()> {
    let is_gen = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| gen_number(n).is_some());
    match path.parent() {
        Some(up) if is_gen && up.join(RECORD).exists() => Err(refuse(format!(
            "{}: this is a generation folder of the store {}, not a store folder: open {}. Nothing was changed.",
            path.display(),
            up.display(),
            up.display()
        ))),
        _ => Ok(()),
    }
}

/// What the door found.
pub(crate) enum Look {
    /// Nothing of a store: a writer makes a new one here.
    Empty,
    /// A store of this build's number (or a download of one that did not finish, when that was allowed). `live`:
    /// the folder of its live files: the store folder itself, or the generation folder that its record names.
    Store { live: std::path::PathBuf },
}

fn refuse(msg: String) -> Error {
    Error::Io(std::io::Error::other(msg))
}

/// The oldest number that this build upgrades in place (docs/DESIGN-UPGRADE.md B2): 14, the format of the first
/// release. It rises only by a decision in docs/PLAN.md, when the reader of an old format costs too much.
pub(crate) const OLDEST_SOURCE: u32 = 14;

/// Is `n` the number of an older store that this build upgrades in place (`crate::upgrade`)? Never in a build whose
/// number is `OLDEST_SOURCE`: there no older store has a way in.
pub(crate) fn is_source(n: u64) -> bool {
    (u64::from(OLDEST_SOURCE)..u64::from(SCHEMA_VERSION)).contains(&n)
}

/// The error for a store of another number: both numbers, and what to do. An older store that this build upgrades
/// in place: `Error::NeedsUpgrade`.
pub(crate) fn version_error(what: &str, n: u64) -> Error {
    let r = SCHEMA_VERSION;
    if is_source(n) {
        return Error::NeedsUpgrade { what: what.to_string(), from: n as u32, to: r, kind: crate::upgrade::kind_from(n as u32) };
    }
    let todo = if n > u64::from(r) {
        "A later build of Magpie wrote it: open it with that build, or a later one."
    } else {
        "An earlier build of Magpie wrote it, and this build does not read that format (there is no upgrade from a \
         build before release 1). Export the store with the build that wrote it (`Store::export` and \
         `Store::export_scores`, or POST /v1/export and /v1/export/scores of its server), and load the export into a \
         new store with `magpie-server import`."
    };
    refuse(format!("{what}: format version {n}, and this build of magpiedb reads format version {r} only. {todo} Nothing was changed."))
}

/// The error for a folder with the mark of a backup that did not finish (`backup::UNFINISHED_BACKUP`).
pub(crate) fn unfinished_backup(what: &str) -> Error {
    refuse(format!(
        "{what}: a backup into this folder did not finish (the file {} is there): it is not a whole store. Delete the folder, and make the backup again. Nothing was changed.",
        crate::backup::UNFINISHED_BACKUP
    ))
}

/// The number in a record. Refuses a record that this build does not know.
pub(crate) fn record_number(bytes: &[u8], what: &str) -> Result<u32> {
    read_record(bytes, what).map(|r| r.0)
}

/// The number and the generation of a record (None: the files are in the store folder itself). Refuses a record
/// that this build does not know, and a generation under 2 (generation 1 has no field).
pub(crate) fn read_record(bytes: &[u8], what: &str) -> Result<(u32, Option<u64>)> {
    let r: Record = serde_json::from_slice(bytes).map_err(|e| {
        refuse(format!("{what}: this build cannot read it ({e}): a store of another kind, or of a later build. Nothing was changed."))
    })?;
    if r.format != FORMAT {
        return Err(refuse(format!("{what}: format {:?}, this build reads {FORMAT:?}: not a Magpie store of this kind. Nothing was changed.", r.format)));
    }
    if r.generation.is_some_and(|g| g < 2) {
        return Err(refuse(format!("{what}: it names generation {}, and a generation in a record is 2 or more: this build cannot read it. Nothing was changed.", r.generation.unwrap_or(0))));
    }
    Ok((r.compat, r.generation))
}

/// The record of a store folder, checked: its generation (None: the store folder holds the files). Ok(None) also
/// for a folder with no record.
pub(crate) fn generation_of(dir: &Path) -> Result<Option<u64>> {
    Ok(record_of_folder(dir, false)?.and_then(|r| r.1))
}

/// The record of a store folder, checked: its number and its generation. None: no record. `older_ok`: the number
/// of an older store that this build upgrades is taken (only the upgrade in place asks so); without it that store
/// is `Error::NeedsUpgrade`. Every other number that is not this build's is refused.
fn record_of_folder(dir: &Path, older_ok: bool) -> Result<Option<(u32, Option<u64>)>> {
    match fs::read(dir.join(RECORD)) {
        Ok(b) => {
            let what = dir.join(RECORD).display().to_string();
            let (n, generation) = read_record(&b, &what)?;
            if n != SCHEMA_VERSION && !(older_ok && is_source(n.into())) {
                return Err(version_error(&what, n.into()));
            }
            Ok(Some((n, generation)))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The folder of the live files of the store in `dir`: `dir` itself, or the generation folder that its record names
/// (docs/DESIGN-UPGRADE.md B3). EVERY path that joins a file name of a store (`meta.json`, `traces/`, `wal/`,
/// `spool/`, a segment file) onto a store folder joins it onto this. It reads the record only, and refuses a record
/// of another number. A folder with no record: `dir`.
pub(crate) fn live(dir: &Path) -> Result<std::path::PathBuf> {
    Ok(match generation_of(dir)? {
        Some(g) => dir.join(gen_name(g)),
        None => dir.to_path_buf(),
    })
}

/// `live` for a test that copies the files of a store by hand: also of a store of an older number that this build
/// upgrades (a store that an older build left in a generation; `tests/model.rs` `model_two_builds`).
pub(crate) fn live_or_source(dir: &Path) -> Result<std::path::PathBuf> {
    Ok(match generation_of_any(dir)? {
        Some(g) => dir.join(gen_name(g)),
        None => dir.to_path_buf(),
    })
}

/// `generation_of`, also of a store of an older number that this build upgrades.
pub(crate) fn generation_of_any(dir: &Path) -> Result<Option<u64>> {
    Ok(record_of_folder(dir, true)?.and_then(|r| r.1))
}

/// Refuses a record with another number (or one that this build does not know).
pub(crate) fn check_record(bytes: &[u8], what: &str) -> Result<()> {
    match record_number(bytes, what)? {
        n if n == SCHEMA_VERSION => Ok(()),
        n => Err(version_error(what, n.into())),
    }
}

/// A name that an empty folder may hold: lock files, hidden files (also the record's temporary file and a
/// `.DS_Store`), and the note and the lock of the S3 writer (`magpie-s3`, `s3-writer.json` and `s3-writer.lock`).
fn nothing_of_a_store(name: &str) -> bool {
    name.starts_with('.') || name == "s3-writer.lock" || name == "s3-writer.json"
}

/// The door of a store folder on local disk. It reads the mark of a download that did not finish, the record, the
/// payloads of both `meta.json` (with the small reader of `commit_seq`, not with Tantivy) and the names in `wal/`,
/// and writes nothing. `download_ok`: the S3 writer, which finishes a download itself, takes a folder with the mark
/// (and no record yet); a record in it must still be of this build's number.
pub(crate) fn look(path: &Path, download_ok: bool) -> Result<Look> {
    look_how(path, download_ok, false).map(|l| l.0)
}

/// The door for the upgrade in place (`store/upgrade.rs`): as `look`, and a store of an older number that this
/// build upgrades is taken too (the record and both payloads must then hold that one number). Returns the live
/// folder and the number of the store. A folder with no store: an error.
pub(crate) fn look_source(path: &Path) -> Result<(std::path::PathBuf, u32)> {
    match look_how(path, false, true)? {
        (Look::Store { live }, n) => Ok((live, n)),
        (Look::Empty, _) => Err(Error::Io(std::io::Error::new(std::io::ErrorKind::NotFound, format!("no store at {}", path.display())))),
    }
}

fn look_how(path: &Path, download_ok: bool, older_ok: bool) -> Result<(Look, u32)> {
    not_a_generation(path)?;
    let names: Vec<String> = match fs::read_dir(path) {
        Ok(list) => list.map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned())).collect::<std::io::Result<_>>()?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Look::Empty, SCHEMA_VERSION)),
        Err(e) => return Err(e.into()),
    };
    // A backup that did not finish (backup.rs): never a store, whatever else is in the folder, also for the S3 writer
    // (`download_ok`).
    if names.iter().any(|n| n == crate::backup::UNFINISHED_BACKUP) {
        return Err(unfinished_backup(&path.display().to_string()));
    }
    let restoring = names.iter().any(|n| n == UNFINISHED_DOWNLOAD);
    if restoring && !download_ok {
        return Err(refuse(format!(
            "{}: a download of this store from a bucket did not finish (the file {UNFINISHED_DOWNLOAD} is there). Start the program that did it (the S3 writer, or the reader whose copy this is) again to finish it, or delete the folder",
            path.display()
        )));
    }
    let record = names.iter().any(|n| n == RECORD);
    // The live folder: the store folder, or the generation that the record names. Its folder must be there: a
    // record that names a generation with no folder is a store that lost its files, never a new store.
    let (number, generation) = record_of_folder(path, older_ok)?.unwrap_or((SCHEMA_VERSION, None));
    let live = match generation {
        Some(g) => {
            let live = path.join(gen_name(g));
            if !live.is_dir() {
                return Err(refuse(format!(
                    "{}: the record names generation {g}, and the folder {} is not there: the files of the store are missing. Nothing was changed.",
                    path.join(RECORD).display(),
                    live.display()
                )));
            }
            live
        }
        None => path.to_path_buf(),
    };
    // A folder with the mark is not a store yet: its `meta.json` files are part of a download that did not finish,
    // and the download writes both again from a manifest that passed the door (`magpie_s3`).
    let metas = if restoring { vec![] } else { vec![live.join("meta.json"), live.join(crate::store::TRACES_DIR).join("meta.json")] };
    for meta in metas {
        match fs::read(&meta) {
            Ok(b) => {
                crate::store::commit_seq_as(&b, &meta.display().to_string(), number)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    crate::wal::refuse_other_forms(&live)?;
    if record || restoring {
        return Ok((Look::Store { live }, number));
    }
    if names.iter().all(|n| nothing_of_a_store(n)) {
        return Ok((Look::Empty, number));
    }
    Err(refuse(format!(
        "{}: the folder has files and no {RECORD}: it is not a Magpie store of this build (a store has its record from \
         its first open on), or it is a store of a build before the record (no release has one). Nothing was changed. \
         A new store needs an empty folder. A store of an earlier build: export it with that build, and load the \
         export into a new store with `magpie-server import`.",
        path.display()
    )))
}

/// The door on a folder of live files that the record does not name (a generation that an upgrade builds,
/// `Store::open_in`): the payloads of both commits and the names in `wal/`. It reads only. (The record and the
/// marks are of the store folder: the caller, who holds its writer lock, asked `look` there.)
pub(crate) fn look_live(live: &Path) -> Result<()> {
    look_live_as(live, SCHEMA_VERSION)
}

/// `look_live` on the live files of a store of the number `number` (the old copy that an undo goes back to).
pub(crate) fn look_live_as(live: &Path, number: u32) -> Result<()> {
    for meta in [live.join("meta.json"), live.join(crate::store::TRACES_DIR).join("meta.json")] {
        match fs::read(&meta) {
            Ok(b) => {
                crate::store::commit_seq_as(&b, &meta.display().to_string(), number)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    crate::wal::refuse_other_forms(live)
}

/// The record of this build's number, as `write_record` writes it.
pub(crate) fn record_bytes() -> Vec<u8> {
    record_of(None)
}

/// The record of this build's number with a generation (None: the files are in the store folder).
pub(crate) fn record_of(generation: Option<u64>) -> Vec<u8> {
    serde_json::to_vec(&Record { format: FORMAT.into(), compat: SCHEMA_VERSION, generation }).expect("a record")
}

/// The record of a store of the number `compat` (an upgrade in place puts the record of the old generation back at
/// an undo).
pub(crate) fn record_with(compat: u32, generation: Option<u64>) -> Vec<u8> {
    serde_json::to_vec(&Record { format: FORMAT.into(), compat, generation }).expect("a record")
}

/// The name of the temporary file of a record.
pub(crate) const RECORD_TMP_NAME: &str = RECORD_TMP;

/// Writes the record into `dir`: a temporary file, a flush of it to the drive, the rename, a flush of the folder.
/// A new store calls it before it makes its indexes, the S3 restore after both `meta.json` of a download.
pub(crate) fn write_record(dir: &Path) -> Result<()> {
    write_record_bytes(dir, &record_bytes())
}

/// Puts `bytes` in place of the record of `dir`, atomically (the steps of `write_record`).
pub(crate) fn write_record_bytes(dir: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = dir.join(RECORD_TMP);
    let mut f = fs::File::create(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?; // on macOS: F_FULLFSYNC
    drop(f);
    fs::rename(&tmp, dir.join(RECORD))?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The number of the store changes with Tantivy's format number (DESIGN-UPGRADE A3): a new Tantivy that writes
    /// another index format is a new store format. Change both numbers in one change, never one alone.
    #[test]
    fn the_numbers_of_tantivy_and_of_the_store_change_together() {
        assert_eq!((tantivy::INDEX_FORMAT_VERSION, SCHEMA_VERSION), (7, if cfg!(feature = "test-next-format") { 16 } else { 15 }));
        // No number below the first release has a way in, and a build of that number upgrades nothing.
        assert_eq!((OLDEST_SOURCE, is_source(13), is_source(14), is_source(15), is_source(16)), (14, false, true, cfg!(feature = "test-next-format"), false));
    }

    #[test]
    fn the_record_is_one_line_of_json() {
        assert_eq!(String::from_utf8(record_bytes()).unwrap(), format!(r#"{{"format":"magpie-store","compat":{SCHEMA_VERSION}}}"#));
        // A generation: read (a build before the field refused it as an unknown field: the release 0.1.0 does).
        assert_eq!(read_record(br#"{"format":"magpie-store","compat":12,"generation":2}"#, "r").unwrap(), (12, Some(2)));
        assert_eq!(String::from_utf8(record_of(Some(2))).unwrap(), format!(r#"{{"format":"magpie-store","compat":{SCHEMA_VERSION},"generation":2}}"#));
        for g in [0, 1] {
            assert!(read_record(format!(r#"{{"format":"magpie-store","compat":12,"generation":{g}}}"#).as_bytes(), "r").unwrap_err().to_string().contains("2 or more"));
        }
        assert!(record_number(br#"{"format":"magpie-store","compat":12,"later":2}"#, "r").unwrap_err().to_string().contains("later"));
        assert_eq!((gen_name(2), gen_number("gen-0000000002"), gen_number("gen-2"), gen_number("gen-00000000ab")), ("gen-0000000002".to_string(), Some(2), None, None));
        assert!(record_number(br#"{"format":"magpie-store"}"#, "r").is_err());
    }
}
