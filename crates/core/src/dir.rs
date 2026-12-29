//! The folder of one index on local disk.
//!
//! Tantivy's own folder type (`MmapDirectory`) makes every file it writes durable on its own: a disk flush per
//! segment file, and one more per file for its list of managed files. On macOS each of these is a full drive
//! flush (`F_FULLFSYNC`, several ms), about 20 per commit. That doubled the commit time when the store got its
//! second index (FINDINGS F18).
//!
//! This folder type writes each file to the disk with a plain `fsync` (on macOS: to the drive, not through its
//! cache), and flushes the drive where a commit needs it: Tantivy calls `sync_directory` right before it writes
//! `meta.json`, and that flush puts every segment file on stable storage first. `meta.json` itself is flushed,
//! renamed into place, and the folder flushed again. So the order a commit needs still holds: a segment file is
//! on stable storage before `meta.json` names it, and a commit is on stable storage when it returns.
//!
//! On other systems a plain `fsync` already flushes the drive, so this behaves like Tantivy's folder there.
//!
//! Also here: `Pinned`, the read-only view of a folder that a read-only store opens its indexes on.

use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tantivy::directory::error::{DeleteError, LockError, OpenDirectoryError, OpenReadError, OpenWriteError};
use tantivy::directory::{
    AntiCallToken, Directory, DirectoryLock, FileHandle, Lock, MmapDirectory, TerminatingWrite, WatchCallback, WatchHandle, WritePtr,
};

use crate::packed::Packed;
use crate::store::Commits;

const META: &str = "meta.json";

#[derive(Clone, Debug)]
pub(crate) struct IndexDir {
    /// Deletes, locks and change watching stay Tantivy's.
    inner: MmapDirectory,
    /// Reads too. The same folder as `inner`, until `forget`.
    reads: Arc<Mutex<MmapDirectory>>,
    root: PathBuf,
    /// Told of every `meta.json` this folder writes (`Store::on_commit`), with the index: 0 spans, 1 traces.
    commits: Option<(Arc<Commits>, usize)>,
}

impl IndexDir {
    pub fn open(root: &Path) -> Result<IndexDir, OpenDirectoryError> {
        let inner = MmapDirectory::open(root)?;
        Ok(IndexDir { reads: Arc::new(Mutex::new(inner.clone())), inner, root: root.to_path_buf(), commits: None })
    }

    /// Every later read opens its file again (also those of the clones of this value). Tantivy keeps the memory map of
    /// a file by its name for as long as a reader holds it, and a file that was replaced since would be read with its
    /// old bytes: a `.del` with the name of another one, or a damaged file that came again (switch.rs).
    pub fn forget(&self) -> Result<(), OpenDirectoryError> {
        let again = MmapDirectory::open(&self.root)?;
        *self.reads.lock().unwrap_or_else(|e| e.into_inner()) = again;
        Ok(())
    }

    pub fn telling(mut self, commits: &Arc<Commits>, index: usize) -> IndexDir {
        self.commits = Some((commits.clone(), index));
        self
    }

    /// For one change of a file of the folder: refused when the writer store of this folder is closed
    /// (`store::Fence`). The guard is held until the change is done. A folder of a read-only store has no fence.
    fn enter(&self) -> io::Result<Option<std::sync::RwLockReadGuard<'_, bool>>> {
        self.commits.as_ref().map(|(c, _)| c.fence().enter()).transpose()
    }
}

/// Moves a file's data to the disk. On macOS without flushing the drive's cache (`fsync`, not `F_FULLFSYNC`).
pub(crate) fn to_disk(f: &File) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: the descriptor belongs to `f`, which is open for the whole call.
        if unsafe { libc::fsync(f.as_raw_fd()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    f.sync_data()
}

struct FileWriter(File);

impl Write for FileWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(()) // the data goes to the disk once, at the end
    }
}

impl TerminatingWrite for FileWriter {
    /// The end of a new segment file (the buffer in front of it was flushed by its own `terminate`): its space, then
    /// its data to the disk. No `meta.json` names the file yet.
    fn terminate_ref(&mut self, _: AntiCallToken) -> io::Result<()> {
        self.0.flush()?;
        release_slack(&self.0)?;
        to_disk(&self.0)
    }
}

