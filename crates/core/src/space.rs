//! The free space of the volume of a store, and the reserve that a store keeps free on it (D-FULL-a,
//! docs/agent-storage.md "A full disk").
//!
//! A store that writes until the disk is full fails in the middle of a record of its write log, and its writer
//! cannot go on (D101). So a store refuses new DATA (spans and scores) before that. Its writer stays alive, and
//! what makes room still runs: commits, deletes, drops, the retention timer, the purge, and the open after a stop.
//!
//! The rule. A write is taken only when the volume has, free: the reserve `min`, the room that the store still
//! needs for what it has taken (`pending`: the commit of the accepted writes that no commit holds yet, and the new
//! segments of the merges that run), and the room of the write itself (its record in the write log, and its
//! commit). The numbers of that room are `COMMIT_ROOM` and `MERGE_ROOM` (measured, F98): the commit of one
//! byte of accepted text can need more than 1.4 bytes of disk. So after every accepted write the
//! volume still has the reserve and room for every commit that waits, whenever it comes, and for the open that
//! applies the write log again after a stop.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Instant;

use crate::{Error, Result};

/// The default reserve is one part in this many of the volume (5%), at least `LEAST` and at most `MOST` bytes.
/// `LEAST`: a volume keeps free space of its own that no write gets (seen on APFS disk images: writes fail with
/// 1.3 MB free of 40 MB, and with 2.7 MB of 64 MB), and a commit needs room for more than its segments.
const SHARE: u64 = 20;
const LEAST: u64 = 16 << 20;
const MOST: u64 = 1 << 30;

/// The room on disk that the commit of one byte of accepted text can need (F98). Measured on a text of words
/// that are all different (the worst case of the word list; real text needs about half of its bytes): 16.0 MB of
/// accepted text had 19.7 MB of segment files (1.23 times) when its commit ran out of room, and the free space of
/// the volume (APFS) had gone down by 1.15 times the bytes that the files had grown (a file that grows by small
/// writes gets more blocks than its length, F83). So more than 1.4, for a commit that had not ended: 3, with a
/// margin of two.
pub(crate) const COMMIT_ROOM: u64 = 3;

/// The room that a merge can need for each byte of the segments it joins: its new segment is at most as large as
/// its parts, and the file system can give it more blocks than its length (as above).
pub(crate) const MERGE_ROOM: u64 = 2;

/// The room that an open is tried with, for each byte of its write log (`open_room`): what was measured, with no
/// margin. A try that fails for room leaves the store open read-only, and comes again.
const OPEN_ROOM: u64 = 2;

/// A reading of the free space is used again for this long, while it is above two times the reserve. Under that,
/// every write reads it again: the last megabytes go fast.
const FRESH_MS: u64 = 50;

/// `pretend`: no test value is set.
const REAL: u64 = u64::MAX;

/// (free, total) bytes of the volume that holds `dir`. Free: the blocks that a process with no special right can
/// take (`f_bavail`). A volume that reports a size of 0 gives no numbers (some network and FUSE file systems, and
/// the automount folders of macOS): an error, so its free space is "not known", never "none".
#[cfg(unix)]
pub(crate) fn volume(dir: &Path) -> std::io::Result<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).map_err(std::io::Error::other)?;
    // SAFETY: `path` is a C string that lives over the call, and `st` is a whole `statvfs` that the call fills.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut st) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    if st.f_blocks == 0 {
        return Err(std::io::Error::other("the volume reports no size"));
    }
    // The block counts are 32 bits on macOS and 64 on Linux: `as u64` for both.
    let block = st.f_frsize as u64;
    Ok(((st.f_bavail as u64).saturating_mul(block), (st.f_blocks as u64).saturating_mul(block)))
}

/// No `statvfs`: the free space is not known, and the reserve is off.
#[cfg(not(unix))]
pub(crate) fn volume(_: &Path) -> std::io::Result<(u64, u64)> {
    Err(std::io::Error::other("the free space of a volume is not read on this system"))
}

