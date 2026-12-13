//! Is the term file (`.term`) of a segment in memory? A list of the traces index asks, for each segment it reads
//! (ANU-132, D552, D553). A list of spans with words asks it too, of the span index (word.rs `few`, D-WP-4).
//!
//! A list can read a string (a trace id, a name) from the dictionary of its column, a block that is unpacked and
//! walked, or from the term dictionary of the field, one path of an FST. In memory the path is much less work than the
//! block. From a disk it costs more: the path lies in more pages of the file (F142: the first list of one user after a
//! restart waited 141 times for the disk, not 86). From a bucket it costs most: the open of a term dictionary reads all
//! of it. So a list reads the terms of a segment only when the file is in memory, and else it goes the way of before.
//!
//! The system says what is in memory (`mincore`). After a process starts again the files mostly still are. After the
//! machine starts again, or the store moves to another one, they are not: the lists that meet such a file go the old way. A
//! file that enough lists met is worth its read: when the last of them has its answer the system is asked to read it, one
//! file for one list.
//!
//! A store on folders that the caller gave (`Store::open_on`: a bucket, the standby of a cluster) has no `TermFiles`:
//! its files are no memory maps.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tantivy::directory::{Directory, ManagedDirectory, OwnedBytes};
use tantivy::index::SegmentId;
use tantivy::SegmentReader;

use crate::store::testing;

/// The pages of a file that are looked at, spread from its first to its last. It is a sample: a wrong yes costs some waits
/// for the disk, never a wrong answer.
const LOOKS: usize = 16;
/// A file that was in memory is not looked at again for this long: a look is an open and up to `LOOKS` calls of the
/// system, for each segment of each list.
const AGAIN: Duration = Duration::from_secs(1);
/// A file is read into memory when lists did not find it there so many times (a list asks once or twice). Not for the first
/// lists: a person who opens the viewer on a cold machine would wait behind a read of many megabytes, and it saves some
/// hundred microseconds of a list.
const MISSES: u32 = 16;
/// A larger file is not read into memory for the lists: its segment goes the old way until something else reads it. (A file
/// that was just written is in memory, whatever its size.) 50,000 traces are about 11 MB (F142).
const LOAD_BYTES: usize = 16 << 20;
/// The same for the span index: its term files have the words of the texts. `few` asks only in an index of at most
/// 1,000,000 documents: the largest files of such stores had 19 to 29 MB (F-WP-3).
const LOAD_SPANS: usize = 32 << 20;
/// A file is read into memory for the lists at most once in this time: a machine with too little memory would read it
/// again and again.
const READ_AGAIN: Duration = Duration::from_secs(600);
/// The most segments that are known (merges make new ones all the time). Then it starts again with none.
const KNOWN: usize = 4_096;

/// The term files of one index of a store on a path.
pub(crate) struct TermFiles {
    dir: ManagedDirectory,
    known: Mutex<HashMap<SegmentId, Known>>,
    /// The file to read when the list that met it has its answer.
    wanted: Mutex<Option<OwnedBytes>>,
    /// A larger file is not read into memory for the lists (`LOAD_BYTES`, `LOAD_SPANS`).
    load: usize,
}

#[derive(Clone, Copy, Default)]
struct Known {
    /// When it was seen in memory. None: it was not, at the last look.
    there: Option<Instant>,
    /// How often a list did not find it in memory, since the last read.
    missed: u32,
    /// When the system was last asked to read it.
    read: Option<Instant>,
}

/// What a list asks (`Store::terms`).
#[derive(Clone)]
pub(crate) struct Terms {
    files: Arc<TermFiles>,
    /// `testing::TERM_FILES` of the thread that called the list: the answer, in place of the system.
    told: Option<fn(&SegmentReader) -> bool>,
}

impl Terms {
    pub(crate) fn of(files: &Arc<TermFiles>) -> Terms {
        Terms { files: files.clone(), told: testing::TERM_FILES.get() }
    }

    /// The term file of this segment is in memory.
    pub(crate) fn there(&self, seg: &SegmentReader) -> bool {
        self.told.map_or_else(|| self.files.there(seg.segment_id()), |told| told(seg))
    }
}

/// Reads a file that is worth it (`MISSES`), when the list ends.
pub(crate) struct After(pub(crate) Option<Terms>);

