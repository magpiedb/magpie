//! The text of a stored span as a STREAM of its bytes, for the streaming scan (gate 6, step 4; scan_stream.rs): the
//! resolver of owners (owners.rs, docs/DESIGN-PIECES.md 5.1) with a byte bound. The bytes come in the order of the
//! text and in parts (a piece, or a part of a piece); the text is never held whole, and no piece is copied.
//!
//! The rules of a text are those of owners.rs, and the tests compare the two byte for byte (`tests/gate6_scan.rs`:
//! the count, the length and the sum of the texts that the reference scan puts together with owners.rs):
//! - a text with no pointer: every value of the field of its document, in order, then its end bytes;
//! - a text with a pointer: its recipe (`r_in`, `r_out`), walked from the RUNS of the column, never as a list of
//!   numbers. A number that the document owns (`p_in`, `p_out`: in either text) is a value of its own document; any
//!   other number is a piece of a live span of the same trace that starts in the same hour. No owner: an error that
//!   says the store is damaged, never a shorter text.
//!
//! WHAT IT HOLDS, all of it under the lease of the scan (`Workspace`), each part reserved BEFORE it is allocated:
//! - `Pool`: unpacked blocks of the document store. A block is unpacked by Tantivy's own reader (one reader for
//!   each block held, with a cache of one block), after its unpacked size was read from the file
//!   (store_stream.rs, `Blocks::decoded_len`) and reserved. A block that has no room is not held: the entries used
//!   longest ago go first, and when it still has no room, its document is read as a stream (`Far`), forward, with
//!   the window of the zstd frame and two small buffers.
//! - the list of the values of a document (`Near`): where every 32nd value of each text starts.
//! - the map of the own runs of one trace and hour (`Owners::Map`). It grows in steps, each reserved first; when a
//!   step has no room the map is thrown away and each owner is found by a walk of the columns of the trace
//!   (`Owners::Walk`): slower, the same answer.
//!
//! Not under the lease, because Tantivy allocates it and gives no number first: the handles of the columns of a
//! segment, the reader of a word list, the list of blocks of a store reader (`SkipIndex`), and the state of the
//! zstd library for one whole block. `tests/gate6_scan.rs` counts them with an allocator.

use std::rc::Rc;
use std::sync::Arc;

use tantivy::columnar::Column;
use tantivy::directory::OwnedBytes;
use tantivy::schema::IndexRecordOption;
use tantivy::store::StoreReader;
use tantivy::{Directory, DocId, DocSet, Searcher, TERMINATED};

use super::store_stream::{doc_start, value, Block, Blocks, Bytes, Head, Slice, Unpack};
use super::{ct, no_room, Lease, Workspace};
use crate::rollup::HOUR_MS;
use crate::span::{f, Fields};
use crate::{cut, Error, Result};

fn damaged(what: String) -> Error {
    Error::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("the store is damaged: {what}")))
}

const TEXTS: [&str; 2] = ["input", "output"];

/// The start of every so many values of a text is kept (`Near`).
const MARK_EVERY: usize = 32;
/// What one reader of the pool takes outside its block (the reader itself and its list of blocks): reserved as a
/// flat number, counted by the allocator test.
const READER_BYTES: usize = 4 << 10;
/// The bytes of unpacked blocks that the pool keeps for a later text: a block that takes the pool over this lets the
/// blocks used longest ago go first (owners.rs keeps 4 MiB of pieces for a call). Not a bound of what the pool
/// holds: a block in work stays whatever its size, and the workspace is the bound.
const POOL_BYTES: usize = 8 << 20;
/// What the read of one list of a packed index file can unpack outside the cache of the store (packed.rs: a block
/// of 16 KiB; a read over several blocks is put together once, as long as the list).
const PACKED_BLOCK: usize = crate::packed::BLOCK;
/// The most blocks in the pool, and the most documents of one block whose lists are kept.
const MOST_BLOCKS: usize = 64;
const MOST_DOCS: usize = 4;
/// The most segments whose columns and lists of blocks are kept open.
const MOST_SEGMENTS: usize = 8;
/// What the open columns and the list of blocks of one segment take: a flat number, counted by the allocator test.
const SEGMENT_BYTES: usize = 16 << 10;

/// The columns of pieces of one segment: the own runs and the recipes.
pub(crate) struct Cols {
    p: [Column<u64>; 2],
    r: [Column<u64>; 2],
}

impl Cols {
    fn pointed(&self, doc: DocId, which: usize) -> bool {
        self.r[which].values_for_doc(doc).next().is_some() && !self.r[which].values_for_doc(doc).eq(self.p[which].values_for_doc(doc))
    }
}

