//! The write log: what was accepted but is not yet in a commit.
//!
//! A write is appended here before `write` returns. Each record has a number that only goes up. A commit stores the
//! number of the last record it holds. On open, records with a higher number are applied again. A record is never
//! applied twice: the commit and its number are one atomic step.
//!
//! Files: `wal/<number of first record>.log`. Record: `len u32 | crc32 u32 | seq u64 | JSON`. A new file starts at
//! each commit, and files that a commit covers are deleted.
//!
//! For a store that has or makes pieces (ANU-72, docs/DESIGN-PIECES.md 3.8) the log also says where the JSON of
//! each span is (`Ref`), and one span can be read back from its file (`ReadBack`). Such a store with no log
//! (`Durability::None`) writes the records of its spans to a spool: the folder `spool/`, with no flush. There a span
//! has its input and its output as they are, not as JSON (`write_raw`, D759). The spool is emptied by every writer
//! `open`, is never read by `open`, and its files go at the commit that holds their records. The mark `wal/DAMAGED`:
//! the running writer found bytes of a record it had appended itself that are not what it wrote; no store opens while
//! the mark is there, and no log file goes.

use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use serde::{Deserialize, Serialize};

use crate::store::testing;
use crate::{DeleteTraces, Result, Score, Span};

/// One accepted write.
#[derive(Serialize, Deserialize)]
pub(crate) enum Op {
    Spans { replace: bool, spans: Vec<Span> },
    Scores(Vec<Score>),
    DeleteTrace(String),
    /// `Store::drop_before`: every span that started before this time (ms, a whole hour) goes.
    DropBefore(i64),
    /// `Store::delete_traces`: every trace that this matches when the record's turn comes goes whole.
    Delete(DeleteTraces),
    /// The outcome of the delete of traces of record `of` (ANU-149, D699): it ran (`ran`), or its query was refused at
    /// its turn. The writer appends it when it has decided, before the commit of the delete: a log sink gets it as
    /// every record, so a restore from a copy of the log gives the outcome of the first run, on other segments. It
    /// changes nothing when it is applied: the replay of record `of` reads it (`Replay::outcome`).
    DeleteOutcome { of: u64, ran: bool },
}

/// Borrowed form of `Op`, to write a record without cloning the spans. Must serialize exactly like `Op`.
#[derive(Serialize)]
pub(crate) enum OpRef<'a> {
    Spans { replace: bool, spans: &'a [Span] },
    Scores(&'a [Score]),
    DeleteTrace(&'a str),
    DropBefore(i64),
    Delete(&'a DeleteTraces),
    DeleteOutcome { of: u64, ran: bool },
}

/// One disk flush for all callers that arrive together.
///
/// A caller appends its record under the log's lock (fast), then comes here. The first one flushes the file,
/// without the log's lock, so others keep appending. Callers that arrive during a flush wait; the next flush
/// covers all of them at once. With one flush per call, 8 callers were no faster than 1 (FINDINGS F17).
#[derive(Default)]
pub(crate) struct Flusher {
    state: Mutex<FlushState>,
    done: Condvar,
}

#[derive(Default)]
struct FlushState {
    /// Every record up to this number is on disk.
    synced_seq: u64,
    flushing: bool,
}

impl Flusher {
    fn mark(&self, seq: u64) {
        let mut st = self.state.lock().unwrap();
        st.synced_seq = st.synced_seq.max(seq);
    }

    /// Returns when record `seq` is on disk.
    pub fn wait_synced(&self, seq: u64, wal: &Mutex<Wal>) -> Result<()> {
        let mut st = self.state.lock().unwrap();
        loop {
            if st.synced_seq >= seq {
                return Ok(());
            }
            if st.flushing {
                st = self.done.wait(st).unwrap();
                continue;
            }
            st.flushing = true;
            drop(st);
            // What is written so far, and the file it is in. A record in an older file is already on disk:
            // a file is flushed before the log moves on to the next one (`committed`).
            let (file, written) = {
                let w = wal.lock().unwrap();
                (w.file.clone(), w.next_seq - 1)
            };
            let res = file.sync_data();
            st = self.state.lock().unwrap();
            st.flushing = false;
            if res.is_ok() {
                st.synced_seq = st.synced_seq.max(written);
            }
            self.done.notify_all();
            res?;
        }
    }
}

pub(crate) struct Wal {
    dir: PathBuf,
    /// Where new files are made: `wal/`, or `spool/` for a store with no log that keeps references.
    files_dir: PathBuf,
    file: Arc<File>,
    pub(crate) flusher: Arc<Flusher>,
    /// (path, last record number in it) of files that are full but not yet covered by a commit.
    sealed: Vec<(PathBuf, u64)>,
    current: PathBuf,
    /// The number in the name of the current file, and the bytes appended to it so far (the place of the next
    /// record: a reference names it).
    current_num: u64,
    current_len: u64,
    next_seq: u64,
    sync: bool,
    /// The file of the spool for the thread next to the caller of a load (`spool_room`), made at its first record after a
    /// commit: its path, its number, and its bytes with those that the thread still writes.
    ahead: Option<(Arc<File>, PathBuf, u64, u64)>,
    /// The highest number in the name of a file.
    newest: u64,
    /// A file of the spool has this number or a higher one. `u64::MAX`: the store has no spool.
    spool_from: u64,
    /// An append failed. A part of the record can be in the file, so the place of the next record is not known
    /// and a record after it would be lost at the next open (a cut record ends its file): no append any more.
    /// Set under the lock of the log, by the append that failed.
    broken: Option<String>,
    /// The mark `wal/DAMAGED` was written (or tried): no file of the log is deleted or started from here on.
    damaged: bool,
    /// `testing::FAIL_UNLINKS`.
    fail_unlinks: u32,
    /// The queue of the log sink (`Options::log_sink`, sink.rs): every record that is appended goes there too, in
    /// the order of the numbers. None: no sink.
    sink: Option<Arc<crate::sink::Queue>>,
    /// With a sink: the first record that the sink lacks at the open (`open`, from `LogSink::start`). `u64::MAX`:
    /// no sink.
    sink_from: u64,
    /// The highest commit that `committed` was told of: a file goes when this and the sink both hold its records.
    commit_seen: u64,
}

const HEADER: usize = 16;

/// The folder of the spool, in the store folder, and the name of the mark, in `wal/`.
pub(crate) const SPOOL_DIR: &str = "spool";
pub(crate) const DAMAGED: &str = "DAMAGED";

/// Where one span is, in a file of the write log (its JSON) or of the spool (`write_raw`): 24 bytes for each pending span.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Ref {
    /// The number in the name of the file (the number of its first record).
    pub file: u64,
    /// The first byte of the span in the file.
    pub at: u64,
    pub len: u32,
    /// The checksum of these bytes.
    pub crc: u32,
}

/// Where one span is in its record: `at` counts from the first byte of the record (its header too).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Place {
    pub at: u64,
    pub len: u32,
    pub crc: u32,
}

impl Place {
    /// `record_at`: the first byte of the record in the file `file`.
    pub fn in_file(&self, file: u64, record_at: u64) -> Ref {
        Ref { file, at: record_at + self.at, len: self.len, crc: self.crc }
    }
}

/// The bytes of a record (`Wal::encode`, `Wal::raw`), and the place of each of its spans when the store keeps references.
pub(crate) struct Record {
    pub bytes: Bytes,
    pub spans: Vec<Place>,
}

/// The largest block of memory that a record asks for (`Bytes`).
pub(crate) const BLOCK: usize = 1 << 20;

/// The bytes of a record, in blocks of at most `BLOCK` bytes: never one buffer of the size of the record.
///
/// A record was one `Vec` that grew by doubling: for a batch of 37 MB a chain of blocks of 1, 2, 4 .. 64 MiB, each
/// asked for, copied into and given back, for every batch. In the measured loads of `heavy` (macOS; batches of 1,000
/// spans of 37 KB, records of 37 MB), the peak memory with a write log was 2.0 to 2.8 GiB while the counted Rust
/// allocations were under 300 MiB, and most of the excess was big blocks that the program had given back and the
/// allocator of macOS kept (F64). Now blocks of one size can be used again, completed blocks are not copied (only the
/// first block grows, as below), and a record holds at most one block more than its bytes.
///
/// Every block but the last has `block` bytes. The last one grows as a `Vec` does, up to `block`: a record of one
/// small span asks for no more than it did. `block` is `BLOCK`, the 1 MiB is a bound on these blocks only: the
/// batch, the decoded values and the places of the spans are other allocations.
pub(crate) struct Bytes {
    full: Vec<Vec<u8>>,
    last: Vec<u8>,
    len: usize,
    /// `BLOCK`, or `testing::RECORD_BLOCK` in a build with the test feature `test-record-blocks`.
    block: usize,
}

impl Bytes {
    fn new() -> Bytes {
        // `record_block` is 0 in an ordinary build: a test size only with the test feature `test-record-blocks`.
        let block = match testing::record_block() {
            0 => BLOCK,
            n => n.max(HEADER), // the header of a record is in its first block
        };
        Bytes { full: Vec::new(), last: Vec::new(), len: 0, block }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    fn push(&mut self, bytes: &[u8]) {
        self.len += bytes.len();
        if bytes.len() <= self.last.capacity() - self.last.len() {
            self.last.extend_from_slice(bytes);
        } else {
            self.grow(bytes);
        }
    }

    /// `push` when the last block has no room for the bytes.
    #[cold]
    fn grow(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            if self.last.len() >= self.block {
                let full = std::mem::replace(&mut self.last, Vec::with_capacity(self.block));
                self.full.push(full);
            }
            let take = bytes.len().min(self.block - self.last.len());
            if take > self.last.capacity() - self.last.len() {
                let capacity = (self.last.capacity() * 2).max(self.last.len() + take).min(self.block);
                self.last.reserve_exact(capacity - self.last.len());
            }
            self.last.extend_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
        }
    }

    /// The blocks, in order: the bytes of the record are their bytes one after the other.
    pub(crate) fn blocks(&self) -> impl Iterator<Item = &[u8]> {
        self.full.iter().chain(std::iter::once(&self.last)).map(Vec::as_slice)
    }

    /// Where the next byte goes: the number of its block, and its place in the block.
    fn mark(&self) -> (usize, usize) {
        (self.full.len(), self.last.len())
    }

    /// The checksum of the bytes from a mark to the end: the one of `crc32fast::hash` over them.
    fn crc_from(&self, (block, at): (usize, usize)) -> u32 {
        let mut hasher = crc32fast::Hasher::new();
        for (i, bytes) in self.blocks().enumerate().skip(block) {
            hasher.update(&bytes[if i == block { at } else { 0 }..]);
        }
        hasher.finalize()
    }

    /// The header of the record: its first `HEADER` bytes (`encode` pushes them first, so they are in one block).
    pub(crate) fn header(&mut self) -> &mut [u8] {
        &mut self.full.first_mut().unwrap_or(&mut self.last)[..HEADER]
    }

    /// A record with these bytes (a test makes a record by hand).
    #[cfg(test)]
    fn of(bytes: &[u8]) -> Bytes {
        let mut b = Bytes::new();
        b.push(bytes);
        b
    }

    #[cfg(test)]
    fn to_vec(&self) -> Vec<u8> {
        self.blocks().collect::<Vec<_>>().concat()
    }
}

/// For `serde_json::to_writer`. Nothing here fails.
impl Write for Bytes {
    #[inline]
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.push(bytes);
        Ok(bytes.len())
    }

    #[inline]
    fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.push(bytes);
        Ok(())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// What `Wal::append` gave a record: its number, and where its first byte is (0, 0 when no record was written).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Appended {
    pub seq: u64,
    pub file: u64,
    pub at: u64,
}

/// A record that `Wal::open` read: to apply again. `file`, `at` and `spans` as `Appended` and `Record` have them.
pub(crate) struct Replayed {
    pub seq: u64,
    pub op: Op,
    pub file: u64,
    pub at: u64,
    pub spans: Vec<Place>,
}

/// The length of a record's JSON, as the header holds it. A batch that does not fit is refused before it is
/// appended: as a `u32` the length would wrap, and replay would take the record for damage. The length of one span
/// in a reference goes through the same check.
fn record_len(json_bytes: usize) -> Result<u32> {
    u32::try_from(json_bytes).map_err(|_| {
        crate::Error::InvalidSpan(format!("a batch of {json_bytes} bytes of JSON is too large for one record of the write log (at most {} bytes): write it in parts", u32::MAX))
    })
}

/// The name of a log file: the number of its first record as exactly 20 digits, then `.log`. This is form 1 of
/// the log, for ever (L1, docs/DESIGN-UPGRADE.md A3): a later form of the records keeps the 20 digits and gets
/// another ending, so that a build that finds files of two forms after a stop reads each one right.
fn file_for(dir: &Path, first_seq: u64) -> PathBuf {
    dir.join(format!("{first_seq:020}.log"))
}

/// L2: refuses a store whose `wal/` has a log file of another form: a name of exactly 20 digits and a dot that is
/// not `<20 digits>.log`. Its records would be passed over without a word, and they are accepted writes. Every other
/// name is passed over as before (`DAMAGED`, a `.DS_Store`). It only reads: the door asks it (door.rs), and
/// `Wal::open` again.
pub(crate) fn refuse_other_forms(store_dir: &Path) -> Result<()> {
    let dir = store_dir.join("wal");
    let list = match fs::read_dir(&dir) {
        Ok(list) => list,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for e in list {
        let name = e?.file_name();
        let b = name.as_encoded_bytes();
        if b.len() > 20 && b[..20].iter().all(u8::is_ascii_digit) && b[20] == b'.' && &b[21..] != b"log" {
            return Err(refuse(format!(
                "{}: a file of the write log of another form than this build writes (<20 digits>.log): a later build of Magpie wrote it, and the writes in it would be lost. This build does not open the store: open it with that build. Nothing was changed.",
                dir.join(&name).display()
            )));
        }
    }
    Ok(())
}

/// A new, empty file for records. Write only: a span is read back through a handle of its own (`ReadBack`), never
/// through this one.
fn new_file(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().create(true).write(true).truncate(true).open(path)
}

fn refuse(msg: String) -> crate::Error {
    crate::Error::Io(std::io::Error::other(msg))
}

/// Refuses a store folder that has the mark `wal/DAMAGED`. It only reads. A writer `open` calls it after it has the
/// writer lock and before anything touches the log; `Wal::open` calls it again; a read-only open calls it too.
pub(crate) fn refuse_damaged(store_dir: &Path) -> Result<()> {
    let mark = store_dir.join("wal").join(DAMAGED);
    let said = match fs::read(&mark) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).trim().to_string(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => format!("(the mark cannot be read: {e})"),
    };
    Err(refuse(format!(
        "{}: the write log of this store is marked as damaged: the file {} is there. It says: {said:?}. The store does not open, and nothing in the folder was changed. What you can do: copy the folder to keep the log files as they are; then remove the file {}: the store then opens, and the damaged record and every accepted write after it in that log file are given up",
        store_dir.display(),
        mark.display(),
        mark.display()
    )))
}

