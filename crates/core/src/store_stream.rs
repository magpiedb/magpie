//! A bounded reader of the document store of one segment (gate 6, step 4; `~/magpie-work-notes` gate 6 design 2.4
//! point 6). A PROTOTYPE OF AN EXTENSION OF THE PINNED READER: it reads the file format of Tantivy 0.27.0
//! (`src/store/` and `src/schema/document/` of that version, pinned in the root `Cargo.toml`) and nothing here
//! writes a file. When the pin moves, this file is read again against the new source, and its tests run.
//!
//! WHY. `StoreReader::get_document_bytes` of the pinned version unpacks the WHOLE block of a document into one
//! buffer before it gives a byte of it (`reader.rs`, `read_block`), and its public API gives no size before that. A
//! block is closed by the first document that takes it over the block size (`writer.rs`, `check_flush_block`), so a
//! block is as large as its last document: a span with a text of 30 MB is in a block of 30 MB or more. A scan with a
//! byte budget cannot call that with no look first.
//!
//! WHAT IS HERE, three parts:
//! 1. `Blocks`: the footer and the index of blocks (the "skip index") of a store file, read from the file as the
//!    pinned reader reads them (`footer.rs`, `index/skip_index.rs`, `index/block.rs`). `Blocks::seek` gives the
//!    block of a document, and `Blocks::decoded_len` gives the bytes that block has when it is unpacked, BEFORE a
//!    byte of it is unpacked: Tantivy writes that number in front of every packed block (`compression_zstd_block.rs`
//!    `compress`, `compression_lz4_block.rs`: "the uncompressed size as a little endian u32"), and its own reader
//!    sizes its buffer with it and fails when the block unpacks to another size. So the caller reserves the bytes
//!    first, and then asks Tantivy's reader for the document (owner_stream.rs, `Pool`).
//! 2. The stored form of a document (`Walk`): the values of a document one after the other, with no value copied.
//!    One copy of the rules for a slice of bytes and for a stream.
//! 3. `Unpack`: a block that is LARGER than the room is unpacked as a stream: zstd with a window (the stream API of
//!    the zstd library that Tantivy already links), or the plain bytes of a store with no compression. What it holds
//!    does not grow with the block: one window of the zstd frame, one buffer of packed bytes and one of unpacked
//!    bytes, all taken from the lease of the scan BEFORE they are allocated (the allocator given to zstd is
//!    `Mem`). A document in such a block is reached from the start of the block, forward only.
//!
//! THE ZSTD LIBRARY. The five functions of the C library that the stream needs are declared here by name
//! (`mod ffi`). The library is the one that the crate's own dependency `zstd` links (Cargo.toml: since store number
//! 14, for packed.rs; before that only Tantivy's feature `zstd-compression` linked it). Four of the five are also in
//! the bindings of that crate (`zstd::zstd_safe::zstd_sys`); `ZSTD_createDCtx_advanced`, which gives the stream the
//! allocator that takes every byte from the lease, is in those bindings only with their feature `experimental`,
//! which the build does not ask for. So the declarations stay here, next to the one place that calls them.
//!
//! NOT HERE: a stream for LZ4 blocks (a store with `Compression::Lz4`). Such a block that is larger than the room is
//! refused with an error that names the limit; it is never a wrong answer.

use std::io;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;

use tantivy::directory::{FileSlice, OwnedBytes};
use tantivy::{DocId, HasLen};

use super::{no_room, Lease, Workspace};
use crate::{Error, Result};

fn bad(what: impl Into<String>) -> Error {
    Error::Io(io::Error::new(io::ErrorKind::InvalidData, format!("the store is damaged: its document store {}", what.into())))
}

/// How the blocks of a store file are packed: the byte of the footer (`Decompressor::from_id`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Packed {
    Plain,
    Lz4,
    Zstd,
}

/// One block: its documents, and its bytes in the file (packed).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Block {
    pub docs: Range<DocId>,
    pub bytes: Range<usize>,
}

/// The footer of a store file: 28 bytes (`footer.rs`: the version, where the index of blocks starts, the packer,
/// 15 bytes not used).
const FOOTER: usize = 28;

/// A number as Tantivy writes it (`common::VInt`): 7 bits a byte, the low ones first, the last byte has bit 7.
fn vint(data: &mut &[u8]) -> Result<u64> {
    let (mut out, mut shift) = (0u64, 0u32);
    loop {
        let (&b, rest) = data.split_first().ok_or_else(|| bad("ends inside a number"))?;
        *data = rest;
        if shift > 63 {
            return Err(bad("has a number of more than 64 bits"));
        }
        out |= u64::from(b & 127) << shift;
        if b >= 128 {
            return Ok(out);
        }
        shift += 7;
    }
}

