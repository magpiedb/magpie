//! Packed index files (stage 2 of the disk plan; D-s2-1 to D-s2-9 in docs/PLAN.md, F87 in docs/FINDINGS.md).
//!
//! Tantivy's postings (`.idx`) and positions (`.pos`) files of both indexes are kept on disk in blocks of 16 KiB of
//! the bytes that Tantivy wrote (the "logical" bytes of the file). Each block is packed on its own with zstd level 1,
//! or kept raw when packing does not save more than `PAYS` bytes. Every other file (`.term`, `.fast`, `.store`,
//! `.fieldnorm`, `.del`, `meta.json`, `.managed.json`, the locks) is written and read byte for byte as before: the
//! offline probe found that packing `.fast` or `.term` with only a block cache costs seconds per query (Tantivy reads
//! whole columns again and again), and that `.store` is packed already.
//!
//! `Packed` is a Tantivy `Directory` over the folder of one index. Tantivy writes and reads the logical bytes only:
//! a packed file is made by `open_write` (Tantivy writes a file once, from its start to its end) and read by
//! `get_file_handle`, whose handle has the logical length and gives any logical range. Every way of the store to
//! the files of an index goes through it: a writer (`open_index`, `create_index`: new segments, merges, the replay of
//! the write log), a read-only open on a path, `Store::open_on` (also the S3 reader), and `internals::open_index`.
//!
//! The layout of a packed file (version 1, every number little endian):
//!
//! | part | bytes | what |
//! |---|---|---|
//! | head | 16 | magic `MAGPIEPK`, version u32 = 1, block size u32 (16,384) |
//! | blocks | sum of the stored lengths | the blocks, one after another, from byte 16 on, no gap |
//! | table | 12 per block | for each block: kind u32 (0 raw, 1 zstd), stored length u32, CRC-32 of its logical bytes u32 |
//! | tail | 52 | logical length u64, blocks u64, block bytes u64 (sum of the stored lengths), CRC-32 of the table u32, block size u32, zstd level of the writer i32, version u32, CRC-32 of the 40 bytes before it u32, magic `MAGPIEPE` |
//!
//! Every block but the last holds exactly one block size of logical bytes; the last holds the rest (1 byte to one
//! block size). An empty file has no block. The level of the writer (`LEVEL`) is in the tail; a reader needs it for
//! nothing (a zstd frame says how to unpack it), so files of two levels are read alike. The reader (`PackedFile`)
//! is not tied to a kind of file: `packs()` is the one list of the kinds a store packs. The table and the tail are at the end because Tantivy writes a file in
//! one pass: the writer keeps the table in memory (12 bytes per 16 KiB) until `terminate`.
//!
//! The open of a file reads its end only (the tail, then the table: one request on S3). It refuses, with an error
//! that names the file, a file that is shorter than its head and tail, a wrong magic of the tail (a plain file of an
//! earlier build), a tail whose own checksum is wrong, a version that is not 1, a block size that is not a power of
//! two from 1 KiB to 1 MiB, a block count that does not fit the logical length, a table that does not end where the
//! tail starts, a table with a wrong checksum, a kind that is not 0 or 1, a raw block whose stored length is not its
//! logical length, a zstd block that is empty or not smaller than its logical length, and a sum of stored lengths
//! that is not the one in the tail. A read refuses a head that is wrong (checked with the first read of block 0,
//! which reads it in the same request), a zstd block that does not unpack to exactly its logical length, and a block
//! (raw or zstd) whose bytes do not have the checksum of the table. It never gives bytes that it did not check, and
//! it does not panic on a damaged file.
//!
//! Reads: a read inside one block gives a slice of that block (no copy); a read over several raw blocks gives the
//! bytes of the folder (mmap, no copy); a read over several blocks with one zstd block in them is put together once.
//! Unpacked zstd blocks are kept in one cache per store (`Cache`, 16 MiB, counted in bytes; the oldest goes out, and
//! one that was read since it came in or since its last turn gets one more turn: D691). A read longer than a quarter
//! of the cache, and every read of a merge (a thread of Tantivy's merge pool), does not put its blocks into the cache
//! (they would push out every block of the queries); such a thread keeps the last block it unpacked of each file (up
//! to 64 files), so a merge that reads many small lists of one block of each of its files unpacks each block about
//! once. A raw block is read from the folder and checked at every read, and
//! the read gives back the bytes it checked (a change of the file under a running reader is an error, not data; a
//! zstd block is checked when it is unpacked, and the cache holds those checked bytes). The budget counts the blocks
//! the cache holds, not all memory: a slice that Tantivy still holds keeps its block in memory after the cache let
//! it go (as a slice of an mmap keeps its pages), and more (F87, "Limits").

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io::{self, BufWriter, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Weak};

use tantivy::directory::footer::Footer;
use tantivy::directory::error::{DeleteError, LockError, OpenReadError, OpenWriteError};
use tantivy::directory::{
    AntiCallToken, Directory, DirectoryLock, FileHandle, Lock, OwnedBytes, TerminatingWrite, WatchCallback, WatchHandle, WritePtr,
};
use tantivy::HasLen;

/// Logical bytes per block (D-s2-2).
pub(crate) const BLOCK: usize = 16 << 10;
/// The zstd level of the blocks this build writes (D-s2-2). The level is stored in the tail of each file, and a
/// reader needs it for nothing (a zstd frame says how to unpack it): a later build can raise it with no change of
/// the format, and files of both levels are read alike (D-s2-9).
pub(crate) const LEVEL: i32 = 1;
/// A block is kept raw unless zstd saves more than this many bytes (the rule of the offline probe).
pub(crate) const PAYS: usize = 24;
/// The cache of unpacked blocks of one store, in bytes (D-s2-4).
pub const CACHE_BYTES: usize = 16 << 20;

/// Bytes of a file that a check of its checksum reads at once (`sum_ok`).
const CHECK_PIECE: usize = 1 << 20;

const HEAD_MAGIC: &[u8; 8] = b"MAGPIEPK";
const TAIL_MAGIC: &[u8; 8] = b"MAGPIEPE";
const VERSION: u32 = 1;
const HEAD: usize = 16;
const ENTRY: usize = 12;
const TAIL: usize = 52;
const RAW: u32 = 0;
const ZSTD: u32 = 1;

/// The files of a segment that are packed: postings and positions.
pub(crate) fn packs(path: &Path) -> bool {
    matches!(path.extension().and_then(|e| e.to_str()), Some("idx" | "pos"))
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("4 bytes"))
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().expect("8 bytes"))
}

fn damaged(path: &Path, what: impl fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("{}: packed index file: {what}", path.display()))
}

/// One read of the folder under a packed file: exactly the bytes asked for, or an error that names the file. A folder
/// can give back fewer bytes than asked with no error: the S3 reader joins the blocks of its disk cache that it
/// finds, and a cut file of that cache makes a short read (its length comes from the manifest). Every read of a
/// packed file goes through here before a byte of it is sliced or checked.
fn read_exact(raw: &dyn FileHandle, path: &Path, r: Range<usize>) -> io::Result<OwnedBytes> {
    let b = raw.read_bytes(r.clone())?;
    if b.len() != r.len() {
        return Err(damaged(path, format!("a read of bytes {}..{} gave {} bytes (a cut file)", r.start, r.end, b.len())));
    }
    Ok(b)
}

/// Are the bytes of this file of an index folder the ones that Tantivy wrote: the checksum in its footer, the question of
/// `Index::validate_checksum`? It reads the file in pieces of `CHECK_PIECE`: Tantivy's own check reads a file whole,
/// and a packed file is then unpacked whole in memory (a store of 20 GB took 6.8 GB for it on 16 threads, F163).
/// `read` is told the bytes of each piece; its error ends the check.
pub(crate) fn sum_ok(dir: &dyn Directory, file: &Path, read: &mut dyn FnMut(u64) -> crate::Result<()>) -> crate::Result<bool> {
    let (footer, body) = Footer::extract_footer(dir.open_read(file).map_err(tantivy::TantivyError::from)?)?;
    let mut sum = crc32fast::Hasher::new();
    for from in (0..body.len()).step_by(CHECK_PIECE) {
        let to = (from + CHECK_PIECE).min(body.len());
        sum.update(&body.read_bytes_slice(from..to)?);
        read((to - from) as u64)?;
    }
    Ok(sum.finalize() == footer.crc)
}