/// Empties the spool: what a store with no log had not committed is lost with its process, as it always was. Only
/// for a writer `open`, after it has the writer lock: never a read-only open, and a second writer is refused at the
/// lock before it gets here.
///
/// A file that cannot be removed is an ERROR, and the store does not open: the file holds the text of spans, no
/// later commit of this store knows of it, and a delete of a user with a purge would say that nothing is left
/// while the file holds the user's text (finding 3 of the review of change 3a-1).
pub(crate) fn empty_spool(store_dir: &Path) -> Result<()> {
    let dir = store_dir.join(SPOOL_DIR);
    let files = match fs::read_dir(&dir) {
        Ok(files) => files,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(refuse(format!("{}: the spool folder cannot be read ({e}), so the store cannot make sure that it is empty: the store does not open", dir.display()))),
    };
    for e in files {
        let path = e.map_err(|e| refuse(format!("{}: the spool folder cannot be read ({e}): the store does not open", dir.display())))?.path();
        remove(&path).map_err(|e| {
            refuse(format!(
                "{}: this file of the spool cannot be removed ({e}). It holds spans that a store with no write log had accepted and not committed: they are lost, and their text must not stay on disk. The store does not open, and nothing else in the folder was changed. Give the folder its permissions back, or remove the file",
                path.display()
            ))
        })?;
    }
    Ok(())
}

/// Removes a file. A file that is gone already is no error.
fn remove(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The two ways a record of spans starts (`Wal::encode`; the same bytes as serde writes for `OpRef::Spans`).
const SPANS_HEAD: [(&[u8], bool); 2] = [(br#"{"Spans":{"replace":false,"spans":["#, false), (br#"{"Spans":{"replace":true,"spans":["#, true)];
const SPANS_END: &[u8] = b"]}}";

/// The spans of a record of spans, each with its place in the record: a walk over the list, one span after the
/// other, with the plain reader of `serde_json` (it says where each value ends). None: the record is not laid out
/// as `encode` writes it, or a span cannot be read; the caller then reads the record whole, which gives the error.
fn spans_with_places(body: &[u8]) -> Option<(bool, Vec<Span>, Vec<Place>)> {
    let (head, replace) = SPANS_HEAD.iter().find(|(head, _)| body.starts_with(head))?;
    let (mut at, mut spans, mut places) = (head.len(), Vec::new(), Vec::new());
    if body[at..] != *SPANS_END {
        loop {
            let mut one = serde_json::Deserializer::from_slice(&body[at..]).into_iter::<Span>();
            spans.push(one.next()?.ok()?);
            let end = at + one.byte_offset();
            places.push(Place { at: (HEADER + at) as u64, len: u32::try_from(end - at).ok()?, crc: crc32fast::hash(&body[at..end]) });
            match body.get(end)? {
                b',' => at = end + 1,
                _ if body[end..] == *SPANS_END => break,
                _ => return None,
            }
        }
    }
    Some((*replace, spans, places))
}

/// The bytes of the record that `write_raw` writes of these spans, or an error for a record that is too large.
pub(crate) fn raw_bytes(spans: &[Span]) -> Result<usize> {
    struct Count(usize);
    impl Write for Count {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 += b.len();
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut n = Count(0);
    for s in spans {
        n.0 += RAW_HEAD + s.input.len() + s.output.len();
        crate::json::write_span_with(&mut n, s, ["", ""]).map_err(std::io::Error::other)?;
    }
    Ok(HEADER + record_len(n.0)? as usize)
}

/// The lengths before a span in the spool: of its input and of its output, two `u32`.
const RAW_HEAD: usize = 8;

/// Writes a record of `len` bytes (`raw_bytes`) of a store with no log, for the spool, and gives the place of each span. The
/// header is that of the log with no checksum: nothing reads the record, only a span of it, which has its own. A span: the
/// lengths of its input and output, its JSON with both of them empty, and the two texts as they are. (The JSON of the
/// texts was most of the work of the record: F226, D759.)
pub(crate) fn write_raw(to: &mut impl Write, seq: u64, len: usize, spans: &[Span]) -> Result<Vec<Place>> {
    to.write_all(&record_len(len - HEADER)?.to_le_bytes())?;
    to.write_all(&[0; 4])?;
    to.write_all(&seq.to_le_bytes())?;
    let (mut at, mut head, mut places) = (HEADER, Vec::new(), Vec::with_capacity(spans.len()));
    for s in spans {
        // JSON is written in many small parts: together first, then one checksum and one write.
        head.clear();
        for text in [&s.input, &s.output] {
            head.extend_from_slice(&record_len(text.len())?.to_le_bytes());
        }
        crate::json::write_span_with(&mut head, s, ["", ""]).map_err(std::io::Error::other)?;
        let (from, mut crc) = (at, crc32fast::Hasher::new());
        for part in [&head[..], s.input.as_bytes(), s.output.as_bytes()] {
            crc.update(part);
            to.write_all(part)?;
            at += part.len();
        }
        places.push(Place { at: from as u64, len: record_len(at - from)?, crc: crc.finalize() });
    }
    debug_assert_eq!(at, len);
    Ok(places)
}

/// `write_raw` through a buffer, so that small texts do not make a write to the file each. It looks at the error of the last
/// flush: a full disk can show there first, and a buffer that is dropped says nothing.
pub(crate) fn write_raw_buffered(to: impl Write, seq: u64, len: usize, spans: &[Span]) -> Result<Vec<Place>> {
    let mut to = std::io::BufWriter::with_capacity(64 << 10, to);
    let places = write_raw(&mut to, seq, len, spans)?;
    to.flush()?;
    Ok(places)
}

/// The span that `write_raw` wrote as these bytes.
pub(crate) fn read_raw(bytes: &[u8]) -> std::result::Result<Span, String> {
    let cut = || {
        let (head, rest) = bytes.split_at_checked(RAW_HEAD)?;
        let n = |i: usize| u32::from_le_bytes(head[i..i + 4].try_into().expect("four bytes")) as usize;
        let (json, texts) = rest.split_at_checked(rest.len().checked_sub(n(0) + n(4))?)?;
        Some((json, texts.split_at(n(0))))
    };
    let (json, (input, output)) = cut().ok_or("the lengths of its texts are wrong")?;
    let mut span: Span = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    for (text, bytes) in [(&mut span.input, input), (&mut span.output, output)] {
        *text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?.to_owned();
    }
    Ok(span)
}

/// The op of a record. With `refs`, for a record of spans: also the place of each span in the record (a record
/// in another layout than `encode` writes gives its spans and no place: no code makes one).
fn decode(body: &[u8], refs: bool) -> serde_json::Result<(Op, Vec<Place>)> {
    if refs {
        if let Some((replace, spans, places)) = spans_with_places(body) {
            return Ok((Op::Spans { replace, spans }, places));
        }
    }
    Ok((serde_json::from_slice::<Op>(body)?, Vec::new()))
}

/// The stack of the thread that reads the records of the log at an open (`Wal::open`).
///
/// The reader of JSON calls itself for each level of a text, up to its limit of 128 levels, and then gives an
/// error. How much stack that takes depends on the build: 127 levels of `not` of a delete by filter took more than
/// 2 MiB and at most 3 MiB in a debug build, and more than 512 KiB and at most 1 MiB in a release build (F62). The
/// thread that calls `Store::open` can have less (a thread of Rust has 2 MiB when nobody sets it), and a log file
/// can hold any text under a good checksum (a file of an older build, a file that somebody made). So the records
/// are read here, on a thread whose stack is known: `open` needs no stack of its caller for it, and a record that
/// is too deep is an error of the open, never a stack overflow. Test `the_stack_of_the_replay_is_enough` reads the
/// deepest texts on a quarter of this.
const REPLAY_STACK: usize = 16 << 20;

/// Runs `f` on a thread of its own with a stack of `bytes`, and waits for it. A panic in `f` goes on here.
fn on_stack<T: Send>(bytes: usize, f: impl FnOnce() -> T + Send) -> std::io::Result<T> {
    std::thread::scope(|s| {
        let thread = std::thread::Builder::new().name("magpie-replay".into()).stack_size(bytes).spawn_scoped(s, f)?;
        Ok(thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
    })
}

/// The records of the log files that the last commit (`committed_seq`) does not hold, in order, each given to `each`
/// and to nothing else (`each` says false: stop here). Returns the number of the last one. Runs on the thread of
/// `REPLAY_STACK`. No caller holds every record at once: a log can be larger than the memory (ANU-77, F178).
///
/// `strict` (`Options::strict_log`): every record must be whole with a good checksum, and above the commit the
/// numbers must go on by exactly 1, from file to file too; anything else is an error of the open, which names the
/// file. Without it a damaged record ends its file and a number out of order ends the replay, in silence: the rule
/// for the torn tail of a crash (agent-storage.md, `Wal::open`).
fn read_files(dir: &Path, files: &[PathBuf], committed_seq: u64, refs: bool, strict: bool, mut each: impl FnMut(Replayed) -> Result<bool>) -> Result<(u64, Option<u64>)> {
    let mut last_seq = committed_seq;
    // The run of whole records that go on by 1 in the order of the files, also those of the commit (first, last):
    // what the files can give a log sink (`open`).
    let mut run: Option<(u64, u64)> = None;
    let stop = |path: &Path, at: u64, what: String| -> crate::Error {
        refuse(format!(
            "write log {}: {what} (the record at byte {at}; the last commit holds the records up to {committed_seq}). The open is strict (Options::strict_log): it stops here, before it applies, deletes or starts any file of the log, so that no record is skipped or applied out of order",
            path.display()
        ))
    };
    'files: for path in files {
        let mut left = fs::metadata(path)?.len();
        let mut r = BufReader::with_capacity(1 << 20, File::open(path)?);
        // The number in the name of the file, for the references: only of a name that this code makes.
        let num = path.file_stem().and_then(|n| n.to_str()).and_then(|n| n.parse::<u64>().ok()).filter(|n| file_for(dir, *n) == *path);
        let mut at = 0u64; // the first byte of the next record
        loop {
            if strict && left > 0 && left < HEADER as u64 {
                return Err(stop(path, at, format!("the file ends {left} bytes into the header of a record: a cut record")));
            }
            let mut head = [0u8; HEADER];
            if let Err(e) = r.read_exact(&mut head) {
                if strict && left > 0 {
                    return Err(stop(path, at, format!("the header of a record cannot be read ({e})")));
                }
                break; // end of file, or a header cut by a crash
            }
            left = left.saturating_sub(HEADER as u64);
            let len = u32::from_le_bytes(head[0..4].try_into().unwrap()) as u64;
            let crc = u32::from_le_bytes(head[4..8].try_into().unwrap());
            let seq = u64::from_le_bytes(head[8..16].try_into().unwrap());
            // A record cut or damaged by a crash ends THIS file: it was the last thing written to it.
            // (A length larger than the rest of the file is damage too; never allocate for it.)
            // Later files are still read: after such a crash the store wrote on in a new file, and
            // the check below makes sure their records continue exactly where the good ones stopped.
            if len > left {
                if strict {
                    return Err(stop(path, at, format!("record {seq} says {len} bytes and the file has {left} more: a cut record")));
                }
                break;
            }
            let mut body = vec![0u8; len as usize];
            let read = r.read_exact(&mut body);
            if read.is_err() || crc32fast::hash(&body) != crc {
                if strict {
                    let what = match read {
                        Err(e) => format!("record {seq} cannot be read ({e})"),
                        Ok(()) => format!("record {seq} has a bad checksum"),
                    };
                    return Err(stop(path, at, what));
                }
                break;
            }
            left -= len;
            let record_at = at;
            at += HEADER as u64 + len;
            if seq > committed_seq {
                if seq != last_seq + 1 {
                    if strict {
                        let how = if seq <= last_seq { "a step back" } else { "a gap" };
                        return Err(stop(path, record_at, format!("record {seq} comes after record {last_seq}: {how}")));
                    }
                    break 'files; // a gap: never apply records out of order
                }
                // The checksum is good, so this is not crash damage: the record's format is not this code's
                // (a field of `Span` or `Score` renamed or removed), or it is deeper than the reader of JSON
                // goes (128 levels: no record of this build is; wal.rs tests). Skipping it would drop it and
                // every accepted write after it, so refuse to open instead.
                let (op, spans) = decode(&body, refs && num.is_some()).map_err(|e| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("write log {}: record {seq} is whole but cannot be read ({e}); the store does not open, so that no accepted write is lost", path.display()),
                    )
                })?;
                drop(body); // `each` may wait (the replay of an open): not with the bytes too
                last_seq = seq;
                if !each(Replayed { seq, op, file: num.unwrap_or(0), at: record_at, spans })? {
                    break 'files;
                }
            }
            run = match run {
                Some((first, last)) if seq == last + 1 => Some((first, seq)),
                _ => Some((seq, seq)),
            };
        }
    }
    // The oldest record from which the files hold every record up to the last one (none: they hold no such run).
    let oldest = run.filter(|(_, last)| *last == last_seq).map(|(first, _)| first);
    Ok((last_seq, oldest))
}

/// The records of the log that the last commit does not hold, for the open to apply again (`Wal::open`). `Wal::open`
/// has read and decoded each of them once and kept none: a whole record that cannot be read stops the open before
/// anything changes, as ever. `read` reads them again, one after the other, on a thread of its own (the stack of
/// `REPLAY_STACK`), while the open applies the ones before: at most two are in memory at once. Before (ANU-77, F178)
/// `Wal::open` gave every record of the log in one list, and an open held all of them before it applied the first.
pub(crate) struct Replay {
    /// How many records the open applies.
    records: u64,
    /// The outcome records among them (`Op::DeleteOutcome`): the number of a delete -> (the number of its outcome
    /// record, it ran). One entry for each outcome in the tail, read in the first read: a delete comes before its
    /// outcome in the log. (Small: a delete commits before its caller has the answer, so a tail has few.)
    outcomes: std::collections::HashMap<u64, (u64, bool)>,
    /// What `read_files` reads again: the files of `Wal::open` but its new file (empty), and its arguments.
    dir: PathBuf,
    files: Vec<PathBuf>,
    committed_seq: u64,
    refs: bool,
    strict: bool,
}

impl Replay {
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.records as usize
    }
    pub fn is_empty(&self) -> bool {
        self.records == 0
    }
    /// The number of the last record. The files stay until a commit holds it (`Wal::committed`): every file that
    /// `Wal::open` keeps is sealed with this number.
    pub fn last_seq(&self) -> u64 {
        self.committed_seq + self.records
    }
    /// The outcome of the delete of record `seq` in the first run, when the log has it (ANU-149): `Some(true)` it ran,
    /// `Some(false)` its query was refused. None: no outcome record (a log of an older build, or a stop before the
    /// writer had decided).
    pub fn outcome(&self, seq: u64) -> Option<bool> {
        self.outcomes.get(&seq).map(|&(_, ran)| ran)
    }
    /// Does the log hold the outcome of the delete whose commit has number `seq` (`Store::open`, a delete that
    /// stopped between its two commits): the outcome of record `seq`, or the outcome record `seq` itself (the commit
    /// of a delete holds its outcome when that is the next record).
    pub fn logged(&self, seq: u64) -> bool {
        self.outcomes.contains_key(&seq) || self.outcomes.values().any(|&(at, _)| at == seq)
    }
    /// The records in order. The thread that reads them waits for the open to take each one (a channel of no room).
    pub fn read(&self) -> Result<Records> {
        let (records, dir, files, committed_seq, refs, strict) = (self.records, self.dir.clone(), self.files.clone(), self.committed_seq, self.refs, self.strict);
        let (tx, rx) = std::sync::mpsc::sync_channel(0);
        let reader = move || {
            let mut sent = 0;
            read_files(&dir, &files, committed_seq, refs, strict, |r| {
                sent += 1;
                Ok(tx.send(r).is_ok() && sent < records)
            })?;
            Ok(sent)
        };
        let thread = std::thread::Builder::new().name("magpie-replay".into()).stack_size(REPLAY_STACK).spawn(reader)?;
        Ok(Records { rx: Some(rx), thread: Some(thread), left: records })
    }
}

/// The records of `Replay::read`, one after the other. An error of the reader comes as the last item.
pub(crate) struct Records {
    rx: Option<std::sync::mpsc::Receiver<Replayed>>,
    thread: Option<std::thread::JoinHandle<Result<u64>>>,
    left: u64,
}

impl Iterator for Records {
    type Item = Result<Replayed>;
    fn next(&mut self) -> Option<Result<Replayed>> {
        if self.left == 0 {
            return None;
        }
        match self.rx.as_ref()?.recv() {
            Ok(r) => {
                self.left -= 1;
                Some(Ok(r))
            }
            // The reader ended before the last record: its error, its panic, or a log that is not what it was.
            Err(_) => {
                let left = std::mem::take(&mut self.left);
                let ended = self.thread.take().map(|t| t.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)));
                Some(Err(match ended {
                    Some(Err(e)) => e,
                    _ => refuse(format!("the write log changed while the open applied it: {left} of its records were not there at the second read")),
                }))
            }
        }
    }
}