/// The footer and the index of blocks of the store file of one segment.
pub(crate) struct Blocks {
    data: FileSlice,
    /// The layers of the index of blocks, the top one first; the last one names the blocks of `data`.
    layers: Vec<OwnedBytes>,
    pub packed: Packed,
}

impl Blocks {
    pub(crate) fn open(file: &FileSlice) -> Result<Blocks> {
        let len = file.len();
        if len < FOOTER {
            return Err(bad("is shorter than its footer"));
        }
        let footer = file.read_bytes_slice(len - FOOTER..len)?;
        let f = footer.as_slice();
        let version = u32::from_le_bytes(f[0..4].try_into().unwrap());
        // Version 2 is what 0.27.0 writes (`DOC_STORE_VERSION`). Version 1 has another form for a JSON object.
        if version != 2 {
            return Err(bad(format!("has version {version}; this reader reads version 2")));
        }
        let offset = u64::from_le_bytes(f[4..12].try_into().unwrap());
        let packed = match f[12] {
            0 => Packed::Plain,
            1 => Packed::Lz4,
            4 => Packed::Zstd,
            id => return Err(bad(format!("names the packer {id}"))),
        };
        let offset = usize::try_from(offset).ok().filter(|o| *o <= len - FOOTER).ok_or_else(|| bad("has an index of blocks outside the file"))?;
        let index = file.read_bytes_slice(offset..len - FOOTER)?;
        // `Vec::<VInt>`: how many layers, then where each one ends (from the end of this list).
        let mut rest = index.as_slice();
        let n = vint(&mut rest)?;
        let mut ends = Vec::new();
        for _ in 0..n {
            ends.push(vint(&mut rest)? as usize);
        }
        let head = index.len() - rest.len();
        let (mut layers, mut start) = (Vec::new(), 0usize);
        for end in ends {
            if end < start || head + end > index.len() {
                return Err(bad("has a layer of its index outside the index"));
            }
            layers.push(index.slice(head + start..head + end));
            start = end;
        }
        Ok(Blocks { data: file.slice(0..offset), layers, packed })
    }

    /// The block of a document (`SkipIndex::seek`). None: the store has no such document.
    pub(crate) fn seek(&self, doc: DocId) -> Result<Option<Block>> {
        let (mut at, mut found) = (0usize, None);
        for layer in &self.layers {
            found = None;
            let mut rest = layer.as_slice().get(at..).ok_or_else(|| bad("has a layer that points outside the next one"))?;
            // Groups of checkpoints, one after the other (`CheckpointBlock::deserialize`).
            'layer: while !rest.is_empty() {
                let len = vint(&mut rest)?;
                if len == 0 {
                    continue;
                }
                let (mut d, mut b) = (vint(&mut rest)?, vint(&mut rest)?);
                for _ in 0..len {
                    let (docs, bytes) = (vint(&mut rest)?, vint(&mut rest)?);
                    if d + docs > u64::from(doc) {
                        found = Some(Block { docs: d as DocId..(d + docs) as DocId, bytes: b as usize..(b + bytes) as usize });
                        break 'layer;
                    }
                    (d, b) = (d + docs, b + bytes);
                }
            }
            match &found {
                Some(f) => at = f.bytes.start,
                None => return Ok(None),
            }
        }
        match found {
            Some(b) if b.docs.contains(&doc) && b.bytes.end <= self.data.len() => Ok(Some(b)),
            Some(_) => Err(bad("has a block outside its file")),
            None => Ok(None),
        }
    }

    /// The bytes of a block when it is unpacked: read from its first four bytes, nothing is unpacked.
    pub(crate) fn decoded_len(&self, block: &Block) -> Result<usize> {
        match self.packed {
            Packed::Plain => Ok(block.bytes.len()),
            Packed::Lz4 | Packed::Zstd => {
                if block.bytes.len() < 4 {
                    return Err(bad("has a block with no size"));
                }
                let head = self.data.read_bytes_slice(block.bytes.start..block.bytes.start + 4)?;
                Ok(u32::from_le_bytes(head.as_slice().try_into().unwrap()) as usize)
            }
        }
    }

    /// The packed bytes of a block, as a part of the file (nothing is read).
    fn packed_bytes(&self, block: &Block) -> FileSlice {
        self.data.slice(block.bytes.clone())
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The stored form of a document (`schema/document/se.rs`, `de.rs`, `mod.rs` `type_codes` of 0.27.0): the number of
// its values, then for each value the number of its field (u32, little endian), the code of its type and the value.

/// Bytes that are read forward: a slice, or a block that is unpacked as a stream.
pub(crate) trait Bytes {
    fn byte(&mut self) -> Result<u8>;
    fn skip(&mut self, n: u64) -> Result<()>;
    /// The next `n` bytes, in one or more parts.
    fn feed(&mut self, n: u64, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()>;

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut out = [0u8; N];
        for b in &mut out {
            *b = self.byte()?;
        }
        Ok(out)
    }

    fn vint(&mut self) -> Result<u64> {
        let (mut out, mut shift) = (0u64, 0u32);
        loop {
            let b = self.byte()?;
            if shift > 63 {
                return Err(bad("has a number of more than 64 bits"));
            }
            out |= u64::from(b & 127) << shift;
            if b >= 128 {
                return Ok(out);
            }
            shift += 7;
        }
    }
}

/// A slice of bytes, read forward from `at`.
pub(crate) struct Slice<'a> {
    pub bytes: &'a [u8],
    pub at: usize,
}