/// Gives back the blocks that the file system holds past the end of a file that grew by small writes (D-s2-10). On
/// APFS a segment file written in pieces of 8 KiB (the buffer of `open_write`) kept megabytes of blocks past its
/// length: `du` of a store was 38 MB more than its file lengths on `small` (F83). A
/// change of the length to one byte more and back gives them back; the bytes of the file stay the same (a change to
/// the same length gives back nothing). Done before the flush of the file and before any `meta.json` names it: a
/// crash between the two changes leaves a file one byte longer that no commit names, which no reader opens and the
/// next writer open deletes (`store::remove_unfinished`). An error of either change fails `terminate`, so Tantivy
/// does not publish the segment. macOS only: the slack was measured on APFS; other systems are not measured.
pub(crate) fn release_slack(f: &File) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let len = f.metadata()?.len();
        let longer = len.checked_add(1).ok_or_else(|| io::Error::other("a segment file of u64::MAX bytes"))?;
        f.set_len(longer)?;
        f.set_len(len)?;
    }
    #[cfg(not(target_os = "macos"))]
    let _ = f;
    Ok(())
}

static TMP: AtomicU64 = AtomicU64::new(0);

impl Directory for IndexDir {
    fn get_file_handle(&self, path: &Path) -> Result<Arc<dyn FileHandle>, OpenReadError> {
        let reads = self.reads.lock().unwrap_or_else(|e| e.into_inner()).clone();
        reads.get_file_handle(path)
    }

    fn delete(&self, path: &Path) -> Result<(), DeleteError> {
        let _open = self.enter().map_err(|e| DeleteError::IoError { io_error: Arc::new(e), filepath: path.to_path_buf() })?;
        self.inner.delete(path)
    }

    fn exists(&self, path: &Path) -> Result<bool, OpenReadError> {
        self.inner.exists(path)
    }

    fn open_write(&self, path: &Path) -> Result<WritePtr, OpenWriteError> {
        // Only the making of the file is fenced: an old thread that has a file open can still write into it. Such a
        // file is in no `meta.json`; the next open of the folder deletes it (`remove_unfinished`).
        let _open = self.enter().map_err(|e| OpenWriteError::wrap_io_error(e, path.to_path_buf()))?;
        let file = OpenOptions::new().write(true).create_new(true).open(self.root.join(path)).map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => OpenWriteError::FileAlreadyExists(path.to_path_buf()),
            _ => OpenWriteError::wrap_io_error(e, path.to_path_buf()),
        })?;
        Ok(BufWriter::new(Box::new(FileWriter(file))))
    }

    fn atomic_read(&self, path: &Path) -> Result<Vec<u8>, OpenReadError> {
        self.inner.atomic_read(path)
    }

    fn atomic_write(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        // `.managed.json` lists the files that garbage collection may delete. If its last change is lost, a file
        // is only left behind: no drive flush for it.
        let quick = path == Path::new(".managed.json");
        if path == Path::new(META) {
            crate::store::testing::before_meta_save(self.commits.as_ref().is_some_and(|(_, i)| *i == 0));
            let pause = crate::store::testing::META_SAVE_PAUSE_MS.load(Ordering::Relaxed);
            if pause > 0 {
                std::thread::sleep(std::time::Duration::from_millis(pause));
            }
        }
        // After the test switches above: a merge that a test holds there is not yet in the fence.
        let _open = self.enter()?;
        // A leading dot: Tantivy never deletes such a file. ponytail: one is left behind after a crash here.
        let tmp = self.root.join(format!(".{}.{}.{}.tmp", path.display(), std::process::id(), TMP.fetch_add(1, Ordering::Relaxed)));
        let res = (|| {
            let mut f = File::create(&tmp)?;
            f.write_all(data)?;
            if quick {
                to_disk(&f)?;
            } else {
                f.sync_data()?; // on macOS: F_FULLFSYNC
            }
            drop(f);
            std::fs::rename(&tmp, self.root.join(path))
        })();
        if res.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        res?;
        if !quick {
            // The new name is on stable storage too.
            let flushed = match path == Path::new(META) && crate::store::testing::fail_folder_flush(&self.root) {
                true => Err(io::Error::other("the flush of the folder failed (a test)")),
                false => self.sync_directory(),
            };
            if let Err(e) = flushed {
                // The file has its new name, and nobody knows if that is on stable storage. The caller gets the error,
                // and its lists in memory stay those of the file before. So from here nothing of this store deletes
                // or replaces a file of its folders: a merge that ends would remove files that the new `meta.json`
                // names (F230). The writer has failed, and the next open reads what the disk has.
                drop(_open);
                if let Some((c, _)) = &self.commits {
                    c.fence().fail(&e);
                }
                return Err(e);
            }
        }
        if path == Path::new(META) {
            if let Some((c, i)) = &self.commits {
                c.note(*i, data); // a commit, or a merge that changed the segment list
            }
        }
        Ok(())
    }

    /// A flush of the folder, and of the drive: every file written before is on stable storage after it.
    fn sync_directory(&self) -> io::Result<()> {
        self.inner.sync_directory()
    }

    /// Tantivy's own (`MmapDirectory::acquire_lock`: the same file, the same kind of lock, so another build of
    /// magpie still sees it), but freed by an unlock when it goes (`store::FileLock`): a copy of the file in a
    /// child process must not keep the index writer of a closed store locked.
    fn acquire_lock(&self, lock: &Lock) -> Result<DirectoryLock, LockError> {
        let file = OpenOptions::new().write(true).create(true).truncate(false).open(self.root.join(&lock.filepath)).map_err(LockError::wrap_io_error)?;
        if lock.is_blocking {
            file.lock().map_err(LockError::wrap_io_error)?;
        } else {
            file.try_lock().map_err(|_| LockError::LockBusy)?; // as Tantivy: any failure is "busy"
        }
        Ok(DirectoryLock::from(Box::new(crate::store::FileLock::held(file))))
    }

    fn watch(&self, watch_callback: WatchCallback) -> tantivy::Result<WatchHandle> {
        self.inner.watch(watch_callback)
    }
}

