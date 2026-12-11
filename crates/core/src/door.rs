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
}

/// What the door found.
pub(crate) enum Look {
    /// Nothing of a store: a writer makes a new one here.
    Empty,
    /// A store of this build's number (or a download of one that did not finish, when that was allowed).
    Store,
}

fn refuse(msg: String) -> Error {
    Error::Io(std::io::Error::other(msg))
}

/// The error for a store of another number: both numbers, and what to do.
pub(crate) fn version_error(what: &str, n: u64) -> Error {
    let r = SCHEMA_VERSION;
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
    let r: Record = serde_json::from_slice(bytes).map_err(|e| {
        refuse(format!("{what}: this build cannot read it ({e}): a store of another kind, or of a later build. Nothing was changed."))
    })?;
    if r.format != FORMAT {
        return Err(refuse(format!("{what}: format {:?}, this build reads {FORMAT:?}: not a Magpie store of this kind. Nothing was changed.", r.format)));
    }
    Ok(r.compat)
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
    let names: Vec<String> = match fs::read_dir(path) {
        Ok(list) => list.map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned())).collect::<std::io::Result<_>>()?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Look::Empty),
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
            "{}: a download of this store from a bucket did not finish (the file {UNFINISHED_DOWNLOAD} is there). Start the S3 writer on the folder again to finish it, or delete the folder",
            path.display()
        )));
    }
    let record = match fs::read(path.join(RECORD)) {
        Ok(b) => {
            check_record(&b, &path.join(RECORD).display().to_string())?;
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
    };
    // A folder with the mark is not a store yet: its `meta.json` files are part of a download that did not finish,
    // and the download writes both again from a manifest that passed the door (`magpie_s3`).
    let metas = if restoring { vec![] } else { vec![path.join("meta.json"), path.join(crate::store::TRACES_DIR).join("meta.json")] };
    for meta in metas {
        match fs::read(&meta) {
            Ok(b) => {
                crate::store::commit_seq(&b, &meta.display().to_string())?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    crate::wal::refuse_other_forms(path)?;
    if record || restoring {
        return Ok(Look::Store);
    }
    if names.iter().all(|n| nothing_of_a_store(n)) {
        return Ok(Look::Empty);
    }
    Err(refuse(format!(
        "{}: the folder has files and no {RECORD}: it is not a Magpie store of this build (a store has its record from \
         its first open on), or it is a store of a build before the record (no release has one). Nothing was changed. \
         A new store needs an empty folder. A store of an earlier build: export it with that build, and load the \
         export into a new store with `magpie-server import`.",
        path.display()
    )))
}

/// The record of this build's number, as `write_record` writes it.
pub(crate) fn record_bytes() -> Vec<u8> {
    serde_json::to_vec(&Record { format: FORMAT.into(), compat: SCHEMA_VERSION }).expect("a record")
}

/// Writes the record into `dir`: a temporary file, a flush of it to the drive, the rename, a flush of the folder.
/// A new store calls it before it makes its indexes, the S3 restore after both `meta.json` of a download.
pub(crate) fn write_record(dir: &Path) -> Result<()> {
    let tmp = dir.join(RECORD_TMP);
    let mut f = fs::File::create(&tmp)?;
    f.write_all(&record_bytes())?;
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
        assert_eq!((tantivy::INDEX_FORMAT_VERSION, SCHEMA_VERSION), (7, 14));
    }

    #[test]
    fn the_record_is_one_line_of_json() {
        assert_eq!(String::from_utf8(record_bytes()).unwrap(), format!(r#"{{"format":"magpie-store","compat":{SCHEMA_VERSION}}}"#));
        assert!(record_number(br#"{"format":"magpie-store","compat":12,"generation":2}"#, "r").unwrap_err().to_string().contains("generation"));
        assert!(record_number(br#"{"format":"magpie-store"}"#, "r").is_err());
    }
}