impl Drop for Records {
    fn drop(&mut self) {
        drop(self.rx.take()); // a reader that waits to give a record stops
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// How many records of the log of `store_dir` the commit `committed_seq` does not hold: the whole records (length
/// and checksum good) that go on from it in order, as an open would apply them (`read_files`). Only reads, and
/// decodes nothing: for a backup with no writer running (backup.rs). A file that is gone at its read is passed over.
pub(crate) fn records_after(store_dir: &Path, committed_seq: u64) -> Result<u64> {
    let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let mut files: Vec<PathBuf> = match fs::read_dir(store_dir.join("wal")) {
        Ok(list) => list.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "log")).collect(),
        Err(e) if gone(&e) => return Ok(0),
        Err(e) => return Err(e.into()),
    };
    files.sort();
    let mut last = committed_seq;
    'files: for path in &files {
        let (mut left, file) = match fs::metadata(path).and_then(|m| Ok((m.len(), File::open(path)?))) {
            Ok(x) => x,
            Err(e) if gone(&e) => continue,
            Err(e) => return Err(e.into()),
        };
        let mut r = BufReader::with_capacity(1 << 20, file);
        loop {
            let mut head = [0u8; HEADER];
            if r.read_exact(&mut head).is_err() {
                break;
            }
            left = left.saturating_sub(HEADER as u64);
            let len = u32::from_le_bytes(head[0..4].try_into().unwrap()) as u64;
            let crc = u32::from_le_bytes(head[4..8].try_into().unwrap());
            let seq = u64::from_le_bytes(head[8..16].try_into().unwrap());
            if len > left {
                break;
            }
            let mut body = vec![0u8; len as usize];
            if r.read_exact(&mut body).is_err() || crc32fast::hash(&body) != crc {
                break;
            }
            left -= len;
            if seq > committed_seq {
                if seq != last + 1 {
                    break 'files;
                }
                last = seq;
            }
        }
    }
    Ok(last - committed_seq)
}

/// Does the log of `store_dir` hold a write after `seq`: a whole record (length and checksum good) with a later number,
/// also one that does not go on from `seq` in order? For a program that may only replace the store when it holds nothing
/// of its own (`internals::writes_after`). It reads the heads, and the bodies of the records that count. A log with the
/// mark of damage, or with files of a later build, is an error: nobody can say what it holds.
pub(crate) fn any_after(store_dir: &Path, seq: u64) -> Result<bool> {
    refuse_damaged(store_dir)?;
    refuse_other_forms(store_dir)?;
    let list = match fs::read_dir(store_dir.join("wal")) {
        Ok(list) => list,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    for e in list {
        let path = e?.path();
        if path.extension().is_none_or(|x| x != "log") {
            continue;
        }
        let (mut left, mut r) = (fs::metadata(&path)?.len(), BufReader::with_capacity(1 << 20, File::open(&path)?));
        let mut head = [0u8; HEADER];
        while left >= HEADER as u64 {
            r.read_exact(&mut head)?;
            left -= HEADER as u64;
            let len = u64::from(u32::from_le_bytes(head[0..4].try_into().expect("4 bytes")));
            let crc = u32::from_le_bytes(head[4..8].try_into().expect("4 bytes"));
            let n = u64::from_le_bytes(head[8..16].try_into().expect("8 bytes"));
            if len > left {
                break; // a record that was cut: no write was accepted with it
            }
            if n > seq {
                let mut body = vec![0u8; len as usize];
                r.read_exact(&mut body)?;
                if crc32fast::hash(&body) != crc {
                    break;
                }
                return Ok(true);
            }
            r.seek_relative(len as i64)?;
            left -= len;
        }
    }
    Ok(false)
}

/// The tail of a store for an upgrade in place (`store/upgrade.rs`, docs/DESIGN-UPGRADE.md B4 "Inspect", B7): its
/// log files, their bytes, and the records that the commit `committed_seq` does not hold, read as an open reads
/// them (`read_files`, on the thread of `REPLAY_STACK`). It only reads. A whole record that cannot be read is the
/// error of an open (D25).
pub(crate) struct Tail {
    /// Every log file of `wal/`, sorted.
    pub files: Vec<PathBuf>,
    pub bytes: u64,
    /// Records that an open would apply.
    pub records: u64,
    /// Of those: deletes by filter.
    pub deletes_by_filter: u64,
    /// The number of the last record (the commit's, with no record after it), and of the oldest record that the
    /// files can give a log sink: what `sink_from` asks.
    pub last_seq: u64,
    pub oldest: Option<u64>,
}

pub(crate) fn tail(store_dir: &Path, committed_seq: u64, strict: bool) -> Result<Tail> {
    refuse_damaged(store_dir)?;
    refuse_other_forms(store_dir)?;
    let dir = store_dir.join("wal");
    let mut files: Vec<PathBuf> = match fs::read_dir(&dir) {
        Ok(list) => list.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "log")).collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.into()),
    };
    files.sort();
    let mut bytes = 0;
    for f in &files {
        bytes += fs::metadata(f)?.len();
    }
    let (mut records, mut deletes_by_filter) = (0, 0);
    let (last_seq, oldest) = on_stack(REPLAY_STACK, || {
        read_files(&dir, &files, committed_seq, false, strict, |r| {
            records += 1;
            deletes_by_filter += matches!(r.op, Op::Delete(DeleteTraces::Filter(_))) as u64;
            Ok(true)
        })
    })??;
    Ok(Tail { files, bytes, records, deletes_by_filter, last_seq, oldest })
}

/// The tail of a store, WRITTEN AGAIN for an upgrade whose step changes what a query means (docs/DESIGN-UPGRADE.md
/// B7): the records that the commit `committed_seq` does not hold are read as an open reads them, and written
/// record by record, with their numbers, into one new log file in `to/wal/`. Spans, scores, a drop and a delete of
/// one trace are written as they are. A delete that runs a query (by a filter, a user id, a session id, trace ids)
/// is NOT carried: a record that does nothing takes its number (a delete of an empty list of trace ids), so the
/// numbers have no gap, and the text of the delete is not in the new log. Returns how many deletes were not
/// carried, and the file that it wrote (flushed; None: no record).
pub(crate) fn rewrite_tail(store_dir: &Path, committed_seq: u64, strict: bool, to: &Path) -> Result<(u64, Option<PathBuf>)> {
    let dir = store_dir.join("wal");
    let mut files: Vec<PathBuf> = match fs::read_dir(&dir) {
        Ok(list) => list.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "log")).collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.into()),
    };
    files.sort();
    let out_dir = to.join("wal");
    fs::create_dir_all(&out_dir)?;
    let nothing = DeleteTraces::TraceIds(Vec::new());
    let (mut not_run, mut out) = (0, None);
    // Record by record, as they are read: never the whole tail in memory.
    let mut write = |r: Replayed| -> Result<bool> {
        let op = match &r.op {
            Op::Spans { replace, spans } => OpRef::Spans { replace: *replace, spans },
            Op::Scores(scores) => OpRef::Scores(scores),
            Op::DeleteTrace(id) => OpRef::DeleteTrace(id),
            Op::DropBefore(t) => OpRef::DropBefore(*t),
            // Its delete is not carried (below): the outcome stays, and it changes nothing (`Op::DeleteOutcome`).
            Op::DeleteOutcome { of, ran } => OpRef::DeleteOutcome { of: *of, ran: *ran },
            Op::Delete(_) => {
                not_run += 1;
                OpRef::Delete(&nothing)
            }
        };
        let mut record = Wal::encode(&op, false)?;
        record.bytes.header()[8..16].copy_from_slice(&r.seq.to_le_bytes());
        let (file, _): &mut (File, PathBuf) = match &mut out {
            Some(out) => out,
            None => {
                let path = file_for(&out_dir, r.seq);
                out.insert((fs::OpenOptions::new().write(true).create_new(true).open(&path)?, path))
            }
        };
        record.bytes.blocks().try_for_each(|block| file.write_all(block))?;
        Ok(true)
    };
    on_stack(REPLAY_STACK, || read_files(&dir, &files, committed_seq, false, strict, &mut write))??;
    Ok(match out {
        Some((file, path)) => {
            file.sync_all()?;
            (not_run, Some(path))
        }
        None => (not_run, None),
    })
}

/// What a log sink holds (`LogSink::start`), checked against the records of the log files: the number of the first
/// record that the sink lacks (`u64::MAX`: no sink). A copy ahead of the log (it holds a record that the files do
/// not), or one that ends before the oldest record of the files (a gap), is refused. It reads nothing and changes
/// nothing: `Wal::open` asks it before it changes a file, and an upgrade in its step `inspect`, before it writes a
/// byte (docs/DESIGN-UPGRADE.md, gate C).
pub(crate) fn sink_from(store_dir: &Path, sink: Option<crate::SinkHolds>, last_seq: u64, oldest: Option<u64>, committed_seq: u64) -> Result<u64> {
    Ok(match sink {
        None => u64::MAX,
        Some(crate::SinkHolds::Nothing) => oldest.unwrap_or(last_seq + 1),
        Some(crate::SinkHolds::UpTo(kept)) if kept > last_seq => {
            return Err(refuse(format!(
                "{}: the log sink (Options::log_sink) holds the records up to {kept}, and the write log of this store ends at record {last_seq}: the copy is ahead of this store (its disk lost the end of its log, which the copy has). The open is refused before it changes anything, so that no new record is written next to or over the records of the copy. Restore the store from the copy first: put the files of the copy in place of the files of wal/ and open with Options::strict_log (docs/guide/log-sink.md)",
                store_dir.display()
            )));
        }
        Some(crate::SinkHolds::UpTo(kept)) => {
            if kept < last_seq && oldest.is_none_or(|o| o > kept + 1) {
                let has = oldest.map_or("no record that goes on to its end".to_string(), |o| format!("its records from {o} on"));
                return Err(refuse(format!(
                    "{}: the log sink (Options::log_sink) holds the records up to {kept}, and the write log of this store no longer has record {} (it has {has}; the last commit holds the records up to {committed_seq}): the copy cannot go on with no gap. Was the store opened without this sink? Make a new backup of the store and start a new copy (a sink that holds nothing) (docs/guide/log-sink.md)",
                    store_dir.display(),
                    kept + 1
                )));
            }
            kept + 1
        }
    })
}

impl Wal {
    /// Opens the log. Returns it with the records that the last commit (`committed_seq`) does not hold, to read in order
    /// (`Replay`).
    /// `refs`: the store keeps references, so each record of spans comes with the places of its spans. `spool`: new
    /// records go to files in `spool/` (a store with no log that keeps references). A writer `open` only, with the
    /// writer lock held: it empties the spool and makes a new file.
    /// `strict`: `Options::strict_log` (`read_files`).
    /// `sink`: what the log sink holds (`LogSink::start`; None: no sink). Checked against the records of the files
    /// BEFORE anything changes: a copy ahead of the log (it holds a record that the files do not), or one that ends
    /// before the oldest record of the files (a gap), refuses the open. With a sink no file is deleted here: each
    /// stays until the sink and a commit hold its records (`committed`). `sink_from` then says where the sink's
    /// records stop (`give_to_sink`).
    pub fn open(store_dir: &Path, committed_seq: u64, sync: bool, refs: bool, spool: bool, strict: bool, sink: Option<crate::SinkHolds>) -> Result<(Wal, Replay)> {
        refuse_damaged(store_dir)?;
        refuse_other_forms(store_dir)?;
        let dir = store_dir.join("wal");
        fs::create_dir_all(&dir)?;
        let mut files: Vec<PathBuf> =
            fs::read_dir(&dir)?.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
        files.sort();
        // The records are read on a thread with a stack of a known size (`REPLAY_STACK`), and each is decoded: one that
        // cannot be read stops the open here, before anything changes. None is kept (`Replay`).
        let (mut records, mut outcomes) = (0, std::collections::HashMap::new());
        let (last_seq, oldest) = on_stack(REPLAY_STACK, || {
            read_files(&dir, &files, committed_seq, refs, strict, |r| {
                records += 1;
                if let Op::DeleteOutcome { of, ran } = r.op {
                    outcomes.entry(of).or_insert((r.seq, ran)); // the first: one is appended for each decision
                }
                Ok(true)
            })
        })??;
        let sink_from = sink_from(store_dir, sink, last_seq, oldest, committed_seq)?;
        // The spool of the last run: never read, never applied again. What it held was not committed, and a store
        // with no log promises nothing of that over a restart. (`Store::open` has emptied it already, before it
        // made or changed anything: this is for a caller that comes here alone.)
        empty_spool(store_dir)?;
        // Start a new file for new records. An old file can have this very name (an empty file left by the
        // last run): it holds nothing we need, and it must not also be in the list of files to delete later,
        // or a commit would delete the file that new records are going into.
        let next_seq = last_seq + 1;
        let files_dir = if spool { store_dir.join(SPOOL_DIR) } else { dir.clone() };
        fs::create_dir_all(&files_dir)?;
        let current = file_for(&files_dir, next_seq);
        testing::hold(3);
        let file = Arc::new(new_file(&current)?);
        let flusher = Arc::new(Flusher::default());
        flusher.mark(last_seq); // everything read back from the files is on disk
        let replay = Replay { records, outcomes, dir: dir.clone(), files: files.iter().filter(|p| **p != current).cloned().collect(), committed_seq, refs, strict };
        let mut sealed = Vec::new();
        for p in files.into_iter().filter(|p| *p != current) {
            if records == 0 && sink.is_none() {
                // Everything in it is in the last commit, or is damage. It holds text: a file that stays is an error.
                remove(&p).map_err(|e| refuse(format!("{}: this file of the write log cannot be removed ({e}); the last commit holds its records. The store does not open", p.display())))?;
            } else {
                sealed.push((p, last_seq)); // kept until the replayed records are in a commit (and with the sink)
            }
        }
        let spool_from = if spool { next_seq } else { u64::MAX };
        let fail_unlinks = testing::FAIL_UNLINKS.get();
        let wal = Wal { dir, files_dir, file, flusher, sealed, current, current_num: next_seq, current_len: 0, next_seq, sync, ahead: None, newest: next_seq, spool_from, broken: None, damaged: false, fail_unlinks, sink: None, sink_from, commit_seen: committed_seq };
        Ok((wal, replay))
    }