/// One own run of a live span of a trace and hour (owners.rs `Run`): the numbers `first .. first + count` are the
/// own pieces `base ..` of its text `which`.
#[derive(Clone, Copy, Debug)]
struct Run {
    first: u64,
    count: u64,
    seg: u32,
    doc: DocId,
    which: u8,
    base: u32,
}

/// A list that grows in steps, each step reserved from the lease before it is allocated (the old list is still
/// there then: both are counted).
struct Grown<T> {
    list: Vec<T>,
    lease: Lease,
}

impl<T: Copy> Grown<T> {
    fn new(ws: &Arc<Workspace>) -> Grown<T> {
        Grown { list: Vec::new(), lease: Lease::none(ws) }
    }

    /// False: the next step has no room (the list is as it was).
    fn push(&mut self, v: T) -> bool {
        if self.list.len() == self.list.capacity() {
            let (old, size) = (self.list.capacity(), std::mem::size_of::<T>());
            let new = (old * 2).max(16);
            if !self.lease.grow(new * size) {
                return false;
            }
            let mut next = Vec::with_capacity(new);
            next.extend_from_slice(&self.list);
            self.list = next;
            self.lease.shrink(old * size);
        }
        self.list.push(v);
        true
    }
}

/// Where a value of a document starts, and how many values the document has from there on.
#[derive(Clone, Copy)]
struct Mark {
    at: u32,
    left: u32,
}

/// The values of one text of a document that is in a block of the pool.
struct NearText {
    /// The values that are not empty: the own pieces.
    count: usize,
    /// The start of the values 0, 32, 64, ..
    marks: Grown<Mark>,
    /// The place after the value that was read last: (the number of the next value, where it starts).
    next: Option<(usize, Mark)>,
    /// The first value of the field, empty or not.
    first: Option<Mark>,
}

/// A document in a block that the pool holds: its bytes (a part of the block, not a copy) and where its texts are.
pub(crate) struct Near {
    bytes: OwnedBytes,
    fields: [u32; 2],
    texts: [NearText; 2],
    ends: [Option<(u32, u32)>; 2],
    trace: (u32, u32),
    started_at: i64,
}

/// The fields of a document that the resolver reads.
#[derive(Clone, Copy)]
struct Ids {
    texts: [u32; 2],
    ends: [u32; 2],
    trace: u32,
    started_at: u32,
    /// The texts come before these two (`Fields::to_doc`): the read stops there.
    stop: [u32; 2],
}

impl Ids {
    fn new(fs: &Fields) -> Ids {
        Ids {
            texts: [fs.input.field_id(), fs.output.field_id()],
            ends: [fs.r_end[0].field_id(), fs.r_end[1].field_id()],
            trace: fs.trace_id.field_id(),
            started_at: fs.started_at.field_id(),
            stop: [fs.attributes.field_id(), fs.events.field_id()],
        }
    }
}

impl Near {
    fn new(bytes: OwnedBytes, ids: &Ids, ws: &Arc<Workspace>) -> Result<Near> {
        let text = || NearText { count: 0, marks: Grown::new(ws), next: None, first: None };
        let mut out = Near { bytes, fields: ids.texts, texts: [text(), text()], ends: [None; 2], trace: (0, 0), started_at: 0 };
        let all = out.bytes.clone();
        let mut b = Slice { bytes: all.as_slice(), at: 0 };
        let mut left = doc_start(&mut b)?;
        let mut seen_trace = false;
        while left > 0 {
            let mark = Mark { at: b.at as u32, left: left as u32 };
            let (field, head) = value(&mut b)?;
            left -= 1;
            if ids.stop.contains(&field) {
                break;
            }
            match head {
                Head::Text(len) => {
                    let at = b.at as u32;
                    b.skip(len)?;
                    if let Some(w) = ids.texts.iter().position(|t| *t == field) {
                        let t = &mut out.texts[w];
                        t.first.get_or_insert(mark);
                        if len > 0 {
                            if t.count % MARK_EVERY == 0 && !t.marks.push(mark) {
                                return Err(no_room("the list of the values of a document", std::mem::size_of::<Mark>() * t.marks.list.len().max(16) * 2, ws));
                            }
                            t.count += 1;
                        }
                    } else if let Some(w) = ids.ends.iter().position(|e| *e == field) {
                        out.ends[w].get_or_insert((at, len as u32));
                    } else if field == ids.trace && !seen_trace {
                        (out.trace, seen_trace) = ((at, len as u32), true);
                    }
                }
                Head::I64(v) if field == ids.started_at => out.started_at = v,
                _ => {}
            }
        }
        Ok(out)
    }