impl<'a> Slice<'a> {
    /// The next `n` bytes, where they are.
    pub(crate) fn take(&mut self, n: u64) -> Result<&'a [u8]> {
        let start = self.at;
        self.skip(n)?;
        Ok(&self.bytes[start..self.at])
    }
}

impl Bytes for Slice<'_> {
    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.take(N as u64)?.try_into().expect("N bytes"))
    }
    fn byte(&mut self) -> Result<u8> {
        let b = *self.bytes.get(self.at).ok_or_else(|| bad("has a document that ends inside a value"))?;
        self.at += 1;
        Ok(b)
    }
    fn skip(&mut self, n: u64) -> Result<()> {
        let end = usize::try_from(n).ok().and_then(|n| self.at.checked_add(n)).filter(|e| *e <= self.bytes.len()).ok_or_else(|| bad("has a document that ends inside a value"))?;
        self.at = end;
        Ok(())
    }
    fn feed(&mut self, n: u64, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        sink(self.take(n)?)
    }
}

/// What a value of a document starts with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Head {
    /// A text of this many bytes. The bytes are NOT read yet: the caller skips them or takes them.
    Text(u64),
    /// A signed number (read).
    I64(i64),
    /// A number with no sign (read).
    U64(u64),
    Bool(bool),
    /// An object (read over): `object` reads it.
    Object,
    /// Any other value (read over).
    Other,
}

const TEXT: u8 = 0;
const U64: u8 = 1;
const I64: u8 = 2;
const FACET: u8 = 3;
const BYTES: u8 = 4;
const DATE: u8 = 5;
const F64: u8 = 6;
const BOOL: u8 = 9;
const IP: u8 = 10;
const NULL: u8 = 11;
const ARRAY: u8 = 12;
const OBJECT: u8 = 13;

/// Reads over values: `todo` of them, and the values inside each array and object (an array of n values is n values
/// after its length; an object of n entries is 2n values, each key a text). No recursion: a count of what is left.
fn skip_values<B: Bytes>(b: &mut B, mut todo: u64) -> Result<()> {
    while todo > 0 {
        todo -= 1;
        match b.byte()? {
            TEXT | FACET | BYTES => {
                let n = b.vint()?;
                b.skip(n)?;
            }
            U64 | I64 | F64 | DATE => b.skip(8)?,
            BOOL => b.skip(1)?,
            IP => b.skip(16)?,
            NULL => {}
            ARRAY | OBJECT => todo = todo.checked_add(b.vint()?).ok_or_else(|| bad("has an array with too many values"))?,
            // 7 (a value given as tokens: the writer stores its text as a text, code 0) and 8 (a JSON object of
            // version 1) are not in a document that 0.27.0 writes.
            code => return Err(bad(format!("has a value of type {code}, which this reader does not read"))),
        }
    }
    Ok(())
}

/// How many values the document that starts here has.
pub(crate) fn doc_start<B: Bytes>(b: &mut B) -> Result<u64> {
    b.vint()
}

/// The next value of a document: its field and its head.
pub(crate) fn value<B: Bytes>(b: &mut B) -> Result<(u32, Head)> {
    let field = u32::from_le_bytes(b.array()?);
    let head = match b.byte()? {
        TEXT => Head::Text(b.vint()?),
        I64 => Head::I64(i64::from_le_bytes(b.array()?)),
        U64 => Head::U64(u64::from_le_bytes(b.array()?)),
        F64 | DATE => {
            b.skip(8)?;
            Head::Other
        }
        FACET | BYTES => {
            let n = b.vint()?;
            b.skip(n)?;
            Head::Other
        }
        BOOL => Head::Bool(b.byte()? != 0),
        IP => {
            b.skip(16)?;
            Head::Other
        }
        NULL => Head::Other,
        code @ (ARRAY | OBJECT) => {
            let n = b.vint()?;
            skip_values(b, n)?;
            if code == OBJECT { Head::Object } else { Head::Other }
        }
        code => return Err(bad(format!("has a value of type {code}, which this reader does not read"))),
    };
    Ok((field, head))
}

