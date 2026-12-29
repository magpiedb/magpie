//! The upgrade in place (docs/DESIGN-UPGRADE.md part B, ANU-118).
//!
//! A store folder holds its live files in itself (generation 1: every new store, a backup, a download from a
//! bucket), or in a generation folder `gen-<10 digits>` that its record names (after an upgrade in place). The door
//! gives the live folder (`door::live`, `door::look`).

use std::fs;
use std::path::Path;

use crate::{Error, Options, Result};

pub use crate::store::upgrade::{UpgradeCheck, UpgradeNow, UpgradeProgress, UpgradeReport};

/// The rebuild of a store to the format of THIS build, in place (docs/DESIGN-UPGRADE.md B12, gate R): every live
/// span and score is read and written again into the next generation folder, the tail of the write log is applied,
/// and the record is moved to the new generation. The whole machine of an upgrade, with no change of the format.
/// For tests and tools of this repository: the upgrade of a real format change comes with its command.
///
/// The store must have no writer (the call holds the writer lock). The old files stay in the store folder as the
/// old copy until `finalize`; `undo` goes back to them.
#[doc(hidden)]
pub fn rebuild_same(path: impl AsRef<Path>, opts: &Options) -> Result<UpgradeReport> {
    crate::store::upgrade::rebuild(path.as_ref(), opts, true, true, &UpgradeProgress::new())
}

/// `rebuild_same`, as `run_with`: for the tests of an upgrade that nobody stands next to, in a build whose format is
/// the format of the store.
#[doc(hidden)]
pub fn rebuild_same_with(path: impl AsRef<Path>, opts: &Options, keep_old: bool, progress: &UpgradeProgress) -> Result<UpgradeReport> {
    crate::store::upgrade::rebuild(path.as_ref(), opts, true, keep_old, progress)
}

/// The upgrade in place of the store in `path` to the format of this build (docs/DESIGN-UPGRADE.md B4): the steps
/// of `STEPS` from the number of the store on. A rebuild: every live span and score is read with the schema of the
/// store and written again into the next generation folder. A relink (the step from format 14 of release 0.4.0):
/// the files of the store are linked into that folder as they are, under the schema of this build. Then the tail of
/// the write log is applied, and the record is moved. A store that has this build's format already: nothing is done, and the report
/// says so (`kind` "none").
///
/// The store must have no writer (the call holds the writer lock). The old files stay in the store folder as the
/// old copy until `finalize`; `undo` goes back to them. From the publish on, the build that wrote the store
/// refuses it.
pub fn run(path: impl AsRef<Path>, opts: &Options) -> Result<UpgradeReport> {
    crate::store::upgrade::rebuild(path.as_ref(), opts, false, true, &UpgradeProgress::new())
}

/// What an upgrade of the store in `path` to the format of this build would do, and what the folder holds of an
/// earlier upgrade (docs/DESIGN-UPGRADE.md B8). Only reads: it takes no lock and makes no file, so it also runs on
/// a store that a server has open. `opts`: `min_free_bytes` and `strict_log` of the store.
pub fn check(path: impl AsRef<Path>, opts: &Options) -> Result<UpgradeCheck> {
    crate::store::upgrade::check(path.as_ref(), opts)
}

/// `run`, with `progress` for another thread: it says how far the upgrade is, and it can stop it.
///
/// `keep_old` false: no old copy is kept, the old files are removed right after the store moved to the new ones, as
/// the upgrade of an open with `Options::upgrade: Auto` does. There is no `undo` after it. Such an upgrade runs with
/// nobody next to it, so a start that does not end (a kill, no memory, a stop) is counted in the store folder: after
/// three of them the call is refused, and `run` is the way on.
pub fn run_with(path: impl AsRef<Path>, opts: &Options, keep_old: bool, progress: &UpgradeProgress) -> Result<UpgradeReport> {
    crate::store::upgrade::rebuild(path.as_ref(), opts, false, keep_old, progress)
}

/// The command `magpie-server upgrade` for the store folder `dir`, to copy into a shell: the folder is quoted when it
/// must be (the default folder of macOS has a space). `flags`: "--finalize" and the like, or none.
#[doc(hidden)]
pub fn command(flags: &str, dir: &Path) -> String {
    let gap = if flags.is_empty() { "" } else { " " };
    format!("magpie-server upgrade {flags}{gap}--dir {}", quoted(&dir.display().to_string()))
}

/// A word for a shell (sh, and the shells that read its quotes): as it is when no character of it means something to
/// a shell, else in single quotes.
#[doc(hidden)]
pub fn quoted(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+=:@%,".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return word.to_string();
    }
    format!("'{}'", word.replace('\'', r"'\''"))
}