/// Does this file of an index folder end as a whole file does: the footer of Tantivy, and for a packed file its tail,
/// its table and its last block, each with its checksum? It reads the end only. A file that was cut, or whose end was
/// never written (zeros after a power cut), does not. Wrong bytes in the middle are not seen: `sum_ok`.
pub(crate) fn end_ok(dir: &dyn Directory, file: &Path) -> bool {
    dir.open_read(file).is_ok_and(|f| Footer::extract_footer(f).is_ok())
}

// ---------------------------------------------------------------------------------------------------------------
// Write

/// The writer of one packed file: Tantivy writes the logical bytes into it, it writes the packed file into `out`.
struct PackWriter {
    out: WritePtr,
    /// The logical bytes of the block being filled.
    block: Vec<u8>,
    /// The table so far.
    table: Vec<u8>,
    logical: u64,
    data: u64,
    bsize: usize,
    level: i32,
    zip: zstd::bulk::Compressor<'static>,
    zbuf: Vec<u8>,
    /// An error of a write: the file is not whole, and every later call fails.
    broken: bool,
    /// `terminate` wrote the table and the tail: a later write fails (it would land after the tail).
    done: bool,
}

impl PackWriter {
    fn new(mut out: WritePtr, bsize: usize, level: i32) -> io::Result<PackWriter> {
        let mut head = Vec::with_capacity(HEAD);
        head.extend_from_slice(HEAD_MAGIC);
        head.extend_from_slice(&VERSION.to_le_bytes());
        head.extend_from_slice(&(bsize as u32).to_le_bytes());
        out.write_all(&head)?;
        Ok(PackWriter {
            out,
            block: Vec::with_capacity(bsize),
            table: Vec::new(),
            logical: 0,
            data: 0,
            bsize,
            level,
            zip: zstd::bulk::Compressor::new(level)?,
            zbuf: Vec::with_capacity(zstd::zstd_safe::compress_bound(bsize)),
            broken: false,
            done: false,
        })
    }

    fn check(&self) -> io::Result<()> {
        if self.broken {
            return Err(io::Error::other("a write of this packed index file failed before: the file is not whole"));
        }
        if self.done {
            return Err(io::Error::other("a write after the end of this packed index file"));
        }
        Ok(())
    }

    /// Writes the block being filled: zstd when that saves more than `PAYS` bytes, else raw.
    fn seal(&mut self) -> io::Result<()> {
        if self.block.is_empty() {
            return Ok(());
        }
        let crc = crc32fast::hash(&self.block);
        self.zbuf.clear();
        // An error of the compressor (no room, no memory) keeps the block raw: raw is always right.
        let zipped = self.zip.compress_to_buffer(&self.block[..], &mut self.zbuf).is_ok_and(|n| n + PAYS < self.block.len());
        let (kind, stored) = if zipped { (ZSTD, &self.zbuf[..]) } else { (RAW, &self.block[..]) };
        self.out.write_all(stored)?;
        self.table.extend_from_slice(&kind.to_le_bytes());
        self.table.extend_from_slice(&(stored.len() as u32).to_le_bytes());
        self.table.extend_from_slice(&crc.to_le_bytes());
        self.logical += self.block.len() as u64;
        self.data += stored.len() as u64;
        self.block.clear();
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        self.seal()?;
        let blocks = (self.table.len() / ENTRY) as u64;
        self.out.write_all(&self.table)?;
        let mut tail = Vec::with_capacity(TAIL);
        tail.extend_from_slice(&self.logical.to_le_bytes());
        tail.extend_from_slice(&blocks.to_le_bytes());
        tail.extend_from_slice(&self.data.to_le_bytes());
        tail.extend_from_slice(&crc32fast::hash(&self.table).to_le_bytes());
        tail.extend_from_slice(&(self.bsize as u32).to_le_bytes());
        tail.extend_from_slice(&self.level.to_le_bytes());
        tail.extend_from_slice(&VERSION.to_le_bytes());
        let crc = crc32fast::hash(&tail);
        tail.extend_from_slice(&crc.to_le_bytes());
        tail.extend_from_slice(TAIL_MAGIC);
        debug_assert_eq!(tail.len(), TAIL);
        self.out.write_all(&tail)
    }
}

impl Write for PackWriter {
    fn write(&mut self, mut buf: &[u8]) -> io::Result<usize> {
        self.check()?;
        let n = buf.len();
        while !buf.is_empty() {
            let take = (self.bsize - self.block.len()).min(buf.len());
            self.block.extend_from_slice(&buf[..take]);
            buf = &buf[take..];
            if self.block.len() == self.bsize {
                if let Err(e) = self.seal() {
                    self.broken = true;
                    return Err(e);
                }
            }
        }
        Ok(n)
    }

    /// A flush does not end the block being filled (every block but the last is whole): it flushes `out`.
    fn flush(&mut self) -> io::Result<()> {
        if self.done {
            return Ok(()); // everything went to `out` at the end
        }
        self.check()?;
        self.out.flush()
    }
}

impl TerminatingWrite for PackWriter {
    fn terminate_ref(&mut self, token: AntiCallToken) -> io::Result<()> {
        self.check()?;
        if let Err(e) = self.finish() {
            self.broken = true;
            return Err(e);
        }
        self.done = true;
        self.out.terminate_ref(token)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The cache of unpacked blocks

/// What the cache did, for tests and reports (`testing::packed_counts`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Reads of a zstd block that the cache had.
    pub hits: u64,
    /// zstd blocks unpacked.
    pub unpacked: u64,
    /// Logical bytes of those blocks.
    pub unpacked_bytes: u64,
    /// Blocks the cache let go to keep its budget.
    pub evicted: u64,
    /// Unpacked blocks of a read too long for the cache, not put in it.
    pub not_kept: u64,
    /// Raw blocks checked (at every read of one).
    pub raw_checked: u64,
    /// Reads put together from several blocks (a copy).
    pub assembled: u64,
    /// Reads on a merge thread of Tantivy: they keep no block in the cache.
    pub merge_reads: u64,
    /// Reads of a block that this thread unpacked last and did not keep (a merge reads list after list of one block).
    pub last_hits: u64,
    /// Bytes the cache holds now, its most since it was made, and its budget.
    pub held: u64,
    pub peak: u64,
    pub budget: u64,
}

/// The hash of numbers that this process made (a file and a block of it, the id of a segment): nobody outside chooses
/// them.
#[derive(Default)]
pub(crate) struct Mix(u64);

impl std::hash::Hasher for Mix {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes.chunks(8) {
            let mut x = [0; 8];
            x[..b.len()].copy_from_slice(b);
            self.write_u64(u64::from_le_bytes(x));
        }
    }
    fn write_u32(&mut self, x: u32) {
        self.write_u64(u64::from(x));
    }
    fn write_u64(&mut self, x: u64) {
        // The high bits of the product go down too: the table takes its places from the low bits.
        let x = (self.0 ^ x).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 = x ^ (x >> 32);
    }
}

/// A block in the cache.
struct Held {
    bytes: OwnedBytes,
    tick: u64,
    /// It was read since `tick`.
    used: bool,
}

#[derive(Default)]
struct Lru {
    map: HashMap<(u64, u32), Held, std::hash::BuildHasherDefault<Mix>>,
    /// tick -> (file, block): the oldest first. A read does not move its block (that was half of the work of opening a
    /// short list, F175): a block that was read is put at the end when its turn to go comes.
    order: BTreeMap<u64, (u64, u32)>,
    tick: u64,
    bytes: usize,
    peak: usize,
}

/// The unpacked zstd blocks of the packed files of one store (both indexes): at most `budget` bytes of them.
pub struct Cache {
    budget: usize,
    lru: Mutex<Lru>,
    hits: AtomicU64,
    unpacked: AtomicU64,
    unpacked_bytes: AtomicU64,
    evicted: AtomicU64,
    not_kept: AtomicU64,
    raw_checked: AtomicU64,
    assembled: AtomicU64,
    merge_reads: AtomicU64,
    last_hits: AtomicU64,
}

impl fmt::Debug for Cache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Cache({:?})", self.counts())
    }
}

impl Cache {
    pub fn new(budget: usize) -> Arc<Cache> {
        Arc::new(Cache {
            budget,
            lru: Mutex::default(),
            hits: AtomicU64::new(0),
            unpacked: AtomicU64::new(0),
            unpacked_bytes: AtomicU64::new(0),
            evicted: AtomicU64::new(0),
            not_kept: AtomicU64::new(0),
            raw_checked: AtomicU64::new(0),
            assembled: AtomicU64::new(0),
            merge_reads: AtomicU64::new(0),
            last_hits: AtomicU64::new(0),
        })
    }