/// Is the volume of `dir` of a kind that makes no hard link: FAT or exFAT? It makes no file to find out. False: it makes
/// them, or it is a kind that may make none (a network or FUSE volume).
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn makes_no_links(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return false };
    // SAFETY: `path` is a C string that lives over the call, and `st` is a whole `statfs` that the call fills.
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(path.as_ptr(), &mut st) } != 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    return matches!(st.f_type as u64 & 0xFFFF_FFFF, 0x4d44 | 0x2011_BAB0); // MSDOS_SUPER_MAGIC, EXFAT_SUPER_MAGIC
    #[cfg(target_os = "macos")]
    return {
        let name: Vec<u8> = st.f_fstypename.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
        matches!(&name[..], b"msdos" | b"exfat")
    };
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn makes_no_links(_: &Path) -> bool {
    false
}

/// The reserve of one open store, and its readings of the free space.
pub(crate) struct Space {
    dir: PathBuf,
    /// The reserve in bytes. 0: off.
    min: u64,
    /// The last reading, and when it was made (ms since `start`).
    free: AtomicU64,
    at: AtomicU64,
    start: Instant,
    /// `testing::free_bytes`: the free space that this store sees, or `REAL`.
    pub(crate) pretend: Arc<AtomicU64>,
    /// Writes that `room` refused since the store opened.
    refused: AtomicU64,
    /// The room that the last write needed for itself if it was refused; 0 after a write that passed. For `low`: a store whose last write was refused is under its reserve until such a write would
    /// pass.
    margin: AtomicU64,
}

impl Space {
    /// `min_free`: `Options::min_free_bytes`. `None`: 5% of the volume, at least 16 MiB and at most 1 GiB. A volume
    /// whose size cannot be read has no reserve.
    pub fn new(dir: &Path, min_free: Option<u64>, pretend: Option<u64>) -> Space {
        let min = min_free.unwrap_or_else(|| volume(dir).map_or(0, |(_, total)| default_reserve(total)));
        Space { dir: dir.to_path_buf(), min, free: AtomicU64::new(u64::MAX), at: AtomicU64::new(u64::MAX), start: Instant::now(), pretend: Arc::new(AtomicU64::new(pretend.unwrap_or(REAL))), refused: AtomicU64::new(0), margin: AtomicU64::new(0) }
    }

    pub fn min(&self) -> u64 {
        self.min
    }

    /// The free bytes of the volume: a reading of at most `FRESH_MS` ago while that was above two times the reserve,
    /// else a new one. A volume that cannot be read counts as one with room (the write then fails by itself, or not).
    pub fn free(&self) -> u64 {
        let pretend = self.pretend.load(Relaxed);
        if pretend != REAL {
            return pretend;
        }
        let now = self.start.elapsed().as_millis() as u64;
        let (last, at) = (self.free.load(Relaxed), self.at.load(Relaxed));
        if at != u64::MAX && now.saturating_sub(at) < FRESH_MS && last >= self.min.saturating_mul(2) {
            return last;
        }
        let free = volume(&self.dir).map_or(u64::MAX, |(free, _)| free);
        self.free.store(free, Relaxed);
        self.at.store(now, Relaxed);
        free
    }

    /// None: the store takes new data. Else (free, the reserve): the volume has less than the reserve and the room
    /// for the `pending` bytes, or the last write was refused and a write of its size would still be refused. It
    /// needs no write to end: with room again it is None.
    pub fn low(&self, pending: u64) -> Option<(u64, u64)> {
        if self.min == 0 {
            return None;
        }
        let free = self.free();
        (free < self.min.saturating_add(pending).saturating_add(self.margin.load(Relaxed))).then_some((free, self.min))
    }

