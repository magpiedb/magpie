//! The upgrade in place (docs/DESIGN-UPGRADE.md part B, ANU-118).
//!
//! A store folder holds its live files in itself (generation 1: every new store, a backup, a download from a
//! bucket), or in a generation folder `gen-<10 digits>` that its record names (after an upgrade in place). The door
//! gives the live folder (`door::live`, `door::look`).

use std::fs;
use std::path::Path;

use crate::{Error, Options, Result};

pub use crate::store::upgrade::UpgradeReport;

/// The rebuild of a store to the format of THIS build, in place (docs/DESIGN-UPGRADE.md B12, gate R): every live
/// span and score is read and written again into the next generation folder, the tail of the write log is applied,
/// and the record is moved to the new generation. The whole machine of an upgrade, with no change of the format.
/// For tests and tools of this repository: the upgrade of a real format change comes with its command.
///
/// The store must have no writer (the call holds the writer lock). The old files stay in the store folder as the
/// old copy until `finalize`; `undo` goes back to them.
#[doc(hidden)]
pub fn rebuild_same(path: impl AsRef<Path>, opts: &Options) -> Result<UpgradeReport> {
    crate::store::upgrade::rebuild(path.as_ref(), opts)
}

/// Removes the old copy that an upgrade in place kept. After it the store has one generation, and `undo` refuses.
#[doc(hidden)]
pub fn finalize(path: impl AsRef<Path>) -> Result<UpgradeReport> {
    crate::store::upgrade::finalize(path.as_ref())
}

/// Goes back to the old copy that an upgrade in place kept, and removes the new generation. Writes that the store
/// accepted after the upgrade are lost: the call refuses when there is one, unless `lose_writes`.
#[doc(hidden)]
pub fn undo(path: impl AsRef<Path>, lose_writes: bool) -> Result<UpgradeReport> {
    crate::store::upgrade::undo(path.as_ref(), lose_writes)
}

/// The file of an upgrade in the store folder: what it does, and where it is.
pub(crate) const STATE: &str = "upgrade.json";

/// The generation of a live folder of the store in `root`: 1 for the store folder itself.
pub(crate) fn generation(root: &Path, live: &Path) -> u64 {
    if live == root {
        return 1;
    }
    live.file_name().and_then(|n| n.to_str()).and_then(crate::door::gen_number).unwrap_or(1)
}

/// Removes what an upgrade that did not finish left in the store folder: every generation folder ABOVE the live
/// one (B3). Nothing in them was ever the store: the record never named them. A generation BELOW the live one, and
/// the files of the store folder under a generation, are the old copy of the store that `--undo` goes back to: they
/// stay. Called by a writer open, under the writer lock and after the door. A folder that cannot be removed is an
/// error, and the store does not open: a later upgrade would build into it.
pub(crate) fn remove_leftovers(root: &Path, live: &Path) -> Result<()> {
    let live_gen = generation(root, live);
    for e in fs::read_dir(root)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if crate::door::gen_number(&name).is_some_and(|g| g > live_gen) && e.file_type()?.is_dir() {
            fs::remove_dir_all(e.path()).map_err(|x| {
                Error::Io(std::io::Error::other(format!(
                    "{}: this folder of an upgrade that did not finish cannot be removed ({x}): the store does not open. Give the folder its permissions back, or remove it",
                    e.path().display()
                )))
            })?;
        }
    }
    Ok(())
}
