//! The switch of a whole store folder from one state to another, made by a program that is not a writer of the store
//! (`magpie_s3::sync`: a folder that follows a bucket), and how a read-only store that is open on the folder sees it.
//!
//! The commits of a writer need no such thing: each `meta.json` names files that never change, and the two indexes of
//! a commit hold the same write-log number (`store::Follow`, ANU-27). A switch can break both rules. A folder whose own
//! writes are dropped can have the write-log number of the new state and other content, so a reader could take one
//! index of each. And a delete file of the new state can have the name of an old one with other bytes (D62), so a
//! reader that just opens the old state could take the new file.
//!
//! So a switch has a token: a small file with new bytes at each switch. The order of a switch: the mark of a download
//! that did not finish (every new open refuses the folder from here on), the new token, the files, the mark goes. A
//! reader reads the token, then looks that no mark is there, then opens its files, then reads the token again: the
//! same bytes say that no file of a switch changed in between. A process that stops in the middle leaves the mark: an
//! open reader keeps what it shows, and the next call of the same program finishes the switch.

use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::store::UNFINISHED_DOWNLOAD;
use crate::Result;

/// The token of the last switch, in the store folder. A name with a dot: nothing of a store (door.rs).
const TOKEN: &str = ".magpie-switch";

/// The bytes of the token. None: no switch was ever made in this folder.
pub(crate) type Token = Option<Vec<u8>>;

fn token(root: &Path) -> Result<Token> {
    match fs::read(root.join(TOKEN)) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Before a reader opens its files: the token, or None while a switch runs (or stopped in the middle). The token is
/// read FIRST: with the mark first, a switch that starts between the two reads would give its own token to a reader
/// that then opens half of its files.
pub(crate) fn before(root: &Path) -> Result<Option<Token>> {
    let t = token(root)?;
    Ok((!root.join(UNFINISHED_DOWNLOAD).exists()).then_some(t))
}

/// After a reader opened its files: did no switch change a file since `before` gave this token?
pub(crate) fn same(root: &Path, before: &Token) -> Result<bool> {
    Ok(token(root)? == *before)
}

/// How long a read-only open waits for a switch that runs.
const WAIT: Duration = Duration::from_secs(2);

/// The door for a read-only open (`door::look`). A folder with the mark AND the record of a store is in a switch, which
/// takes milliseconds: it waits for its end, up to `WAIT`. (A first download has no record until it is whole.)
pub(crate) fn look(root: &Path) -> Result<crate::door::Look> {
    let end = Instant::now() + WAIT;
    loop {
        let res = crate::door::look(root, false);
        let switching = res.is_err() && root.join(UNFINISHED_DOWNLOAD).exists() && root.join(crate::door::RECORD).exists();
        if !switching || Instant::now() >= end {
            // The mark can go between the two looks: the door again, with no mark.
            return if res.is_err() && !switching { crate::door::look(root, false) } else { res };
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Starts a switch of the store folder `root`: the mark (on the drive before this returns), then the new token. The
/// caller holds the writer lock of the folder. Safe on a folder that has the mark already.
pub(crate) fn begin(root: &Path) -> Result<()> {
    File::create(root.join(UNFINISHED_DOWNLOAD))?.sync_all()?;
    File::open(root)?.sync_all()?;
    use std::hash::{BuildHasher, Hasher};
    let random = || std::collections::hash_map::RandomState::new().build_hasher().finish(); // a new random key each call
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let tmp = root.join(format!("{TOKEN}.tmp"));
    // No flush of it: after a power cut no reader is left that knows the token before.
    fs::write(&tmp, format!("{at:032x}{:016x}{:016x}\n", random(), random()))?;
    fs::rename(&tmp, root.join(TOKEN))?;
    Ok(())
}

/// Ends a switch: the new state is whole and on the drive. The mark goes, and the folder is flushed.
pub(crate) fn end(root: &Path) -> Result<()> {
    fs::remove_file(root.join(UNFINISHED_DOWNLOAD))?;
    File::open(root)?.sync_all()?;
    Ok(())
}