    pub fn counts(&self) -> Counts {
        let l = self.lru.lock().unwrap_or_else(|e| e.into_inner());
        Counts {
            hits: self.hits.load(Relaxed),
            unpacked: self.unpacked.load(Relaxed),
            unpacked_bytes: self.unpacked_bytes.load(Relaxed),
            evicted: self.evicted.load(Relaxed),
            not_kept: self.not_kept.load(Relaxed),
            raw_checked: self.raw_checked.load(Relaxed),
            assembled: self.assembled.load(Relaxed),
            merge_reads: self.merge_reads.load(Relaxed),
            last_hits: self.last_hits.load(Relaxed),
            held: l.bytes as u64,
            peak: l.peak as u64,
            budget: self.budget as u64,
        }
    }

    /// A read longer than this does not keep its blocks.
    fn admits(&self, len: usize) -> bool {
        len <= self.budget / 4
    }

    fn get(&self, key: (u64, u32)) -> Option<OwnedBytes> {
        let mut l = self.lru.lock().unwrap_or_else(|e| e.into_inner());
        let held = l.map.get_mut(&key)?;
        held.used = true;
        Some(held.bytes.clone())
    }

    fn put(&self, key: (u64, u32), bytes: &OwnedBytes) {
        if bytes.len() > self.budget {
            self.not_kept.fetch_add(1, Relaxed);
            return;
        }
        let mut l = self.lru.lock().unwrap_or_else(|e| e.into_inner());
        let l = &mut *l;
        if l.map.contains_key(&key) {
            return; // another thread unpacked it at the same time
        }
        while l.bytes + bytes.len() > self.budget {
            let Some((_, old)) = l.order.pop_first() else { break };
            l.tick += 1;
            match l.map.get_mut(&old) {
                // One more turn. It ends: each turn takes the mark away, and no block is read while the lock is held.
                Some(held) if held.used => {
                    (held.tick, held.used) = (l.tick, false);
                    l.order.insert(l.tick, old);
                }
                _ => {
                    if let Some(gone) = l.map.remove(&old) {
                        l.bytes -= gone.bytes.len();
                        self.evicted.fetch_add(1, Relaxed);
                    }
                }
            }
        }
        l.tick += 1;
        l.order.insert(l.tick, key);
        l.map.insert(key, Held { bytes: bytes.clone(), tick: l.tick, used: false });
        l.bytes += bytes.len();
        l.peak = l.peak.max(l.bytes);
    }

    /// Lets go of every block of a file that nobody holds any more.
    fn forget(&self, file: u64) {
        let mut l = self.lru.lock().unwrap_or_else(|e| e.into_inner());
        let l = &mut *l;
        let (order, mut bytes) = (&mut l.order, l.bytes);
        l.map.retain(|k, held| {
            if k.0 != file {
                return true;
            }
            order.remove(&held.tick);
            bytes -= held.bytes.len();
            false
        });
        l.bytes = bytes;
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Read

#[derive(Clone, Copy, Debug)]
struct Entry {
    /// Where its stored bytes start in the file.
    off: u64,
    stored: u32,
    crc: u32,
    zstd: bool,
}

/// Process-wide numbers of the opened packed files: the key of their blocks in a cache.
static FILES: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static UNZIP: RefCell<Option<zstd::bulk::Decompressor<'static>>> = const { RefCell::new(None) };
    /// For each file (at most `LAST_FILES`, the oldest out first), the block this thread unpacked last and did not
    /// keep in the cache. A merge reads word after word, and for each word the list in the postings and in the
    /// positions file of each of its segments: one small list after another from one block of each file. With one
    /// block for the whole thread it unpacked a block for almost every read (a probe: 87,207 blocks, 1.4 GB, for
    /// 123,450 reads of merges); with one per file it unpacks each block about once.
    static LAST: RefCell<Vec<((u64, u32), OwnedBytes)>> = const { RefCell::new(Vec::new()) };
}

/// Files whose last block a thread keeps (`LAST`): a merge of 32 segments reads 64 files. At most 1 MiB per thread
/// with blocks of 16 KiB.
pub(crate) const LAST_FILES: usize = 64;

/// A merge of Tantivy 0.27 runs on the threads of its merge pool, named `merge_thread_<n>`
/// (`indexer/segment_updater.rs`): the merges of the merge rule, the purge, and a merge of a tool. A merge reads every
/// list of its segments once: its blocks would push every block of the queries out of the cache. Checked on a real
/// store by `tests/packed.rs` (`merge_reads` is above 0 after merges): a Tantivy that names them otherwise fails it.
fn on_merge_thread() -> bool {
    // Asked at every read, and the name of a thread never changes.
    thread_local!(static MERGES: bool = std::thread::current().name().is_some_and(|n| n.starts_with("merge_thread_")));
    MERGES.with(|m| *m)
}

/// One opened packed file: its table, checked, and the handle of its stored bytes.
pub(crate) struct PackedFile {
    id: u64,
    path: PathBuf,
    raw: Arc<dyn FileHandle>,
    /// Its length on disk, and its tail: an open of the same name with the same two gives this file again.
    stored_len: usize,
    tail: [u8; TAIL],
    logical: usize,
    /// The zstd level of the writer (for tools: the reader does not need it).
    level: i32,
    shift: u32,
    entries: Vec<Entry>,
    /// The head was read and is right (with the first read of block 0).
    head_checked: AtomicBool,
    cache: Arc<Cache>,
}

impl fmt::Debug for PackedFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PackedFile({}, {} bytes, {} blocks, level {})", self.path.display(), self.logical, self.entries.len(), self.level)
    }
}

impl Drop for PackedFile {
    fn drop(&mut self) {
        self.cache.forget(self.id);
    }
}

impl HasLen for PackedFile {
    fn len(&self) -> usize {
        self.logical
    }
}

impl PackedFile {
    /// Reads and checks the head, the tail and the table. `tail`: the last `TAIL` bytes of the file, read by the
    /// caller (or fewer, for a file that is too short).
    ///
    /// The open reads the end of the file only (the tail and the table): on S3 that is one request, which the
    /// prefetch of the tails makes for every file at once (`store::prefetch_tails`). The head is checked with the
    /// first read of block 0, which reads it in the same request (`stored`).
    fn parse(path: &Path, raw: Arc<dyn FileHandle>, tail: &[u8], cache: &Arc<Cache>) -> io::Result<PackedFile> {
        let n = raw.len();
        if n < HEAD + TAIL || tail.len() != TAIL {
            return Err(damaged(path, format!("{n} bytes, shorter than its head and tail ({} bytes): cut, or not a packed file", HEAD + TAIL)));
        }
        if &tail[44..52] != TAIL_MAGIC {
            return Err(damaged(path, "no packed tail (a file of an earlier build, cut, or not a file of a store)"));
        }
        if crc32fast::hash(&tail[..40]) != u32_at(tail, 40) {
            return Err(damaged(path, "the checksum of its tail is wrong"));
        }
        let (logical, blocks, data, table_crc) = (u64_at(tail, 0), u64_at(tail, 8), u64_at(tail, 16), u32_at(tail, 24));
        if u32_at(tail, 36) != VERSION {
            return Err(damaged(path, format!("version {} in its tail, this build reads version {VERSION}", u32_at(tail, 36))));
        }
        let bsize = u32_at(tail, 28) as usize;
        if !bsize.is_power_of_two() || !(1 << 10..=1 << 20).contains(&bsize) {
            return Err(damaged(path, format!("block size {bsize} in its tail")));
        }
        // Not needed to read (a zstd frame says how to unpack it): a level that zstd does not have is damage.
        let level = u32_at(tail, 32) as i32;
        if !(zstd::zstd_safe::min_c_level()..=zstd::zstd_safe::max_c_level()).contains(&level) {
            return Err(damaged(path, format!("zstd level {level} in its tail")));
        }
        let logical = usize::try_from(logical).map_err(|_| damaged(path, "logical length too large"))?;
        if blocks != logical.div_ceil(bsize) as u64 {
            return Err(damaged(path, format!("{blocks} blocks for {logical} logical bytes")));
        }
        let table_len = (blocks as usize).checked_mul(ENTRY);
        let table_at = usize::try_from(data).ok().and_then(|d| d.checked_add(HEAD));
        let end = table_at.zip(table_len).and_then(|(a, t)| a.checked_add(t)).and_then(|e| e.checked_add(TAIL));
        if end != Some(n) {
            return Err(damaged(path, format!("{n} bytes on disk, but its tail says {data} bytes of blocks and {blocks} blocks")));
        }
        let (table_at, table_len) = (table_at.unwrap_or(0), table_len.unwrap_or(0));
        let table = read_exact(&*raw, path, table_at..table_at + table_len)?;
        if crc32fast::hash(&table) != table_crc {
            return Err(damaged(path, "the checksum of its table is wrong"));
        }
        let mut entries = Vec::with_capacity(blocks as usize);
        let mut off = HEAD as u64;
        for (i, e) in table.chunks_exact(ENTRY).enumerate() {
            let (kind, stored, crc) = (u32_at(e, 0), u32_at(e, 4), u32_at(e, 8));
            let len = (logical - i * bsize).min(bsize);
            let zstd = match kind {
                RAW if stored as usize == len => false,
                ZSTD if stored > 0 && (stored as usize) < len => true,
                RAW | ZSTD => return Err(damaged(path, format!("block {i}: stored length {stored} does not fit kind {kind} and {len} logical bytes"))),
                _ => return Err(damaged(path, format!("block {i}: kind {kind}"))),
            };
            entries.push(Entry { off, stored, crc, zstd });
            off += u64::from(stored);
        }
        if off != table_at as u64 {
            return Err(damaged(path, "its blocks do not end where its table starts"));
        }
        Ok(PackedFile {
            id: FILES.fetch_add(1, Relaxed),
            path: path.to_path_buf(),
            stored_len: n,
            tail: tail.try_into().expect("TAIL bytes"),
            logical,
            level,
            shift: bsize.trailing_zeros(),
            head_checked: AtomicBool::new(false),
            entries,
            raw,
            cache: cache.clone(),
        })
    }