/// A stored object (its type, then its entries) as JSON: what `serde_json::to_value` gives for the value that Tantivy
/// reads. Only the kinds of values that JSON has (`span.rs`, `json_to_owned`, wrote them).
pub(crate) fn object(b: &mut Slice<'_>) -> Result<serde_json::Value> {
    use serde_json::Value;
    fn string(b: &mut Slice<'_>) -> Result<String> {
        let len = b.vint()?;
        Ok(std::str::from_utf8(b.take(len)?).map_err(|_| bad("has a text that is not UTF-8"))?.to_owned())
    }
    Ok(match b.byte()? {
        NULL => Value::Null,
        TEXT => Value::String(string(b)?),
        U64 => u64::from_le_bytes(b.array()?).into(),
        I64 => i64::from_le_bytes(b.array()?).into(),
        F64 => tantivy::u64_to_f64(u64::from_le_bytes(b.array()?)).into(),
        BOOL => Value::Bool(b.byte()? != 0),
        ARRAY => (0..b.vint()?).map(|_| object(b)).collect::<Result<_>>()?,
        OBJECT => {
            let n = b.vint()? / 2; // keys and values are counted
            let entries = (0..n).map(|_| match b.byte()? {
                TEXT => Ok((string(b)?, object(b)?)),
                code => Err(bad(format!("has a key of type {code} in an object"))),
            });
            Value::Object(entries.collect::<Result<_>>()?)
        }
        code => return Err(bad(format!("has a value of type {code} in an object"))),
    })
}

/// Where the document `at` of an unpacked block is (`reader.rs`, `block_read_index`): a block ends with the start
/// of each of its documents (u32) and their count (u32). For the test of this file: the stream reads the documents
/// of a block one after the other, and the pool gets a document from Tantivy's reader.
#[cfg(test)]
pub(crate) fn doc_range(block: &[u8], at: u32) -> Result<Range<usize>> {
    let short = || bad("has a block with no list of its documents");
    let n = u32::from_le_bytes(block.get(block.len().wrapping_sub(4)..).ok_or_else(short)?.try_into().map_err(|_| short())?) as usize;
    let list = block.len().checked_sub((n + 1) * 4).ok_or_else(short)?;
    let start = |i: usize| u32::from_le_bytes(block[list + i * 4..list + i * 4 + 4].try_into().unwrap()) as usize;
    let at = at as usize;
    if at >= n {
        return Err(bad("has a block with fewer documents than its index says"));
    }
    let (from, to) = (start(at), if at + 1 < n { start(at + 1) } else { list });
    if from > to || to > list {
        return Err(bad("has a block whose list of documents is not in order"));
    }
    Ok(from..to)
}

// ---------------------------------------------------------------------------------------------------------------
// A block as a stream.

/// The five functions of the zstd library that the stream needs (zstd 1.5 and later, `zstd.h`; the first one is in
/// the part of the header for static linking, which `zstd-sys` builds). See the module doc.
mod ffi {
    use std::ffi::c_void;

    #[repr(C)]
    pub struct In {
        pub src: *const c_void,
        pub size: usize,
        pub pos: usize,
    }
    #[repr(C)]
    pub struct Out {
        pub dst: *mut c_void,
        pub size: usize,
        pub pos: usize,
    }
    /// `ZSTD_customMem`.
    #[repr(C)]
    pub struct CustomMem {
        pub alloc: Option<unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void>,
        pub free: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
        pub opaque: *mut c_void,
    }
    extern "C" {
        pub fn ZSTD_createDCtx_advanced(mem: CustomMem) -> *mut c_void;
        pub fn ZSTD_freeDCtx(dctx: *mut c_void) -> usize;
        pub fn ZSTD_decompressStream(dctx: *mut c_void, output: *mut Out, input: *mut In) -> usize;
        pub fn ZSTD_isError(code: usize) -> u32;
        pub fn ZSTD_getErrorName(code: usize) -> *const std::ffi::c_char;
    }
}

/// The allocator that the zstd stream gets: every byte it asks for is taken from the lease of the scan first, and
/// refused when the workspace has no room. In front of each block: its size (16 bytes, so the block keeps the
/// alignment of 16 that `malloc` gives).
struct Mem {
    ws: Arc<Workspace>,
    held: AtomicUsize,
    refused: AtomicBool,
}

