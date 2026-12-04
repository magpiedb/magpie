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
    /// Reads, deletes, locks and change watching stay Tantivy's.
    inner: MmapDirectory,
    root: PathBuf,
    /// Told of every `meta.json` this folder writes (`Store::on_commit`), with the index: 0 spans, 1 traces.
    commits: Option<(Arc<Commits>, usize)>,
}

impl IndexDir {
    pub fn open(root: &Path) -> Result<IndexDir, OpenDirectoryError> {
        Ok(IndexDir { inner: MmapDirectory::open(root)?, root: root.to_path_buf(), commits: None })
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
fn to_disk(f: &File) -> io::Result<()> {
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
    fn terminate_ref(&mut self, _: AntiCallToken) -> io::Result<()> {
        self.0.flush()?;
        to_disk(&self.0)
    }
}

static TMP: AtomicU64 = AtomicU64::new(0);

impl Directory for IndexDir {
    fn get_file_handle(&self, path: &Path) -> Result<Arc<dyn FileHandle>, OpenReadError> {
        self.inner.get_file_handle(path)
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
            self.sync_directory()?; // the new name is on stable storage too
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

    fn acquire_lock(&self, lock: &Lock) -> Result<DirectoryLock, LockError> {
        self.inner.acquire_lock(lock)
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
