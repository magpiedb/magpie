//! Builds an id map (`idmap_format.rs`) for one segment, within a memory budget (disk step I, part 1).
//!
//! The input of a field is its finished string column: for each document its ids, as ordinals of the column's
//! dictionary. The map is the other direction: for each ordinal its documents. So the builder sorts the pairs
//! (ordinal, document). Pairs that do not fit the budget go to scratch files in sorted runs, and the runs are
//! merged, at most `FAN_IN` at a time.
//!
//! The builder takes every document of the column, deleted ones too: a column knows nothing of deletes, and a reader
//! of the map filters with the alive bits of its searcher. After a merge of segments the builder runs again on the
//! column of the NEW segment: it never keeps a document number or an ordinal of an old segment.
//!
//! Memory: what the builder itself asks of the allocator stays under `Options::budget` (`tests/idmap_memory.rs`
//! counts it). The open column is not in that number: it is the caller's.
//!
//! Scratch files: one folder `idmap-spill-<pid>-<random>` under `Options::spill_dir`, made at the first pair that does
//! not fit and removed when the builder goes away, also on an error. `sweep` removes the folders that a
//! process left when it was stopped. The folder is not in Tantivy's directory, so no commit names a file of it.
//!
//! Nothing of the store uses this file yet (`docs/disk/i-integration.md`).

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fs::{self, File};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use tantivy::columnar::{ColumnType, ColumnarReader, DynamicColumn, DynamicColumnHandle};
use tantivy::directory::FileSlice;

use crate::idmap_format::{
    self as format, bits, doc_width, list_len, packed_len, put_varint, varint_len, Descriptor, Error, Extent, IdMap, Result, Sha256, Source,
    CHECKPOINT_LEN, MAX_VARINT, MODE_DUPLICATE, MODE_EMPTY, MODE_UNIQUE, PAGE, RUN,
};

/// The budget of a builder when the caller has no other number: the "64 MiB for each active writer" of the design.
pub const DEFAULT_BUDGET: usize = 64 << 20;
/// Below this a builder is refused: the buffers of a merge of `FAN_IN` runs need room.
pub const MIN_BUDGET: usize = 64 << 10;
/// The most runs that one merge reads, so the most scratch files open at once is this and one.
pub const FAN_IN: usize = 16;
/// The start of the name of a scratch folder.
pub const SPILL_PREFIX: &str = "idmap-spill-";
/// Kept free of the budget for small things: the lists of runs, a path, the heap of a merge.
const SLACK: usize = 16 << 10;

#[derive(Clone, Debug)]
pub struct Options {
    /// The most bytes that the builder asks of the allocator at one time.
    pub budget: usize,
    /// Where the scratch folder is made when pairs do not fit. Not a folder that Tantivy lists.
    pub spill_dir: PathBuf,
}

/// What `Builder::write` wrote.
#[derive(Clone, Debug)]
pub struct Summary {
    pub max_doc: u32,
    pub file_length: u64,
    /// The last 32 bytes of the file: the SHA-256 of all bytes before them.
    pub sha: [u8; 32],
    pub fields: Vec<Descriptor>,
    /// Scratch files made, and the most bytes of them on disk at one time. Both 0 when everything fit in memory.
    pub spill_files: u64,
    pub spill_peak_bytes: u64,
}

/// Removes the scratch folders that a stopped process left under `spill_dir`, and gives their number. Call it only
/// when no builder runs in that folder (at the open of a writer, under the writer lock).
pub fn sweep(spill_dir: &Path) -> io::Result<usize> {
    let mut removed = 0;
    let entries = match fs::read_dir(spill_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(SPILL_PREFIX) && entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())?;
            removed += 1;
        }
    }
    Ok(removed)
}

// ---------------------------------------------------------------------------------------------------------------
// Scratch files
// ---------------------------------------------------------------------------------------------------------------

/// One sorted run in a scratch file: 8 bytes for each pair, `ordinal << 32 | document`, little-endian.
#[derive(Clone, Copy)]
struct Run {
    number: u64,
    pairs: u64,
    crc: u32,
}

struct Spill {
    parent: PathBuf,
    dir: Option<PathBuf>,
    next: u64,
    files: u64,
    bytes: u64,
    peak_bytes: u64,
}

impl Spill {
    fn path(&self, number: u64) -> PathBuf {
        self.dir.as_ref().expect("a run is made after its folder").join(format!("{number}.run"))
    }