    fn trace(&self) -> &[u8] {
        &self.bytes.as_slice()[self.trace.0 as usize..(self.trace.0 + self.trace.1) as usize]
    }

    /// The value `idx` (of those that are not empty) of text `which`.
    fn value(&mut self, which: usize, idx: usize, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<bool> {
        let (field, t) = (self.fields[which], &mut self.texts[which]);
        if idx >= t.count {
            return Ok(false);
        }
        let (mut at, mark) = match t.next {
            Some((n, m)) if n <= idx && idx - n < MARK_EVERY => (n, m),
            _ => (idx - idx % MARK_EVERY, t.marks.list[idx / MARK_EVERY]),
        };
        let all = self.bytes.as_slice();
        let (mut b, mut left) = (Slice { bytes: all, at: mark.at as usize }, u64::from(mark.left));
        while left > 0 {
            let (got, head) = value(&mut b)?;
            left -= 1;
            let Head::Text(len) = head else { continue };
            if got != field || len == 0 {
                b.skip(len)?;
                continue;
            }
            if at < idx {
                b.skip(len)?;
                at += 1;
                continue;
            }
            b.feed(len, sink)?;
            t.next = Some((idx + 1, Mark { at: b.at as u32, left: left as u32 }));
            return Ok(true);
        }
        Ok(false)
    }

    /// Every value of text `which`, in order.
    fn all(&mut self, which: usize, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let Some(first) = self.texts[which].first else { return Ok(()) };
        let all = self.bytes.as_slice();
        let (mut b, mut left) = (Slice { bytes: all, at: first.at as usize }, u64::from(first.left));
        while left > 0 {
            let (got, head) = value(&mut b)?;
            left -= 1;
            match head {
                Head::Text(len) if got == self.fields[which] => b.feed(len, sink)?,
                Head::Text(len) => b.skip(len)?,
                _ => {}
            }
        }
        Ok(())
    }

    fn end(&self, which: usize, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        match self.ends[which] {
            Some((at, len)) => sink(&self.bytes.as_slice()[at as usize..(at + len) as usize]),
            None => Ok(()),
        }
    }
}

/// A document in a block that has no room in the pool: read as a stream from the start of its block, forward. A
/// value that is before the place of the stream starts the stream again.
pub(crate) struct Far {
    ws: Arc<Workspace>,
    blocks: Rc<Blocks>,
    block: Block,
    /// The place of the document in its block.
    at: u32,
    ids: Ids,
    counts: [usize; 2],
    ends: [Vec<u8>; 2],
    trace: Vec<u8>,
    started_at: i64,
    /// The stream in work: the values left in the document, and the values of each text that it has passed.
    stream: Option<(Unpack, u64, [usize; 2])>,
    /// What `trace` and `ends` hold.
    _lease: Lease,
}

impl Far {
    /// A stream at the first value of the document.
    fn start(&self) -> Result<(Unpack, u64, [usize; 2])> {
        self.ws.count(ct::STREAM_STARTS, 1);
        let mut u = Unpack::open(&self.blocks, &self.block, &self.ws)?;
        for _ in 0..self.at {
            let n = doc_start(&mut u)?;
            for _ in 0..n {
                if let (_, Head::Text(len)) = value(&mut u)? {
                    u.skip(len)?;
                }
            }
        }
        let left = doc_start(&mut u)?;
        Ok((u, left, [0; 2]))
    }

    /// One pass over the document: the counts of its texts, its trace and start, its end bytes.
    fn new(blocks: Rc<Blocks>, block: Block, doc: DocId, ids: &Ids, ws: &Arc<Workspace>) -> Result<Far> {
        let at = doc - block.docs.start;
        let mut far = Far { ws: ws.clone(), blocks, block, at, ids: *ids, counts: [0; 2], ends: [Vec::new(), Vec::new()], trace: Vec::new(), started_at: 0, stream: None, _lease: Lease::none(ws) };
        let (mut u, mut left, _) = far.start()?;
        let (mut seen_trace, mut seen_end) = (false, [false; 2]);
        while left > 0 {
            let (field, head) = value(&mut u)?;
            left -= 1;
            if ids.stop.contains(&field) {
                break;
            }
            match head {
                Head::Text(len) => {
                    let keep = match (ids.ends.iter().position(|e| *e == field), field == ids.trace) {
                        (Some(w), _) if !std::mem::replace(&mut seen_end[w], true) => Some(&mut far.ends[w]),
                        (None, true) if !std::mem::replace(&mut seen_trace, true) => Some(&mut far.trace),
                        _ => None,
                    };
                    match keep {
                        Some(to) => {
                            // A value kept whole: the id of the trace, the end bytes (256 at most from the writer).
                            let n = usize::try_from(len).unwrap_or(usize::MAX);
                            if !far._lease.grow(n) {
                                return Err(no_room("the end bytes or the trace id of a document read as a stream", n, ws));
                            }
                            to.reserve_exact(n);
                            u.feed(len, &mut |part| {
                                to.extend_from_slice(part);
                                Ok(())
                            })?;
                        }
                        None => {
                            u.skip(len)?;
                            if let (Some(w), true) = (ids.texts.iter().position(|t| *t == field), len > 0) {
                                far.counts[w] += 1;
                            }
                        }
                    }
                }
                Head::I64(v) if field == ids.started_at => far.started_at = v,
                _ => {}
            }
        }
        Ok(far)
    }