impl Drop for After {
    fn drop(&mut self) {
        if let Some(t) = &self.0 {
            t.files.load();
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl TermFiles {
    /// Of the traces index, or of the span index (`spans`).
    pub(crate) fn new(index: &tantivy::Index, spans: bool) -> Arc<TermFiles> {
        let load = if spans { LOAD_SPANS } else { LOAD_BYTES };
        Arc::new(TermFiles { dir: index.directory().clone(), known: Mutex::default(), wanted: Mutex::default(), load })
    }

    fn there(&self, id: SegmentId) -> bool {
        if lock(&self.known).get(&id).and_then(|k| k.there).is_some_and(|at| at.elapsed() < AGAIN) {
            return true;
        }
        if cfg!(not(unix)) {
            return false; // no such question there: the lists stay as they were before
        }
        let file = self.dir.open_read(Path::new(&format!("{}.term", id.uuid_string()))).ok().and_then(|f| f.read_bytes().ok());
        let Some(file) = file else { return false }; // the list reads the column, and tells an error of its own
        let there = in_memory(&file);
        let mut known = lock(&self.known);
        if known.len() >= KNOWN {
            known.clear();
        }
        let k = known.entry(id).or_default();
        k.there = there.then(Instant::now);
        if !there {
            k.missed = k.missed.saturating_add(1);
            let mut wanted = lock(&self.wanted);
            if k.missed >= MISSES && file.len() <= self.load && k.read.is_none_or(|at| at.elapsed() >= READ_AGAIN) && wanted.is_none() {
                (k.missed, k.read) = (0, Some(Instant::now()));
                *wanted = Some(file);
            }
        }
        there
    }

    fn load(&self) {
        let Some(file) = lock(&self.wanted).take() else { return };
        // On a thread of its own: the system can make the caller wait until its queue has room. With no thread to have,
        // the lists stay as they were before.
        let _ = std::thread::Builder::new().name("magpie-term-file".into()).spawn(move || read_ahead(&file));
    }
}

/// Are the pages of this memory map in memory (in the page cache of the system, also when this process never read
/// them)? `LOOKS` of them are asked for.
#[cfg(unix)]
fn in_memory(map: &[u8]) -> bool {
    // SAFETY: a question about the system, with no pointer.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(1) as usize;
    let Some(end) = map.len().checked_sub(1) else { return true };
    let (first, last) = (map.as_ptr() as usize / page, (map.as_ptr() as usize + end) / page);
    let n = (last - first + 1).min(LOOKS);
    (0..n).all(|i| {
        let at = first + (last - first) * i / (n - 1).max(1);
        let mut answer = 0u8;
        // SAFETY: the page holds a byte of `map`, so it is mapped for as long as `map` lives; `mincore` reads nothing of it
        // and writes one byte for one page.
        let done = unsafe { libc::mincore((at * page) as *mut libc::c_void, 1, (&raw mut answer).cast()) } == 0;
        done && answer & 1 == 1
    })
}

/// Asks the system to read this memory map into memory. It is not an error when it does not.
#[cfg(unix)]
fn read_ahead(map: &[u8]) {
    // SAFETY: a question about the system, with no pointer.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(1) as usize;
    // In small parts: Linux reads of one advice only as much as one request to the disk can have, and drops the rest.
    for part in map.chunks(64 << 10) {
        let first = part.as_ptr() as usize / page * page;
        // SAFETY: from the page of the first byte to the last byte of `part`, all mapped for as long as `map` lives. The
        // advice changes no byte.
        unsafe { libc::madvise(first as *mut libc::c_void, part.as_ptr() as usize + part.len() - first, libc::MADV_WILLNEED) };
    }
}

#[cfg(not(unix))]
fn in_memory(_: &[u8]) -> bool {
    false
}

#[cfg(not(unix))]
fn read_ahead(_: &[u8]) {}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A file that was just written is in memory, with no page of the map read yet. Pages that were thrown out are not,
    /// and one of them is enough for the answer no.
    #[test]
    fn the_system_says_what_is_in_memory() {
        use std::os::fd::AsRawFd;
        let path = std::env::temp_dir().join(format!("magpie-in-memory-{}", std::process::id()));
        let bytes: Vec<u8> = (0..4u32 << 20).map(|i| (i / 7) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let f = std::fs::File::open(&path).unwrap();
        let len = bytes.len();
        // SAFETY: a new map of the whole file; nobody changes the file.
        let at = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, f.as_raw_fd(), 0) };
        assert_ne!(at, libc::MAP_FAILED);
        // SAFETY: `len` bytes are mapped until `munmap` below.
        let map = unsafe { std::slice::from_raw_parts(at as *const u8, len) };
        assert!(in_memory(map) && in_memory(&map[..1]) && in_memory(&map[..0]));
        f.sync_all().unwrap();
        #[cfg(target_os = "linux")]
        // SAFETY: the descriptor belongs to `f`.
        unsafe {
            libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED)
        };
        #[cfg(target_os = "macos")]
        // SAFETY: the whole map.
        unsafe {
            libc::msync(at, len, libc::MS_INVALIDATE)
        };
        if in_memory(map) {
            // A file system that is memory (tmpfs) keeps every page.
            println!("SKIPPED: this file system does not let its pages go");
        } else {
            assert_eq!(map[0], bytes[0]);
            assert!(!in_memory(map), "one page came back, not all");
            read_ahead(&map[1..]);
            let end = Instant::now() + Duration::from_secs(60);
            while !in_memory(map) {
                assert!(Instant::now() < end, "the system was asked to read the file and did not");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(map == bytes);
        }
        // SAFETY: the map of above, with no borrow of it left.
        unsafe { libc::munmap(at, len) };
        std::fs::remove_file(&path).unwrap();
    }
}