    /// The bytes of a record, without its number. Done outside the log's lock: it is the slow part.
    /// `refs`: with the place and the checksum of each span (a record of spans).
    pub fn encode(op: &OpRef<'_>, refs: bool) -> Result<Record> {
        let mut buf = Bytes::new();
        buf.push(&[0u8; HEADER]);
        let mut places = Vec::new();
        match op {
            // The bytes that `serde_json::to_writer(op)` writes (test `a_record_of_spans_is_coded_span_by_span`),
            // made span by span: so the place of each span is known.
            OpRef::Spans { replace, spans } => {
                buf.push(SPANS_HEAD[usize::from(*replace)].0);
                places.reserve(if refs { spans.len() } else { 0 });
                for (i, span) in spans.iter().enumerate() {
                    if i > 0 {
                        buf.push(b",");
                    }
                    let (at, mark) = (buf.len(), buf.mark());
                    crate::json::write_span(&mut buf, span).map_err(std::io::Error::other)?;
                    if refs {
                        // The bytes of a span are hashed two times (here, and in the checksum of the record).
                        // `crc32fast::Hasher::combine` makes the second from the first: measured and NOT built
                        // (F64): it is 3% of the making of a record of spans of 37 KB, and each call costs more
                        // than the pass it saves for a span of 1 KB (the record took 17% longer to make).
                        places.push(Place { at: at as u64, len: record_len(buf.len() - at)?, crc: buf.crc_from(mark) });
                    }
                }
                buf.push(SPANS_END);
            }
            _ => serde_json::to_writer(&mut buf, op).map_err(std::io::Error::other)?,
        }
        let (len, crc) = (record_len(buf.len() - HEADER)?, buf.crc_from((0, HEADER)));
        buf.header()[0..4].copy_from_slice(&len.to_le_bytes());
        buf.header()[4..8].copy_from_slice(&crc.to_le_bytes());
        Ok(Record { bytes: buf, spans: places })
    }

    /// The record of these spans for the spool of a store with no log, in memory (`write_raw`).
    pub fn raw(spans: &[Span]) -> Result<Record> {
        let mut bytes = Bytes::new();
        let spans = write_raw(&mut bytes, 0, raw_bytes(spans)?, spans)?;
        Ok(Record { bytes, spans })
    }

    /// Gives the next record number. With a record (`encode`), appends it to the file, and says where it is. It is
    /// NOT on disk yet: with `Durability::Disk` the caller then waits in `Flusher::wait_synced`, outside this lock.
    /// Without a record (durability off) only the number is used, so numbers stay in order.
    ///
    /// An append that fails leaves the log broken (`broken`): every later append is refused, here, under the lock
    /// that the caller holds. The caller fails the store (`Shared::failed`) before it frees that lock.
    pub fn append(&mut self, record: Option<Record>) -> Result<Appended> {
        if let Some(why) = &self.broken {
            return Err(refuse(format!("the write log failed earlier, and no record can follow: {why}")));
        }
        if let Some(sink) = &self.sink {
            // A log sink gets every number with its record: a number with no record would be a gap in its copy.
            // (A store with a sink has a log: `Durability::None` is refused at the open.)
            if record.is_none() {
                return Err(refuse("a store with a log sink takes no record number without a record".into()));
            }
            if let Some(why) = sink.failed() {
                return Err(refuse(format!("the log sink failed earlier, and no record can follow: {why}")));
            }
        }
        let seq = self.next_seq;
        let mut place = Appended { seq, file: 0, at: 0 };
        if let Some(Record { bytes: mut buf, .. }) = record {
            buf.header()[8..16].copy_from_slice(&seq.to_le_bytes());
            // Block after block. A write that fails leaves a part of the record in the file, as one write of the
            // whole record did.
            let res = if testing::FAIL_APPEND.replace(false) {
                // Every block but the last, then half of the last (a record of one block: half of it).
                let blocks: Vec<&[u8]> = buf.blocks().collect();
                let (last, whole) = blocks.split_last().expect("a record has a block");
                let res = whole.iter().try_for_each(|block| (&*self.file).write_all(block)).and_then(|()| (&*self.file).write_all(&last[..last.len() / 2]));
                res.and(Err(std::io::Error::other("testing::FAIL_APPEND: the append stopped after a part of the record")))
            } else {
                buf.blocks().try_for_each(|block| (&*self.file).write_all(block))
            };
            if let Err(e) = res {
                let why = format!("an append to {} failed ({e}); a part of the record can be in the file", self.current.display());
                self.broken = Some(why.clone());
                return Err(refuse(why));
            }
            (place.file, place.at) = (self.current_num, self.current_len);
            self.current_len += buf.len() as u64;
            // The same blocks go to the sink, in the order of the numbers (this runs under the lock of the log).
            // They stay in memory until the sink has them: a commit can delete this file before that.
            if let Some(sink) = &self.sink {
                sink.push(seq, buf);
            }
        }
        self.next_seq += 1;
        Ok(place)
    }

    /// Room in the spool for a record of `len` bytes, whose write took its number before (`append` with no record): the file,
    /// and where the record goes. The one caller (store/ahead.rs) writes it with no lock held, one record after the other, so
    /// it has a file of its own. (With the lock the caller of the load waited a quarter of its time for its next number.)
    ///
    /// Numbers after that of the record can be taken already. A file goes when a commit holds every number that was taken
    /// before the file was left (`committed`), so no span in it is still pending.
    pub fn spool_room(&mut self, len: u64) -> Result<(Arc<File>, u64, u64)> {
        if self.ahead.is_none() {
            let num = self.name();
            let path = file_for(&self.files_dir, num);
            self.ahead = Some((Arc::new(new_file(&path)?), path, num, 0));
        }
        let (file, _, num, end) = self.ahead.as_mut().expect("made above");
        let at = *end;
        *end += len;
        Ok((file.clone(), *num, at))
    }

    /// The number for the name of a new file: that of the next record, or a higher one when a file has that name (only in a
    /// spool: `spool_room`).
    fn name(&mut self) -> u64 {
        self.newest = self.next_seq.max(self.newest + 1);
        self.newest
    }

    /// An append of `Store::open` itself, before the writer thread and before any caller: the outcome of a delete
    /// that the replay decides, or finishes (ANU-149). Not to the queue of the log sink: after its replay the open
    /// gives the sink every record that it lacks from the files (`give_to_sink`), in order, this one too, and only
    /// then can anything else append. On the disk when it returns, with `Durability::Disk`: before a commit holds
    /// the effect of its delete.
    pub fn append_at_open(&mut self, record: Record) -> Result<Appended> {
        let sink = self.sink.take();
        let at = self.append(Some(record));
        self.sink = sink;
        let at = at?;
        if self.sync {
            self.file.sync_data()?;
            self.flusher.mark(at.seq);
        }
        Ok(at)
    }

    /// The number of the next record.
    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    /// From here on every record that is appended goes to the queue of the log sink too (sink.rs), and no file
    /// goes before the sink has its records. Set by `Store::open` before the replay and its commit, before any
    /// caller or the writer thread can append.
    pub fn set_sink(&mut self, sink: Arc<crate::sink::Queue>) {
        self.sink = Some(sink);
    }

    /// The first record that the log sink lacks at the open (`open`): the sink holds every record before it.
    pub fn sink_from(&self) -> u64 {
        self.sink_from
    }

    /// Gives the log sink the records `from` to `to` of the files of the log: the records that it lacks at the open
    /// (its `keep` failed, or the process died while it waited). `Store::open` calls it once, with the thread of the
    /// sink running and before anything else can append, and then waits until the sink has `to`. The records are read
    /// as `open` read them (whole, with a good checksum; a cut one ends its file), each in blocks of at most 1 MiB,
    /// and they are the bytes of the files. A record that is not there is an error of the open.
    pub fn give_to_sink(&self, from: u64, to: u64) -> Result<()> {
        let Some(q) = &self.sink else { return Ok(()) };
        if from > to {
            return Ok(());
        }
        let mut files: Vec<PathBuf> = fs::read_dir(&self.dir)?.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
        files.sort();
        let mut next = from;
        let mut chunk = vec![0u8; 64 << 10];
        'files: for path in &files {
            let mut left = fs::metadata(path)?.len();
            let mut r = BufReader::with_capacity(1 << 20, File::open(path)?);
            loop {
                let mut head = [0u8; HEADER];
                if left < HEADER as u64 || r.read_exact(&mut head).is_err() {
                    break;
                }
                left -= HEADER as u64;
                let len = u32::from_le_bytes(head[0..4].try_into().unwrap()) as u64;
                let crc = u32::from_le_bytes(head[4..8].try_into().unwrap());
                let seq = u64::from_le_bytes(head[8..16].try_into().unwrap());
                if len > left {
                    break; // a cut record ends its file
                }
                let mut bytes = Bytes::new();
                bytes.push(&head);
                let (mut hash, mut rest) = (crc32fast::Hasher::new(), len as usize);
                while rest > 0 {
                    let n = rest.min(chunk.len());
                    if r.read_exact(&mut chunk[..n]).is_err() {
                        break;
                    }
                    hash.update(&chunk[..n]);
                    bytes.push(&chunk[..n]);
                    rest -= n;
                }
                if rest > 0 || hash.finalize() != crc {
                    break; // damage ends its file
                }
                left -= len;
                if seq < next {
                    continue; // the sink has it
                }
                if seq > next {
                    break 'files;
                }
                q.give(seq, bytes)?;
                next += 1;
                if next > to {
                    break 'files;
                }
            }
        }
        if next <= to {
            // How: the machine lost the end of the log (`Durability::Os`), and the commit of a drop or a delete
            // that was cut between its two commits holds a later number (`finish_spans`). That write had no success.
            return Err(refuse(format!("{}: the write log has no record {next}, which the log sink lacks (it needs the records {from} to {to}): the copy cannot go on with no gap. Make a new backup of the store and start a new copy (a sink that holds nothing) (docs/guide/log-sink.md)", self.dir.display())));
        }
        Ok(())
    }

    /// Record numbers up to `seq` are in a commit: the next record gets a higher one.
    pub fn used_up_to(&mut self, seq: u64) {
        self.next_seq = self.next_seq.max(seq + 1);
    }

    /// Does a caller have to wait for a disk flush after `append`?
    pub fn sync(&self) -> bool {
        self.sync
    }

    /// Called when a commit that holds every record up to `committed_seq` is on disk: starts a new file and
    /// deletes the files that the commit covers. A file with a record of a later batch (one that is still in the
    /// queue) stays until the commit that holds it: the references of that batch name the file.
    pub fn committed(&mut self, committed_seq: u64) -> Result<()> {
        if self.damaged {
            return Ok(()); // the mark is there: every file of the log stays as it is
        }
        self.commit_seen = self.commit_seen.max(committed_seq);
        if self.current_len > 0 {
            // Flush the file before leaving it: `Flusher` only flushes the current file.
            if self.sync {
                self.file.sync_data()?;
                self.flusher.mark(self.next_seq - 1);
            }
            let num = self.name();
            let next = file_for(&self.files_dir, num);
            self.file = Arc::new(new_file(&next)?);
            let old = std::mem::replace(&mut self.current, next);
            self.sealed.push((old, self.next_seq - 1));
            (self.current_num, self.current_len) = (num, 0);
        }
        if let Some((_, path, ..)) = self.ahead.take() {
            self.sealed.push((path, self.next_seq - 1));
        }
        self.remove_covered()
    }

    /// With a log sink: deletes the files that the last commit and the sink both hold, when a commit came before
    /// the sink had their last records (`Store::close`, and a `Store::commit` with nothing new to commit). With no
    /// sink each commit has deleted them already, and this does nothing.
    pub fn tidy(&mut self) -> Result<()> {
        if self.damaged || self.sink.is_none() {
            return Ok(());
        }
        self.remove_covered()
    }

    /// Deletes the full files whose records the last commit holds, and the log sink too: with a sink, a file stays
    /// until the sink has all its records, so that an open after a kill (or after an error of the sink) can give
    /// them to it (`give_to_sink`).
    fn remove_covered(&mut self) -> Result<()> {
        let covered = match &self.sink {
            Some(q) => self.commit_seen.min(q.kept()),
            None => self.commit_seen,
        };
        // A file that the commit covers and that cannot be removed stays in the list, and the commit says so: its
        // records are in the index, but the file holds their text, and a caller (a purge) must not hear that all
        // is done. Before, the error was dropped and the file was forgotten.
        let (mut fail, mut failed) = (self.fail_unlinks, None);
        self.sealed.retain(|(path, last)| {
            if *last > covered {
                return true;
            }
            let res = if fail > 0 {
                fail -= 1;
                Err(std::io::Error::other("testing::FAIL_UNLINKS"))
            } else {
                remove(path)
            };
            match res {
                Ok(()) => false,
                Err(e) => {
                    failed.get_or_insert_with(|| format!("{}: this file of the write log (or of the spool) cannot be removed ({e}). The commit is on disk and holds every record of the file, but the file still holds their text", path.display()));
                    true
                }
            }
        });
        self.fail_unlinks = fail;
        failed.map_or(Ok(()), |why| Err(refuse(why)))
    }

    /// The bytes of the files of the log, and of the spool.
    pub fn bytes(&self) -> u64 {
        let of = |dir: &Path| fs::read_dir(dir).map_or(0, |d| d.filter_map(|e| e.ok()?.metadata().ok()).map(|m| m.len()).sum::<u64>());
        of(&self.dir) + if self.files_dir == self.dir { 0 } else { of(&self.files_dir) }
    }

    /// The reader of the references that this log gives.
    pub fn read_back(&self) -> ReadBack {
        ReadBack { wal: self.dir.clone(), spool: self.files_dir.clone(), spool_from: self.spool_from, open: None, fail_reads: testing::FAIL_READS.get(), wrong_reads: testing::WRONG_READS.get() }
    }

    /// The running writer read back bytes of a record that it appended itself, and they are not what it wrote
    /// (`ReadBack::read`). Writes the mark `wal/DAMAGED` with `what` in it, and flushes the file and the folder to
    /// the drive. The caller reports the failure only after this returns: nobody can see the store fail, open it
    /// again and lose the record without a word while the mark is not there. From the call on, this log deletes
    /// and starts no file, and takes no record.
    pub fn mark_damaged(&mut self, what: &str) -> std::io::Result<()> {
        self.damaged = true;
        self.broken.get_or_insert_with(|| "the write log is marked as damaged".into());
        let mut mark = File::create(self.dir.join(DAMAGED))?;
        mark.write_all(what.as_bytes())?;
        flushed(&mark, 0)?;
        flushed(&File::open(&self.dir)?, 1)?; // the name of the mark
        Ok(())
    }
}

