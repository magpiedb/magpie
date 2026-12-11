//! The upgrade in place (docs/DESIGN-UPGRADE.md part B, ANU-118).
//!
//! A store folder holds its live files in itself (generation 1: every new store, a backup, a download from a
//! bucket), or in a generation folder `gen-<10 digits>` that its record names (after an upgrade in place). The door
//! gives the live folder (`door::live`, `door::look`).

use std::fs;
use std::path::Path;

use crate::{Error, Result};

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