const MEM_HEAD: usize = 16;

unsafe extern "C" fn mem_alloc(opaque: *mut std::ffi::c_void, size: usize) -> *mut std::ffi::c_void {
    // SAFETY: `opaque` is the `Mem` of the `Zstd` that made the context, and lives as long as the context.
    let mem = unsafe { &*(opaque as *const Mem) };
    let Some(total) = size.checked_add(MEM_HEAD) else { return std::ptr::null_mut() };
    let Ok(layout) = std::alloc::Layout::from_size_align(total, MEM_HEAD) else { return std::ptr::null_mut() };
    if !mem.ws.take(total) {
        mem.refused.store(true, Relaxed);
        return std::ptr::null_mut();
    }
    // SAFETY: the layout has a size above 0.
    let p = unsafe { std::alloc::alloc(layout) };
    if p.is_null() {
        mem.ws.give(total);
        return std::ptr::null_mut();
    }
    mem.held.fetch_add(total, Relaxed);
    // SAFETY: the block has `total` >= 16 bytes and the alignment of a `usize`.
    unsafe {
        (p as *mut usize).write(total);
        p.add(MEM_HEAD) as *mut std::ffi::c_void
    }
}

unsafe extern "C" fn mem_free(opaque: *mut std::ffi::c_void, address: *mut std::ffi::c_void) {
    if address.is_null() {
        return;
    }
    // SAFETY: as in `mem_alloc`; `address` came from it, so the size is in the 16 bytes before it.
    unsafe {
        let mem = &*(opaque as *const Mem);
        let p = (address as *mut u8).sub(MEM_HEAD);
        let total = (p as *const usize).read();
        std::alloc::dealloc(p, std::alloc::Layout::from_size_align_unchecked(total, MEM_HEAD));
        mem.ws.give(total);
        mem.held.fetch_sub(total, Relaxed);
    }
}

/// The packed bytes read at a time, and the unpacked bytes held at a time.
const PACKED_STEP: usize = 64 << 10;
const UNPACKED_STEP: usize = 128 << 10;

/// One zstd frame, unpacked forward.
struct Zstd {
    dctx: *mut std::ffi::c_void,
    /// The allocator of `dctx`: it must not move, and must live until the context is freed.
    mem: Box<Mem>,
}

impl Zstd {
    fn new(ws: &Arc<Workspace>) -> Result<Zstd> {
        let mem = Box::new(Mem { ws: ws.clone(), held: AtomicUsize::new(0), refused: AtomicBool::new(false) });
        let custom = ffi::CustomMem { alloc: Some(mem_alloc), free: Some(mem_free), opaque: &*mem as *const Mem as *mut std::ffi::c_void };
        // SAFETY: the allocator functions take the `Mem` that `custom` names, which the box keeps in place.
        let dctx = unsafe { ffi::ZSTD_createDCtx_advanced(custom) };
        if dctx.is_null() {
            return Err(no_room("the state of a zstd stream", 0, ws));
        }
        Ok(Zstd { dctx, mem })
    }
}

impl Drop for Zstd {
    fn drop(&mut self) {
        // SAFETY: the context was made by `ZSTD_createDCtx_advanced` and is freed once; it frees its blocks through
        // `mem_free` while `self.mem` still lives.
        unsafe { ffi::ZSTD_freeDCtx(self.dctx) };
        debug_assert_eq!(self.mem.held.load(Relaxed), 0, "the zstd stream gave back every block");
    }
}

/// A block of a store, unpacked as a stream from its first byte: what it holds does not grow with the block.
pub(crate) struct Unpack {
    ws: Arc<Workspace>,
    /// The packed bytes of the block (for zstd: after the four bytes of its size).
    file: FileSlice,
    next: usize,
    input: Option<OwnedBytes>,
    input_at: usize,
    zstd: Option<Zstd>,
    out: Vec<u8>,
    out_at: usize,
    /// Unpacked bytes given so far, and how many the block has.
    given: u64,
    len: u64,
    _lease: Lease,
}