    /// A new scratch file. The folder is made with the first one: its name is new, so `create_dir` fails on a
    /// folder that is there, and nothing of another builder is ever opened or removed.
    fn create(&mut self, io: usize) -> Result<RunWriter> {
        if self.dir.is_none() {
            fs::create_dir_all(&self.parent)?;
            for _ in 0..8 {
                let random = std::collections::hash_map::RandomState::new().build_hasher().finish();
                let dir = self.parent.join(format!("{SPILL_PREFIX}{}-{random:016x}", std::process::id()));
                match fs::create_dir(&dir) {
                    Ok(()) => {
                        self.dir = Some(dir);
                        break;
                    }
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(e.into()),
                }
            }
            if self.dir.is_none() {
                return Err(Error::Io(io::Error::other("no new name for the scratch folder of an id map")));
            }
        }
        let number = self.next;
        self.next += 1;
        self.files += 1;
        let file = File::options().write(true).create_new(true).open(self.path(number))?;
        Ok(RunWriter { number, out: BufWriter::with_capacity(io, file), crc: crc32fast::Hasher::new(), pairs: 0 })
    }

    fn made(&mut self, run: &Run) {
        self.bytes += run.pairs * 8;
        self.peak_bytes = self.peak_bytes.max(self.bytes);
    }

    fn remove(&mut self, run: Run) -> Result<()> {
        fs::remove_file(self.path(run.number))?;
        self.bytes -= run.pairs * 8;
        Ok(())
    }

    fn open(&self, run: &Run, io: usize) -> Result<BufReader<File>> {
        Ok(BufReader::with_capacity(io, File::open(self.path(run.number))?))
    }
}