/// A read-only view of an index folder that shows a chosen `meta.json`. A reader on it opens exactly that commit,
/// whatever the folder holds by then: how a read-only store takes both indexes at one commit (ANU-27). Over the
/// folder that reads the packed `.idx` and `.pos` files (packed.rs).
#[derive(Clone, Debug)]
pub(crate) struct Pinned {
    pub inner: Packed,
    meta: Arc<Mutex<Option<Arc<Vec<u8>>>>>,
}

impl Pinned {
    pub fn new(inner: Packed) -> Pinned {
        Pinned { inner, meta: Arc::default() }
    }

    pub fn pin(&self, meta: &[u8]) {
        *self.meta.lock().unwrap() = Some(Arc::new(meta.to_vec()));
    }

    /// The newest `meta.json` in the folder.
    pub fn newest(&self) -> Result<Vec<u8>, OpenReadError> {
        self.inner.atomic_read(Path::new(META))
    }
}

fn read_only() -> io::Error {
    io::Error::other("a read-only store does not write")
}

impl Directory for Pinned {
    fn get_file_handle(&self, path: &Path) -> Result<Arc<dyn FileHandle>, OpenReadError> {
        self.inner.get_file_handle(path)
    }

    fn delete(&self, path: &Path) -> Result<(), DeleteError> {
        Err(DeleteError::IoError { io_error: Arc::new(read_only()), filepath: path.to_path_buf() })
    }

    fn exists(&self, path: &Path) -> Result<bool, OpenReadError> {
        self.inner.exists(path)
    }

    fn open_write(&self, path: &Path) -> Result<WritePtr, OpenWriteError> {
        Err(OpenWriteError::wrap_io_error(read_only(), path.to_path_buf()))
    }

    fn atomic_read(&self, path: &Path) -> Result<Vec<u8>, OpenReadError> {
        if path == Path::new(META) {
            if let Some(m) = &*self.meta.lock().unwrap() {
                return Ok(m.to_vec());
            }
        }
        self.inner.atomic_read(path)
    }

    fn atomic_write(&self, _: &Path, _: &[u8]) -> io::Result<()> {
        Err(read_only())
    }

    fn sync_directory(&self) -> io::Result<()> {
        Ok(())
    }

    /// Readers take the meta lock while they open segments, so that the writer does not delete their files then.
    fn acquire_lock(&self, lock: &Lock) -> Result<DirectoryLock, LockError> {
        self.inner.acquire_lock(lock)
    }

    fn watch(&self, watch_callback: WatchCallback) -> tantivy::Result<WatchHandle> {
        self.inner.watch(watch_callback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packed::{Cache, Packed, CACHE_BYTES};

    /// Blocks past the end of an open file, made on purpose (macOS `F_PREALLOCATE`, from the end of the file on): the
    /// state that APFS leaves after small writes, but every time. How much APFS leaves by itself varies from run to
    /// run (a probe of three files that grow together by writes of 1,000 bytes: 4 KiB to 0.96 MB per file; whole
    /// loads: F87), so a test cannot wait for it.
    #[cfg(target_os = "macos")]
    fn hold_blocks_past_the_end(path: &Path, bytes: i64) {
        use std::os::fd::AsRawFd;
        let f = OpenOptions::new().write(true).open(path).unwrap();
        let mut store = libc::fstore_t { fst_flags: libc::F_ALLOCATEALL, fst_posmode: libc::F_PEOFPOSMODE, fst_offset: 0, fst_length: bytes, fst_bytesalloc: 0 };
        // SAFETY: the descriptor is open for the call, and `store` is a valid `fstore_t`.
        let r = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_PREALLOCATE, &mut store) };
        assert_ne!(r, -1, "F_PREALLOCATE: {}", io::Error::last_os_error());
    }