impl Unpack {
    /// The lease of what this holds outside the zstd context: the two buffers.
    pub(crate) fn open(blocks: &Blocks, block: &Block, ws: &Arc<Workspace>) -> Result<Unpack> {
        let len = blocks.decoded_len(block)? as u64;
        let file = blocks.packed_bytes(block);
        let (file, zstd, buffer) = match blocks.packed {
            Packed::Plain => (file, None, 0),
            Packed::Zstd => (file.slice_from(4), Some(()), UNPACKED_STEP),
            Packed::Lz4 => {
                return Err(Error::Io(io::Error::new(
                    io::ErrorKind::OutOfMemory,
                    format!("the scan search has no room for a block of {len} bytes of the document store, and a block packed with LZ4 is not read as a stream (its workspace has {} bytes)", ws.limit()),
                )))
            }
        };
        // A file that is not mapped gives its bytes in buffers of its own: `PACKED_STEP` at a time.
        let lease = ws.lease(buffer + PACKED_STEP).ok_or_else(|| no_room("the buffers of a block read as a stream", buffer + PACKED_STEP, ws))?;
        let zstd = zstd.map(|()| Zstd::new(ws)).transpose()?;
        Ok(Unpack { ws: ws.clone(), file, next: 0, input: None, input_at: 0, zstd, out: Vec::with_capacity(buffer), out_at: 0, given: 0, len, _lease: lease })
    }

    /// The next packed bytes of the file. False: the file has no more.
    fn more_input(&mut self) -> Result<bool> {
        if self.next >= self.file.len() {
            return Ok(false);
        }
        let end = (self.next + PACKED_STEP).min(self.file.len());
        self.input = Some(self.file.read_bytes_slice(self.next..end)?);
        (self.next, self.input_at) = (end, 0);
        Ok(true)
    }

    /// The unpacked bytes that are ready (not empty), or None at the end of the block.
    fn ready(&mut self) -> Result<Option<&[u8]>> {
        if self.given >= self.len {
            return Ok(None);
        }
        let Some(dctx) = self.zstd.as_ref().map(|z| z.dctx) else {
            // No compression: the bytes of the file are the bytes of the block.
            if self.input.as_ref().is_none_or(|i| self.input_at >= i.len()) && !self.more_input()? {
                return Err(bad("has a block that is shorter than its index says"));
            }
            let all = &self.input.as_ref().expect("read above").as_slice()[self.input_at..];
            let left = usize::try_from(self.len - self.given).unwrap_or(usize::MAX);
            return Ok(Some(&all[..all.len().min(left)]));
        };
        while self.out_at >= self.out.len() {
            if self.input.as_ref().is_none_or(|i| self.input_at >= i.len()) && !self.more_input()? {
                return Err(bad("has a zstd block that ends before all its bytes are unpacked"));
            }
            let packed = &self.input.as_ref().expect("read above").as_slice()[self.input_at..];
            let mut input = ffi::In { src: packed.as_ptr().cast(), size: packed.len(), pos: 0 };
            let mut output = ffi::Out { dst: self.out.as_mut_ptr().cast(), size: self.out.capacity(), pos: 0 };
            // SAFETY: `input` names `packed`, which lives over the call; `output` names the capacity of `self.out`,
            // whose first `output.pos` bytes the call writes.
            let code = unsafe { ffi::ZSTD_decompressStream(dctx, &mut output, &mut input) };
            // SAFETY: as above: the library wrote `output.pos` bytes, at most the capacity.
            unsafe { self.out.set_len(output.pos) };
            self.out_at = 0;
            self.input_at += input.pos;
            // SAFETY: a call with no pointer.
            if unsafe { ffi::ZSTD_isError(code) } != 0 {
                if self.zstd.as_ref().is_some_and(|z| z.mem.refused.load(Relaxed)) {
                    return Err(no_room("the window of a zstd block read as a stream", 0, &self.ws));
                }
                // SAFETY: the library gives a text that lives for the whole program.
                let name = unsafe { std::ffi::CStr::from_ptr(ffi::ZSTD_getErrorName(code)) }.to_string_lossy();
                return Err(bad(format!("has a zstd block that cannot be unpacked ({name})")));
            }
        }
        Ok(Some(&self.out[self.out_at..]))
    }

    fn used(&mut self, n: usize) {
        match self.zstd {
            Some(_) => self.out_at += n,
            None => self.input_at += n,
        }
        self.given += n as u64;
    }
}