    /// The stored bytes of blocks `first..=last` (one after another on disk), in one read. The first read of block
    /// 0 reads the head with it and checks it: the magic, the version and the block size of the tail.
    fn stored(&self, first: usize, last: usize) -> io::Result<OwnedBytes> {
        let (from, to) = (self.entries[first].off as usize, self.entries[last].off as usize + self.entries[last].stored as usize);
        if first > 0 || self.head_checked.load(Relaxed) {
            return read_exact(&*self.raw, &self.path, from..to);
        }
        let b = read_exact(&*self.raw, &self.path, 0..to)?;
        let head = &b[..HEAD];
        if &head[..8] != HEAD_MAGIC || u32_at(head, 8) != VERSION || u32_at(head, 12) as usize != 1 << self.shift {
            return Err(damaged(&self.path, "its head is wrong (magic, version or block size)"));
        }
        self.head_checked.store(true, Relaxed);
        Ok(b.slice(from..to))
    }

    /// The bytes of raw blocks `first..=last`, read once and each checked against the table: the bytes that it gives
    /// back are the bytes that it checked, at every read. A raw block is not kept: the next read reads and checks it
    /// again, so a change of the file (or of the disk cache of S3) under a running reader is an error, never data.
    fn raw_blocks(&self, first: usize, last: usize) -> io::Result<OwnedBytes> {
        let run = self.stored(first, last)?;
        let base = self.entries[first].off as usize;
        for i in first..=last {
            let e = &self.entries[i];
            let at = e.off as usize - base;
            if crc32fast::hash(&run[at..at + e.stored as usize]) != e.crc {
                return Err(damaged(&self.path, format!("block {i} (raw): its checksum is wrong")));
            }
            self.cache.raw_checked.fetch_add(1, Relaxed);
        }
        Ok(run)
    }

    /// The logical bytes of zstd block `i`: from the cache, or unpacked and checked (and kept when `keep`).
    fn zstd_block(&self, i: usize, keep: bool) -> io::Result<OwnedBytes> {
        let key = (self.id, i as u32);
        if let Some(b) = self.cache.get(key) {
            self.cache.hits.fetch_add(1, Relaxed);
            return Ok(b);
        }
        if !keep {
            if let Some(b) = LAST.with(|l| l.borrow().iter().find(|(k, _)| *k == key).map(|(_, b)| b.clone())) {
                self.cache.last_hits.fetch_add(1, Relaxed);
                return Ok(b);
            }
        }
        let e = &self.entries[i];
        let len = (self.logical - (i << self.shift)).min(1 << self.shift);
        let src = self.stored(i, i)?;
        let mut out = Vec::with_capacity(len);
        let n = UNZIP.with(|z| -> io::Result<usize> {
            let mut z = z.borrow_mut();
            if z.is_none() {
                *z = Some(zstd::bulk::Decompressor::new()?);
            }
            z.as_mut().expect("made above").decompress_to_buffer(&src[..], &mut out)
        });
        match n {
            Ok(n) if n == len && out.len() == len => {}
            Ok(n) => return Err(damaged(&self.path, format!("block {i} (zstd): unpacks to {n} bytes, not {len}"))),
            Err(err) => return Err(damaged(&self.path, format!("block {i} (zstd): {err}"))),
        }
        if crc32fast::hash(&out) != e.crc {
            return Err(damaged(&self.path, format!("block {i} (zstd): its checksum is wrong")));
        }
        self.cache.unpacked.fetch_add(1, Relaxed);
        self.cache.unpacked_bytes.fetch_add(len as u64, Relaxed);
        let b = OwnedBytes::new(out);
        if keep {
            self.cache.put(key, &b);
        } else {
            self.cache.not_kept.fetch_add(1, Relaxed);
            LAST.with(|l| {
                let mut l = l.borrow_mut();
                l.retain(|(k, _)| k.0 != key.0);
                if l.len() >= LAST_FILES {
                    l.remove(0);
                }
                l.push((key, b.clone()));
            });
        }
        Ok(b)
    }

    fn block(&self, i: usize, keep: bool) -> io::Result<OwnedBytes> {
        if self.entries[i].zstd {
            self.zstd_block(i, keep)
        } else {
            self.raw_blocks(i, i)
        }
    }
}

impl FileHandle for PackedFile {
    fn read_bytes(&self, r: Range<usize>) -> io::Result<OwnedBytes> {
        if r.start > r.end || r.end > self.logical {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{}: read of {r:?} in a file of {} bytes", self.path.display(), self.logical)));
        }
        if r.is_empty() {
            return Ok(OwnedBytes::empty());
        }
        let (first, last) = (r.start >> self.shift, (r.end - 1) >> self.shift);
        let at = |i: usize| i << self.shift;
        let merging = on_merge_thread();
        if merging {
            self.cache.merge_reads.fetch_add(1, Relaxed);
        }
        if first == last {
            let b = self.block(first, !merging)?;
            return Ok(b.slice(r.start - at(first)..r.end - at(first)));
        }
        if self.entries[first..=last].iter().all(|e| !e.zstd) {
            // Raw blocks lie one after another on disk, and a raw block's stored bytes are its logical bytes: one read
            // of the run, every block of it checked, and a slice of those same bytes (no copy, no second read).
            let run = self.raw_blocks(first, last)?;
            return Ok(run.slice(r.start - at(first)..r.end - at(first)));
        }
        let keep = !merging && self.cache.admits(r.len());
        let mut out = Vec::with_capacity(r.len());
        for i in first..=last {
            let b = self.block(i, keep)?;
            let (s, e) = (r.start.max(at(i)) - at(i), r.end.min(at(i) + b.len()) - at(i));
            out.extend_from_slice(&b[s..e]);
        }
        self.cache.assembled.fetch_add(1, Relaxed);
        Ok(OwnedBytes::new(out))
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The folder

/// A Tantivy folder that packs `.idx` and `.pos` files (see the top of this file) and passes every other file and
/// every other call to the folder it wraps.
#[derive(Clone)]
pub struct Packed {
    inner: Box<dyn Directory>,
    cache: Arc<Cache>,
    /// The packed files that are open, by name: a second open of the same file (every reload opens every segment
    /// again) gets the same table and the same blocks in the cache.
    open: Arc<Mutex<HashMap<PathBuf, Weak<PackedFile>>>>,
}

impl fmt::Debug for Packed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Packed({:?})", self.inner)
    }
}

impl Packed {
    pub fn new(inner: impl Into<Box<dyn Directory>>, cache: &Arc<Cache>) -> Packed {
        Packed { inner: inner.into(), cache: cache.clone(), open: Arc::default() }
    }

    /// The length of a file on disk (packed), not its logical length.
    pub(crate) fn stored_len(&self, path: &Path) -> Result<usize, OpenReadError> {
        self.inner.get_file_handle(path).map(|h| h.len())
    }