    #[cfg(target_os = "macos")]
    fn allocated(path: &Path) -> (u64, u64) {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(path).unwrap();
        (m.len(), m.blocks() * 512)
    }

    /// The flush of the folder fails after `meta.json` took its new name: the save is an error, the file is the new
    /// one, and after it this store deletes and makes no file of the folder (F230).
    #[test]
    fn a_save_that_may_or_may_not_be_there_ends_the_changes_of_its_store() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("magpie-dir-flush-{}-{nanos}", std::process::id()));
        std::fs::create_dir(&d).unwrap();
        let dir = IndexDir::open(&d).unwrap().telling(&Arc::new(Commits::default()), 0);
        let (meta, old) = (Path::new(META), Path::new("old.term"));
        dir.atomic_write(meta, b"one").unwrap();
        drop(dir.open_write(old).unwrap().into_inner().map_err(|_| ()).unwrap());
        *crate::store::testing::FAIL_FOLDER_FLUSH.lock().unwrap() = Some(d.clone());
        assert!(dir.atomic_write(meta, b"two").is_err());
        assert_eq!(std::fs::read(d.join(META)).unwrap(), b"two");
        assert!(dir.delete(old).is_err() && d.join("old.term").exists(), "a file that the new meta.json can name was deleted");
        assert!(dir.open_write(Path::new("new.term")).is_err() && dir.atomic_write(meta, b"three").is_err());
        assert_eq!(std::fs::read(d.join(META)).unwrap(), b"two");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A segment file that holds blocks past its end when Tantivy ends it gives them back (D-s2-10): after its end
    /// it holds no more than its length in blocks of 4 KiB and 64 KiB more, and its bytes are the bytes written. A plain
    /// file and a packed `.idx` (its writer ends the plain writer under it), each written as Tantivy writes (the writer
    /// taken out of the buffer of `open_write`, as `ManagedDirectory` does; pieces of 1,000 bytes), with 8 MiB held past
    /// its end just before its end. The blocks are checked on macOS only, where the slack was measured; on other
    /// systems the test writes and reads the files and checks no blocks.
    #[test]
    fn an_ended_segment_file_gives_back_its_slack() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("magpie-dir-slack-{}-{nanos}", std::process::id()));
        std::fs::create_dir(&d).unwrap();
        let dir = IndexDir::open(&d).unwrap();
        let packed = Packed::new(dir.clone(), &Cache::new(CACHE_BYTES));
        for (name, folder) in [("s.term", &dir as &dyn Directory), ("s.idx", &packed as &dyn Directory)] {
            let mut w = folder.open_write(Path::new(name)).unwrap().into_inner().map_err(|_| ()).unwrap();
            let mut sum = crc32fast::Hasher::new();
            // Bytes that zstd does not pack: a packed file stays as long as a plain one.
            let mut x = 0x9E37_79B9_7F4A_7C15u64;
            let piece: &mut [u8] = &mut [0; 1000];
            for _ in 0..(4 << 20) / piece.len() {
                for b in piece.iter_mut() {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    *b = x as u8;
                }
                sum.update(piece);
                w.write_all(piece).unwrap();
            }
            #[cfg(target_os = "macos")]
            {
                hold_blocks_past_the_end(&d.join(name), 8 << 20);
                let (len, held) = allocated(&d.join(name));
                assert!(held >= len + (7 << 20), "{name}: the test made no slack ({held} bytes allocated for {len})");
            }
            w.terminate().unwrap();
            let h = folder.get_file_handle(Path::new(name)).unwrap();
            assert_eq!(crc32fast::hash(&h.read_bytes(0..h.len()).unwrap()), sum.finalize(), "{name}: the bytes read are not the bytes written");
            #[cfg(target_os = "macos")]
            {
                let (len, held) = allocated(&d.join(name));
                let limit = len.div_ceil(4096) * 4096 + (64 << 10);
                assert!(held <= limit, "{name}: {held} bytes allocated for {len} bytes of file (at most {limit})");
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