impl Bytes for Unpack {
    fn byte(&mut self) -> Result<u8> {
        let b = self.ready()?.ok_or_else(|| bad("has a document that ends inside a value"))?[0];
        self.used(1);
        Ok(b)
    }
    fn skip(&mut self, n: u64) -> Result<()> {
        self.feed(n, &mut |_| Ok(()))
    }
    fn feed(&mut self, mut n: u64, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        while n > 0 {
            let ready = self.ready()?.ok_or_else(|| bad("has a document that ends inside a value"))?;
            let take = ready.len().min(usize::try_from(n).unwrap_or(usize::MAX));
            sink(&ready[..take])?;
            self.used(take);
            n -= take as u64;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use tantivy::schema::{Schema, STORED, TEXT};
    use tantivy::store::{Compressor, StoreReader, ZstdCompressor};
    use tantivy::{Directory, Index, TantivyDocument};

    use super::*;

    /// Unpacks a whole block with `Unpack`.
    fn stream(blocks: &Blocks, block: &Block, ws: &Arc<Workspace>) -> Result<Vec<u8>> {
        let mut u = Unpack::open(blocks, block, ws)?;
        let mut out = Vec::new();
        let len = u.len;
        u.feed(len, &mut |part| {
            out.extend_from_slice(part);
            Ok(())
        })?;
        assert!(u.ready()?.is_none(), "the block has no byte after its length");
        Ok(out)
    }

    /// A store file of each packer, with documents of every kind of value, small blocks and one document that is a
    /// block alone: `Blocks` gives for every document the block that Tantivy's reader takes it from (the bytes of the
    /// document are at `doc_range` of the block as `Unpack` gives it, byte for byte what `get_document_bytes`
    /// gives), the unpacked length that the block has, and the reader of values reads every value that Tantivy's own
    /// reader of documents reads. A block of 12 MB of text that does not repeat is unpacked as a stream in a
    /// workspace of 6 MiB (the window of a zstd frame of level 9 is 4 MiB: `clevels.h` of zstd 1.6.0, the first
    /// table), and is refused, with nothing held, in a workspace with no room for the window.
    #[test]
    fn the_blocks_and_the_documents_of_the_pinned_format() {
        for (packer, name) in [(Compressor::None, "plain"), (Compressor::Zstd(ZstdCompressor { compression_level: Some(9) }), "zstd 9"), (Compressor::Zstd(ZstdCompressor { compression_level: Some(1) }), "zstd 1")] {
            let mut b = Schema::builder();
            let text = b.add_text_field("text", TEXT | STORED);
            let other = b.add_text_field("other", STORED);
            let number = b.add_i64_field("number", STORED);
            let unsigned = b.add_u64_field("unsigned", STORED);
            let float = b.add_f64_field("float", STORED);
            let flag = b.add_bool_field("flag", STORED);
            let json = b.add_json_field("json", STORED);
            let bytes = b.add_bytes_field("bytes", STORED);
            let date = b.add_date_field("date", STORED);
            let ip = b.add_ip_addr_field("ip", STORED);
            let mut index = Index::create_in_ram(b.build());
            (index.settings_mut().docstore_compression, index.settings_mut().docstore_blocksize) = (packer, 4096);
            // room for every document in one segment (the large one is 12 MB)
            let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 400 << 20).unwrap();
            let mut seed = 7u64;
            let mut next = |n: u64| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed % n
            };
            let docs = 300;
            for i in 0..docs {
                let mut d = TantivyDocument::default();
                d.add_i64(number, i as i64 - 100);
                for _ in 0..next(5) {
                    // an empty value too
                    let n = if next(4) == 0 { 0 } else { next(900) };
                    d.add_text(text, (0..n).map(|k| format!("w{} ", next(5000) + k)).collect::<String>());
                }
                if i == 150 {
                    // a document that is a block alone: 12 MB of words that do not repeat
                    d.add_text(text, (0..600_000).map(|k| format!("u{k}x{} ", next(1 << 30))).collect::<String>());
                }
                d.add_u64(unsigned, next(1 << 40));
                d.add_f64(float, i as f64 / 7.0);
                d.add_bool(flag, i % 2 == 0);
                let object: serde_json::Value = serde_json::json!({"a": {"b": [1, "two", 3.5, null, true, {"c": []}]}, "s": "x".repeat(next(50) as usize), "n": -3});
                d.add_object(json, serde_json::from_value(object).unwrap());
                d.add_bytes(bytes, &[1u8, 2, 3, 4][..next(5) as usize]);
                d.add_date(date, tantivy::DateTime::from_timestamp_secs(1_700_000_000 + i as i64));
                d.add_ip_addr(ip, std::net::Ipv6Addr::from(next(1 << 60) as u128));
                d.add_text(other, format!("the last value of document {i}"));
                w.add_document(d).unwrap();
            }
            w.commit().unwrap();
            let searcher = index.reader().unwrap().searcher();
            assert_eq!(searcher.segment_readers().len(), 1);
            let seg = searcher.segment_reader(0);
            let file = index.directory().open_read(std::path::Path::new(&format!("{}.store", seg.segment_id().uuid_string()))).unwrap();
            let blocks = Blocks::open(&file).unwrap();
            assert_eq!(blocks.packed, if name == "plain" { Packed::Plain } else { Packed::Zstd });
            let reader: StoreReader = seg.get_store_reader(1).unwrap();
            let ws = Workspace::new(6 << 20);
            let (mut last, mut unpacked, mut seen_blocks, mut texts) = (None, Vec::new(), 0, 0usize);
            for doc in 0..docs {
                let block = blocks.seek(doc).unwrap().unwrap_or_else(|| panic!("{name}: the block of document {doc}"));
                assert!(block.docs.contains(&doc));
                if last.as_ref() != Some(&block) {
                    assert!(last.as_ref().is_none_or(|l: &Block| l.docs.end == block.docs.start && l.bytes.end == block.bytes.start), "{name}: the blocks follow each other");
                    unpacked = stream(&blocks, &block, &ws).unwrap();
                    assert_eq!(unpacked.len(), blocks.decoded_len(&block).unwrap(), "{name}: the length in front of the block");
                    assert_eq!(ws.used(), 0, "{name}: the stream gave back what it took");
                    (last, seen_blocks) = (Some(block.clone()), seen_blocks + 1);
                }
                let range = doc_range(&unpacked, doc - block.docs.start).unwrap();
                let want = reader.get_document_bytes(doc).unwrap();
                assert!(unpacked[range.clone()] == *want.as_slice(), "{name}: the bytes of document {doc}");
                // The values: the fields and the texts that Tantivy's reader of documents gives.
                let d: TantivyDocument = reader.get(doc).unwrap();
                let want: Vec<(u32, Option<String>)> = d.field_values().map(|(f, v)| (f.field_id(), tantivy::schema::Value::as_str(&v).map(str::to_string))).collect();
                let mut b = Slice { bytes: &unpacked[range.clone()], at: 0 };
                let (n, mut got) = (doc_start(&mut b).unwrap(), Vec::new());
                for _ in 0..n {
                    let start = b.at + 4;
                    let (field, head) = value(&mut b).unwrap();
                    got.push((
                        field,
                        match head {
                            Head::Text(len) => {
                                let mut t = Vec::new();
                                b.feed(len, &mut |part| {
                                    t.extend_from_slice(part);
                                    Ok(())
                                })
                                .unwrap();
                                texts += 1;
                                Some(String::from_utf8(t).unwrap())
                            }
                            Head::I64(v) => {
                                assert_eq!(v, doc as i64 - 100);
                                None
                            }
                            Head::U64(v) => {
                                assert_eq!(tantivy::schema::Value::as_u64(&d.get_first(unsigned).unwrap()), Some(v));
                                None
                            }
                            Head::Bool(v) => {
                                assert_eq!(v, doc % 2 == 0);
                                None
                            }
                            // An object is read as JSON: what the value of Tantivy's reader is as JSON.
                            Head::Object => {
                                let want = serde_json::to_value(tantivy::schema::OwnedValue::from(d.get_first(json).unwrap())).unwrap();
                                assert_eq!(object(&mut Slice { bytes: &b.bytes[start..b.at], at: 0 }).unwrap(), want, "{name}: the object of document {doc}");
                                None
                            }
                            Head::Other => None,
                        },
                    ));
                }
                assert_eq!(b.at, range.len(), "{name}: document {doc} is read to its end");
                assert!(got == want, "{name}: the values of document {doc}");
            }
            assert!(blocks.seek(docs).unwrap().is_none(), "{name}: no block after the last document");
            assert!(seen_blocks > 20 && texts > 600, "{name}: {seen_blocks} blocks, {texts} texts");
            // The block of the large document: over 10 MB unpacked, read as a stream in a workspace of 6 MiB.
            let big = blocks.seek(150).unwrap().unwrap();
            assert!(blocks.decoded_len(&big).unwrap() > 10_000_000 && ws.peak() <= 6 << 20, "{name}: the block has {} bytes, the stream held {} at most", blocks.decoded_len(&big).unwrap(), ws.peak());
            println!("{name}: {seen_blocks} blocks; the block of the large document has {} bytes unpacked and {} packed; the stream held at most {} bytes", blocks.decoded_len(&big).unwrap(), big.bytes.len(), ws.peak());
            // A workspace with no room for the window: an error that says so, never bytes.
            if blocks.packed == Packed::Zstd {
                let small = Workspace::new(PACKED_STEP + UNPACKED_STEP + (64 << 10));
                let e = stream(&blocks, &big, &small).unwrap_err().to_string();
                assert!(e.contains("the scan search has no room"), "{e}");
                assert_eq!(small.used(), 0, "a refused stream holds nothing");
            }
        }
    }
}