impl Drop for Spill {
    fn drop(&mut self) {
        if let Some(dir) = &self.dir {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

struct RunWriter {
    number: u64,
    out: BufWriter<File>,
    crc: crc32fast::Hasher,
    pairs: u64,
}

impl RunWriter {
    fn put(&mut self, pair: u64) -> io::Result<()> {
        let bytes = pair.to_le_bytes();
        self.crc.update(&bytes);
        self.pairs += 1;
        self.out.write_all(&bytes)
    }

    /// No flush to the drive: a scratch file is of this process only, and gone with it.
    fn finish(mut self, spill: &mut Spill) -> Result<Run> {
        self.out.flush()?;
        let run = Run { number: self.number, pairs: self.pairs, crc: self.crc.finalize() };
        spill.made(&run);
        Ok(run)
    }
}

/// A run read from its first pair to its last. The last read compares the checksum of what was read with the one
/// of what was written: a scratch file that came back changed stops the build.
struct RunReader {
    input: BufReader<File>,
    left: u64,
    crc: crc32fast::Hasher,
    want: u32,
}

impl RunReader {
    fn new(spill: &Spill, run: &Run, io: usize) -> Result<RunReader> {
        Ok(RunReader { input: spill.open(run, io)?, left: run.pairs, crc: crc32fast::Hasher::new(), want: run.crc })
    }

    fn next(&mut self) -> Result<Option<u64>> {
        if self.left == 0 {
            return Ok(None);
        }
        let mut bytes = [0u8; 8];
        self.input.read_exact(&mut bytes)?;
        self.crc.update(&bytes);
        self.left -= 1;
        if self.left == 0 && self.crc.clone().finalize() != self.want {
            return Err(Error::Io(io::Error::other("a scratch file of an id map came back changed")));
        }
        Ok(Some(u64::from_le_bytes(bytes)))
    }
}

/// Merges sorted runs into one sorted run with each pair once, and removes them.
fn merge(spill: &mut Spill, runs: &[Run], io: usize) -> Result<Run> {
    debug_assert!(runs.len() <= FAN_IN);
    let mut readers = Vec::with_capacity(runs.len());
    let mut heap = BinaryHeap::with_capacity(runs.len());
    for (i, run) in runs.iter().enumerate() {
        let mut reader = RunReader::new(spill, run, io)?;
        if let Some(pair) = reader.next()? {
            heap.push(Reverse((pair, i)));
        }
        readers.push(reader);
    }
    let mut out = spill.create(io)?;
    let mut last = None;
    while let Some(Reverse((pair, i))) = heap.pop() {
        if last != Some(pair) {
            out.put(pair)?;
            last = Some(pair);
        }
        if let Some(next) = readers[i].next()? {
            heap.push(Reverse((next, i)));
        }
    }
    let merged = out.finish(spill)?;
    drop(readers);
    for run in runs {
        spill.remove(*run)?;
    }
    Ok(merged)
}

// ---------------------------------------------------------------------------------------------------------------
// The sorted pairs of a field, read again for each stream
// ---------------------------------------------------------------------------------------------------------------

enum Sorted {
    Mem(Vec<u64>),
    File(Run),
}

/// A cursor over the sorted pairs of a field: from memory, or from the one run that the merges left.
enum Seq<'a> {
    Mem { pairs: &'a [u64], at: usize },
    File { input: BufReader<File>, at: u64, pairs: u64 },
}

impl<'a> Seq<'a> {
    fn open(sorted: &'a Sorted, spill: &Spill, io: usize) -> Result<Seq<'a>> {
        Ok(match sorted {
            Sorted::Mem(pairs) => Seq::Mem { pairs, at: 0 },
            Sorted::File(run) => Seq::File { input: spill.open(run, io)?, at: 0, pairs: run.pairs },
        })
    }

    /// How many pairs the cursor went over.
    fn at(&self) -> u64 {
        match self {
            Seq::Mem { at, .. } => *at as u64,
            Seq::File { at, .. } => *at,
        }
    }

    fn seek(&mut self, to: u64) -> Result<()> {
        match self {
            Seq::Mem { at, .. } => *at = to as usize,
            Seq::File { input, at, .. } => {
                input.seek(SeekFrom::Start(to * 8))?;
                *at = to;
            }
        }
        Ok(())
    }

    fn next(&mut self) -> Result<Option<u64>> {
        match self {
            Seq::Mem { pairs, at } => {
                let pair = pairs.get(*at).copied();
                *at += usize::from(pair.is_some());
                Ok(pair)
            }
            Seq::File { input, at, pairs } => {
                if *at >= *pairs {
                    return Ok(None);
                }
                let mut bytes = [0u8; 8];
                input.read_exact(&mut bytes)?;
                *at += 1;
                Ok(Some(u64::from_le_bytes(bytes)))
            }
        }
    }
}

/// One id of a field with its documents counted: `steps` is the bytes of their LEB128 numbers.
struct Group {
    ord: u64,
    count: u64,
    steps: u64,
}

fn out_of_order<T>() -> Result<T> {
    Err(Error::Limit("the sorted pairs are not in order (a fault of the builder)".into()))
}

/// Calls `each` for every id that has a document, in the order of the ordinals. `next` gives the sorted pairs.
fn groups(mut next: impl FnMut() -> Result<Option<u64>>, mut each: impl FnMut(Group) -> Result<()>) -> Result<()> {
    let mut open: Option<(Group, u32)> = None;
    while let Some(pair) = next()? {
        let (ord, doc) = (pair >> 32, pair as u32);
        match &mut open {
            Some((group, last)) if group.ord == ord => {
                if doc <= *last {
                    return out_of_order();
                }
                group.steps += varint_len(doc - *last);
                group.count += 1;
                *last = doc;
            }
            _ => {
                if let Some((group, _)) = open.take() {
                    if group.ord >= ord {
                        return out_of_order();
                    }
                    each(group)?;
                }
                open = Some((Group { ord, count: 1, steps: varint_len(doc) }, doc));
            }
        }
    }
    if let Some((group, _)) = open {
        each(group)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// The output: every byte goes through the SHA-256 of the file; a stream goes out in pages with their checksums
// ---------------------------------------------------------------------------------------------------------------

struct Hashed<W> {
    out: W,
    sha: Sha256,
    written: u64,
}

impl<W: Write> Hashed<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.sha.update(bytes);
        self.written += bytes.len() as u64;
        self.out.write_all(bytes)
    }
}

struct Paged<'w, W> {
    out: &'w mut Hashed<W>,
    page: [u8; PAGE as usize],
    fill: usize,
    logical: u64,
}

impl<'w, W: Write> Paged<'w, W> {
    /// Starts a stream. It must start at the byte that its descriptor names.
    fn start(out: &'w mut Hashed<W>, extent: Extent) -> Result<Paged<'w, W>> {
        if out.written != extent.offset {
            return Err(Error::Limit(format!("a stream planned at byte {} starts at byte {} (a fault of the builder)", extent.offset, out.written)));
        }
        Ok(Paged { out, page: [0; PAGE as usize], fill: 0, logical: 0 })
    }

    fn put(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            let take = (PAGE as usize - self.fill).min(bytes.len());
            self.page[self.fill..self.fill + take].copy_from_slice(&bytes[..take]);
            self.fill += take;
            bytes = &bytes[take..];
            if self.fill == PAGE as usize {
                self.flush()?;
            }
        }
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        let page = &self.page[..self.fill];
        let crc = crc32fast::hash(page);
        self.out.write(page)?;
        self.out.write(&crc.to_le_bytes())?;
        self.logical += self.fill as u64;
        self.fill = 0;
        Ok(())
    }

    /// Ends the stream. It must have the length that its descriptor names.
    fn end(mut self, extent: Extent) -> Result<()> {
        if self.fill > 0 {
            self.flush()?;
        }
        if self.logical != extent.len {
            return Err(Error::Limit(format!("a stream planned with {} bytes has {} (a fault of the builder)", extent.len, self.logical)));
        }
        Ok(())
    }
}

/// Bit-packs values of one width: value after value, the lowest bit of a byte first.
struct Packer {
    width: u32,
    bits: u32,
    waiting: u128,
}

impl Packer {
    fn put<W: Write>(&mut self, value: u64, out: &mut Paged<W>) -> Result<()> {
        if bits(value) > self.width {
            return Err(Error::Limit(format!("the value {value} does not fit {} bits (a fault of the builder)", self.width)));
        }
        self.waiting |= u128::from(value) << self.bits;
        self.bits += self.width;
        while self.bits >= 8 {
            out.put(&[self.waiting as u8])?;
            self.waiting >>= 8;
            self.bits -= 8;
        }
        Ok(())
    }

    fn end<W: Write>(self, out: &mut Paged<W>) -> Result<()> {
        if self.bits > 0 {
            out.put(&[self.waiting as u8])?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The builder
// ---------------------------------------------------------------------------------------------------------------

struct Done {
    d: Descriptor,
    sorted: Option<Sorted>,
}

pub struct Builder {
    max_doc: u32,
    budget: usize,
    /// The buffer of one scratch file that is read or written.
    io: usize,
    spill: Spill,
    fields: Vec<Done>,
}

impl Builder {
    pub fn new(max_doc: u32, options: &Options) -> Result<Builder> {
        if options.budget < MIN_BUDGET {
            return Err(Error::Limit(format!("a budget of {} bytes, at least {MIN_BUDGET}", options.budget)));
        }
        // A multiple of 8 bytes: a pair is never over the edge of two buffers of a writer.
        let io = (options.budget / 64).clamp(1024, 1 << 16) & !7;
        let spill = Spill { parent: options.spill_dir.clone(), dir: None, next: 0, files: 0, bytes: 0, peak_bytes: 0 };
        Ok(Builder { max_doc, budget: options.budget, io, spill, fields: Vec::new() })
    }

    fn next_field(&self, field_id: u32) -> Result<()> {
        if self.fields.last().is_some_and(|last| last.d.field_id >= field_id) {
            return Err(Error::Limit(format!("field {field_id} comes after a field with the same id or a larger one")));
        }
        if self.fields.len() as u64 >= u64::from(format::MAX_FIELDS) {
            return Err(Error::Limit(format!("more than {} fields", format::MAX_FIELDS)));
        }
        Ok(())
    }

    /// The bytes of the sorted pairs that finished fields hold in memory.
    fn held(&self) -> usize {
        self.fields.iter().map(|f| if let Some(Sorted::Mem(pairs)) = &f.sorted { pairs.capacity() * 8 } else { 0 }).sum()
    }

    /// A field whose column is not in the segment (a segment of scores of sessions has no trace id).
    pub fn absent(&mut self, field_id: u32) -> Result<()> {
        self.next_field(field_id)?;
        self.fields.push(Done { d: Descriptor::absent(field_id), sorted: None });
        Ok(())
    }

    /// Starts a field. `num_terms`: the ids of the column's dictionary. `dict_sha`: the SHA-256 of the bytes of that
    /// dictionary. `expected_pairs`: how many pairs will come, when the caller knows (the values of the column);
    /// a wrong number costs memory or a scratch file, never a wrong map. Fields come in the order of their ids.
    pub fn field(&mut self, field_id: u32, num_terms: u64, dict_sha: [u8; 32], expected_pairs: u64) -> Result<FieldSorter<'_>> {
        self.next_field(field_id)?;
        if num_terms > 1 << 32 {
            return Err(Error::Limit(format!("field {field_id}: {num_terms} ids in one segment, at most 2^32")));
        }
        // Kept free for a merge of `FAN_IN` runs and for small things; the rest is for pairs, 8 bytes each.
        let reserve = (FAN_IN + 1) * self.io + SLACK;
        let room = |held: usize| self.budget.saturating_sub(reserve + held) / 8;
        let want = usize::try_from(expected_pairs).unwrap_or(usize::MAX).max(1);
        // The sorted pairs of the finished fields stay in memory while this field fits next to them. If not, they
        // go to scratch files now, and this field has the budget.
        if self.held() > 0 && room(self.held()) < want {
            for i in 0..self.fields.len() {
                let Some(Sorted::Mem(pairs)) = &self.fields[i].sorted else { continue };
                let mut out = self.spill.create(self.io)?;
                for pair in pairs {
                    out.put(*pair)?;
                }
                let run = out.finish(&mut self.spill)?;
                self.fields[i].sorted = Some(Sorted::File(run));
            }
        }
        let cap = want.min(room(self.held()).max(1));
        Ok(FieldSorter { field_id, num_terms, dict_sha, cap, buf: Vec::with_capacity(cap), levels: Vec::new(), b: self })
    }

    /// Writes the map: the header, the descriptors, the streams, the trailer. `out` gets exactly the bytes of the
    /// file; the caller ends the file (Tantivy puts its footer after them).
    pub fn write<W: Write>(mut self, out: W) -> Result<Summary> {
        let mut descriptors: Vec<Descriptor> = self.fields.iter().map(|f| f.d.clone()).collect();
        let header = format::lay_out(self.max_doc, &mut descriptors)?;
        let mut out = Hashed { out, sha: Sha256::new(), written: 0 };
        out.write(&header.encode())?;
        for d in &descriptors {
            out.write(&d.encode())?;
        }
        for (field, d) in self.fields.iter().zip(&descriptors) {
            let Some(sorted) = &field.sorted else { continue };
            match d.mode {
                MODE_UNIQUE => {
                    let mut seq = Seq::open(sorted, &self.spill, self.io)?;
                    let mut stream = Paged::start(&mut out, d.a)?;
                    let mut packer = Packer { width: d.doc_width, bits: 0, waiting: 0 };
                    let mut ord = 0;
                    while let Some(pair) = seq.next()? {
                        if pair >> 32 != ord {
                            return out_of_order();
                        }
                        packer.put(pair & 0xffff_ffff, &mut stream)?;
                        ord += 1;
                    }
                    packer.end(&mut stream)?;
                    stream.end(d.a)?;
                }
                MODE_DUPLICATE => {
                    // A: the start of each list, and the end of the last. An id with no document has an empty list.
                    let mut seq = Seq::open(sorted, &self.spill, self.io)?;
                    let mut stream = Paged::start(&mut out, d.a)?;
                    let mut packer = Packer { width: d.offset_width, bits: 0, waiting: 0 };
                    let (mut next_ord, mut at) = (0, 0);
                    groups(|| seq.next(), |group| {
                        for _ in next_ord..=group.ord {
                            packer.put(at, &mut stream)?;
                        }
                        next_ord = group.ord + 1;
                        at += list_len(group.count, group.steps);
                        Ok(())
                    })?;
                    for _ in next_ord..=d.num_terms {
                        packer.put(at, &mut stream)?;
                    }
                    packer.end(&mut stream)?;
                    stream.end(d.a)?;

                    // B: the number of documents of each id.
                    seq.seek(0)?;
                    let mut stream = Paged::start(&mut out, d.b)?;
                    let mut packer = Packer { width: d.count_width, bits: 0, waiting: 0 };
                    let mut next_ord = 0;
                    groups(|| seq.next(), |group| {
                        for _ in next_ord..group.ord {
                            packer.put(0, &mut stream)?;
                        }
                        next_ord = group.ord + 1;
                        packer.put(group.count, &mut stream)
                    })?;
                    for _ in next_ord..d.num_terms {
                        packer.put(0, &mut stream)?;
                    }
                    packer.end(&mut stream)?;
                    stream.end(d.b)?;

                    // C: the lists.
                    seq.seek(0)?;
                    let mut stream = Paged::start(&mut out, d.c)?;
                    write_lists(&mut seq, &mut stream)?;
                    stream.end(d.c)?;
                }
                _ => {}
            }
        }
        if out.written + format::TRAILER_LEN != header.file_length {
            return Err(Error::Limit(format!("a map planned with {} bytes has {} (a fault of the builder)", header.file_length, out.written + 32)));
        }
        let sha = out.sha.finish();
        out.out.write_all(&sha)?;
        out.out.flush()?;
        self.fields.clear();
        Ok(Summary {
            max_doc: self.max_doc,
            file_length: header.file_length,
            sha,
            fields: descriptors,
            spill_files: self.spill.files,
            spill_peak_bytes: self.spill.peak_bytes,
        })
    }
}

/// Writes the lists of a field. A list of at most 128 documents is read once. A longer one is read three times
/// (its length, its table, its steps), so no list is ever held in memory, however long.
fn write_lists<W: Write>(seq: &mut Seq, out: &mut Paged<W>) -> Result<()> {
    let mut number = [0u8; MAX_VARINT];
    let mut waiting = seq.next()?;
    while let Some(first) = waiting {
        let ord = first >> 32;
        let start = seq.at() - 1;
        let mut docs = [0u32; RUN as usize];
        docs[0] = first as u32;
        let mut count = 1u64;
        waiting = None;
        while let Some(pair) = seq.next()? {
            if pair >> 32 != ord {
                waiting = Some(pair);
                break;
            }
            if (count as usize) < docs.len() {
                docs[count as usize] = pair as u32;
            }
            count += 1;
        }
        if count <= u64::from(RUN) {
            let mut last = 0;
            for doc in &docs[..count as usize] {
                let n = put_varint(doc - last, &mut number);
                out.put(&number[..n])?;
                last = *doc;
            }
            continue;
        }
        let after = seq.at() - u64::from(waiting.is_some());
        let runs = count.div_ceil(u64::from(RUN));
        out.put(&(runs as u32).to_le_bytes())?;
        // The table: for each run its last document, the last document before it, the byte of its first step.
        seq.seek(start)?;
        let (mut last, mut at, mut row) = (0u32, 0u64, (0u32, 0u64));
        for i in 0..count {
            let Some(pair) = seq.next()? else { return out_of_order() };
            let doc = pair as u32;
            if i % u64::from(RUN) == 0 {
                row = (last, at);
            }
            at += varint_len(doc - last);
            last = doc;
            if (i + 1) % u64::from(RUN) == 0 || i + 1 == count {
                let mut bytes = [0u8; CHECKPOINT_LEN as usize];
                bytes[0..4].copy_from_slice(&doc.to_le_bytes());
                bytes[4..8].copy_from_slice(&row.0.to_le_bytes());
                bytes[8..16].copy_from_slice(&row.1.to_le_bytes());
                out.put(&bytes)?;
            }
        }
        // The steps.
        seq.seek(start)?;
        let mut last = 0;
        for _ in 0..count {
            let Some(pair) = seq.next()? else { return out_of_order() };
            let doc = pair as u32;
            let n = put_varint(doc - last, &mut number);
            out.put(&number[..n])?;
            last = doc;
        }
        debug_assert_eq!(seq.at(), after);
        waiting = seq.next()?;
    }
    Ok(())
}

/// Takes the pairs of one field, in any order, and sorts them.
pub struct FieldSorter<'b> {
    b: &'b mut Builder,
    field_id: u32,
    num_terms: u64,
    dict_sha: [u8; 32],
    /// The pairs that the buffer holds before it goes to a scratch file.
    cap: usize,
    buf: Vec<u64>,
    /// The runs on disk: `levels[n]` holds runs that are merges of `FAN_IN.pow(n)` buffers, fewer than `FAN_IN` of them.
    levels: Vec<Vec<Run>>,
}

impl FieldSorter<'_> {
    /// One id of one document: the ordinal of the id in the column's dictionary, and the document.
    pub fn push(&mut self, ord: u64, doc: u32) -> Result<()> {
        if ord >= self.num_terms {
            return Err(Error::Damaged(format!("field {}: the column gives ordinal {ord}, its dictionary has {} ids", self.field_id, self.num_terms)));
        }
        if doc >= self.b.max_doc {
            return Err(Error::Damaged(format!("field {}: the column gives document {doc}, the segment has {}", self.field_id, self.b.max_doc)));
        }
        if self.buf.len() >= self.cap {
            self.spill()?;
        }
        self.buf.push(ord << 32 | u64::from(doc));
        Ok(())
    }

    /// Sorts the buffer and writes it as a run; `FAN_IN` runs of one level become one run of the next.
    fn spill(&mut self) -> Result<()> {
        self.buf.sort_unstable();
        self.buf.dedup();
        let mut out = self.b.spill.create(self.b.io)?;
        for pair in &self.buf {
            out.put(*pair)?;
        }
        let mut run = out.finish(&mut self.b.spill)?;
        self.buf.clear();
        for level in 0.. {
            if self.levels.len() == level {
                self.levels.push(Vec::with_capacity(FAN_IN));
            }
            self.levels[level].push(run);
            if self.levels[level].len() < FAN_IN {
                break;
            }
            run = merge(&mut self.b.spill, &self.levels[level], self.b.io)?;
            self.levels[level].clear();
        }
        Ok(())
    }

    /// The last pair came: sorts what is left and plans the streams of the field.
    pub fn finish(mut self) -> Result<()> {
        let sorted = if self.levels.is_empty() {
            self.buf.sort_unstable();
            self.buf.dedup();
            Sorted::Mem(std::mem::take(&mut self.buf))
        } else {
            if !self.buf.is_empty() {
                self.spill()?;
            }
            self.buf = Vec::new();
            // The small runs first: the pairs of the large ones are read again as few times as can be.
            let mut runs: Vec<Run> = self.levels.drain(..).flatten().collect();
            while runs.len() > 1 {
                let take = runs.len().min(FAN_IN);
                let merged = merge(&mut self.b.spill, &runs[..take], self.b.io)?;
                runs.drain(..take);
                runs.push(merged);
            }
            Sorted::File(runs[0])
        };
        let d = self.plan(&sorted)?;
        self.b.fields.push(Done { d, sorted: Some(sorted) });
        Ok(())
    }

    /// One read of the sorted pairs: the mode, the widths and the lengths of the streams. A run on disk is checked
    /// against its checksum by this read.
    fn plan(&self, sorted: &Sorted) -> Result<Descriptor> {
        let id = self.field_id;
        let max_doc = self.b.max_doc;
        let mut d = Descriptor::absent(id);
        d.dict_sha = self.dict_sha;
        d.num_terms = self.num_terms;
        let (mut ids, mut pairs, mut most, mut lists, mut all_one) = (0u64, 0u64, 0u64, 0u64, true);
        let mut each = |group: Group| -> Result<()> {
            ids += 1;
            pairs += group.count;
            most = most.max(group.count);
            all_one &= group.count == 1;
            lists += list_len(group.count, group.steps);
            Ok(())
        };
        match sorted {
            Sorted::Mem(_) => {
                let mut seq = Seq::open(sorted, &self.b.spill, self.b.io)?;
                groups(|| seq.next(), &mut each)?;
            }
            Sorted::File(run) => {
                // Through the reader that checks the checksum of the run.
                let mut reader = RunReader::new(&self.b.spill, run, self.b.io)?;
                groups(|| reader.next(), &mut each)?;
            }
        }
        d.entry_count = pairs;
        if self.num_terms == 0 {
            // A column with no id: nothing to map.
            d.mode = MODE_EMPTY;
        } else if ids == self.num_terms && all_one {
            d.mode = MODE_UNIQUE;
            d.doc_width = doc_width(max_doc);
            d.a.len = packed_len(self.num_terms, d.doc_width).ok_or_else(|| Error::Limit(format!("field {id}: too many ids")))?;
        } else {
            d.mode = MODE_DUPLICATE;
            d.offset_width = bits(lists);
            d.count_width = bits(most);
            let too_many = || Error::Limit(format!("field {id}: too many ids"));
            d.a.len = packed_len(self.num_terms + 1, d.offset_width).ok_or_else(too_many)?;
            d.b.len = packed_len(self.num_terms, d.count_width).ok_or_else(too_many)?;
            d.c.len = lists;
        }
        Ok(d)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The door to a finished column file of Tantivy
// ---------------------------------------------------------------------------------------------------------------

/// The bytes of the dictionary of a string column, as they are in the column file: what `open_column_bytes` of
/// `tantivy-columnar` 0.27.0 gives to `Dictionary::from_bytes` (the last 4 bytes of a column are the length of its
/// dictionary, which is the first part). The caller compares the length with `Dictionary::num_bytes`.
pub fn dictionary_bytes(handle: &DynamicColumnHandle) -> Result<tantivy::directory::OwnedBytes> {
    let column = handle.file_slice().read_bytes()?;
    if column.len() < 4 {
        return Err(Error::Damaged("a string column of less than 4 bytes".into()));
    }
    let (body, length) = column.rsplit(4);
    let length = u32::from_le_bytes(length.as_slice().try_into().expect("4 bytes")) as usize;
    if length > body.len() {
        return Err(Error::Damaged("the dictionary of a string column ends after the column".into()));
    }
    Ok(body.split(length).0)
}

/// Builds the map of one segment from its FINISHED column file (`.fast`): for a new segment after its columns are
/// written, for a merged segment after the merge of the columns. `max_doc`: the documents of the segment, deleted
/// ones too. `fields`: the id and the column name of each id field, in the order of the ids. A field with no
/// string column in the segment gets an empty map.
pub fn build_from_fast<W: Write>(fast: FileSlice, max_doc: u32, fields: &[(u32, &str)], options: &Options, out: W) -> Result<Summary> {
    let columnar = ColumnarReader::open(fast)?;
    if columnar.num_docs() != max_doc {
        return Err(Error::Damaged(format!("the column file has {} documents, the segment {max_doc}", columnar.num_docs())));
    }
    let mut builder = Builder::new(max_doc, options)?;
    for &(field_id, name) in fields {
        let mut handles = columnar.read_columns(name)?;
        handles.retain(|handle| handle.column_type() == ColumnType::Str);
        let handle = match handles.as_slice() {
            [] => {
                builder.absent(field_id)?;
                continue;
            }
            [handle] => handle,
            more => return Err(Error::Damaged(format!("{} string columns with the name {name:?}", more.len()))),
        };
        let DynamicColumn::Str(column) = handle.open()? else {
            return Err(Error::Damaged(format!("the column {name:?} did not open as a string column")));
        };
        let dictionary = dictionary_bytes(handle)?;
        if dictionary.len() as u64 != column.dictionary().num_bytes().get_bytes() {
            return Err(Error::Damaged(format!("the dictionary of the column {name:?} is not where this build looks for it")));
        }
        let ords = column.ords();
        let mut sorter = builder.field(field_id, column.num_terms() as u64, Sha256::of(dictionary.as_slice()), u64::from(ords.values.num_vals()))?;
        for doc in 0..max_doc {
            for ord in ords.values_for_doc(doc) {
                sorter.push(ord, doc)?;
            }
        }
        sorter.finish()?;
    }
    builder.write(out)
}

/// Is this the map of this column file? The same number of documents, exactly these fields, and for each field the
/// hash of the dictionary of its column (a field with no column: the empty map, the hash all 0). For the check
/// after a build and for a tool: it reads and hashes every dictionary, so it is not for a query. A map that was
/// built from the column of ANOTHER segment fails here, also when both segments have as many documents.
pub fn check_columns<S: Source>(fast: FileSlice, fields: &[(u32, &str)], map: &IdMap<S>) -> Result<()> {
    let columnar = ColumnarReader::open(fast)?;
    let ids: Vec<u32> = fields.iter().map(|(id, _)| *id).collect();
    map.expect(columnar.num_docs(), &ids)?;
    for &(field_id, name) in fields {
        let d = map.field(field_id)?.descriptor();
        let mut handles = columnar.read_columns(name)?;
        handles.retain(|handle| handle.column_type() == ColumnType::Str);
        match handles.as_slice() {
            [] => {
                if d.mode != MODE_EMPTY || d.dict_sha != [0; 32] {
                    return Err(Error::Damaged(format!("field {field_id}: the segment has no column {name:?}, and its map is not the empty one")));
                }
            }
            [handle] => {
                let DynamicColumn::Str(column) = handle.open()? else {
                    return Err(Error::Damaged(format!("the column {name:?} did not open as a string column")));
                };
                if Sha256::of(dictionary_bytes(handle)?.as_slice()) != d.dict_sha || column.num_terms() as u64 != d.num_terms {
                    return Err(Error::Damaged(format!("field {field_id}: the map is not of the dictionary of the column {name:?}")));
                }
            }
            more => return Err(Error::Damaged(format!("{} string columns with the name {name:?}", more.len()))),
        }
    }
    Ok(())
}