/// What a store needs for one step of the number (B2). There is no kind "nothing": a step that changed nothing
/// would not have raised the number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Every span and every score is read and written again.
    Rebuild,
    /// The files of the store are linked into the new generation as they are, under a new `meta.json` with the
    /// schema and the number of this build (B6). Only for a step that holds C1 to C5 of B6: it adds fields at the
    /// end of the schema, with no fieldnorms, and every reader takes a segment without their columns.
    Relink,
}

impl Kind {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Kind::Rebuild => "rebuild",
            Kind::Relink => "relink",
        }
    }
}

/// One step of the number, from `from` to `from + 1`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Step {
    pub from: u32,
    pub kind: Kind,
    /// A query of the new build can give another answer over the same documents (a tokenizer, a rule of exact
    /// fields). Then no delete of the tail is run from its old record (B7): the tail is written again.
    pub queries_change: bool,
    /// `Span::rules` or `Score::normalized` of the new build refuse or change something that the old build took.
    /// A rebuild never asks the rules for a span of the source; the flag names the steps whose test must show it.
    pub rules_change: bool,
}

/// Every step from `door::OLDEST_SOURCE` to `SCHEMA_VERSION` of this build, in order. A real change of the format
/// adds its row here, its fixture of the release before it, and its own test (B16).
///
/// 14 to 15 (release 0.5.0, the tight pack, D-pack-10-1): a RELINK. The step adds the two columns of a packed span at
/// the end of the schema (no terms, no fieldnorms) and two optional lists in the commit payload. No document of a
/// store of 14 is packed, so every document means what it meant, no analyzer and no summary changes, and a segment
/// of 14 is read as it is (`packs::column`). The proof is `tests/upgrade_relink.rs`, on the fixtures of 0.4.0.
///
/// 15 to 16: the test format, in a build with the test feature `test-next-format` only. Its column is the FIRST
/// field, so it is a rebuild.
pub(crate) const STEPS: &[Step] = &[
    Step { from: 14, kind: Kind::Relink, queries_change: false, rules_change: false },
    #[cfg(feature = "test-next-format")]
    Step { from: 15, kind: Kind::Rebuild, queries_change: false, rules_change: false },
];

/// What the steps from `from` to this build's number need together: the heaviest kind, and a flag is true when it
/// is true for one step. The test switches `testing::QUERIES_CHANGE` and `testing::RULES_CHANGE` set the flags too.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Plan {
    pub kind: Kind,
    pub queries_change: bool,
    #[allow(dead_code)] // read by the tests of a step with new rules
    pub rules_change: bool,
}

pub(crate) fn plan(from: u32) -> Plan {
    let steps = STEPS.iter().filter(|s| s.from >= from);
    Plan {
        // The heaviest kind of the steps: one rebuild makes the whole way a rebuild. No step (a rebuild to the same
        // format, `rebuild_same`): a rebuild.
        kind: if steps.clone().next().is_some() && steps.clone().all(|s| s.kind == Kind::Relink) { Kind::Relink } else { Kind::Rebuild },
        queries_change: steps.clone().any(|s| s.queries_change) || crate::store::testing::QUERIES_CHANGE.get() || crate::store::testing::QUERIES_CHANGE_ALL.load(std::sync::atomic::Ordering::Relaxed),
        rules_change: steps.clone().any(|s| s.rules_change) || crate::store::testing::RULES_CHANGE.load(std::sync::atomic::Ordering::Relaxed),
    }
}

/// The name of the kind of the upgrade from `from` (`Error::NeedsUpgrade`).
pub(crate) fn kind_from(from: u32) -> &'static str {
    plan(from).kind.name()
}

/// Removes the old copy that an upgrade in place kept. After it the store has one generation, and `undo` refuses.
pub fn finalize(path: impl AsRef<Path>) -> Result<UpgradeReport> {
    crate::store::upgrade::finalize(path.as_ref())
}

/// Goes back to the old copy that an upgrade in place kept, and removes the new generation. Writes that the store
/// accepted after the upgrade are lost: the call refuses when there is one, unless `lose_writes`.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::span::SCHEMA_VERSION;

    /// The table has one step for each number from the oldest source to this build's, in order, and no other.
    #[test]
    fn every_number_from_the_oldest_source_has_its_step() {
        let numbers: Vec<u32> = STEPS.iter().map(|s| s.from).collect();
        assert_eq!(numbers, (crate::door::OLDEST_SOURCE..SCHEMA_VERSION).collect::<Vec<u32>>());
    }
}