/// A flush of the mark (0) or of its folder (1) to the drive, counted for a test (`testing::MARK_FLUSHES`).
fn flushed(f: &File, which: usize) -> std::io::Result<()> {
    f.sync_all()?;
    testing::MARK_FLUSHES[which].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(())
}

/// Why a read-back gave no span.
pub(crate) enum Bad {
    /// The read call failed in both tries. The bytes on disk may be good: no mark; the next `open` applies the log again.
    Call(std::io::Error),
    /// In one try at least, the bytes came back and are not the bytes of the reference (the checksum), or the file
    /// ends before them or is gone; and no try read the span. For a file of the log: the mark.
    Bytes(String),
}

/// Reads spans back by their references, through file handles of its own: a read at a given place, never a seek
/// on the handle that appends. One file is open at a time (the references of a commit are in one file or two).
pub(crate) struct ReadBack {
    wal: PathBuf,
    spool: PathBuf,
    spool_from: u64,
    open: Option<(u64, File)>,
    /// `testing::FAIL_READS`: a bit for each of the next read calls; a call whose bit is set fails.
    fail_reads: u32,
    /// `testing::WRONG_READS`: a bit for each of the next read calls; a call whose bit is set gets its bytes with
    /// one bit changed (the file is not touched).
    wrong_reads: u32,
}

#[cfg(unix)]
fn read_at(f: &File, buf: &mut [u8], at: u64) -> std::io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(f, buf, at)
}

#[cfg(windows)]
fn read_at(f: &File, buf: &mut [u8], at: u64) -> std::io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(f, buf, at)
}

impl ReadBack {
    /// Is the span of this reference in the spool (a store with no log)? Nothing of it was promised over a restart.
    pub fn in_spool(&self, r: &Ref) -> bool {
        r.file >= self.spool_from
    }

    pub fn path(&self, r: &Ref) -> PathBuf {
        file_for(if self.in_spool(r) { &self.spool } else { &self.wal }, r.file)
    }