    /// Is there room for a write that needs `own` bytes of disk, while the store still needs `pending` for what it
    /// has taken (the rule of the module doc)? The error of a refused write, which is counted.
    pub fn room(&self, pending: u64, own: u64) -> Result<()> {
        if self.min == 0 {
            return Ok(());
        }
        let free = self.free();
        if free >= self.min.saturating_add(pending).saturating_add(own) {
            self.margin.store(0, Relaxed);
            return Ok(());
        }
        self.margin.store(own, Relaxed);
        self.refused.fetch_add(1, Relaxed);
        Err(Error::Io(std::io::Error::new(std::io::ErrorKind::StorageFull, full(free, self.min, pending))))
    }

    /// Writes that `room` refused since the store opened.
    pub fn refused(&self) -> u64 {
        self.refused.load(Relaxed)
    }

    /// Is there room for a merge that needs `bytes` bytes of disk, while the store still needs `pending` for what
    /// it has taken? With no reserve every merge has room, as before there was one.
    pub fn merge_room(&self, pending: u64, bytes: u64) -> bool {
        self.min == 0 || self.free() >= self.min.saturating_add(pending).saturating_add(bytes)
    }
}

/// The default reserve of a store on a volume of `total` bytes (`Options::min_free_bytes` None): 5%, at least 16 MiB
/// and at most 1 GiB. A backup onto the volume of a store leaves it free too (backup.rs).
pub(crate) fn default_reserve(total: u64) -> u64 {
    (total / SHARE).clamp(LEAST, MOST)
}

/// The text of the error of `Space::room`. It starts with `DISK_FULL:` (a caller can look for that).
pub(crate) fn full(free: u64, min: u64, pending: u64) -> String {
    format!(
        "DISK_FULL: the volume of the store has {free} bytes free. The store keeps {min} bytes free (min_free_bytes) and {pending} more for the commits and merges \
         of what it has accepted: there is no room for this write. Queries, deletes, drops and the purge still work. \
         Free space on the volume, or drop or delete old data: writes are taken again when there is room"
    )
}

/// The least room in which an open for writing is tried, whatever the reserve is.
const OPEN_NEEDS: u64 = 1 << 20;

/// The room of an open for writing of a store folder that is there: (the bytes it has, the bytes it needs).
/// It needs: two times the bytes of its write log (the open applies them again and commits them: `OPEN_ROOM`), and
/// on top the reserve of the store, at least 1 MiB. That is the reserve that its writes keep (`Space::new` with
/// `min_free`: the bytes that were asked for, or by default 5% of the volume and at most 1 GiB), and the one that
/// a start of the server asks for (`low_space`). It was 5% of the volume with no upper limit: on a volume of
/// 1 TiB a server waited for 51 GiB free before it opened its store again, and a start of the same server did not
/// (the review of 99dd8a2, M3). It has: the free bytes of the volume, and the bytes of the segment files that no
/// commit names (an open removes them first: `remove_unfinished`). The owner of a store that cannot write asks
/// this before it closes the store to open it again: a try with no room would end with a store that is not open
/// at all. None: the folder or its volume cannot be read.
pub(crate) fn open_room(dir: &Path, min_free: Option<u64>) -> Option<(u64, u64)> {
    let (free, _) = volume(dir).ok()?;
    // The files of the store: in the store folder, or in its generation (door.rs `live`).
    let (log, unfinished) = log_and_unfinished(&crate::door::live(dir).unwrap_or_else(|_| dir.to_path_buf()));
    Some(open_sum(free, Space::new(dir, min_free, None).min(), log, unfinished))
}

/// `open_room` from its numbers: the free bytes of the volume, the reserve of the store, the bytes of the write
/// log, and the bytes of the segment files that no commit names.
fn open_sum(free: u64, min: u64, log: u64, unfinished: u64) -> (u64, u64) {
    let reserve = min.max(OPEN_NEEDS);
    (free.saturating_add(unfinished), log.saturating_mul(OPEN_ROOM).saturating_add(reserve))
}