    /// Every later read opens its file again (`IndexDir::forget`): an open packed file is known by its name, its length
    /// and its end, and a damaged one that was replaced by a good one can have the same three.
    pub(crate) fn forget(&self) {
        self.opened().clear();
    }

    fn opened(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, Weak<PackedFile>>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Directory for Packed {
    fn get_file_handle(&self, path: &Path) -> Result<Arc<dyn FileHandle>, OpenReadError> {
        if !packs(path) {
            return self.inner.get_file_handle(path);
        }
        let err = |e: io::Error| OpenReadError::IoError { io_error: Arc::new(e), filepath: path.to_path_buf() };
        let raw = self.inner.get_file_handle(path)?;
        let n = raw.len();
        let tail = if n >= TAIL { read_exact(&*raw, path, n - TAIL..n).map_err(err)? } else { OwnedBytes::empty() };
        if let Some(f) = self.opened().get(path).and_then(Weak::upgrade) {
            if f.stored_len == n && f.tail[..] == tail[..] {
                return Ok(f);
            }
        }
        let f = Arc::new(PackedFile::parse(path, raw, &tail, &self.cache).map_err(err)?);
        let mut open = self.opened();
        if open.len() >= 256 {
            open.retain(|_, w| w.strong_count() > 0);
        }
        open.insert(path.to_path_buf(), Arc::downgrade(&f));
        Ok(f)
    }

    fn delete(&self, path: &Path) -> Result<(), DeleteError> {
        self.opened().remove(path);
        self.inner.delete(path)
    }

    fn exists(&self, path: &Path) -> Result<bool, OpenReadError> {
        self.inner.exists(path)
    }

    fn open_write(&self, path: &Path) -> Result<WritePtr, OpenWriteError> {
        if !packs(path) {
            return self.inner.open_write(path);
        }
        self.opened().remove(path);
        let out = self.inner.open_write(path)?;
        let w = PackWriter::new(out, BLOCK, LEVEL).map_err(|e| OpenWriteError::wrap_io_error(e, path.to_path_buf()))?;
        Ok(BufWriter::new(Box::new(w)))
    }

    fn atomic_read(&self, path: &Path) -> Result<Vec<u8>, OpenReadError> {
        self.inner.atomic_read(path)
    }

    fn atomic_write(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        self.inner.atomic_write(path, data)
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use tantivy::directory::RamDirectory;

    /// Bytes that zstd packs well (`zip`) or not at all.
    fn bytes(n: usize, zip: bool, seed: u64) -> Vec<u8> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..n)
            .map(|i| {
                if zip {
                    (i / 7 % 13) as u8
                } else {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    x as u8
                }
            })
            .collect()
    }

    /// Mixed: some blocks pack, some do not.
    fn mixed(n: usize) -> Vec<u8> {
        let (a, b) = (bytes(n, true, 1), bytes(n, false, 2));
        (0..n).map(|i| if (i / BLOCK) % 3 == 1 { b[i] } else { a[i] }).collect()
    }

    fn write(dir: &Packed, name: &str, data: &[u8], chunk: usize) {
        let mut w = dir.open_write(Path::new(name)).unwrap();
        for c in data.chunks(chunk.max(1)) {
            w.write_all(c).unwrap();
            w.flush().unwrap(); // a flush must not end a block
        }
        w.terminate().unwrap();
    }

    fn dir() -> (Packed, RamDirectory) {
        let ram = RamDirectory::create();
        (Packed::new(ram.clone(), &Cache::new(CACHE_BYTES)), ram)
    }

    /// Every range that matters for a file of `n` bytes: empty, the first byte, the last byte, each side of each
    /// block edge, across one edge and across several, the last short block, the whole file.
    fn ranges(n: usize) -> Vec<Range<usize>> {
        let mut out = vec![0..0, 0..n, n..n];
        if n > 0 {
            out.extend([0..1, n - 1..n]);
        }
        let mut edge = BLOCK;
        while edge < n {
            for (a, b) in [(edge - 1, edge), (edge, edge + 1), (edge - 1, edge + 1), (edge - 100, edge + 100), (edge - BLOCK, edge), (edge, (edge + BLOCK).min(n))] {
                if a <= b && b <= n {
                    out.push(a..b);
                }
            }
            if edge + 2 * BLOCK < n {
                out.push(edge - 3..edge + 2 * BLOCK + 3);
            }
            edge += BLOCK;
        }
        let last = (n.saturating_sub(1) / BLOCK) * BLOCK;
        out.extend([last..n, last.saturating_sub(5)..n, (last + 1).min(n)..n]);
        out
    }

    /// Round trips: sizes around the block edges, packed and raw blocks, written in chunks of several sizes.
    #[test]
    fn every_range_of_every_size_comes_back() {
        let sizes = [0, 1, 2, 100, BLOCK - 1, BLOCK, BLOCK + 1, 2 * BLOCK - 1, 2 * BLOCK, 2 * BLOCK + 1, 3 * BLOCK + 7, 7 * BLOCK + 4095];
        for &n in &sizes {
            for (kind, data) in [("zip", bytes(n, true, n as u64)), ("raw", bytes(n, false, n as u64)), ("mixed", mixed(n))] {
                for chunk in [1, 13, 8192, BLOCK, BLOCK + 3, 1 << 20] {
                    if chunk == 1 && n > 3 * BLOCK {
                        continue;
                    }
                    let (d, ram) = dir();
                    let name = format!("{kind}-{n}-{chunk}.idx");
                    write(&d, &name, &data, chunk);
                    let h = d.get_file_handle(Path::new(&name)).unwrap();
                    assert_eq!(h.len(), n, "{name}");
                    for r in ranges(n) {
                        assert_eq!(&h.read_bytes(r.clone()).unwrap()[..], &data[r.clone()], "{name} {r:?}");
                    }
                    let stored = ram.get_file_handle(Path::new(&name)).unwrap().len();
                    let blocks = n.div_ceil(BLOCK);
                    assert_eq!(&ram.atomic_read(Path::new(&name)).unwrap()[..8], HEAD_MAGIC);
                    if kind == "zip" && n >= BLOCK {
                        assert!(stored < n / 4, "{name}: {stored} bytes on disk for {n}");
                    }
                    if kind == "raw" {
                        assert_eq!(stored, HEAD + n + ENTRY * blocks + TAIL, "{name}: raw blocks stay raw");
                    }
                }
            }
        }
    }

    /// A write after the end fails; the file stays as it was ended.
    #[test]
    fn a_write_after_the_end_fails() {
        let (d, _) = dir();
        let data = bytes(BLOCK + 5, true, 3);
        let mut w = PackWriter::new(d.inner.open_write(Path::new("e.idx")).unwrap(), BLOCK, LEVEL).unwrap();
        w.write_all(&data).unwrap();
        // `terminate` takes its writer: end it through a borrow, to write again after.
        struct End<'a>(&'a mut PackWriter);
        impl Write for End<'_> {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                self.0.write(b)
            }
            fn flush(&mut self) -> io::Result<()> {
                self.0.flush()
            }
        }
        impl TerminatingWrite for End<'_> {
            fn terminate_ref(&mut self, t: AntiCallToken) -> io::Result<()> {
                self.0.terminate_ref(t)
            }
        }
        End(&mut w).terminate().unwrap();
        assert!(w.write_all(b"more").is_err());
        assert!(w.flush().is_ok());
        assert_eq!(&d.get_file_handle(Path::new("e.idx")).unwrap().read_bytes(0..data.len()).unwrap()[..], &data[..]);
    }

    /// The level of the writer is in the tail, and the reader needs it for nothing: a file of level 19 reads as one
    /// of level 1, and is smaller. A level that zstd does not have is refused (with the checksum of the tail right).
    #[test]
    fn a_file_of_another_level_is_read_alike() {
        let (d, ram) = dir();
        let data = mixed(9 * BLOCK + 77);
        let mut sizes = vec![];
        for level in [LEVEL, 19] {
            let name = format!("l{level}.pos");
            let mut w = PackWriter::new(d.inner.open_write(Path::new(&name)).unwrap(), BLOCK, level).unwrap();
            w.write_all(&data).unwrap();
            w.terminate().unwrap();
            let b = ram.atomic_read(Path::new(&name)).unwrap();
            let t = b.len() - TAIL;
            assert_eq!(u32_at(&b, t + 32) as i32, level);
            let h = d.get_file_handle(Path::new(&name)).unwrap();
            for r in ranges(data.len()) {
                assert_eq!(&h.read_bytes(r.clone()).unwrap()[..], &data[r.clone()], "level {level} {r:?}");
            }
            sizes.push(b.len());
            let mut bad = b.clone();
            bad[t + 32..t + 36].copy_from_slice(&99i32.to_le_bytes());
            let crc = crc32fast::hash(&bad[t..t + 40]);
            bad[t + 40..t + 44].copy_from_slice(&crc.to_le_bytes());
            let other = RamDirectory::create();
            other.atomic_write(Path::new("x.pos"), &bad).unwrap();
            let e = Packed::new(other, &Cache::new(CACHE_BYTES)).get_file_handle(Path::new("x.pos")).err().expect("level 99 taken");
            assert!(e.to_string().contains("zstd level 99"), "{e}");
        }
        assert!(sizes[1] <= sizes[0], "level 19 is larger: {sizes:?}");
    }

    /// A raw block that changes on disk after a good read (damage of the disk, or of the S3 disk cache under a
    /// running reader) is an error at its next read, in a read of that block alone and in a read over several raw
    /// blocks; the blocks around it still read right. Every byte that a read gives was checked by that read.
    #[test]
    fn a_raw_block_changed_after_a_read_is_an_error() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("magpie-packed-raw-{}-{nanos}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let d = Packed::new(tantivy::directory::MmapDirectory::open(&root).unwrap(), &Cache::new(CACHE_BYTES));
        let data = bytes(3 * BLOCK, false, 7); // raw blocks: the stored bytes are the logical bytes
        write(&d, "r.idx", &data, 4096);
        let h = d.get_file_handle(Path::new("r.idx")).unwrap();
        assert_eq!(&h.read_bytes(0..data.len()).unwrap()[..], &data[..], "the first read");
        assert_eq!(&h.read_bytes(BLOCK + 31..BLOCK + 32).unwrap()[..], &data[BLOCK + 31..BLOCK + 32]);
        let flip = |b: u8| {
            use std::io::{Seek, SeekFrom};
            let mut f = std::fs::OpenOptions::new().write(true).open(root.join("r.idx")).unwrap();
            f.seek(SeekFrom::Start((HEAD + BLOCK + 31) as u64)).unwrap();
            f.write_all(&[b]).unwrap();
            f.sync_data().unwrap();
        };
        flip(data[BLOCK + 31] ^ 1);
        for (what, r) in [("one block", BLOCK + 31..BLOCK + 32), ("the whole block", BLOCK..2 * BLOCK), ("three blocks", 0..data.len()), ("two blocks", BLOCK - 5..BLOCK + 40)] {
            match h.read_bytes(r.clone()) {
                Ok(b) => panic!("{what}: a read after the change gave bytes (the same bytes: {})", &b[..] == &data[r]),
                Err(e) => assert!(e.to_string().contains("r.idx"), "{what}: the error names the file: {e}"),
            }
        }
        assert_eq!(&h.read_bytes(0..BLOCK).unwrap()[..], &data[..BLOCK], "the block before");
        assert_eq!(&h.read_bytes(2 * BLOCK..3 * BLOCK).unwrap()[..], &data[2 * BLOCK..], "the block after");
        flip(data[BLOCK + 31]);
        assert_eq!(&h.read_bytes(0..data.len()).unwrap()[..], &data[..], "the right byte back: the file reads again");
        drop((h, d));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A tail that says one logical byte more than the blocks hold (its own checksum made again; the block, its
    /// checksum and the table unchanged): the read is an error, never a panic and never 1,001 bytes. The block
    /// checksum alone does not see it (the unpacked bytes are right); the check of the unpacked length does.
    #[test]
    fn a_logical_length_longer_than_the_blocks_is_an_error() {
        let ram = RamDirectory::create();
        let d = Packed::new(ram.clone(), &Cache::new(CACHE_BYTES));
        let data = vec![7u8; 1000];
        write(&d, "len.idx", &data, 4096);
        let mut b = ram.atomic_read(Path::new("len.idx")).unwrap();
        let t = b.len() - TAIL;
        b[t..t + 8].copy_from_slice(&1001u64.to_le_bytes());
        let crc = crc32fast::hash(&b[t..t + 40]);
        b[t + 40..t + 44].copy_from_slice(&crc.to_le_bytes());
        let other = RamDirectory::create();
        other.atomic_write(Path::new("len.idx"), &b).unwrap();
        let h = Packed::new(other, &Cache::new(CACHE_BYTES)).get_file_handle(Path::new("len.idx")).unwrap();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.read_bytes(0..1001)));
        match r {
            Err(_) => panic!("a panic"),
            Ok(Ok(got)) => panic!("{} bytes read", got.len()),
            Ok(Err(e)) => assert!(e.to_string().contains("unpacks to 1000 bytes, not 1001"), "{e}"),
        }
    }

    /// A folder whose reads come back SHORT when they cross a chosen byte, with the length of the file unchanged:
    /// what the S3 reader gives for a file of its disk cache that was cut (its length comes from the manifest, and it
    /// joins the cached bytes it finds). `usize::MAX`: no read is short.
    #[derive(Clone, Debug)]
    struct Short(RamDirectory, Arc<AtomicU64>);

    #[derive(Debug)]
    struct ShortFile(Arc<dyn FileHandle>, Arc<AtomicU64>);

    impl HasLen for ShortFile {
        fn len(&self) -> usize {
            self.0.len()
        }
    }

    impl FileHandle for ShortFile {
        fn read_bytes(&self, r: Range<usize>) -> io::Result<OwnedBytes> {
            let cut = self.1.load(Relaxed) as usize;
            if r.start < cut && cut < r.end {
                return self.0.read_bytes(r.start..cut);
            }
            self.0.read_bytes(r)
        }
    }

    impl Directory for Short {
        fn get_file_handle(&self, path: &Path) -> Result<Arc<dyn FileHandle>, OpenReadError> {
            Ok(Arc::new(ShortFile(self.0.get_file_handle(path)?, self.1.clone())))
        }
        fn delete(&self, path: &Path) -> Result<(), DeleteError> {
            self.0.delete(path)
        }
        fn exists(&self, path: &Path) -> Result<bool, OpenReadError> {
            self.0.exists(path)
        }
        fn open_write(&self, path: &Path) -> Result<WritePtr, OpenWriteError> {
            self.0.open_write(path)
        }
        fn atomic_read(&self, path: &Path) -> Result<Vec<u8>, OpenReadError> {
            self.0.atomic_read(path)
        }
        fn atomic_write(&self, path: &Path, data: &[u8]) -> io::Result<()> {
            self.0.atomic_write(path, data)
        }
        fn sync_directory(&self) -> io::Result<()> {
            Ok(())
        }
        fn acquire_lock(&self, lock: &Lock) -> Result<DirectoryLock, LockError> {
            self.0.acquire_lock(lock)
        }
        fn watch(&self, c: WatchCallback) -> tantivy::Result<WatchHandle> {
            self.0.watch(c)
        }
    }

    /// A read of the folder that gives fewer bytes than asked (a cut file of the S3 disk cache) is an error that
    /// names the file, never a panic and never other bytes: for a raw block, a range over raw and zstd blocks, a zstd
    /// block, the first read of block 0 (with the head), and the table at the open.
    #[test]
    fn a_short_read_is_an_error_not_a_panic() {
        let n = 5 * BLOCK + 300;
        let data = mixed(n); // blocks 0 zstd, 1 raw, 2 zstd, 3 zstd, 4 raw, 5 zstd
        let ram = RamDirectory::create();
        write(&Packed::new(ram.clone(), &Cache::new(CACHE_BYTES)), "s.pos", &data, 1000);
        let b = ram.atomic_read(Path::new("s.pos")).unwrap();
        let blocks = n.div_ceil(BLOCK);
        let table_at = b.len() - TAIL - ENTRY * blocks;
        let mut ends = vec![];
        let mut off = HEAD;
        for i in 0..blocks {
            off += u32_at(&b, table_at + i * ENTRY + 4) as usize;
            ends.push(off); // the end of block i on disk
        }
        assert_eq!((u32_at(&b, table_at), u32_at(&b, table_at + ENTRY), u32_at(&b, table_at + 2 * ENTRY)), (ZSTD, RAW, ZSTD), "the kinds the test needs");
        let cut = Arc::new(AtomicU64::new(u64::MAX));
        let open = || Packed::new(Short(ram.clone(), cut.clone()), &Cache::new(CACHE_BYTES)).get_file_handle(Path::new("s.pos"));
        let expect_error = |what: &str, h: &Arc<dyn FileHandle>, r: Range<usize>| {
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.read_bytes(r))) {
                Err(_) => panic!("{what}: a panic"),
                Ok(Ok(got)) => panic!("{what}: {} bytes read", got.len()),
                Ok(Err(e)) => assert!(e.to_string().contains("s.pos"), "{what}: the error names the file: {e}"),
            }
        };
        let h = open().unwrap();
        assert_eq!(&h.read_bytes(0..BLOCK).unwrap()[..], &data[..BLOCK], "block 0, no cut");
        // The file cut one byte before the end of block 1 (raw), after the open and the first read.
        cut.store((ends[1] - 1) as u64, Relaxed);
        expect_error("block 1 (raw), cut", &h, BLOCK + 5..BLOCK + 9);
        expect_error("blocks 0 to 2 (raw and zstd), cut in block 1", &h, BLOCK - 3..2 * BLOCK + 3);
        assert_eq!(&h.read_bytes(0..BLOCK).unwrap()[..], &data[..BLOCK], "block 0 is not cut");
        // Cut in block 2 (zstd).
        cut.store((ends[2] - 1) as u64, Relaxed);
        expect_error("block 2 (zstd), cut", &h, 2 * BLOCK + 5..2 * BLOCK + 9);
        // The first read of block 0 reads the head with it: cut inside the head.
        cut.store(u64::MAX, Relaxed);
        let fresh = open().unwrap();
        cut.store(10, Relaxed);
        expect_error("the first read of block 0, cut in the head", &fresh, 0..5);
        // The table, cut at the open.
        cut.store((table_at + 7) as u64, Relaxed);
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(open)) {
            Err(_) => panic!("the open with the table cut: a panic"),
            Ok(Ok(_)) => panic!("the open with the table cut took the file"),
            Ok(Err(e)) => assert!(e.to_string().contains("s.pos"), "{e}"),
        }
        cut.store(u64::MAX, Relaxed);
        assert_eq!(&open().unwrap().read_bytes(0..n).unwrap()[..], &data[..], "no cut: the whole file");
    }

    /// Other files are not packed: their bytes on disk are the bytes written.
    #[test]
    fn only_postings_and_positions_are_packed() {
        let (d, ram) = dir();
        let data = bytes(3 * BLOCK, true, 5);
        for name in ["a.term", "a.fast", "a.store", "a.fieldnorm", "a.1.del", "x.json"] {
            write(&d, name, &data, 4096);
            assert_eq!(ram.atomic_read(Path::new(name)).unwrap(), data, "{name}");
        }
        for name in ["a.idx", "a.pos"] {
            write(&d, name, &data, 4096);
            assert_ne!(ram.atomic_read(Path::new(name)).unwrap(), data, "{name}");
            assert_eq!(&d.get_file_handle(Path::new(name)).unwrap().read_bytes(0..data.len()).unwrap()[..], &data[..]);
        }
    }

    /// Each damage: the open of the file or the read of the damaged block is an error, never other bytes, never a
    /// panic. A damaged block that a read does not touch does not fail that read.
    #[test]
    fn every_damage_is_refused() {
        let n = 5 * BLOCK + 300;
        let data = mixed(n);
        let (d, ram) = dir();
        write(&d, "f.pos", &data, 1000);
        let good = ram.atomic_read(Path::new("f.pos")).unwrap();
        let blocks = n.div_ceil(BLOCK);
        let table_at = good.len() - TAIL - ENTRY * blocks;
        let entry = |i: usize| (u32_at(&good, table_at + i * ENTRY), u32_at(&good, table_at + i * ENTRY + 4) as usize);
        let mut off = HEAD;
        let mut places = vec![]; // (block, first stored byte, kind)
        for i in 0..blocks {
            places.push((i, off, entry(i).0));
            off += entry(i).1;
        }
        assert!(places.iter().any(|p| p.2 == RAW) && places.iter().any(|p| p.2 == ZSTD), "the test needs both kinds");
        let try_read = |bytes: &[u8], name: &str| -> io::Result<Vec<Vec<u8>>> {
            let ram = RamDirectory::create();
            ram.atomic_write(Path::new(name), bytes).unwrap();
            let d = Packed::new(ram, &Cache::new(CACHE_BYTES));
            let h = d.get_file_handle(Path::new(name)).map_err(|e| io::Error::other(e.to_string()))?;
            (0..blocks).map(|i| h.read_bytes(i * BLOCK..((i + 1) * BLOCK).min(n)).map(|b| b.to_vec())).collect()
        };
        let mut cases: Vec<(String, Vec<u8>)> = vec![];
        let flip = |at: usize| {
            let mut b = good.clone();
            b[at] ^= 0x10;
            b
        };
        for (what, at) in [("head magic", 0), ("head version", 8), ("head block size", 13), ("table kind", table_at), ("table length", table_at + 4), ("table crc", table_at + 8), ("last table entry", table_at + ENTRY * blocks - 1)] {
            cases.push((what.to_string(), flip(at)));
        }
        for k in 0..TAIL {
            cases.push((format!("tail byte {k}"), flip(good.len() - TAIL + k)));
        }
        for &(i, at, kind) in &places {
            let len = entry(i).1;
            for (where_, x) in [("first", at), ("middle", at + len / 2), ("last", at + len - 1)] {
                cases.push((format!("block {i} ({}) {where_} byte", if kind == RAW { "raw" } else { "zstd" }), flip(x)));
            }
        }
        for cut in [1, 2, TAIL, TAIL + 1, TAIL + ENTRY, good.len() - HEAD, good.len() - 1, good.len()] {
            cases.push((format!("cut by {cut} bytes"), good[..good.len() - cut].to_vec()));
        }
        cases.push(("one byte more".into(), [good.clone(), vec![0]].concat()));
        cases.push(("one byte more before the tail".into(), [&good[..good.len() - TAIL], &[0], &good[good.len() - TAIL..]].concat()));
        // Changes of the table with both checksums made again, so that only the rule of the table can see them.
        let retable = |change: &dyn Fn(&mut [u8])| {
            let mut b = good.clone();
            change(&mut b[table_at..table_at + ENTRY * blocks]);
            let crc = crc32fast::hash(&b[table_at..table_at + ENTRY * blocks]);
            let t = b.len() - TAIL;
            b[t + 24..t + 28].copy_from_slice(&crc.to_le_bytes());
            let crc = crc32fast::hash(&b[t..t + 40]);
            b[t + 40..t + 44].copy_from_slice(&crc.to_le_bytes());
            b
        };
        let set = |t: &mut [u8], at: usize, v: u32| t[at..at + 4].copy_from_slice(&v.to_le_bytes());
        // A zstd block marked raw, a raw block marked zstd, and a kind 2.
        for &(i, _, kind) in &places {
            cases.push((format!("block {i} kind swapped"), retable(&|t| set(t, i * ENTRY, if kind == RAW { ZSTD } else { RAW }))));
            cases.push((format!("block {i} kind 2"), retable(&|t| set(t, i * ENTRY, 2))));
            cases.push((format!("block {i} checksum of the table changed"), retable(&|t| set(t, i * ENTRY + 8, u32_at(t, i * ENTRY + 8) ^ 1))));
        }
        // A zstd block one byte longer: the sum of the lengths is wrong. Then one byte longer and the next zstd block
        // one byte shorter: the sum is right, and the blocks start one byte late.
        let zs: Vec<usize> = places.iter().filter(|p| p.2 == ZSTD).map(|p| p.0).collect();
        let (z, z2) = (zs[0], zs[1]);
        cases.push(("a block length one too long".into(), retable(&|t| set(t, z * ENTRY + 4, u32_at(t, z * ENTRY + 4) + 1))));
        cases.push((
            "two blocks moved by one byte (the sum is right)".into(),
            retable(&|t| {
                set(t, z * ENTRY + 4, u32_at(t, z * ENTRY + 4) + 1);
                set(t, z2 * ENTRY + 4, u32_at(t, z2 * ENTRY + 4) - 1);
            }),
        ));
        assert_eq!(try_read(&good, "f.pos").unwrap().concat(), data, "the good file");
        // Damage of the table or the tail is refused by the open, before any read.
        for (what, bytes) in cases.iter().filter(|(w, _)| w.starts_with("table") || w.starts_with("tail") || w.starts_with("last table") || w.contains("length") || w.contains("kind") || w.starts_with("cut") || w.starts_with("one byte more")) {
            let ram = RamDirectory::create();
            ram.atomic_write(Path::new("o.pos"), bytes).unwrap();
            let d = Packed::new(ram, &Cache::new(CACHE_BYTES));
            assert!(d.get_file_handle(Path::new("o.pos")).is_err(), "{what}: the open took it");
        }
        for (what, bytes) in cases {
            let r = std::panic::catch_unwind(|| try_read(&bytes, "f.pos"));
            match r {
                Err(_) => panic!("{what}: a panic"),
                Ok(Ok(got)) => panic!("{what}: read with no error (same bytes: {})", got.concat() == data),
                Ok(Err(e)) => assert!(e.to_string().contains("f.pos"), "{what}: the error names the file: {e}"),
            }
        }
        // Reads of blocks that are not damaged still work, and the damaged block fails each time.
        let (i, at, _) = places[2];
        let bytes = flip(at + 3);
        let ram = RamDirectory::create();
        ram.atomic_write(Path::new("g.idx"), &bytes).unwrap();
        let d = Packed::new(ram, &Cache::new(CACHE_BYTES));
        let h = d.get_file_handle(Path::new("g.idx")).unwrap();
        for _ in 0..2 {
            assert!(h.read_bytes(i * BLOCK..i * BLOCK + 1).is_err());
            assert!(h.read_bytes(i * BLOCK - 1..i * BLOCK + 1).is_err(), "a read across the damaged block");
            assert_eq!(&h.read_bytes(0..BLOCK).unwrap()[..], &data[..BLOCK]);
        }
        // A read past the end is an error, not a panic.
        assert!(h.read_bytes(n - 1..n + 1).is_err());
        #[allow(clippy::reversed_empty_ranges)]
        let backwards = 5..4;
        assert!(h.read_bytes(backwards).is_err());
    }

    /// A read on a merge thread keeps nothing in the cache, and unpacks each block once when it reads many small
    /// ranges of one block after another. The same reads on another thread fill the cache.
    #[test]
    fn a_merge_keeps_nothing_in_the_cache() {
        let ram = RamDirectory::create();
        let cache = Cache::new(CACHE_BYTES);
        let d = Packed::new(ram, &cache);
        let n = 6 * BLOCK;
        let data = bytes(n, true, 4);
        // Two files read in turn, as a merge reads the postings and the positions of each word.
        write(&d, "m.idx", &data, 1 << 20);
        write(&d, "m.pos", &data, 1 << 20);
        let (h, p) = (d.get_file_handle(Path::new("m.idx")).unwrap(), d.get_file_handle(Path::new("m.pos")).unwrap());
        let read_all = |h: &Arc<dyn FileHandle>, p: &Arc<dyn FileHandle>| {
            for at in (0..n).step_by(100) {
                let e = (at + 100).min(n);
                assert_eq!(&h.read_bytes(at..e).unwrap()[..], &data[at..e]);
                assert_eq!(&p.read_bytes(at..e).unwrap()[..], &data[at..e]);
            }
        };
        std::thread::scope(|s| std::thread::Builder::new().name("merge_thread_0".into()).spawn_scoped(s, || read_all(&h, &p)).unwrap().join().unwrap());
        let c = cache.counts();
        assert_eq!(c.held, 0, "a merge kept blocks: {c:?}");
        assert_eq!(c.unpacked, 12, "each block of each file unpacked once: {c:?}");
        assert!(c.merge_reads > 0 && c.last_hits > 0, "{c:?}");
        read_all(&h, &p);
        let c = cache.counts();
        assert_eq!(c.held, 2 * n as u64, "{c:?}");
        assert_eq!(c.unpacked, 24, "{c:?}");
    }

    /// A folder that reads a file that another folder (a writer process) deleted and made again with the same name
    /// reads the new file, not the table and the blocks of the old one.
    #[test]
    fn a_file_made_again_with_the_same_name_is_read_again() {
        let ram = RamDirectory::create();
        let (writer, reader) = (Packed::new(ram.clone(), &Cache::new(CACHE_BYTES)), Packed::new(ram, &Cache::new(CACHE_BYTES)));
        // Two files of one length and other bytes (raw blocks: the same length on disk too), so that only the tail
        // tells them apart.
        let (old, new) = (bytes(3 * BLOCK + 9, false, 1), bytes(3 * BLOCK + 9, false, 2));
        assert_ne!(old, new);
        write(&writer, "s.idx", &old, 4096);
        let held = reader.get_file_handle(Path::new("s.idx")).unwrap();
        assert_eq!(&held.read_bytes(0..old.len()).unwrap()[..], &old[..]);
        writer.delete(Path::new("s.idx")).unwrap();
        write(&writer, "s.idx", &new, 4096);
        let again = reader.get_file_handle(Path::new("s.idx")).unwrap();
        assert_eq!(&again.read_bytes(0..new.len()).unwrap()[..], &new[..], "the old file came back");
        assert_eq!(&held.read_bytes(0..old.len()).unwrap()[..], &old[..], "a handle that was held reads its own file");
    }

    /// A block that is read again and again stays, while others come and go through a cache that is full; with no read
    /// since its last turn it goes out as the others do.
    #[test]
    fn a_block_that_is_read_stays() {
        let cache = Cache::new(4 * BLOCK);
        let d = Packed::new(RamDirectory::create(), &cache);
        let data = bytes(30 * BLOCK, true, 3);
        write(&d, "r.idx", &data, 1 << 20);
        let h = d.get_file_handle(Path::new("r.idx")).unwrap();
        let read = |i: usize| assert_eq!(&h.read_bytes(i * BLOCK + 1..i * BLOCK + 3).unwrap()[..], &data[i * BLOCK + 1..i * BLOCK + 3]);
        read(0);
        for i in 1..20 {
            read(i);
            read(0);
        }
        let c = cache.counts();
        assert_eq!((c.unpacked, c.hits, c.held), (20, 19, 4 * BLOCK as u64), "{c:?}");
        // Four new ones: block 0 had its mark, gets one turn, and then goes.
        (20..28).for_each(read);
        let before = cache.counts().unpacked;
        read(0);
        assert_eq!(cache.counts().unpacked, before + 1);
        // The map and the order hold the same blocks.
        let l = cache.lru.lock().unwrap();
        assert_eq!((l.map.len(), l.order.len()), (4, 4));
        assert!(l.order.iter().all(|(t, k)| l.map[k].tick == *t));
    }

    /// The cache holds at most its budget, gives the same bytes from memory, keeps no block of a read longer than a
    /// quarter of it, and lets go of the blocks of a file that is closed.
    #[test]
    fn the_cache_keeps_its_budget() {
        let budget = 8 * BLOCK;
        let ram = RamDirectory::create();
        let cache = Cache::new(budget);
        let d = Packed::new(ram.clone(), &cache);
        let n = 40 * BLOCK;
        let data = bytes(n, true, 9);
        write(&d, "c.idx", &data, 1 << 20);
        let h = d.get_file_handle(Path::new("c.idx")).unwrap();
        for round in 0..3 {
            for i in 0..40 {
                assert_eq!(&h.read_bytes(i * BLOCK + 5..i * BLOCK + 9).unwrap()[..], &data[i * BLOCK + 5..i * BLOCK + 9]);
                let c = cache.counts();
                assert!(c.held <= budget as u64 && c.peak <= budget as u64, "round {round} block {i}: {c:?}");
            }
        }
        let c = cache.counts();
        assert_eq!((c.held, c.peak), (budget as u64, budget as u64), "{c:?}");
        assert_eq!(c.unpacked, 120, "every read unpacked: the cycle of 40 is longer than the 8 kept: {c:?}");
        assert_eq!(c.evicted, 112, "{c:?}");
        // Hits: the last 8 blocks again.
        for i in 32..40 {
            h.read_bytes(i * BLOCK..i * BLOCK + 1).unwrap();
        }
        assert_eq!(cache.counts().hits, 8);
        assert_eq!(cache.counts().unpacked, 120);
        // A read longer than budget / 4 (2 blocks here) keeps nothing new.
        let before = cache.counts();
        assert_eq!(&h.read_bytes(3..5 * BLOCK).unwrap()[..], &data[3..5 * BLOCK]);
        let after = cache.counts();
        assert_eq!(after.not_kept - before.not_kept, 5, "{after:?}");
        assert_eq!(after.evicted, before.evicted, "a long read pushed blocks out: {after:?}");
        // A second open of the same file shares the blocks; a closed file lets them go.
        let h2 = d.get_file_handle(Path::new("c.idx")).unwrap();
        h2.read_bytes(39 * BLOCK..39 * BLOCK + 1).unwrap();
        assert_eq!(cache.counts().hits, before.hits + 1);
        drop((h, h2));
        assert_eq!(cache.counts().held, 0, "the blocks of a closed file stay in the cache");
    }
}