    /// One try.
    fn once(&mut self, r: &Ref) -> std::result::Result<Vec<u8>, Bad> {
        let (fail, wrong) = (self.fail_reads & 1 == 1, self.wrong_reads & 1 == 1);
        (self.fail_reads, self.wrong_reads) = (self.fail_reads >> 1, self.wrong_reads >> 1);
        if fail {
            return Err(Bad::Call(std::io::Error::other("testing::FAIL_READS")));
        }
        if self.open.as_ref().is_none_or(|(file, _)| *file != r.file) {
            let f = File::open(self.path(r)).map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => Bad::Bytes("the file is gone".into()),
                _ => Bad::Call(e),
            })?;
            self.open = Some((r.file, f));
        }
        let f = &self.open.as_ref().expect("opened above").1;
        let mut bytes = vec![0u8; r.len as usize];
        let mut got = 0;
        while got < bytes.len() {
            match read_at(f, &mut bytes[got..], r.at + got as u64) {
                Ok(0) => return Err(Bad::Bytes(format!("the file ends at byte {}", r.at + got as u64))),
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(Bad::Call(e)),
            }
        }
        if wrong && !bytes.is_empty() {
            bytes[0] ^= 1;
        }
        if crc32fast::hash(&bytes) != r.crc {
            return Err(Bad::Bytes("the checksum of the bytes is not the checksum of the span that was written".into()));
        }
        Ok(bytes)
    }

    /// The bytes of one span. A try that fails is made a second time, with a new file handle; a second try that
    /// reads the span gives the span. Else: WRONG BYTES WIN. If one of the two tries got bytes that are not the
    /// bytes of the reference, that is damage that was seen (`Bad::Bytes`), whatever the other try did: a read call
    /// that failed says nothing about the bytes. `Bad::Call` only when both tries failed in the call itself.
    /// (Before, one failed call hid the wrong bytes of the other try: no mark, and the next open gave up the
    /// record and every answered write after it with no word. Finding 2 of the review of change 3a-1.)
    /// The second value: a second try was made.
    pub fn read(&mut self, r: &Ref) -> (std::result::Result<Vec<u8>, Bad>, bool) {
        let first = match self.once(r) {
            Ok(bytes) => return (Ok(bytes), false),
            Err(e) => e,
        };
        self.open = None;
        let res = match (self.once(r), first) {
            (Ok(bytes), _) => Ok(bytes),
            (Err(Bad::Bytes(what)), _) | (Err(Bad::Call(_)), Bad::Bytes(what)) => Err(Bad::Bytes(what)),
            (Err(Bad::Call(e)), Bad::Call(_)) => Err(Bad::Call(e)),
        };
        (res, true)
    }

    /// The number of the record that holds byte `at` of a file of the log, for the text of the mark: found by a
    /// walk over the headers of the file. None: a header on the way cannot be read (it can be the damage itself).
    pub fn record_of(&mut self, r: &Ref) -> Option<u64> {
        let f = File::open(self.path(r)).ok()?;
        let mut pos = 0u64;
        loop {
            let mut head = [0u8; HEADER];
            let mut got = 0;
            while got < HEADER {
                match read_at(&f, &mut head[got..], pos + got as u64) {
                    Ok(0) | Err(_) => return None,
                    Ok(n) => got += n,
                }
            }
            let end = pos + HEADER as u64 + u32::from_le_bytes(head[0..4].try_into().unwrap()) as u64;
            if r.at < end {
                return (r.at >= pos).then(|| u64::from_le_bytes(head[8..16].try_into().unwrap()));
            }
            pos = end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Status;

    /// Spans and scores refuse unknown JSON fields; the log must still read back what it wrote, every field and every
    /// bit of every number (`float_roundtrip`).
    #[test]
    fn record_reads_back_exactly() {
        let mut s = Span::new("t", "s", "k", 1_700_000_000_123);
        s.parent_span_id = Some("p".into());
        s.name = "n".into();
        s.model = Some("m".into());
        s.user_id = Some("u".into());
        s.session_id = Some("c".into());
        s.service = Some("svc".into());
        s.environment = Some("prod".into());
        s.tags = vec!["a".into(), "b".into()];
        s.ended_at = Some(1_700_000_000_456);
        s.input_tokens = u64::MAX / 2;
        s.output_tokens = 7;
        s.cost = Some(0.1 + 0.2);
        s.status = Status::Error;
        s.error = Some("boom".into());
        s.input = "in \u{2028} put".into();
        s.output = "out".into();
        s.attributes = Some(serde_json::json!({"x": {"y": 1.0000000000000002}, "z": [true, null]}));
        s.events = Some(serde_json::json!([{"name": "e"}]));
        let mut sc = Score::new("t", "q", 0.30000000000000004, 9);
        (sc.span_id, sc.label, sc.source, sc.comment) = (Some("s".into()), Some("l".into()), Some("src".into()), Some("c".into()));
        let spans = vec![s, Span::new("t", "s2", "k", 0)];
        let buf = Wal::encode(&OpRef::Spans { replace: true, spans: &spans }, false).unwrap().bytes.to_vec();
        let Op::Spans { replace: true, spans: back } = serde_json::from_slice(&buf[HEADER..]).unwrap() else { panic!("not spans") };
        assert_eq!(back, spans);
        let buf = Wal::encode(&OpRef::Scores(std::slice::from_ref(&sc)), false).unwrap().bytes.to_vec();
        let Op::Scores(back) = serde_json::from_slice(&buf[HEADER..]).unwrap() else { panic!("not scores") };
        assert_eq!(back, vec![sc]);
        let buf = Wal::encode(&OpRef::DropBefore(-7_200_000), false).unwrap().bytes.to_vec();
        assert!(matches!(serde_json::from_slice(&buf[HEADER..]).unwrap(), Op::DropBefore(-7_200_000)));
        // A delete by filter: the whole tree comes back (a filter writes `null` for what is not set, and reads it).
        let tree: DeleteTraces = serde_json::from_str(r#"{"filter": {"or": [{"userId": "u"}, {"anySpan": [{"text": {"words": "x y"}, "attributes": {"a.b": 1.5}}]}], "not": {"costNanos": {"min": 7}}}}"#).unwrap();
        for d in [tree, DeleteTraces::UserId("ü".into()), DeleteTraces::SessionId("s".into()), DeleteTraces::TraceIds(vec!["a".into(), "b".into()])] {
            let buf = Wal::encode(&OpRef::Delete(&d), true).unwrap().bytes.to_vec();
            let Op::Delete(back) = serde_json::from_slice(&buf[HEADER..]).unwrap() else { panic!("not a delete") };
            assert_eq!(serde_json::to_value(&back).unwrap(), serde_json::to_value(&d).unwrap());
        }

        let e = serde_json::from_str::<Span>(r#"{"traceId": "t", "spanId": "s", "kind": "k", "startedAt": 1, "inputToken": 5}"#).unwrap_err();
        assert!(e.to_string().contains("unknown field `inputToken`"), "{e}");
        let e = serde_json::from_str::<Score>(r#"{"traceId": "t", "name": "q", "value": 1, "at": 1, "comments": ""}"#).unwrap_err();
        assert!(e.to_string().contains("unknown field `comments`"), "{e}");
        // null = not set, also for fields that are not optional
        let s: Span = serde_json::from_str(r#"{"traceId": "t", "spanId": "s", "kind": "k", "startedAt": 1, "name": null, "tags": null, "inputTokens": null, "status": null, "input": null}"#).unwrap();
        assert_eq!(s, Span::new("t", "s", "k", 1));
    }

    /// A batch whose JSON does not fit the `u32` length of a record is refused before it is appended. Before, the
    /// length wrapped (4 GiB of JSON got the length 0): replay then read the record as damage and dropped it and
    /// every accepted write after it, without a word.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn a_record_too_long_for_its_length_field_is_refused() {
        assert_eq!(record_len(0).unwrap(), 0);
        assert_eq!(record_len(u32::MAX as usize).unwrap(), u32::MAX);
        for n in [u32::MAX as usize + 1, u32::MAX as usize + 17, usize::MAX] {
            let e = record_len(n).err().unwrap_or_else(|| panic!("{n} bytes must be refused")).to_string();
            assert!(e.contains("too large") && e.contains(&n.to_string()), "{e}");
        }
        // The length of one span in a reference (`Place::len`) is made by the same helper (`encode`), and read with a
        // checked conversion (`decode`).
    }

    /// A whole record (good checksum) that does not parse is not crash damage. Open must fail and name it; before,
    /// replay stopped there without a word, and that record and every later one were lost.
    #[test]
    fn a_whole_record_that_cannot_be_read_stops_open() {
        // With references and without: the two ways to read a record of spans refuse the same record.
        for refs in [false, true] {
            let dir = std::env::temp_dir().join(format!("magpie-wal-test-{}-{refs}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            let spans = vec![Span::new("t", "s", "k", 1)];
            {
                let (mut wal, replay) = Wal::open(&dir, 0, false, refs, false, false, None).unwrap();
                assert!(replay.is_empty());
                wal.append(Some(Wal::encode(&OpRef::Spans { replace: false, spans: &spans }, refs).unwrap())).unwrap();
                let body = br#"{"Spans":{"replace":false,"spans":[{"traceId":"t","spanId":"s2","kind":"k","startedAt":1,"oldField":1}]}}"#;
                let mut bad = vec![0u8; HEADER];
                bad[0..4].copy_from_slice(&(body.len() as u32).to_le_bytes());
                bad[4..8].copy_from_slice(&crc32fast::hash(body).to_le_bytes());
                bad.extend_from_slice(body);
                wal.append(Some(Record { bytes: Bytes::of(&bad), spans: vec![] })).unwrap();
                wal.append(Some(Wal::encode(&OpRef::Spans { replace: false, spans: &spans }, refs).unwrap())).unwrap();
            }
            let e = Wal::open(&dir, 0, false, refs, false, false, None).err().expect("open must fail").to_string();
            assert!(e.contains("record 2") && e.contains("oldField"), "{e}");
            // Records the last commit holds are not read again, so they cannot stop open.
            assert_eq!(Wal::open(&dir, 3, false, refs, false, false, None).unwrap().1.len(), 0);
            let _ = fs::remove_dir_all(&dir);
        }
    }

    fn rich(i: usize) -> Span {
        let mut s = Span::new(format!("t{}", i % 3), format!("s{i}"), "k", i as i64);
        s.input = format!("in {i} \u{2028} \"quoted\" \\ back ] }} , [ {{ é 日本 {}", "x".repeat(i * 7));
        s.output = "]}}".repeat(i);
        s.cost = Some(0.1 + 0.2 * i as f64);
        s.attributes = Some(serde_json::json!({"a": [1, {"b": "]},{"}], "n": 1.0000000000000002}));
        s
    }

    /// The record of a batch of spans is made span by span. Its bytes must be the bytes that serde writes for the
    /// whole `OpRef` (a build that reads records is any build), and each place must be the JSON of its span, with
    /// its checksum. The same places come from `decode` (a replay).
    #[test]
    fn a_record_of_spans_is_coded_span_by_span() {
        for (n, replace) in [(0, false), (1, true), (2, false), (9, true)] {
            let spans: Vec<Span> = (0..n).map(rich).collect();
            let op = OpRef::Spans { replace, spans: &spans };
            let rec = Wal::encode(&op, true).unwrap();
            let bytes = rec.bytes.to_vec();
            assert_eq!(&bytes[HEADER..], &serde_json::to_vec(&op).unwrap()[..], "{n} spans");
            assert_eq!(Wal::encode(&op, false).unwrap().bytes.to_vec(), bytes);
            assert!(Wal::encode(&op, false).unwrap().spans.is_empty());
            assert_eq!(rec.spans.len(), n);
            for (place, span) in rec.spans.iter().zip(&spans) {
                let bytes = &bytes[place.at as usize..place.at as usize + place.len as usize];
                assert_eq!(bytes, &serde_json::to_vec(span).unwrap()[..]);
                assert_eq!(place.crc, crc32fast::hash(bytes));
                assert_eq!(&serde_json::from_slice::<Span>(bytes).unwrap(), span);
            }
            let (back, places) = decode(&rec.bytes.to_vec()[HEADER..], true).unwrap();
            let Op::Spans { replace: r, spans: read } = back else { panic!("not spans") };
            assert_eq!((r, &read, &places), (replace, &spans, &rec.spans));
            // Without references, and for a record that is not of spans: today's read, and no place.
            assert!(decode(&rec.bytes.to_vec()[HEADER..], false).unwrap().1.is_empty());
        }
        let rec = Wal::encode(&OpRef::DeleteTrace("t"), true).unwrap();
        assert!(matches!(decode(&rec.bytes.to_vec()[HEADER..], true).unwrap(), (Op::DeleteTrace(t), p) if t == "t" && p.is_empty()));
        // A record of spans in another layout (spaces, the fields in another order; no code writes one): the same
        // spans, read as a whole record, and no place.
        let body = br#" { "Spans" : { "spans" : [ {"traceId":"t","spanId":"a","kind":"k","startedAt":1} , {"traceId":"t","spanId":"b","kind":"k","startedAt":2} ], "replace" : true } } "#;
        let (Op::Spans { replace: true, spans }, places) = decode(body, true).unwrap() else { panic!("not spans") };
        assert_eq!((spans.iter().map(|s| s.span_id.as_str()).collect::<Vec<_>>(), places.len()), (vec!["a", "b"], 0));
    }

    /// A record of the spool (D759): its length is known before, each span comes back from its place with every field, also
    /// one with an empty text or the largest number, and its checksum sees one changed byte anywhere. A record that a full
    /// disk cuts is an error. Bytes that are no span are an error, whatever their lengths say.
    #[test]
    fn a_span_of_the_spool_has_its_texts_as_they_are() {
        struct Full(usize);
        impl Write for Full {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                let n = b.len().min(self.0);
                self.0 -= n;
                if n == 0 { Err(std::io::Error::other("the disk is full")) } else { Ok(n) }
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let all: Span = serde_json::from_str(crate::json::PROBE).unwrap();
        for n in [0, 1, 9] {
            let mut spans: Vec<Span> = (0..n).map(rich).collect();
            spans.extend((n > 1).then(|| Span { input: String::new(), output: "\0\n\"\\ 日本".into(), started_at: i64::MIN, input_tokens: u64::MAX, ..all.clone() }));
            spans.extend((n > 1).then(|| Span { input: "é".repeat(700_000), output: String::new(), ..all.clone() }));
            let record = Wal::raw(&spans).unwrap();
            let bytes = record.bytes.to_vec();
            assert_eq!((bytes.len(), record.spans.len()), (raw_bytes(&spans).unwrap(), spans.len()));
            for (p, want) in record.spans.iter().zip(&spans) {
                let one = &bytes[p.at as usize..][..p.len as usize];
                assert_eq!((&read_raw(one).unwrap(), crc32fast::hash(one)), (want, p.crc));
                for text in [&want.input, &want.output] {
                    assert!(text.is_empty() || one.windows(text.len()).any(|w| w == text.as_bytes()), "a text is not there as it is");
                }
                let mut wrong = one.to_vec();
                for i in (0..one.len()).step_by(1 + one.len() / 500) {
                    wrong[i] ^= 1;
                    assert_ne!(crc32fast::hash(&wrong), p.crc);
                    let _ = read_raw(&wrong); // an error or another span, never a panic
                    wrong[i] ^= 1;
                    assert!(read_raw(&one[..i.min(RAW_HEAD + 20)]).is_err());
                }
            }
            for room in (0..bytes.len()).step_by(1 + bytes.len() / 50).chain([bytes.len() - 1, bytes.len()]) {
                let fits = [write_raw(&mut Full(room), 1, bytes.len(), &spans).is_ok(), write_raw_buffered(Full(room), 1, bytes.len(), &spans).is_ok()];
                assert_eq!(fits, [room == bytes.len(); 2], "room for {room} bytes of {}", bytes.len());
            }
        }
    }

    /// The bytes of a record of spans are the bytes that `main` at 4adb084 wrote (it gave the whole `OpRef` to
    /// serde: `old` below is that code), for a fixed batch whose text is written out here. And a record that
    /// `main` wrote, with the keys that `serde_json` reads in its own way in some builds, is read back as the same
    /// spans, with references and without: every value as its text says.
    #[test]
    fn a_record_has_the_bytes_of_main_and_a_record_of_main_reads_back() {
        const PLAIN: &str = r#"{"traceId":"t2","spanId":"s2","parentSpanId":"p","name":"n","kind":"k","model":null,"userId":null,"sessionId":null,"service":null,"environment":null,"tags":["a"],"startedAt":-5,"endedAt":7,"inputTokens":3,"outputTokens":0,"cost":null,"status":"unset","error":null,"input":"","output":"out ] } ,","attributes":null,"events":null}"#;
        let fixed = format!(r#"{{"Spans":{{"replace":true,"spans":[{},{PLAIN}]}}}}"#, crate::json::PROBE);
        let spans: Vec<Span> = [crate::json::PROBE, PLAIN].iter().map(|text| serde_json::from_str(text).unwrap()).collect();
        // The spans are what the text says (the first one: `json::tests`).
        assert_eq!((spans[1].span_id.as_str(), spans[1].started_at, spans[1].ended_at, spans[1].output.as_str(), &spans[1].attributes), ("s2", -5, Some(7), "out ] } ,", &None));
        assert_eq!(spans[0].attributes.as_ref().unwrap()["n"]["$serde_json::private::RawValue"], serde_json::Value::String("1".into()));
        let op = OpRef::Spans { replace: true, spans: &spans };
        let old = serde_json::to_vec(&op).unwrap();
        for refs in [false, true] {
            let rec = Wal::encode(&op, refs).unwrap();
            assert_eq!(std::str::from_utf8(&rec.bytes.to_vec()[HEADER..]).unwrap(), fixed, "refs {refs}: the bytes of a record changed");
            assert_eq!(&rec.bytes.to_vec()[HEADER..], &old[..]);
            let (Op::Spans { replace: true, spans: back }, places) = decode(fixed.as_bytes(), refs).unwrap() else { panic!("not spans") };
            assert_eq!(back, spans, "refs {refs}: a record of `main` is not read back as its spans");
            assert_eq!(places, rec.spans);
            if refs {
                let texts: Vec<&str> = places.iter().map(|p| &fixed[p.at as usize - HEADER..p.at as usize - HEADER + p.len as usize]).collect();
                assert_eq!(texts, [crate::json::PROBE, PLAIN]);
            }
        }
    }

    /// How deep the lists and objects of a JSON text are in each other, by a pass over its bytes (a text in quotes
    /// is passed over). A loop: it does not go deeper with the text.
    fn json_depth(text: &[u8]) -> usize {
        let (mut depth, mut deepest, mut in_text, mut escaped) = (0usize, 0usize, false, false);
        for &b in text {
            match b {
                _ if escaped => escaped = false,
                b'\\' if in_text => escaped = true,
                b'"' => in_text = !in_text,
                b'[' | b'{' if !in_text => {
                    depth += 1;
                    deepest = deepest.max(depth);
                }
                b']' | b'}' if !in_text => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        deepest
    }

    /// The JSON depth of the record of `op`, the same with and without references (the same bytes).
    fn depth_of(op: &OpRef<'_>) -> usize {
        let rec = Wal::encode(op, true).unwrap();
        assert_eq!(rec.bytes.to_vec(), Wal::encode(op, false).unwrap().bytes.to_vec(), "a record with references has other bytes");
        json_depth(&rec.bytes.to_vec()[HEADER..])
    }

    /// A span filter with every kind of condition that is no level: the deepest JSON that a filter of 0 levels has.
    /// `value`: the value of its attribute condition.
    fn span_leaf(value: serde_json::Value) -> crate::Filter {
        crate::Filter {
            text: Some(crate::Text::Words("w".into())),
            error_text: Some(crate::Text::Phrase("a b".into())),
            trace_id: Some("t".into()),
            tag: Some("x".into()),
            has_error: Some(true),
            from: Some(1),
            to: Some(2),
            root_only: true,
            attributes: vec![("k.l".into(), value)],
            ..Default::default()
        }
    }

    /// The same for a filter on traces.
    fn trace_leaf() -> crate::TraceFilter {
        let range = Some(crate::NumRange { min: Some(1), max: Some(2) });
        crate::TraceFilter {
            user_id: Some("u".into()),
            tag: Some("x".into()),
            span_count: range.clone(),
            cost_nanos: range,
            any_score: vec![crate::ScoreFilter { name: "q".into(), min: Some(0.5), label: Some("l".into()), ..Default::default() }],
            ..Default::default()
        }
    }

    /// A filter on traces that is nested by `steps`, from the outside in: `A`, `O`, `N` are `and`, `or`, `not` of a
    /// filter on traces; `S` and `R` are a span condition (`anySpan`, `root`); `a`, `o`, `n` are `and`, `or`, `not`
    /// of a filter on spans, inside a span condition. `value`: the value in the attribute condition of the last
    /// span filter (when there is one).
    fn nested(steps: &str, value: serde_json::Value) -> crate::TraceFilter {
        use crate::{Filter, TraceFilter};
        let (trace_steps, span_steps) = match steps.find(['S', 'R']) {
            Some(at) => (&steps[..at], Some(&steps[at..])),
            None => (steps, None),
        };
        let mut f = match span_steps {
            None => trace_leaf(),
            Some(span_steps) => {
                let span = span_steps[1..].bytes().rev().fold(span_leaf(value), |f, step| match step {
                    b'a' => Filter { and: vec![f], ..Default::default() },
                    b'o' => Filter { or: Some(vec![f]), ..Default::default() },
                    b'n' => Filter { not: Some(Box::new(f)), ..Default::default() },
                    _ => panic!("{steps}"),
                });
                match span_steps.as_bytes()[0] {
                    b'S' => TraceFilter { any_span: vec![span], ..Default::default() },
                    _ => TraceFilter { root: Some(span), ..Default::default() },
                }
            }
        };
        for step in trace_steps.bytes().rev() {
            f = match step {
                b'A' => TraceFilter { and: vec![f], ..Default::default() },
                b'O' => TraceFilter { or: Some(vec![f]), ..Default::default() },
                b'N' => TraceFilter { not: Some(Box::new(f)), ..Default::default() },
                _ => panic!("{steps}"),
            };
        }
        f
    }

    /// `levels` lists in each other around a number.
    fn lists(levels: usize) -> serde_json::Value {
        (0..levels).fold(serde_json::Value::from(0), |v, _| serde_json::Value::Array(vec![v]))
    }

    /// The bound that the depth rule gives (D107): NO RECORD THAT THIS BUILD WRITES IS DEEPER THAN 100 LEVELS OF
    /// JSON, and so every record is far under the 128 where the reader of JSON stops. Measured, with a loop over
    /// the bytes of the record, for every kind of record with the deepest value that the rule lets in.
    ///
    /// A filter is the hard one: one level of it can be two levels of JSON. First, for EVERY way to nest a filter
    /// up to 5 levels (3,000 and more), each level adds at most two levels of JSON, and a level of an attribute
    /// value adds one. Then the deepest filters of the full limit, each kind of nesting and the mixes, are measured
    /// one by one: the deepest is `FILTER` levels of JSON, and one level more is refused by the rule.
    #[test]
    fn no_record_of_this_build_is_deeper_than_100_levels() {
        use crate::json::{MAX_FILTER_DEPTH as F, MAX_JSON_DEPTH as S};
        const BOUND: usize = 100;
        // What was measured (the report of this test, F62): the deepest record of each kind.
        const SPANS: usize = 68;
        const FILTER: usize = 69;
        // A record of spans: the deepest attributes and events (objects in objects, lists in lists, and a mix).
        let object = |levels: usize| (1..levels).fold(serde_json::json!({"k": 1, "l": "a"}), |v, _| serde_json::Value::Object(serde_json::Map::from_iter([("k".to_string(), v)])));
        let mixed = |levels: usize| (0..levels).fold(serde_json::Value::from(0), |v, i| if i % 2 == 0 { serde_json::Value::Array(vec![v]) } else { serde_json::json!({ "k": v }) });
        let mut deepest_spans = 0;
        for (attributes, events) in [(object(S), lists(S)), (mixed(S), lists(S)), (object(1), serde_json::Value::Array(vec![mixed(S - 1)])), (object(S), serde_json::Value::Array(vec![object(S - 1)]))] {
            let mut s = rich(1);
            (s.attributes, s.events) = (Some(attributes), Some(events));
            assert!(s.attributes.as_ref().unwrap().is_object() && s.validate().is_ok(), "the rule refuses the deepest span that it should take");
            for replace in [false, true] {
                deepest_spans = deepest_spans.max(depth_of(&OpRef::Spans { replace, spans: &[rich(0), s.clone(), rich(2)] }));
            }
            // One level more is refused.
            let mut more = s.clone();
            more.events = Some(serde_json::Value::Array(vec![more.events.take().unwrap()]));
            assert!(more.validate().is_err());
        }
        assert_eq!(deepest_spans, SPANS, "the deepest record of spans");
        assert_eq!(SPANS, S + 4);
        // Scores, a delete of one trace, a drop by time, a delete by a user, a session, a list of ids: nothing nests.
        let mut score = crate::Score::new("t", "q", 0.5, 1);
        (score.span_id, score.label) = (Some("s".into()), Some("l".into()));
        let flat = [
            (depth_of(&OpRef::Scores(&[score.clone(), score])), 3),
            (depth_of(&OpRef::DeleteTrace("t")), 1),
            (depth_of(&OpRef::DropBefore(3_600_000)), 1),
            (depth_of(&OpRef::Delete(&DeleteTraces::UserId("u".into()))), 2),
            (depth_of(&OpRef::Delete(&DeleteTraces::SessionId("s".into()))), 2),
            (depth_of(&OpRef::Delete(&DeleteTraces::TraceIds(vec!["a".into(), "b".into()]))), 3),
        ];
        for (measured, expected) in flat {
            assert_eq!(measured, expected);
        }
        // A delete by filter. The deepest record of a filter of 0 levels, and of a span condition alone:
        let delete = |f: crate::TraceFilter| depth_of(&OpRef::Delete(&DeleteTraces::Filter(f)));
        let base = delete(nested("", lists(0)));
        assert_eq!(base, 5, "a filter with no level");
        // (a) Every nesting of up to 5 levels: each level is at most two levels of JSON more, and each level of an
        // attribute value one more.
        fn every(steps: &mut String, in_span: bool, left: usize, f: &mut dyn FnMut(&str)) {
            f(steps);
            if left == 0 {
                return;
            }
            for step in if in_span { "aon" } else { "AONSR" }.chars() {
                steps.push(step);
                every(steps, in_span || step == 'S' || step == 'R', left - 1, f);
                steps.pop();
            }
        }
        let mut seen = 0;
        every(&mut String::new(), false, 5, &mut |steps| {
            for value in [0, 1, 3] {
                let f = nested(steps, lists(value));
                let has_span = steps.contains(['S', 'R']);
                let levels = steps.len() + if has_span { value } else { 0 };
                assert!(f.check_depth("").is_ok());
                let depth = delete(f);
                assert!(depth <= base + 2 * steps.len() + if has_span { value } else { 0 }, "{steps} with a value of {value} levels: {depth} levels of JSON for {levels} levels of the filter");
                seen += 1;
            }
        });
        assert!(seen > 3_000, "{seen}");
        // So a filter of `F` levels is at most `base + 2 * F` levels of JSON. That is under the bound:
        assert!(base + 2 * F <= BOUND && SPANS <= BOUND, "the rule lets in a record of {} levels", (base + 2 * F).max(SPANS));
        // (b) The deepest filters of the full limit, one by one: each kind of nesting, and the worst mixes.
        let full: Vec<(String, usize)> = [
            ("A".repeat(F), 0),                           // `and` in `and`
            ("O".repeat(F), 0),                           // `or` in `or`
            ("N".repeat(F), 0),                           // `not` in `not`
            ("AO".repeat(F / 2), 0),                      // `and` and `or` by turns
            ("ANO".repeat(F / 3) + &"A".repeat(F % 3), 0),
            ("A".repeat(F - 1) + "S", 0),                 // `and` down to a span condition
            ("O".repeat(F - 1) + "R", 0),
            ("S".to_string() + &"a".repeat(F - 1), 0),    // a span condition, then `and` of span filters
            ("R".to_string() + &"o".repeat(F - 1), 0),
            ("S".to_string() + &"n".repeat(F - 1), 0),
            ("A".repeat(F / 2) + "S" + &"a".repeat(F - F / 2 - 1), 0),
            ("AO".repeat(F / 4) + "S" + &"ao".repeat(F / 4 - 1) + "a", 0),
            // an attribute value with lists, as many as the rule leaves at the level of its filter
            ("A".repeat(F - 2) + "S", 1),
            ("A".repeat(F - 9) + "S", 8),
            ("A".repeat(F / 2) + "S" + &"a".repeat(F / 4 - 1), F / 4),
            ("S".to_string(), F - 1),
            ("R".to_string(), F - 1),
        ]
        .into_iter()
        .collect();
        let mut deepest_filter = 0;
        for (steps, value) in &full {
            let levels = steps.len() + value;
            assert_eq!(levels, F, "{steps}: the test does not make a filter of the full limit");
            let f = nested(steps, lists(*value));
            assert!(f.check_depth("").is_ok(), "{steps}: the rule refuses a filter of {F} levels");
            let depth = delete(f);
            assert!(depth <= base + 2 * F && depth <= BOUND, "{steps}, a value of {value} levels: {depth} levels of JSON");
            deepest_filter = deepest_filter.max(depth);
            // One level more, at the outside or in the value: refused by the rule, so it is never a record.
            assert!(crate::TraceFilter { not: Some(Box::new(nested(steps, lists(*value)))), ..Default::default() }.check_depth("").is_err(), "{steps}");
            if steps.contains(['S', 'R']) {
                assert!(nested(steps, lists(*value + 1)).check_depth("").is_err(), "{steps}: a value of {} levels", value + 1);
            }
        }
        assert_eq!(deepest_filter, FILTER, "the deepest record of a delete by filter");
        assert_eq!(FILTER, base + 2 * F);
    }

    /// A whole record with a text that the reader of JSON does not read to its end (128 levels and more) is an
    /// ERROR of the open, the error of `main`, whatever the stack of the caller is: `open` reads the records on a
    /// thread of its own. Here the open runs on a thread with a stack of 1 MiB, in a debug and a release build.
    /// (With the 200-level reader that this change once had, a record of 197 `not` stopped the process there; and
    /// in a debug build the reader of `main` did too, at 128 `not`.) Only an older build or a file that somebody
    /// made can hold such a record.
    #[test]
    fn a_record_deeper_than_the_reader_goes_stops_the_open() {
        let span = |field: &str, open: &str, close: &str, n: usize| format!(r#"{{"Spans":{{"replace":false,"spans":[{{"traceId":"t","spanId":"s","kind":"k","startedAt":1,"{field}":{}0{}}}]}}}}"#, open.repeat(n), close.repeat(n));
        let delete = |open: &str, close: &str, n: usize| format!(r#"{{"Delete":{{"filter":{}{{"userId":"nobody"}}{}}}}}"#, open.repeat(n), close.repeat(n));
        let mut cases = Vec::new();
        for levels in [128usize, 131, 200, 300, 5_000, 200_000] {
            // `levels` is the depth of the whole record.
            cases.push((format!("{levels} levels, events"), true, span("events", "[", "]", levels - 4)));
            cases.push((format!("{levels} levels, attributes"), true, span("attributes", r#"{"k":"#, "}", levels - 4)));
            cases.push((format!("{levels} levels, `not`"), false, delete(r#"{"not":"#, "}", levels - 3)));
            cases.push((format!("{levels} levels, `and`"), false, delete(r#"{"and":["#, "]}", (levels - 2) / 2)));
            cases.push((format!("{levels} levels, `not` of a span condition"), false, delete(r#"{"anySpan":[{"not":"#, "}]}", 1).replace(r#"{"userId":"nobody"}"#, &format!("{}{{}}{}", r#"{"not":"#.repeat(levels - 6), "}".repeat(levels - 6)))));
        }
        for (what, spans, body) in cases {
            let depth = json_depth(body.as_bytes());
            assert!(depth >= 128, "{what}: {depth}");
            for refs in [false, true] {
                // With references a record of spans is read span by span (`spans_with_places`), and a span alone
                // is three levels less than its record: the reader then reads a record of up to 130 levels.
                if spans && refs && depth <= 130 {
                    continue;
                }
                let dir = std::env::temp_dir().join(format!("magpie-wal-deep-{}-{refs}", std::process::id()));
                let _ = fs::remove_dir_all(&dir);
                {
                    let (mut wal, _) = Wal::open(&dir, 0, false, refs, false, false, None).unwrap();
                    wal.append(Some(Wal::encode(&OpRef::DeleteTrace("first"), refs).unwrap())).unwrap();
                    let mut rec = vec![0u8; HEADER];
                    rec[0..4].copy_from_slice(&(body.len() as u32).to_le_bytes());
                    rec[4..8].copy_from_slice(&crc32fast::hash(body.as_bytes()).to_le_bytes());
                    rec.extend_from_slice(body.as_bytes());
                    wal.append(Some(Record { bytes: Bytes::of(&rec), spans: vec![] })).unwrap();
                }
                let opened = on_stack(1 << 20, || Wal::open(&dir, 0, false, refs, false, false, None).map(|(_, replay)| replay.len())).unwrap();
                let e = opened.err().unwrap_or_else(|| panic!("{what}, refs {refs}: the log opens")).to_string();
                assert!(e.contains("record 2 is whole but cannot be read (recursion limit exceeded"), "{what}, refs {refs}: {e}");
                let _ = fs::remove_dir_all(&dir);
            }
        }
    }

    /// The edge of the reader, for a record of an older build (from before the depth rule): a span with attributes
    /// or events `d` levels deep is a record of `d` + 4 levels. The reader reads 127 levels: 123 of a span, when it
    /// reads the record whole (a store with no pieces). 124 and more are then the error of `main` (a store with
    /// such a span in its log did not open after a crash, and does not). A span line by itself is read up to 126
    /// levels, the deepest that came in as JSON: a store that keeps references reads a record span by span, so it
    /// reads those three levels more.
    #[test]
    fn the_reader_reads_a_record_of_127_levels() {
        for (d, whole, by_span) in [(64, true, true), (123, true, true), (124, false, true), (126, false, true), (127, false, false), (196, false, false)] {
            let mut s = Span::new("t", "s", "k", 1);
            s.attributes = Some((1..d).fold(serde_json::json!({"k": 1}), |v, _| serde_json::Value::Object(serde_json::Map::from_iter([("k".to_string(), v)]))));
            s.events = Some(lists(d));
            let rec = Wal::encode(&OpRef::Spans { replace: false, spans: std::slice::from_ref(&s) }, false).unwrap();
            let body = &rec.bytes.to_vec()[HEADER..];
            assert_eq!(json_depth(body), d + 4);
            // With references (a store that has or makes pieces) a record of spans is read span by span, and a span
            // alone is three levels less than its record: 126 levels of a span are read there.
            for (refs, read) in [(false, whole), (true, by_span)] {
                match decode(body, refs) {
                    Ok((Op::Spans { spans, .. }, _)) => assert!(read && spans == [s.clone()], "{d} levels, refs {refs}: read"),
                    Ok(_) => panic!("not spans"),
                    Err(e) => assert!(!read && e.to_string().starts_with("recursion limit exceeded"), "{d} levels, refs {refs}: {e}"),
                }
            }
            assert_eq!(serde_json::from_str::<Span>(&serde_json::to_string(&s).unwrap()).is_ok(), d <= 126, "a span line, {d} levels");
        }
    }

    /// The thread that reads the log has stack enough, with room: the deepest texts that the reader of JSON goes
    /// into (127 levels are read, at 128 it stops; every kind of nesting of a filter and of a span) are read on a
    /// QUARTER of `REPLAY_STACK`. A debug build needs the most (`REPLAY_STACK`). A stack that is too small stops
    /// the test process: there is no "FAILED" line then.
    #[test]
    fn the_stack_of_the_replay_is_enough() {
        let span = |field: &str, open: &str, close: &str, n: usize| format!(r#"{{"Spans":{{"replace":false,"spans":[{{"traceId":"t","spanId":"s","kind":"k","startedAt":1,"{field}":{}0{}}}]}}}}"#, open.repeat(n), close.repeat(n));
        let filter = |outer: (&str, &str), open: &str, close: &str, n: usize| format!(r#"{{"Delete":{{"filter":{}{}{{"userId":"nobody"}}{}{}}}}}"#, outer.0, open.repeat(n), close.repeat(n), outer.1);
        let (none, any_span, root) = (("", ""), (r#"{"anySpan":["#, "]}"), (r#"{"root":"#, "}"));
        for n in [60usize, 123, 124, 125, 126, 127, 128, 129, 300, 5_000] {
            let texts = [
                span("events", "[", "]", n),
                span("attributes", r#"{"k":"#, "}", n),
                filter(none, r#"{"not":"#, "}", n),
                filter(none, r#"{"and":["#, "]}", n / 2),
                filter(none, r#"{"or":["#, "]}", n / 2),
                filter(any_span, r#"{"not":"#, "}", n),
                filter(any_span, r#"{"and":["#, "]}", n / 2),
                filter(root, r#"{"or":["#, "]}", n / 2),
                filter(any_span, r#"{"attributes":[["k","#, "]]}", 1).replace(r#"{"userId":"nobody"}"#, &format!("{}0{}", "[".repeat(n), "]".repeat(n))),
            ];
            for text in texts {
                let depth = json_depth(text.as_bytes());
                for refs in [false, true] {
                    let read = on_stack(REPLAY_STACK / 4, || decode(text.as_bytes(), refs).map(|_| ()).map_err(|e| e.to_string())).unwrap();
                    match read {
                        // What is read is under the limit of the reader. (Not every text under it is a filter that
                        // reads: a list is no value of an attribute condition for the reader of a filter.)
                        Ok(()) => assert!(depth <= if refs { 130 } else { 127 }, "a text of {depth} levels was read"),
                        Err(e) => assert!(depth < 128 || e.starts_with("recursion limit exceeded"), "{depth} levels: {e}"),
                    }
                }
            }
        }
        // The edge itself, by a text that reads: 127 levels are read, 128 are not.
        for (n, read) in [(124, true), (125, false)] {
            let text = filter(none, r#"{"not":"#, "}", n);
            assert_eq!(json_depth(text.as_bytes()), n + 3);
            assert_eq!(on_stack(REPLAY_STACK / 4, || decode(text.as_bytes(), false).is_ok()).unwrap(), read, "{n} `not`");
        }
    }

    /// A file of the log: records come back with the file, the place and the spans' places that `append` and
    /// `encode` gave, and `ReadBack` reads each span by its reference. A byte that changed, a file that is cut, a
    /// file that is gone: `Bad::Bytes`. A read call that fails: tried again; two times: `Bad::Call`.
    #[test]
    fn a_span_is_read_back_by_its_reference() {
        let dir = std::env::temp_dir().join(format!("magpie-wal-refs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (mut wal, _) = Wal::open(&dir, 0, false, true, false, false, None).unwrap();
        let batches: Vec<Vec<Span>> = vec![(0..3).map(rich).collect(), vec![rich(7)], (3..6).map(rich).collect()];
        let mut refs: Vec<(Ref, Span)> = Vec::new();
        for (i, spans) in batches.iter().enumerate() {
            if i == 2 {
                wal.committed(1).unwrap(); // a new file: the third batch is in it, the second keeps the first file
            }
            let rec = Wal::encode(&OpRef::Spans { replace: false, spans }, true).unwrap();
            let places = rec.spans.clone();
            let a = wal.append(Some(rec)).unwrap();
            assert_eq!((a.seq, a.file), (i as u64 + 1, if i == 2 { 3 } else { 1 }));
            refs.extend(places.iter().zip(spans).map(|(p, s)| (p.in_file(a.file, a.at), s.clone())));
        }
        let mut back = wal.read_back();
        for (r, span) in &refs {
            let (got, again) = back.read(r);
            let Ok(bytes) = got else { panic!("{r:?} was not read") };
            assert_eq!((&serde_json::from_slice::<Span>(&bytes).unwrap(), again, back.in_spool(r)), (span, false, false));
        }
        assert_eq!(refs.iter().map(|(r, _)| back.record_of(r)).collect::<Vec<_>>(), [1, 1, 1, 2, 3, 3, 3].map(Some));
        // The same from a replay: the places of `Wal::open` are the places of `append`.
        drop(wal);
        let (wal, replay) = Wal::open(&dir, 1, false, true, false, false, None).unwrap();
        let again: Vec<Ref> = replay.read().unwrap().map(Result::unwrap).flat_map(|r| r.spans.into_iter().map(move |p| p.in_file(r.file, r.at))).collect();
        assert_eq!(again, refs[3..].iter().map(|(r, _)| *r).collect::<Vec<_>>());
        let mut back = wal.read_back();
        // One read call fails: the second try gives the span. Two fail: no span, and not `Bad::Bytes`.
        back.fail_reads = 1;
        assert!(matches!(back.read(&refs[3].0), (Ok(_), true)));
        back.fail_reads = 3;
        assert!(matches!(back.read(&refs[3].0), (Err(Bad::Call(_)), true)));
        // Wrong bytes in the first try, the span in the second: the span, with the second try said.
        back.wrong_reads = 1;
        let (got, again) = back.read(&refs[3].0);
        assert_eq!((got.ok().map(|b| serde_json::from_slice::<Span>(&b).unwrap()), again), (Some(refs[3].1.clone()), true));
        // Wrong bytes in both tries: damage, though the file is good.
        back.wrong_reads = 3;
        assert!(matches!(back.read(&refs[3].0), (Err(Bad::Bytes(why)), true) if why.contains("checksum")));
        // A byte of the span changed on disk.
        let (r, path) = (refs[4].0, back.path(&refs[4].0));
        let mut bytes = fs::read(&path).unwrap();
        bytes[r.at as usize + 5] ^= 1;
        fs::write(&path, &bytes).unwrap();
        assert!(matches!(back.read(&r), (Err(Bad::Bytes(why)), true) if why.contains("checksum")));
        assert!(matches!(back.read(&refs[5].0), (Ok(_), false)), "the span after it is whole");
        // Wrong bytes win: one try fails in the read call, the other one gets the changed bytes, in both orders.
        for which in [1, 2] {
            back.fail_reads = which;
            assert!(matches!(back.read(&r), (Err(Bad::Bytes(why)), true) if why.contains("checksum")), "fail_reads {which}: a failed call hid the wrong bytes of the other try");
            assert_eq!(back.fail_reads, 0);
        }
        // The file ends inside the span; the file is gone.
        fs::write(&path, &bytes[..r.at as usize + 5]).unwrap();
        assert!(matches!(back.read(&r), (Err(Bad::Bytes(why)), true) if why.contains("ends at byte")));
        fs::remove_file(&path).unwrap();
        assert!(matches!(back.read(&r), (Err(Bad::Bytes(why)), true) if why.contains("gone")));
        let _ = fs::remove_dir_all(&dir);
    }

    /// An append that fails leaves a part of the record in the file. No record may follow it: at the next open the
    /// cut record ends its file, and a record after it would be lost. The log refuses by itself, under its lock.
    #[test]
    fn no_record_follows_an_append_that_failed() {
        // The rounds after the first: a record in many blocks (`Bytes`), and the append fails after one or more
        // whole blocks (`testing::FAIL_APPEND`: every block but the last, then half of the last).
        for block in [0, 64, 100] {
            testing::RECORD_BLOCK.set(block);
            let dir = std::env::temp_dir().join(format!("magpie-wal-broken-{}-{block}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            let spans = vec![rich(1)];
            let rec = || Some(Wal::encode(&OpRef::Spans { replace: false, spans: &spans }, false).unwrap());
            let (mut wal, _) = Wal::open(&dir, 0, false, false, false, false, None).unwrap();
            wal.append(rec()).unwrap();
            let whole = wal.bytes();
            testing::FAIL_APPEND.set(true);
            assert!(wal.append(rec()).is_err());
            let len = wal.bytes();
            assert!(len > whole && len < 2 * whole, "the append that failed left {} bytes of a record of {whole}", len - whole);
            // What the failed append left is the first bytes of its record, in order: with small blocks, one whole
            // block or more of them.
            let file = fs::read(file_for(&testing::live(&dir).join("wal"), 1)).unwrap();
            let mut second = rec().unwrap().bytes.to_vec();
            second[8..16].copy_from_slice(&2u64.to_le_bytes());
            let left = &file[whole as usize..];
            assert!(second.starts_with(left), "blocks of {block}: the failed append left bytes that are not the start of its record");
            if block > 0 {
                assert!(left.len() > block, "blocks of {block}: the append failed after {} bytes, inside its first block", left.len());
            }
            for record in [rec(), None] {
                let e = wal.append(record).err().expect("an append after a failed one").to_string();
                assert!(e.contains("failed earlier"), "{e}");
            }
            assert_eq!(wal.bytes(), len, "a record was appended after the cut one");
            drop(wal);
            assert_eq!(Wal::open(&dir, 0, false, false, false, false, None).unwrap().1.len(), 1);
            let _ = fs::remove_dir_all(&dir);
        }
        testing::RECORD_BLOCK.set(0);
    }

    /// The size of the blocks of a record that this thread makes now (`Bytes::new`).
    fn block_size() -> usize {
        match testing::RECORD_BLOCK.get() {
            0 => BLOCK,
            n => n.max(HEADER),
        }
    }

    /// The bytes of a record are in blocks (ANU-80, F64): every block but the last has the block size, no block
    /// is larger, and a record holds at most one block more than its bytes: never one buffer of its whole size,
    /// and never a buffer that it grew out of. A record of a few bytes asks for a few bytes. The bytes, and the
    /// checksum of every range, are those of one buffer.
    #[test]
    fn the_bytes_of_a_record_are_in_blocks() {
        let text: Vec<u8> = (0..5 * BLOCK + 77).map(|i| (i * 31 % 251) as u8).collect();
        // The block size of the test switch (0: the size of the product), and the lengths of the writes.
        let cases: [(usize, Vec<usize>); 7] = [
            (0, vec![16, 1, 7, 4096, BLOCK - 4120 - 1, 1, 1, BLOCK + 3, 2 * BLOCK, 99]),
            (0, vec![5 * BLOCK + 77]),
            (0, vec![BLOCK; 3]),
            (0, vec![16, 35, 300, 3]),
            (64, vec![16, 48, 1, 63, 64, 65, 1000, 3]),
            (16, vec![16, 1, 15, 16, 40]),
            (1, vec![16, 5]), // a size under the header: the header size
        ];
        for (block, steps) in cases {
            testing::RECORD_BLOCK.set(block);
            let size = block_size();
            // A mark before each write: the checksum from it to the end must be the one of these bytes, after
            // every later write (over the edges of blocks, inside one block, nothing at all).
            let (mut bytes, mut n, mut marks) = (Bytes::new(), 0, Vec::new());
            for step in steps {
                marks.push((bytes.mark(), n));
                bytes.write_all(&text[n..n + step]).unwrap();
                n += step;
                marks.push((bytes.mark(), n));
                let what = format!("blocks of {size}, {n} bytes after a write of {step}");
                assert_eq!(bytes.len(), n, "{what}");
                assert!(bytes.to_vec() == text[..n], "{what}: the bytes");
                assert!(bytes.full.iter().all(|b| b.len() == size && b.capacity() == size), "{what}: a full block is not of the block size");
                assert_eq!(bytes.full.len(), (n - 1) / size, "{what}: the count of full blocks");
                assert!(bytes.last.capacity() <= size, "{what}: the last block can hold {}", bytes.last.capacity());
                let held: usize = bytes.full.iter().map(Vec::capacity).sum::<usize>() + bytes.last.capacity();
                assert!(held <= n + size && held <= 2 * n.max(HEADER), "{what}: the record holds {held} bytes");
                for (mark, from) in &marks {
                    assert_eq!(bytes.crc_from(*mark), crc32fast::hash(&text[*from..n]), "{what}: the checksum from byte {from}");
                }
                assert_eq!(bytes.crc_from((0, HEADER)), crc32fast::hash(&text[HEADER..n]), "{what}: the checksum after the header");
            }
            // The header is the first bytes of the first block.
            bytes.header().copy_from_slice(&[0xEE; HEADER]);
            let now = bytes.to_vec();
            assert!(now[..HEADER] == [0xEE; HEADER] && now[HEADER..] == text[HEADER..n]);
        }
        testing::RECORD_BLOCK.set(0);
    }

    /// A record of many blocks goes through the log as its bytes: in the file, they are the bytes that serde
    /// writes, after the header; each place is its span, also a span that lies over the edge of two blocks; a
    /// span is read back by its reference; a replay gives the spans and the same places. With the block size of
    /// the product (a record of 3 MB) and with small blocks.
    #[test]
    fn a_record_of_many_blocks_goes_through_the_log() {
        for block in [0, 64, 1000] {
            testing::RECORD_BLOCK.set(block);
            let size = block_size();
            let spans: Vec<Span> = (0..if block == 0 { 40 } else { 9 })
                .map(|i| {
                    let mut s = rich(i);
                    if block == 0 {
                        s.output = format!("{i} \"q\" ").repeat(9_000 + i * 97);
                    }
                    s
                })
                .collect();
            let op = OpRef::Spans { replace: false, spans: &spans };
            let whole = serde_json::to_vec(&op).unwrap();
            let rec = Wal::encode(&op, true).unwrap();
            let bytes = rec.bytes.to_vec();
            assert!(rec.bytes.full.len() >= 2, "blocks of {size}: the record of {} bytes has {} full blocks", bytes.len(), rec.bytes.full.len());
            assert!(rec.spans.iter().any(|p| p.at as usize / size != (p.at as usize + p.len as usize - 1) / size), "blocks of {size}: no span lies over an edge");
            assert!(bytes[HEADER..] == whole[..], "blocks of {size}: the bytes of the record are not the bytes of serde");
            assert_eq!(rec.spans.len(), spans.len());
            for (place, span) in rec.spans.iter().zip(&spans) {
                let json = &bytes[place.at as usize..place.at as usize + place.len as usize];
                assert!(json == &serde_json::to_vec(span).unwrap()[..], "blocks of {size}: the place of span {}", span.span_id);
                assert_eq!(place.crc, crc32fast::hash(json), "blocks of {size}: the checksum of span {}", span.span_id);
            }
            assert!(Wal::encode(&op, false).unwrap().bytes.to_vec() == bytes);
            let places = rec.spans.clone();
            let dir = std::env::temp_dir().join(format!("magpie-wal-blocks-{}-{block}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            let (mut wal, _) = Wal::open(&dir, 0, false, true, false, false, None).unwrap();
            wal.append(Some(Wal::encode(&OpRef::DeleteTrace("first"), true).unwrap())).unwrap();
            let at = wal.append(Some(rec)).unwrap();
            // The file: the first record, then the header of this one (length, checksum, number) and its bytes.
            let file = fs::read(file_for(&testing::live(&dir).join("wal"), 1)).unwrap();
            let start = at.at as usize;
            assert!((at.seq, at.file) == (2, 1) && start > HEADER && file.len() == start + HEADER + whole.len());
            assert_eq!(file[start..start + 4], (whole.len() as u32).to_le_bytes());
            assert_eq!(file[start + 4..start + 8], crc32fast::hash(&whole).to_le_bytes());
            assert_eq!(file[start + 8..start + 16], 2u64.to_le_bytes());
            assert!(file[start + HEADER..] == whole[..], "blocks of {size}: the bytes in the file are not the bytes of serde");
            // The record after it starts where this one ends.
            let next = wal.append(Some(Wal::encode(&OpRef::DeleteTrace("last"), true).unwrap())).unwrap();
            assert_eq!((next.seq, next.file, next.at as usize), (3, 1, file.len()), "blocks of {size}: the place of the next record");
            let mut back = wal.read_back();
            for (place, span) in places.iter().zip(&spans) {
                let (Ok(json), false) = back.read(&place.in_file(at.file, at.at)) else { panic!("blocks of {size}: span {} is not read back", span.span_id) };
                assert_eq!(&serde_json::from_slice::<Span>(&json).unwrap(), span);
            }
            drop(wal);
            let (_, replay) = Wal::open(&dir, 0, false, true, false, false, None).unwrap();
            assert_eq!(replay.len(), 3);
            let replay: Vec<Replayed> = replay.read().unwrap().map(Result::unwrap).collect();
            let Op::Spans { replace: false, spans: read } = &replay[1].op else { panic!("not spans") };
            assert!((read, &replay[1].spans, replay[1].at) == (&spans, &places, at.at), "blocks of {size}: the replay");
            assert!(matches!(&replay[2].op, Op::DeleteTrace(t) if t == "last") && replay[2].at == next.at);
            let _ = fs::remove_dir_all(&dir);
        }
        testing::RECORD_BLOCK.set(0);
    }

    /// The mark: `open` refuses, changes nothing, and names the file; no file of the log goes while it is there.
    /// The spool: emptied by `open`, never read; its files go at their commit.
    #[test]
    fn the_mark_and_the_spool() {
        let dir = std::env::temp_dir().join(format!("magpie-wal-mark-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let spans = vec![rich(2)];
        let rec = || Some(Wal::encode(&OpRef::Spans { replace: false, spans: &spans }, true).unwrap());
        let list = |sub: &str| {
            let mut v: Vec<(String, u64)> = fs::read_dir(testing::live(&dir).join(sub)).unwrap().flatten().map(|e| (e.file_name().to_string_lossy().to_string(), e.metadata().unwrap().len())).collect();
            v.sort();
            v
        };
        let (mut wal, _) = Wal::open(&dir, 0, false, true, false, false, None).unwrap();
        wal.append(rec()).unwrap();
        let before = testing::MARK_FLUSHES.each_ref().map(|n| n.load(std::sync::atomic::Ordering::Relaxed));
        wal.mark_damaged("file x, record 1, bytes 2 to 3").unwrap();
        let after = testing::MARK_FLUSHES.each_ref().map(|n| n.load(std::sync::atomic::Ordering::Relaxed));
        assert!(after[0] > before[0] && after[1] > before[1], "the mark and its folder were not flushed: {before:?} {after:?}");
        let files = list("wal");
        wal.committed(1).unwrap();
        assert_eq!(list("wal"), files, "a commit changed a file of a marked log");
        assert!(wal.append(rec()).is_err());
        drop(wal);
        let e = Wal::open(&dir, 0, false, true, false, false, None).err().expect("a marked log opened").to_string();
        assert!(e.contains("DAMAGED") && e.contains("record 1, bytes 2 to 3") && e.contains("remove the file"), "{e}");
        assert_eq!(list("wal"), files, "an open changed a file of a marked log");
        fs::remove_file(testing::live(&dir).join("wal").join(DAMAGED)).unwrap();
        assert_eq!(Wal::open(&dir, 0, false, true, false, false, None).unwrap().1.len(), 1);

        // The spool.
        let _ = fs::remove_dir_all(&dir);
        let (mut wal, _) = Wal::open(&dir, 0, false, true, true, false, None).unwrap();
        let a = wal.append(rec()).unwrap();
        let r = wal.append(rec()).map(|b| Wal::encode(&OpRef::Spans { replace: false, spans: &spans }, true).unwrap().spans[0].in_file(b.file, b.at)).unwrap();
        assert_eq!((a.file, a.at, r.file), (1, 0, 1));
        let mut back = wal.read_back();
        assert!(back.in_spool(&r) && matches!(back.read(&r), (Ok(_), false)));
        assert_eq!((list("wal").len(), list(SPOOL_DIR).len()), (0, 1), "the records of a store with no log are in the spool only");
        wal.committed(1).unwrap(); // record 2 is not in the commit: its file stays
        assert_eq!(list(SPOOL_DIR).iter().filter(|f| f.1 > 0).count(), 1);
        wal.committed(2).unwrap();
        assert_eq!(list(SPOOL_DIR).iter().filter(|f| f.1 > 0).count(), 0, "a file of the spool stayed after its commit");
        // The records of writes that took their numbers before (`spool_room`), with commits in between: each can be read until
        // its commit, and then its file goes. Another record goes to the other file.
        assert_eq!([(); 3].map(|()| wal.append(None).unwrap().seq), [3, 4, 5]);
        let place = |file, at| Wal::encode(&OpRef::Spans { replace: false, spans: &spans }, true).unwrap().spans[0].in_file(file, at);
        let mut refs = vec![wal.append(rec()).map(|b| place(b.file, b.at)).unwrap()];
        for seq in 3..=5 {
            for _ in 0..2 {
                let record = rec().unwrap().bytes;
                let (file, num, at) = wal.spool_room(record.len() as u64).unwrap();
                record.blocks().for_each(|b| (&*file).write_all(b).unwrap());
                refs.push(place(num, at));
            }
            wal.committed(seq - 1).unwrap();
            assert!(refs.iter().all(|r| matches!(wal.read_back().read(r), (Ok(_), _))), "a record is gone after the commit {}", seq - 1);
        }
        wal.committed(6).unwrap();
        assert_eq!(list(SPOOL_DIR).iter().filter(|f| f.1 > 0).count(), 0, "a file of the spool stayed after the last commit");
        wal.append(rec()).unwrap();
        drop(wal);
        // The next open: with a spool or without, the spool is empty and nothing of it comes back.
        let left = fs::read(dir.join(SPOOL_DIR).join(&list(SPOOL_DIR).last().unwrap().0)).unwrap();
        assert!(left.len() > HEADER, "the test left no record in the spool");
        for spool in [false, true] {
            fs::write(file_for(&dir.join(SPOOL_DIR), 7), &left).unwrap(); // a whole record 7, as a kill leaves it
            let (_wal, replay) = Wal::open(&dir, 6, false, true, spool, false, None).unwrap();
            assert_eq!((replay.len(), list(SPOOL_DIR).iter().filter(|f| f.1 > 0).count()), (0, 0), "spool {spool}");
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