/// Of a store folder: (the bytes of its write log, the bytes of the segment files of both indexes that no commit
/// names).
fn log_and_unfinished(dir: &Path) -> (u64, u64) {
    let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    let files = |d: &Path| std::fs::read_dir(d).map(|list| list.flatten().map(|e| e.path()).collect::<Vec<_>>()).unwrap_or_default();
    let log: u64 = files(&dir.join("wal")).iter().filter(|p| p.extension().is_some_and(|x| x == "log")).map(|p| size(p)).sum();
    // The segment files that the last commit of an index does not name: a name of 32 hex digits before its first
    // dot, which `meta.json` does not list (the rule of `remove_unfinished` in store.rs).
    let unfinished = |index: &Path| -> u64 {
        let Ok(meta) = std::fs::read_to_string(index.join("meta.json")) else { return 0 };
        let living: std::collections::HashSet<String> = crate::json::from_str(&meta) // the plain reader (crates/core/AGENTS.md, "JSON")
            .ok()
            .and_then(|m| m["segments"].as_array().map(|v| v.iter().filter_map(|s| s["segment_id"].as_str().map(|id| id.replace('-', ""))).collect()))
            .unwrap_or_default();
        let segment = |p: &Path| p.file_name().and_then(|n| n.to_str()).and_then(|n| n.split('.').next()).filter(|stem| stem.len() == 32 && stem.bytes().all(|b| b.is_ascii_hexdigit())).map(str::to_string);
        files(index).iter().filter(|p| p.is_file() && segment(p).is_some_and(|stem| !living.contains(&stem))).map(|p| size(p)).sum()
    };
    (log, unfinished(dir).saturating_add(unfinished(&dir.join("traces"))))
}

/// Has the volume of a store folder too little room to open the store for writing: under its reserve
/// (`min_free`: `Options::min_free_bytes`), or under 1 MiB? Some((free, the bytes it needs)). The folder need not be
/// there yet: the nearest folder above it that is there says which volume. None also when the volume cannot be read.
pub(crate) fn low_space(dir: &Path, min_free: Option<u64>) -> Option<(u64, u64)> {
    let dir = if dir.is_absolute() { dir.to_path_buf() } else { std::env::current_dir().ok()?.join(dir) };
    let there = dir.ancestors().find(|p| p.exists())?;
    let (free, _) = volume(there).ok()?;
    let need = Space::new(there, min_free, None).min().max(OPEN_NEEDS);
    (free < need).then_some((free, need))
}

/// The volume of a folder that is there: (its free bytes, the reserve of a store on it: `Space::new` with `min_free`).
/// None: the volume cannot be read, so nothing is known.
pub(crate) fn free_and_reserve(dir: &Path, min_free: Option<u64>) -> Option<(u64, u64)> {
    let (free, total) = volume(dir).ok()?;
    Some((free, min_free.unwrap_or_else(|| default_reserve(total))))
}