    /// The value `idx` (of those that are not empty) of text `which`; with `all`, every value of the text from the
    /// start (the empty ones give nothing).
    /// A stream that failed is thrown away: the next read starts a new one.
    fn read(&mut self, which: usize, idx: usize, all: bool, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<bool> {
        let out = self.read_on(which, idx, all, sink);
        if out.is_err() {
            self.stream = None;
        }
        out
    }

    fn read_on(&mut self, which: usize, idx: usize, all: bool, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<bool> {
        if !all && idx >= self.counts[which] {
            return Ok(false);
        }
        if all || self.stream.as_ref().is_none_or(|(_, _, passed)| passed[which] > idx) {
            self.stream = None; // the old stream gives back its window before the new one takes one
            self.stream = Some(self.start()?);
        }
        let (u, left, passed) = self.stream.as_mut().expect("made above");
        while *left > 0 {
            let (field, head) = value(u)?;
            *left -= 1;
            let Head::Text(len) = head else { continue };
            match self.ids.texts.iter().position(|t| *t == field) {
                Some(w) if len > 0 => {
                    passed[w] += 1;
                    if w == which && (all || passed[w] == idx + 1) {
                        u.feed(len, sink)?;
                        if !all {
                            return Ok(true);
                        }
                    } else {
                        u.skip(len)?;
                    }
                }
                _ => u.skip(len)?,
            }
        }
        Ok(all)
    }
}

/// The document of a span: in a block of the pool, or read as a stream.
enum Doc {
    Near(Near),
    Far(Far),
}

impl Doc {
    fn count(&self, which: usize) -> usize {
        match self {
            Doc::Near(d) => d.texts[which].count,
            Doc::Far(d) => d.counts[which],
        }
    }
    fn trace(&self) -> &[u8] {
        match self {
            Doc::Near(d) => d.trace(),
            Doc::Far(d) => &d.trace,
        }
    }
    fn started_at(&self) -> i64 {
        match self {
            Doc::Near(d) => d.started_at,
            Doc::Far(d) => d.started_at,
        }
    }
    fn value(&mut self, which: usize, idx: usize, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<bool> {
        match self {
            Doc::Near(d) => d.value(which, idx, sink),
            Doc::Far(d) => d.read(which, idx, false, sink),
        }
    }
    fn all(&mut self, which: usize, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        match self {
            Doc::Near(d) => d.all(which, sink),
            Doc::Far(d) => d.read(which, 0, true, sink).map(drop),
        }
    }
    fn end(&self, which: usize, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        match self {
            Doc::Near(d) => d.end(which, sink),
            Doc::Far(d) => sink(&d.ends[which]),
        }
    }
}

/// One unpacked block that the pool holds: Tantivy's reader with its cache of one block, and the documents of the
/// block whose lists are made.
struct Held {
    seg: u32,
    start: usize,
    /// The unpacked bytes of the block.
    bytes: usize,
    reader: StoreReader,
    used: u64,
    /// A document of the block is in work as the document of the text: the block stays.
    pinned: bool,
    docs: Vec<(DocId, u64, Near)>,
    _lease: Lease,
}

/// What one segment has open: its columns of pieces (None: it has none) and the list of the blocks of its store.
struct Seg {
    ord: u32,
    cols: Option<Rc<Cols>>,
    blocks: Rc<Blocks>,
    used: u64,
    _lease: Lease,
}

/// The owners of the pieces of one trace and hour.
enum Owners {
    /// Every own run, in the order of the numbers.
    Map(Grown<Run>),
    /// No room for the map: each owner is found by a walk of the columns. The run found last.
    Walk(Option<Run>),
}

/// The resolver of the texts of one scan in work. See the module doc.
pub(crate) struct Resolver<'a> {
    fs: Fields,
    ids: Ids,
    searcher: &'a Searcher,
    ws: Arc<Workspace>,
    segs: Vec<Seg>,
    pool: Vec<Held>,
    tick: u64,
    /// The trace and hour of `owners`.
    of: Option<(Vec<u8>, i64, Lease)>,
    owners: Owners,
    /// The owner that is read as a stream.
    far: Option<((u32, DocId), Far)>,
}

/// An error of a reservation that had no room (`no_room`).
pub(crate) fn is_no_room(e: &Error) -> bool {
    matches!(e, Error::Io(e) if e.kind() == std::io::ErrorKind::OutOfMemory)
}

impl<'a> Resolver<'a> {
    pub(crate) fn new(fs: Fields, searcher: &'a Searcher, ws: &Arc<Workspace>) -> Resolver<'a> {
        Resolver { fs, ids: Ids::new(&fs), searcher, ws: ws.clone(), segs: Vec::new(), pool: Vec::new(), tick: 0, of: None, owners: Owners::Walk(None), far: None }
    }

    /// The place of a segment among the segments of the searcher.
    pub(crate) fn ord(&self, id: tantivy::index::SegmentId) -> Result<u32> {
        self.searcher.segment_readers().iter().position(|s| s.segment_id() == id).map(|i| i as u32).ok_or_else(|| damaged("a segment of the query is not in its searcher".into()))
    }

    /// Lets the block of the pool that was used longest ago go (never one that a text in work holds). False: no
    /// block can go. The pool is what gives room: every other reservation of the scan that is refused asks here
    /// first (`with_room`, and the matches of a segment in scan_stream.rs).
    pub(crate) fn drop_one(&mut self) -> bool {
        match (0..self.pool.len()).filter(|i| !self.pool[*i].pinned).min_by_key(|i| self.pool[*i].used) {
            Some(oldest) => {
                self.pool.remove(oldest);
                self.ws.count(ct::BLOCKS_DROPPED, 1);
                true
            }
            None => false,
        }
    }

    /// Runs `call` again while it fails for room and a block of the pool can go. `call` must leave nothing behind
    /// when it fails for room: a reservation is refused before its buffer is made, and a stream asks for its
    /// buffers and its window before it gives a byte.
    fn with_room<T>(&mut self, mut call: impl FnMut(&mut Self) -> Result<T>) -> Result<T> {
        loop {
            match call(self) {
                Err(e) if is_no_room(&e) && self.drop_one() => continue,
                out => return out,
            }
        }
    }

    fn lease(&mut self, bytes: usize, what: &str) -> Result<Lease> {
        self.with_room(|r| r.ws.lease(bytes).ok_or_else(|| no_room(what, bytes, &r.ws)))
    }

    fn seg(&mut self, ord: u32) -> Result<usize> {
        self.tick += 1;
        if let Some(i) = self.segs.iter().position(|s| s.ord == ord) {
            self.segs[i].used = self.tick;
            return Ok(i);
        }
        if self.segs.len() >= MOST_SEGMENTS {
            let oldest = (0..self.segs.len()).min_by_key(|i| self.segs[*i].used).expect("not empty");
            self.segs.swap_remove(oldest);
        }
        let lease = self.lease(SEGMENT_BYTES, "the columns of a segment")?;
        let reader = &self.searcher.segment_readers()[ord as usize];
        let ff = reader.fast_fields();
        let col = |i: usize| ff.u64(f::PIECE_COLUMNS[i]);
        let (p, r) = ([col(0)?, col(1)?], [col(4)?, col(5)?]);
        let cols = (p.iter().chain(&r).any(|c| c.values.num_vals() > 0)).then(|| Rc::new(Cols { p, r }));
        let path = format!("{}.store", reader.segment_id().uuid_string());
        let file = self.searcher.index().directory().open_read(std::path::Path::new(&path)).map_err(|e| Error::Io(std::io::Error::other(format!("the document store of a segment: {e}"))))?;
        self.segs.push(Seg { ord, cols, blocks: Rc::new(Blocks::open(&file)?), used: self.tick, _lease: lease });
        Ok(self.segs.len() - 1)
    }

    /// The place in the pool of the block that starts at `start` in the store of segment `ord`.
    fn find(&self, ord: u32, start: usize) -> Option<usize> {
        self.pool.iter().position(|h| h.seg == ord && h.start == start)
    }

    /// The block of a document in the pool: its place there (until a block is dropped: `find`). None: the block has
    /// no room, also with every other block gone (but those in work).
    fn held(&mut self, ord: u32, block: &Block, size: usize) -> Result<Option<usize>> {
        self.tick += 1;
        if let Some(i) = self.find(ord, block.bytes.start) {
            self.pool[i].used = self.tick;
            self.ws.count(ct::BLOCK_HITS, 1);
            return Ok(Some(i));
        }
        let need = size.saturating_add(READER_BYTES);
        // The pool keeps `POOL_BYTES` for later texts, no more: the oldest blocks go before this one comes.
        while self.pool.iter().map(|h| h.bytes).sum::<usize>().saturating_add(size) > POOL_BYTES && self.drop_one() {}
        let lease = loop {
            if self.pool.len() < MOST_BLOCKS {
                if let Some(l) = self.ws.lease(need) {
                    break l;
                }
            }
            if !self.drop_one() {
                return Ok(None);
            }
        };
        self.ws.count(ct::BLOCKS_UNPACKED, 1);
        self.ws.count(ct::BYTES_UNPACKED, size);
        let reader = self.searcher.segment_readers()[ord as usize].get_store_reader(1)?;
        self.pool.push(Held { seg: ord, start: block.bytes.start, bytes: size, reader, used: self.tick, pinned: false, docs: Vec::new(), _lease: lease });
        Ok(Some(self.pool.len() - 1))
    }

    /// The document of a text in work: its block is pinned in the pool, or it is read as a stream.
    fn open(&mut self, ord: u32, doc: DocId) -> Result<Doc> {
        let s = self.seg(ord)?;
        let blocks = self.segs[s].blocks.clone();
        let block = blocks.seek(doc)?.ok_or_else(|| damaged(format!("its document store has no document {doc}")))?;
        let size = blocks.decoded_len(&block)?;
        match self.held(ord, &block, size)? {
            Some(i) => {
                self.pool[i].pinned = true;
                let bytes = self.pool[i].reader.get_document_bytes(doc)?;
                Ok(Doc::Near(self.with_room(|r| Near::new(bytes.clone(), &r.ids, &r.ws))?))
            }
            None => {
                self.ws.count(ct::FAR_DOCS, 1);
                Ok(Doc::Far(self.with_room(|r| Far::new(blocks.clone(), block.clone(), doc, &r.ids, &r.ws))?))
            }
        }
    }

    /// The pieces `from .. from + n` (of those that are not empty) of text `which` of an owner.
    fn owner_values(&mut self, run: Run, from: usize, n: usize, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let gone = |place: usize, has: usize| damaged(format!("an owner has {has} pieces in its {} and a recipe asks for its piece {place}", TEXTS[run.which as usize]));
        let which = run.which as usize;
        if self.far.as_ref().is_none_or(|(key, _)| *key != (run.seg, run.doc)) {
            self.far = None; // a stream gives back its window before a block or another stream takes room
            let s = self.seg(run.seg)?;
            let blocks = self.segs[s].blocks.clone();
            let block = blocks.seek(run.doc)?.ok_or_else(|| damaged(format!("its document store has no document {}", run.doc)))?;
            let size = blocks.decoded_len(&block)?;
            if let Some(i) = self.held(run.seg, &block, size)? {
                if !self.pool[i].docs.iter().any(|d| d.0 == run.doc) {
                    // The list of the values of this owner. Its block stays while the list is made (a block that
                    // goes for the room of the list moves the others: the place is looked up again).
                    self.ws.count(ct::OWNER_DOCS, 1);
                    let bytes = self.pool[i].reader.get_document_bytes(run.doc)?;
                    let was = std::mem::replace(&mut self.pool[i].pinned, true);
                    let near = self.with_room(|r| Near::new(bytes.clone(), &r.ids, &r.ws));
                    let i = self.find(run.seg, block.bytes.start).expect("a pinned block stays in the pool");
                    self.pool[i].pinned = was;
                    let (near, tick, held) = (near?, self.tick, &mut self.pool[i]);
                    if held.docs.len() >= MOST_DOCS {
                        let oldest = (0..held.docs.len()).min_by_key(|i| held.docs[*i].1).expect("not empty");
                        held.docs.swap_remove(oldest);
                    }
                    held.docs.push((run.doc, tick, near));
                }
                let i = self.find(run.seg, block.bytes.start).expect("the block is in the pool");
                self.tick += 1;
                let (tick, held) = (self.tick, &mut self.pool[i]);
                let at = held.docs.iter().position(|d| d.0 == run.doc).expect("listed above");
                held.docs[at].1 = tick;
                let near = &mut held.docs[at].2;
                for place in from..from + n {
                    if !near.value(which, place, sink)? {
                        return Err(gone(place, near.texts[which].count));
                    }
                }
                return Ok(());
            }
            self.ws.count(ct::FAR_DOCS, 1);
            let far = self.with_room(|r| Far::new(blocks.clone(), block.clone(), run.doc, &r.ids, &r.ws))?;
            self.far = Some(((run.seg, run.doc), far));
        }
        for place in from..from + n {
            let mut far = self.far.take().expect("made above");
            let got = self.with_room(|_| far.1.read(which, place, false, &mut *sink));
            let has = far.1.counts[which];
            self.far = Some(far);
            if !got? {
                return Err(gone(place, has));
            }
        }
        Ok(())
    }

    /// Every own run of the live spans of a trace that start in an hour, in the order of the segments and their
    /// documents (owners.rs `Texts::map`). False: `each` said stop.
    fn runs(&self, trace: &[u8], hour: i64, mut each: impl FnMut(Run) -> bool) -> Result<bool> {
        let (from, to) = (hour.checked_mul(HOUR_MS), hour.checked_add(1).and_then(|h| h.checked_mul(HOUR_MS)));
        let mut visits = 0;
        for (i, seg) in self.searcher.segment_readers().iter().enumerate() {
            let ff = seg.fast_fields();
            let time = ff.i64(f::STARTED_AT)?;
            if time.values.num_vals() == 0 || from.is_some_and(|from| time.max_value() < from) || to.is_some_and(|to| time.min_value() >= to) {
                continue;
            }
            let inv = seg.inverted_index(self.fs.trace_id)?;
            let Some(info) = inv.terms().get(trace)? else { continue };
            let p = [ff.u64(f::PIECE_COLUMNS[0])?, ff.u64(f::PIECE_COLUMNS[1])?];
            // The list of the spans of the trace is in a packed file (schema 14): its read unpacks a block, or puts
            // the bytes of a list over several blocks together once. Reserved before the read, for as long as the
            // list is walked.
            let bytes = info.postings_range.len().saturating_add(PACKED_BLOCK);
            let _list = self.ws.lease(bytes).ok_or_else(|| no_room("the list of the spans of a trace", bytes, &self.ws))?;
            let mut list = inv.read_postings_from_terminfo(&info, IndexRecordOption::Basic)?;
            let mut doc = list.doc();
            while doc != TERMINATED {
                // A dead document is no owner (owners.rs).
                if !seg.is_deleted(doc) && time.first(doc).is_some_and(|t| t.div_euclid(HOUR_MS) == hour) {
                    visits += 1;
                    for (which, column) in p.iter().enumerate() {
                        let mut base = 0u32;
                        for v in column.values_for_doc(doc) {
                            let r = cut::run_of(v);
                            if !each(Run { first: r.start, count: r.end - r.start, seg: i as u32, doc, which: which as u8, base }) {
                                self.ws.count(ct::COLUMN_VISITS, visits);
                                return Ok(false);
                            }
                            base += (r.end - r.start) as u32;
                        }
                    }
                }
                doc = list.advance();
            }
        }
        self.ws.count(ct::COLUMN_VISITS, visits);
        Ok(true)
    }

    /// The owner of the piece `n` of a trace and hour: the run with the largest start at or under `n` (owners.rs
    /// `build`: `partition_point`), when it holds `n`.
    fn owner(&mut self, trace: &[u8], hour: i64, n: u64) -> Result<Option<Run>> {
        if self.of.as_ref().is_none_or(|(t, h, _)| t != trace || *h != hour) {
            // Another trace or hour: the old map goes first, then the new one is made, in steps.
            self.of = None;
            self.owners = Owners::Walk(None);
            let lease = self.lease(trace.len(), "the id of a trace")?;
            self.of = Some((trace.to_vec(), hour, lease));
            // With no room for a step: once more with every block of the pool gone (but those in work). Still no
            // room: no map, and a walk of the columns for each owner.
            let mut made = None;
            for again in [false, true] {
                if again && !self.drop_one() {
                    break;
                }
                while again && self.drop_one() {}
                let mut map = Grown::new(&self.ws);
                match self.runs(trace, hour, |run| map.push(run)) {
                    Ok(true) => {
                        made = Some(map);
                        break;
                    }
                    Ok(false) => {}
                    // No room to read a list: once more with the blocks gone; then the walk below says so.
                    Err(e) if is_no_room(&e) => {}
                    Err(e) => return Err(e),
                }
            }
            self.ws.count(if made.is_some() { ct::MAPS } else { ct::MAPS_REFUSED }, 1);
            if let Some(mut map) = made {
                map.list.sort_unstable_by_key(|r| r.first);
                self.owners = Owners::Map(map);
            }
        }
        let last = match &self.owners {
            Owners::Map(map) => {
                let at = map.list.partition_point(|run| run.first <= n);
                return Ok(at.checked_sub(1).map(|a| map.list[a]).filter(|run| n < run.first + run.count));
            }
            Owners::Walk(last) => *last,
        };
        if let Some(run) = last.filter(|run| run.first <= n && n < run.first + run.count) {
            return Ok(Some(run));
        }
        self.ws.count(ct::WALKS, 1);
        let mut best: Option<Run> = None;
        self.with_room(|r| {
            best = None;
            r.runs(trace, hour, |run| {
                if run.first <= n && best.is_none_or(|b| b.first < run.first) {
                    best = Some(run);
                }
                true
            })
        })?;
        let found = best.filter(|run| n < run.first + run.count);
        self.owners = Owners::Walk(found);
        Ok(found)
    }

    /// The whole text `which` of the document `doc` of segment `ord` (its place in the searcher), as its bytes in
    /// order. An error leaves nothing pinned.
    pub(crate) fn text(&mut self, ord: u32, doc: DocId, which: usize, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let out = self.text_inner(ord, doc, which, sink);
        self.pool.iter_mut().for_each(|h| h.pinned = false);
        out
    }

    fn text_inner(&mut self, ord: u32, doc: DocId, which: usize, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let s = self.seg(ord)?;
        let cols = self.segs[s].cols.clone();
        let mut own = self.open(ord, doc)?;
        let Some(cols) = cols.filter(|c| c.pointed(doc, which)) else {
            // No pointer: the values of the document, then the end bytes (`Fields::text`).
            self.with_room(|_| own.all(which, &mut *sink))?;
            return own.end(which, sink);
        };
        let span = || format!("document {doc} of segment {ord}");
        // The own runs of the document, of both texts: (first, count, text, the place of its first piece).
        let mut mine: Grown<(u64, u64, u8, u32)> = Grown::new(&self.ws);
        for w in 0..2 {
            let mut base = 0u32;
            for v in cols.p[w].values_for_doc(doc) {
                let r = cut::run_of(v);
                while !mine.push((r.start, r.end - r.start, w as u8, base)) {
                    if !self.drop_one() {
                        return Err(no_room("the own runs of a document", 0, &self.ws));
                    }
                }
                base += (r.end - r.start) as u32;
            }
            // owners.rs `build`: a text with a recipe and a value but no own piece is damaged; so is a text whose
            // values are not its own pieces.
            if base == 0 {
                if w == which && own.count(w) > 0 {
                    return Err(damaged(format!("{}: its {} has a recipe and no own piece, and {} values", span(), TEXTS[w], own.count(w))));
                }
                continue;
            }
            if base as usize != own.count(w) {
                return Err(damaged(format!("{} owns {base} pieces of its {} and has {} values", span(), TEXTS[w], own.count(w))));
            }
        }
        let hour = own.started_at().div_euclid(HOUR_MS);
        for v in cols.r[which].values_for_doc(doc) {
            let run = cut::run_of(v);
            let mut n = run.start;
            while n < run.end {
                self.ws.count(ct::PIECES, 1);
                if let Some(&(first, _, w, base)) = mine.list.iter().find(|m| m.0 <= n && n < m.0 + m.1) {
                    let place = (u64::from(base) + (n - first)) as usize;
                    if !self.with_room(|_| own.value(w as usize, place, &mut *sink))? {
                        return Err(damaged(format!("{} has no value for its own piece {n}", span())));
                    }
                    n += 1;
                    continue;
                }
                let lost = || damaged(format!("piece {n} of the {} of {} has no live owner in its trace and hour", TEXTS[which], span()));
                let owner = self.owner(own.trace(), hour, n)?.ok_or_else(lost)?;
                // The pieces of this recipe run that follow each other in this owner run, up to the next number
                // that the document itself owns.
                let mut upto = run.end.min(owner.first + owner.count);
                for m in &mine.list {
                    if m.0 > n {
                        upto = upto.min(m.0);
                    }
                }
                self.ws.count(ct::POINTERS, (upto - n) as usize);
                self.ws.count(ct::PIECES, (upto - n) as usize - 1);
                self.owner_values(owner, (u64::from(owner.base) + (n - owner.first)) as usize, (upto - n) as usize, sink)?;
                n = upto;
            }
        }
        own.end(which, sink)
    }
}