/// Is this the error of a disk with no room (`ENOSPC`, a quota)? By the kind of an I/O error, or by the text of the
/// system's error inside an error that was wrapped on its way (Tantivy's errors, the errors of the write log).
pub(crate) fn disk_full(e: &Error) -> bool {
    let by_text = |text: String| text.contains("No space left on device") || text.contains("os error 28") || text.contains("Disk quota exceeded") || text.contains("DISK_FULL:");
    match e {
        Error::Io(io) => matches!(io.kind(), std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded) || by_text(io.to_string()),
        Error::Index(t) => by_text(t.to_string()),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The volume of the temporary folder has a size, and some of it is free.
    #[test]
    fn the_volume_of_a_folder_is_read() {
        let (free, total) = volume(&std::env::temp_dir()).unwrap();
        assert!(total > 0 && free <= total, "free {free}, total {total}");
        assert!(volume(Path::new("/no/such/folder/of/magpie")).is_err());
    }

    /// The default reserve is 5% of the volume and at most 1 GiB; a given one is taken as it is; 0 is off.
    #[test]
    fn the_reserve_and_its_error() {
        let dir = std::env::temp_dir();
        let (_, total) = volume(&dir).unwrap();
        assert_eq!(Space::new(&dir, None, None).min(), (total / 20).clamp(16 << 20, 1 << 30));
        let s = Space::new(&dir, Some(1_000), Some(999));
        assert_eq!((s.low(0), s.refused()), (Some((999, 1_000)), 0));
        let e = s.room(0, 0).unwrap_err();
        assert!(matches!(&e, Error::Io(io) if io.kind() == std::io::ErrorKind::StorageFull) && e.to_string().starts_with("io: DISK_FULL: the volume of the store has 999 bytes free. The store keeps 1000 bytes free"), "{e}");
        assert!(disk_full(&e) && s.refused() == 1);
        // The rule: the reserve, what the store still needs, and the room of the write.
        s.pretend.store(1_000, Relaxed);
        assert!(s.room(0, 0).is_ok() && s.low(0).is_none());
        assert!(s.room(1, 0).is_err() && s.low(1) == Some((1_000, 1_000)) && s.room(0, 1).is_err());
        s.pretend.store(1_000 + 300 + 100, Relaxed);
        assert!(s.room(300, 100).is_ok() && s.room(301, 100).is_err() && s.room(300, 101).is_err());
        assert_eq!(s.refused(), 5);
        // After a refused write the store is "low" until a write of that size would pass: here 1,000 + 300 + 101.
        assert_eq!(s.low(300), Some((1_400, 1_000)));
        s.pretend.store(1_401, Relaxed);
        assert_eq!(s.low(300), None);
        s.pretend.store(1_400, Relaxed);
        assert!(s.room(300, 100).is_ok() && s.low(300).is_none(), "a write that passed ends it too");
        // A merge: the reserve, what the store still needs, and the room of its new segment.
        assert!(s.merge_room(300, 100) && !s.merge_room(300, 101) && off_reserve(&dir).merge_room(u64::MAX, u64::MAX));
        // Off: also with no byte free.
        fn off_reserve(dir: &Path) -> Space {
            Space::new(dir, Some(0), Some(0))
        }
        let off = off_reserve(&dir);
        assert!(off.room(1 << 40, 1 << 40).is_ok() && off.low(1 << 40).is_none());
        // A folder that is not there: no reserve by default, and no reading refuses a write.
        let gone = Space::new(Path::new("/no/such/folder/of/magpie"), None, None);
        assert_eq!(gone.min(), 0);
        assert!(Space::new(Path::new("/no/such/folder/of/magpie"), Some(1 << 40), None).room(0, 1).is_ok());
        // The room of an open: the volume of the temporary folder has more than 1 MiB, and less than 2^62 bytes.
        assert_eq!(low_space(&dir.join("not/there/yet"), Some(0)), None);
        assert!(matches!(low_space(&dir, Some(1 << 62)), Some((free, need)) if need == 1 << 62 && free < need));
        // The error of a full disk, by its kind and by its text.
        assert!(disk_full(&Error::Io(std::io::Error::from_raw_os_error(28))));
        assert!(disk_full(&Error::Io(std::io::Error::other("an append to x failed (No space left on device (os error 28)); a part of the record can be in the file"))));
        assert!(!disk_full(&Error::Io(std::io::Error::other("another writer has this store open"))) && !disk_full(&Error::ReadOnly));
    }

    /// A volume that reports a size of 0 has no numbers: its free space is not known, a store on it has no reserve
    /// by default, and a reserve that was asked for refuses nothing (it cannot be measured). Without this rule a
    /// store on such a volume refused every write. (macOS has one such volume at a fixed place: the automount
    /// folder `/System/Volumes/Data/home`.)
    #[cfg(target_os = "macos")]
    #[test]
    fn a_volume_that_reports_no_size_has_no_reserve() {
        let dir = Path::new("/System/Volumes/Data/home");
        if !dir.is_dir() {
            return; // not on this Mac
        }
        assert!(volume(dir).is_err(), "{:?}", volume(dir));
        let by_default = Space::new(dir, None, None);
        assert_eq!((by_default.min(), by_default.low(0)), (0, None));
        by_default.room(0, 1 << 40).unwrap();
        let asked = Space::new(dir, Some(1 << 30), None);
        asked.room(1 << 30, 1 << 40).unwrap();
        assert_eq!((asked.low(0), asked.refused(), asked.merge_room(0, 1 << 40)), (None, 0, true));
        assert_eq!((open_room(dir, None), low_space(dir, None)), (None, None));
    }

    /// The room of an open for writing (`open_room`). It needs two times the bytes of the write log and the
    /// reserve of the store (the one of its writes: never 5% of a large volume), at least 1 MiB. It has the free
    /// bytes and the bytes of the segment files that no commit names, in both indexes. Other files do not count: a
    /// file of the log folder that is no log file, the files of a segment of the last commit, a file that is no
    /// segment file.
    #[test]
    fn the_room_of_an_open() {
        let dir = std::env::temp_dir().join(format!("magpie-space-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["wal", "traces"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        let put = |name: &str, bytes: usize| std::fs::write(dir.join(name), vec![b'x'; bytes]).unwrap();
        put("wal/00000001.log", 1_000);
        put("wal/00000002.log", 500);
        put("wal/00000003.tmp", 70);
        let (living, other, third) = ("0".repeat(30) + "aa", "0".repeat(30) + "bb", "0".repeat(30) + "cc");
        std::fs::write(dir.join("meta.json"), r#"{"segments":[{"segment_id":"00000000-0000-0000-0000-0000000000aa","max_doc":1}],"opstamp":1}"#).unwrap();
        put(&format!("{living}.store"), 2_000);
        put(&format!("{other}.store"), 3_000);
        put(&format!("{other}.7.del"), 100);
        put(".managed.json", 10);
        put("store.json", 40);
        std::fs::write(dir.join("traces/meta.json"), r#"{"segments":[],"opstamp":1}"#).unwrap();
        put(&format!("traces/{third}.term"), 400);
        assert_eq!(log_and_unfinished(&dir), (1_500, 3_500));
        // A store folder with no index yet, and a folder that is not there.
        assert_eq!((log_and_unfinished(&dir.join("wal")), log_and_unfinished(&dir.join("none"))), ((0, 0), (0, 0)));

        const MIB: u64 = 1 << 20;
        // (free, the reserve, the log, the files of no commit) -> (it has, it needs)
        assert_eq!(open_sum(10 * MIB, 0, 1_500, 3_500), (10 * MIB + 3_500, 3_000 + MIB), "with no reserve: 1 MiB");
        assert_eq!(open_sum(10 * MIB, 64 * MIB, 1_500, 0), (10 * MIB, 3_000 + 64 * MIB), "the reserve of the store");
        assert_eq!(open_sum(0, 1 << 30, 0, 0), (0, 1 << 30), "the largest default reserve, on a volume of any size");
        assert_eq!(open_sum(u64::MAX, u64::MAX, u64::MAX, u64::MAX), (u64::MAX, u64::MAX), "no overflow");
        // The call reads the folder and its volume: the reserve is the one of a store there (`Space::new`).
        // (A system with no `statvfs` knows no volume: `open_room` is None there.)
        if let Ok((_, total)) = volume(&dir) {
            let (have, need) = open_room(&dir, Some(0)).unwrap();
            assert_eq!(need, 3_000 + MIB);
            assert!(have >= 3_500);
            assert_eq!(open_room(&dir, Some(total)).unwrap().1, 3_000 + total, "a reserve that was asked for");
            assert_eq!(open_room(&dir, None).unwrap().1, 3_000 + (total / SHARE).clamp(LEAST, MOST), "the default reserve");
            assert_eq!(open_room(&dir, None).unwrap().1, 3_000 + Space::new(&dir, None, None).min());
        }
        assert_eq!(open_room(&dir.join("none"), Some(0)), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
