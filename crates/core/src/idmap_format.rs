//! The file format of an id map, `<segment>.ids` (disk step I, part 1; `docs/disk/i-decisions.md`).
//!
//! An id map finds the documents of one exact span id or trace id with no word list. The string column of the field
//! already holds every id once, in order, and gives each one a number (its ordinal). This file holds, for each
//! ordinal, the documents that have the id. So a look-up is: the id -> its ordinal (the dictionary of the column) ->
//! its documents (this file). No second copy of the id strings, and no hash in place of an id.
//!
//! The file knows nothing of deletes: it holds every document of the segment, as the column and the word list do.
//! A reader takes the alive bits of the searcher it holds and passes them to `Field::live`.
//!
//! This file is the format only: the bytes, the reader, and the check that refuses a damaged map. It does not
//! use Tantivy. `idmap_build.rs` writes the file. Nothing of the store uses either yet (`docs/disk/i-integration.md`).
//!
//! The layout, all numbers little-endian:
//!
//! ```text
//! header        64 bytes   magic "MAGPID01", version 1, field count, max_doc, flags 0, the place and the length
//!                          of the descriptors, the length of the file, a CRC of the header, a CRC of the
//!                          descriptors, 8 bytes 0
//! descriptors   128 bytes for each field, in the order of the field ids
//! streams       for each field: A, B, C (below), each in pages of at most 4,096 bytes, each page followed by its CRC
//! trailer       32 bytes   SHA-256 of every byte before it
//! ```
//!
//! A field has one of three modes:
//!
//! - `MODE_EMPTY`: the column is not in the segment, or has no id. No stream.
//! - `MODE_UNIQUE`: every id is on exactly one document. Stream A: the document of each ordinal, bit-packed.
//! - `MODE_DUPLICATE`: stream A: for each ordinal, the byte where its list starts in C, and one more for the end
//!   (bit-packed); stream B: the number of documents of each ordinal (bit-packed); stream C: the lists.
//!
//! A list has its documents in order, each one once, as LEB128 numbers: the first document, then the steps. A list of
//! more than 128 documents starts with a table: the number of runs (u32), then for each run of 128 documents its
//! last document (u32), the last document before it (u32) and the byte where its steps start (u64). A seek reads
//! the table and then at most one run.

use std::fmt;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};

pub const MAGIC: [u8; 8] = *b"MAGPID01";
pub const VERSION: u32 = 1;
pub const HEADER_LEN: u64 = 64;
pub const DESCRIPTOR_LEN: u64 = 128;
pub const TRAILER_LEN: u64 = 32;
/// The bytes of a page of a stream, without its CRC.
pub const PAGE: u64 = 4096;
/// The CRC after each page.
pub const PAGE_CRC: u64 = 4;
/// The documents of one run of a long list. A list of more than this has a table.
pub const RUN: u32 = 128;
/// One row of the table of a long list.
pub const CHECKPOINT_LEN: u64 = 16;
/// The count in front of the table of a long list.
pub const TABLE_HEAD: u64 = 4;
/// No file has more fields: a field count is checked before anything is made from it.
pub const MAX_FIELDS: u32 = 16;
/// The longest LEB128 number of a list: a document is 32 bits.
pub const MAX_VARINT: usize = 5;
/// The widest bit-packed value: one read of 8 bytes holds it at every bit place.
pub const MAX_WIDTH: u32 = 56;

pub const MODE_EMPTY: u32 = 0;
pub const MODE_UNIQUE: u32 = 1;
pub const MODE_DUPLICATE: u32 = 2;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// The bytes are not a whole id map of this format: refuse the map. Never an empty answer.
    Damaged(String),
    /// A version, a flag or a mode that this build does not know: refuse the map.
    Unknown(String),
    /// The builder was asked for something it does not do (a budget that is too small, ids out of order).
    Limit(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "id map: {e}"),
            Error::Damaged(what) => write!(f, "id map is damaged: {what}"),
            Error::Unknown(what) => write!(f, "id map of another build: {what}"),
            Error::Limit(what) => write!(f, "id map builder: {what}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Error {
        Error::Io(e)
    }
}

fn damaged<T>(what: impl Into<String>) -> Result<T> {
    Err(Error::Damaged(what.into()))
}

/// The bits that a value needs: 0 for 0.
pub fn bits(v: u64) -> u32 {
    64 - v.leading_zeros()
}

/// The bits of a document of a segment with `max_doc` documents: 0 for a segment of one document (its only
/// document is 0, and the stream has no byte).
pub fn doc_width(max_doc: u32) -> u32 {
    if max_doc <= 1 {
        0
    } else {
        bits(u64::from(max_doc - 1))
    }
}

/// The bytes of `n` bit-packed values of `width` bits.
pub fn packed_len(n: u64, width: u32) -> Option<u64> {
    Some(n.checked_mul(u64::from(width))?.checked_add(7)? / 8)
}

/// The bytes of a stream in the file: its bytes and one CRC for each page.
pub fn physical_len(logical: u64) -> Option<u64> {
    logical.checked_add(logical.div_ceil(PAGE).checked_mul(PAGE_CRC)?)
}

/// The bytes of the LEB128 form of a value.
pub fn varint_len(v: u32) -> u64 {
    match v {
        0..=0x7f => 1,
        0x80..=0x3fff => 2,
        0x4000..=0x1f_ffff => 3,
        0x20_0000..=0x0fff_ffff => 4,
        _ => 5,
    }
}

/// Writes the LEB128 form of a value into `out` and gives its length.
pub fn put_varint(mut v: u32, out: &mut [u8; MAX_VARINT]) -> usize {
    let mut n = 0;
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out[n] = byte;
            return n + 1;
        }
        out[n] = byte | 0x80;
        n += 1;
    }
}

/// The bytes of the list of an id with `count` documents whose LEB128 numbers take `steps` bytes.
pub fn list_len(count: u64, steps: u64) -> u64 {
    if count > u64::from(RUN) {
        TABLE_HEAD + CHECKPOINT_LEN * count.div_ceil(u64::from(RUN)) + steps
    } else {
        steps
    }
}

// ---------------------------------------------------------------------------------------------------------------
// SHA-256 (FIPS 180-4). In this file because the crate has no SHA-256 among its dependencies (`ring` is for the
// tests only) and this change may not edit a Cargo file (D-I-9). `tests/idmap.rs` compares it with `ring`.
// ---------------------------------------------------------------------------------------------------------------

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01,
    0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc,
    0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147,
    0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08,
    0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
    0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn compress(h: &mut [u32; 8], block: &[u8]) {
    let mut w = [0u32; 64];
    for (i, word) in block.chunks_exact(4).enumerate() {
        w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ (!e & g);
        let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);
        hh = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    for (state, add) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
        *state = state.wrapping_add(add);
    }
}

pub struct Sha256 {
    h: [u32; 8],
    block: [u8; 64],
    fill: usize,
    total: u64,
}

impl Default for Sha256 {
    fn default() -> Sha256 {
        Sha256::new()
    }
}

impl Sha256 {
    pub fn new() -> Sha256 {
        Sha256 {
            h: [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19],
            block: [0; 64],
            fill: 0,
            total: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        if self.fill > 0 {
            let take = (64 - self.fill).min(data.len());
            self.block[self.fill..self.fill + take].copy_from_slice(&data[..take]);
            self.fill += take;
            data = &data[take..];
            if self.fill < 64 {
                return;
            }
            compress(&mut self.h, &self.block);
            self.fill = 0;
        }
        let mut blocks = data.chunks_exact(64);
        for block in &mut blocks {
            compress(&mut self.h, block);
        }
        let rest = blocks.remainder();
        self.block[..rest.len()].copy_from_slice(rest);
        self.fill = rest.len();
    }

    pub fn finish(mut self) -> [u8; 32] {
        let bit_len = self.total.wrapping_mul(8);
        self.block[self.fill] = 0x80;
        self.fill += 1;
        if self.fill > 56 {
            self.block[self.fill..].fill(0);
            compress(&mut self.h, &self.block);
            self.fill = 0;
        }
        self.block[self.fill..56].fill(0);
        self.block[56..].copy_from_slice(&bit_len.to_be_bytes());
        compress(&mut self.h, &self.block);
        let mut out = [0u8; 32];
        for (i, word) in self.h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    pub fn of(data: &[u8]) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(data);
        h.finish()
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The header and the descriptors
// ---------------------------------------------------------------------------------------------------------------

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut v = [0u8; 8];
    v.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(v)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub field_count: u32,
    pub max_doc: u32,
    pub descriptors_offset: u64,
    pub descriptors_length: u64,
    pub file_length: u64,
    pub descriptors_crc: u32,
}

impl Header {
    pub fn encode(&self) -> [u8; HEADER_LEN as usize] {
        let mut b = [0u8; HEADER_LEN as usize];
        b[0..8].copy_from_slice(&MAGIC);
        b[8..12].copy_from_slice(&VERSION.to_le_bytes());
        b[12..16].copy_from_slice(&self.field_count.to_le_bytes());
        b[16..20].copy_from_slice(&self.max_doc.to_le_bytes());
        // 20..24: flags, 0
        b[24..32].copy_from_slice(&self.descriptors_offset.to_le_bytes());
        b[32..40].copy_from_slice(&self.descriptors_length.to_le_bytes());
        b[40..48].copy_from_slice(&self.file_length.to_le_bytes());
        // 48..52: the CRC of the header, made with these four bytes 0
        b[52..56].copy_from_slice(&self.descriptors_crc.to_le_bytes());
        // 56..64: reserved, 0
        let crc = crc32fast::hash(&b);
        b[48..52].copy_from_slice(&crc.to_le_bytes());
        b
    }

    pub fn decode(b: &[u8; HEADER_LEN as usize]) -> Result<Header> {
        if b[0..8] != MAGIC {
            return damaged("the first 8 bytes are not the mark of an id map");
        }
        let version = u32_at(b, 8);
        if version != VERSION {
            return Err(Error::Unknown(format!("version {version} (this build reads version {VERSION})")));
        }
        let mut zeroed = *b;
        zeroed[48..52].fill(0);
        if crc32fast::hash(&zeroed) != u32_at(b, 48) {
            return damaged("the checksum of the header does not fit");
        }
        let flags = u32_at(b, 20);
        if flags != 0 {
            return Err(Error::Unknown(format!("header flags {flags:#x}")));
        }
        if b[56..64] != [0u8; 8] {
            return Err(Error::Unknown("the reserved bytes of the header are not 0".into()));
        }
        Ok(Header {
            field_count: u32_at(b, 12),
            max_doc: u32_at(b, 16),
            descriptors_offset: u64_at(b, 24),
            descriptors_length: u64_at(b, 32),
            file_length: u64_at(b, 40),
            descriptors_crc: u32_at(b, 52),
        })
    }
}

/// Where a stream is: its first byte in the file, and its length WITHOUT the CRCs of its pages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Extent {
    pub offset: u64,
    pub len: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Descriptor {
    pub field_id: u32,
    pub mode: u32,
    /// The ids of the column's dictionary: the ordinals are 0 to `num_terms` - 1.
    pub num_terms: u64,
    /// The (id, document) pairs of the field: the sum of the counts.
    pub entry_count: u64,
    /// Unique: the document of each ordinal. Duplicate: the start of each list, and the end of the last.
    pub a: Extent,
    /// Duplicate: the number of documents of each ordinal.
    pub b: Extent,
    /// Duplicate: the lists.
    pub c: Extent,
    pub doc_width: u32,
    pub offset_width: u32,
    pub count_width: u32,
    /// SHA-256 of the bytes of the column's dictionary that the ordinals are of. All 0 when the column is absent.
    pub dict_sha: [u8; 32],
}

impl Descriptor {
    /// The descriptor of a field whose column is not in the segment.
    pub fn absent(field_id: u32) -> Descriptor {
        Descriptor {
            field_id,
            mode: MODE_EMPTY,
            num_terms: 0,
            entry_count: 0,
            a: Extent::default(),
            b: Extent::default(),
            c: Extent::default(),
            doc_width: 0,
            offset_width: 0,
            count_width: 0,
            dict_sha: [0; 32],
        }
    }

    pub fn encode(&self) -> [u8; DESCRIPTOR_LEN as usize] {
        let mut b = [0u8; DESCRIPTOR_LEN as usize];
        b[0..4].copy_from_slice(&self.field_id.to_le_bytes());
        b[4..8].copy_from_slice(&self.mode.to_le_bytes());
        b[8..16].copy_from_slice(&self.num_terms.to_le_bytes());
        b[16..24].copy_from_slice(&self.entry_count.to_le_bytes());
        for (i, extent) in [self.a, self.b, self.c].iter().enumerate() {
            b[24 + i * 16..32 + i * 16].copy_from_slice(&extent.offset.to_le_bytes());
            b[32 + i * 16..40 + i * 16].copy_from_slice(&extent.len.to_le_bytes());
        }
        b[72..76].copy_from_slice(&self.doc_width.to_le_bytes());
        b[76..80].copy_from_slice(&self.offset_width.to_le_bytes());
        b[80..84].copy_from_slice(&self.count_width.to_le_bytes());
        // 84..88: flags, 0
        b[88..120].copy_from_slice(&self.dict_sha);
        // 120..128: reserved, 0
        b
    }

    pub fn decode(b: &[u8]) -> Result<Descriptor> {
        debug_assert_eq!(b.len() as u64, DESCRIPTOR_LEN);
        let field_id = u32_at(b, 0);
        let mode = u32_at(b, 4);
        if mode > MODE_DUPLICATE {
            return Err(Error::Unknown(format!("field {field_id}: mode {mode}")));
        }
        let flags = u32_at(b, 84);
        if flags != 0 {
            return Err(Error::Unknown(format!("field {field_id}: flags {flags:#x}")));
        }
        if b[120..128] != [0u8; 8] {
            return Err(Error::Unknown(format!("field {field_id}: the reserved bytes are not 0")));
        }
        let extent = |i: usize| Extent { offset: u64_at(b, 24 + i * 16), len: u64_at(b, 32 + i * 16) };
        let mut dict_sha = [0u8; 32];
        dict_sha.copy_from_slice(&b[88..120]);
        Ok(Descriptor {
            field_id,
            mode,
            num_terms: u64_at(b, 8),
            entry_count: u64_at(b, 16),
            a: extent(0),
            b: extent(1),
            c: extent(2),
            doc_width: u32_at(b, 72),
            offset_width: u32_at(b, 76),
            count_width: u32_at(b, 80),
            dict_sha,
        })
    }

    /// What can be checked of one descriptor with no read of a stream. The widths and the lengths have ONE right
    /// value for each content, so a file has one form: the builder and the reader ask the same function.
    fn check(&self, max_doc: u32) -> Result<()> {
        let id = self.field_id;
        let bad = |what: &str| damaged(format!("field {id}: {what}"));
        match self.mode {
            MODE_EMPTY => {
                if self.num_terms != 0 || self.entry_count != 0 {
                    return bad("an empty map with ids");
                }
                if self.a.len != 0 || self.b.len != 0 || self.c.len != 0 {
                    return bad("an empty map with a stream");
                }
                if self.doc_width != 0 || self.offset_width != 0 || self.count_width != 0 {
                    return bad("an empty map with a width");
                }
            }
            MODE_UNIQUE => {
                if self.num_terms == 0 || max_doc == 0 {
                    return bad("a map of one document for each id, with no id or no document");
                }
                if self.entry_count != self.num_terms {
                    return bad("a map of one document for each id, and the pairs are not the ids");
                }
                if self.doc_width != doc_width(max_doc) || self.offset_width != 0 || self.count_width != 0 {
                    return bad("the widths do not fit the mode");
                }
                if Some(self.a.len) != packed_len(self.num_terms, self.doc_width) || self.b.len != 0 || self.c.len != 0 {
                    return bad("the lengths of the streams do not fit the ids");
                }
            }
            MODE_DUPLICATE => {
                if self.num_terms == 0 || max_doc == 0 {
                    return bad("a map of lists with no id or no document");
                }
                if self.doc_width != 0 || self.offset_width > MAX_WIDTH || self.count_width > 32 {
                    return bad("the widths do not fit the mode");
                }
                if self.offset_width != bits(self.c.len) {
                    return bad("the width of the list starts does not fit the length of the lists");
                }
                let starts = self.num_terms.checked_add(1).and_then(|n| packed_len(n, self.offset_width));
                if starts.is_none() || Some(self.a.len) != starts || Some(self.b.len) != packed_len(self.num_terms, self.count_width) {
                    return bad("the lengths of the streams do not fit the ids");
                }
                // A document of a list is at least one byte, and no more than 5 and its part of a table.
                let most = self.entry_count.checked_mul(MAX_VARINT as u64 + 1);
                if self.c.len < self.entry_count || most.is_none_or(|most| self.c.len > most) {
                    return bad("the length of the lists does not fit the pairs");
                }
                if self.count_width < 32 && self.entry_count > self.num_terms.saturating_mul((1u64 << self.count_width) - 1) {
                    return bad("more pairs than the counts can hold");
                }
                if self.entry_count > self.num_terms.saturating_mul(u64::from(max_doc)) {
                    return bad("more pairs than ids times documents");
                }
            }
            mode => return Err(Error::Unknown(format!("field {id}: mode {mode}"))),
        }
        Ok(())
    }
}

/// Gives every stream its place, one after the other with no gap, and makes the header. The file has ONE layout
/// for each content: the fields in the order of their ids; for each field the streams A, B, C.
pub fn lay_out(max_doc: u32, fields: &mut [Descriptor]) -> Result<Header> {
    if fields.len() as u64 > u64::from(MAX_FIELDS) {
        return Err(Error::Limit(format!("{} fields, at most {MAX_FIELDS}", fields.len())));
    }
    let descriptors_length = fields.len() as u64 * DESCRIPTOR_LEN;
    let mut at = HEADER_LEN + descriptors_length;
    let too_long = || Error::Limit("the map is longer than 2^64 bytes".into());
    for d in fields.iter_mut() {
        for extent in [&mut d.a, &mut d.b, &mut d.c] {
            extent.offset = at;
            at = physical_len(extent.len).and_then(|len| at.checked_add(len)).ok_or_else(too_long)?;
        }
    }
    let file_length = at.checked_add(TRAILER_LEN).ok_or_else(too_long)?;
    let mut bytes = Vec::with_capacity(descriptors_length as usize);
    for d in fields.iter() {
        bytes.extend_from_slice(&d.encode());
    }
    let header = Header {
        field_count: fields.len() as u32,
        max_doc,
        descriptors_offset: HEADER_LEN,
        descriptors_length,
        file_length,
        descriptors_crc: crc32fast::hash(&bytes),
    };
    check_layout(&header, fields)?;
    Ok(header)
}

/// Every rule of the header and the descriptors that needs no read of a stream. `IdMap::open` asks it of a file
/// before it trusts a number of it; the builder asks it of what it is about to write.
pub fn check_layout(header: &Header, fields: &[Descriptor]) -> Result<()> {
    if header.field_count > MAX_FIELDS || fields.len() as u64 != u64::from(header.field_count) {
        return damaged(format!("{} fields (at most {MAX_FIELDS})", header.field_count));
    }
    if header.descriptors_offset != HEADER_LEN || header.descriptors_length != u64::from(header.field_count) * DESCRIPTOR_LEN {
        return damaged("the descriptors are not right after the header, or not 128 bytes for each field");
    }
    let mut at = HEADER_LEN + header.descriptors_length;
    let mut last_id = None;
    for d in fields {
        if last_id.is_some_and(|last| d.field_id <= last) {
            return damaged(format!("field {}: the fields are not in the order of their ids", d.field_id));
        }
        last_id = Some(d.field_id);
        d.check(header.max_doc)?;
        for (name, extent) in [("A", d.a), ("B", d.b), ("C", d.c)] {
            if extent.offset != at {
                return damaged(format!("field {}: stream {name} is at byte {}, not right after the part before it ({at})", d.field_id, extent.offset));
            }
            let Some(end) = physical_len(extent.len).and_then(|len| at.checked_add(len)) else {
                return damaged(format!("field {}: stream {name} ends after the largest number", d.field_id));
            };
            at = end;
        }
    }
    if at.checked_add(TRAILER_LEN) != Some(header.file_length) {
        return damaged(format!("the streams end at byte {at}, and the file is {} bytes", header.file_length));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// The reader
// ---------------------------------------------------------------------------------------------------------------

/// The bytes of a map file (without the footer that Tantivy puts after every file of its own).
pub trait Source {
    fn len(&self) -> u64;
    /// Fills `buf` with the bytes from `at` on. A read past the end is an error.
    fn read_at(&self, at: u64, buf: &mut [u8]) -> io::Result<()>;
}

/// Bytes in memory as a source.
pub struct Mem<T>(pub T);

impl<T: AsRef<[u8]>> Source for Mem<T> {
    fn len(&self) -> u64 {
        self.0.as_ref().len() as u64
    }

    fn read_at(&self, at: u64, buf: &mut [u8]) -> io::Result<()> {
        let bytes = self.0.as_ref();
        let part = usize::try_from(at).ok().and_then(|at| bytes.get(at..)?.get(..buf.len()));
        match part {
            Some(part) => {
                buf.copy_from_slice(part);
                Ok(())
            }
            None => Err(io::Error::new(io::ErrorKind::UnexpectedEof, "a read past the end of the id map")),
        }
    }
}

/// One stream of a field: where it is, and which of its pages had their checksum checked since the open.
struct Stream {
    at: u64,
    len: u64,
    checked: Box<[AtomicU64]>,
}

impl Stream {
    fn new(extent: Extent) -> Stream {
        let pages = extent.len.div_ceil(PAGE);
        let checked = (0..pages.div_ceil(64)).map(|_| AtomicU64::new(0)).collect();
        Stream { at: extent.offset, len: extent.len, checked }
    }

    /// Bytes of the stream, by their place in the stream. The checksum of each page that the read touches is
    /// checked the first time; a page that does not fit its checksum is an error for ever (its bit is never set).
    fn read<S: Source + ?Sized>(&self, src: &S, from: u64, buf: &mut [u8]) -> Result<()> {
        if from.checked_add(buf.len() as u64).is_none_or(|end| end > self.len) {
            return damaged(format!("a read of {} bytes at byte {from} of a stream of {} bytes", buf.len(), self.len));
        }
        let (mut done, mut pos) = (0usize, from);
        while done < buf.len() {
            let page = pos / PAGE;
            let within = (pos % PAGE) as usize;
            let page_len = PAGE.min(self.len - page * PAGE) as usize;
            let take = (page_len - within).min(buf.len() - done);
            let page_at = self.at + page * (PAGE + PAGE_CRC);
            let (word, bit) = ((page / 64) as usize, 1u64 << (page % 64));
            if self.checked[word].load(Ordering::Relaxed) & bit == 0 {
                let mut whole = [0u8; (PAGE + PAGE_CRC) as usize];
                src.read_at(page_at, &mut whole[..page_len + PAGE_CRC as usize])?;
                if crc32fast::hash(&whole[..page_len]) != u32_at(&whole, page_len) {
                    return damaged(format!("the checksum of page {page} of the stream at byte {} does not fit", self.at));
                }
                buf[done..done + take].copy_from_slice(&whole[within..within + take]);
                self.checked[word].fetch_or(bit, Ordering::Relaxed);
            } else {
                src.read_at(page_at + within as u64, &mut buf[done..done + take])?;
            }
            done += take;
            pos += take as u64;
        }
        Ok(())
    }

    /// Value `index` of a bit-packed stream: the bits `index * width` and up, the lowest bit of a byte first.
    fn packed<S: Source + ?Sized>(&self, src: &S, index: u64, width: u32) -> Result<u64> {
        if width == 0 {
            return Ok(0);
        }
        debug_assert!(width <= MAX_WIDTH);
        let Some(bit) = index.checked_mul(u64::from(width)) else {
            return damaged("a place in a bit-packed stream past the largest number");
        };
        let shift = (bit % 8) as u32;
        let bytes = (shift + width).div_ceil(8) as usize;
        let mut raw = [0u8; 8];
        self.read(src, bit / 8, &mut raw[..bytes])?;
        Ok((u64::from_le_bytes(raw) >> shift) & ((1u64 << width) - 1))
    }
}

struct FieldState {
    d: Descriptor,
    a: Stream,
    b: Stream,
    c: Stream,
}

/// An open id map. `open` reads the header and the descriptors only.
pub struct IdMap<S> {
    src: S,
    header: Header,
    fields: Vec<FieldState>,
}

impl<S: Source> IdMap<S> {
    /// Reads and checks the header and the descriptors: 64 + 128 bytes for each field. Nothing of a stream.
    pub fn open(src: S) -> Result<IdMap<S>> {
        let len = src.len();
        if len < HEADER_LEN + TRAILER_LEN {
            return damaged(format!("{len} bytes: shorter than a header and a trailer"));
        }
        let mut head = [0u8; HEADER_LEN as usize];
        src.read_at(0, &mut head)?;
        let header = Header::decode(&head)?;
        if header.file_length != len {
            return damaged(format!("the header says {} bytes, the file has {len}", header.file_length));
        }
        if header.field_count > MAX_FIELDS {
            return damaged(format!("{} fields (at most {MAX_FIELDS})", header.field_count));
        }
        let descriptors_length = u64::from(header.field_count) * DESCRIPTOR_LEN;
        if header.descriptors_offset != HEADER_LEN || header.descriptors_length != descriptors_length {
            return damaged("the descriptors are not right after the header, or not 128 bytes for each field");
        }
        if HEADER_LEN + descriptors_length + TRAILER_LEN > len {
            return damaged("the descriptors end after the file");
        }
        let mut bytes = vec![0u8; descriptors_length as usize];
        src.read_at(HEADER_LEN, &mut bytes)?;
        if crc32fast::hash(&bytes) != header.descriptors_crc {
            return damaged("the checksum of the descriptors does not fit");
        }
        let descriptors = bytes.chunks_exact(DESCRIPTOR_LEN as usize).map(Descriptor::decode).collect::<Result<Vec<_>>>()?;
        check_layout(&header, &descriptors)?;
        let fields = descriptors
            .into_iter()
            .map(|d| FieldState { a: Stream::new(d.a), b: Stream::new(d.b), c: Stream::new(d.c), d })
            .collect();
        Ok(IdMap { src, header, fields })
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    pub fn max_doc(&self) -> u32 {
        self.header.max_doc
    }

    pub fn descriptors(&self) -> impl Iterator<Item = &Descriptor> {
        self.fields.iter().map(|f| &f.d)
    }

    /// The map must be the one of a segment with `max_doc` documents and exactly these fields, in this order.
    pub fn expect(&self, max_doc: u32, field_ids: &[u32]) -> Result<()> {
        if self.header.max_doc != max_doc {
            return damaged(format!("the map is of a segment of {} documents, this one has {max_doc}", self.header.max_doc));
        }
        if !self.descriptors().map(|d| d.field_id).eq(field_ids.iter().copied()) {
            return damaged(format!("the map has not exactly the fields {field_ids:?}"));
        }
        Ok(())
    }

    /// The map of one field. An error when the file has no such field: a reader asks only for a field that the
    /// segment's map must have.
    pub fn field(&self, field_id: u32) -> Result<Field<'_, S>> {
        match self.fields.iter().find(|f| f.d.field_id == field_id) {
            Some(f) => Ok(Field { src: &self.src, max_doc: self.header.max_doc, f }),
            None => damaged(format!("the map has no field {field_id}")),
        }
    }

    /// The whole check, for the builder and for a tool: the SHA-256 of the file, the checksum of every page, every
    /// document of every list, and the one form that a content has (the least widths, no bit after the last
    /// value, a map of lists only when an id has not exactly one document). Reads the whole file.
    pub fn verify(&self) -> Result<Checked> {
        let len = self.header.file_length;
        let mut sha = Sha256::new();
        let mut buf = vec![0u8; 1 << 16];
        let mut at = 0;
        while at < len - TRAILER_LEN {
            let take = ((len - TRAILER_LEN - at) as usize).min(buf.len());
            self.src.read_at(at, &mut buf[..take])?;
            sha.update(&buf[..take]);
            at += take as u64;
        }
        let sha = sha.finish();
        let mut trailer = [0u8; TRAILER_LEN as usize];
        self.src.read_at(len - TRAILER_LEN, &mut trailer)?;
        if sha != trailer {
            return damaged("the SHA-256 of the file does not fit its last 32 bytes");
        }
        let mut fields = Vec::with_capacity(self.fields.len());
        for f in &self.fields {
            // Every page again, whatever was checked before: the bytes can have changed since.
            for stream in [&f.a, &f.b, &f.c] {
                let fresh = Stream::new(Extent { offset: stream.at, len: stream.len });
                let mut pos = 0;
                while pos < fresh.len {
                    let take = PAGE.min(fresh.len - pos) as usize;
                    fresh.read(&self.src, pos, &mut buf[..take])?;
                    pos += take as u64;
                }
            }
            fields.push(Field { src: &self.src, max_doc: self.header.max_doc, f }.verify()?);
        }
        Ok(Checked { file_length: len, sha, fields })
    }
}

/// What the whole check counted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    pub file_length: u64,
    pub sha: [u8; 32],
    pub fields: Vec<FieldChecked>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldChecked {
    pub field_id: u32,
    pub mode: u32,
    pub num_terms: u64,
    pub entries: u64,
    /// The most documents of one id.
    pub max_count: u32,
    /// The ids with a table (more than 128 documents).
    pub long_lists: u64,
    /// The ids of the dictionary with no document.
    pub unused: u64,
}

/// The map of one field.
pub struct Field<'a, S> {
    src: &'a S,
    max_doc: u32,
    f: &'a FieldState,
}

impl<S> Clone for Field<'_, S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S> Copy for Field<'_, S> {}

impl<'a, S: Source> Field<'a, S> {
    pub fn descriptor(&self) -> &'a Descriptor {
        &self.f.d
    }

    pub fn num_terms(&self) -> u64 {
        self.f.d.num_terms
    }

    fn ordinal(&self, ord: u64) -> Result<()> {
        if ord >= self.f.d.num_terms {
            return damaged(format!(
                "field {}: ordinal {ord}, and the map has {} ids: the map is not the one of this column",
                self.f.d.field_id, self.f.d.num_terms
            ));
        }
        Ok(())
    }

    /// How many documents of the segment have the id, deleted ones too: one read, no list is opened. It is the
    /// number that the word list of the field had for the id (`TermInfo::doc_freq`).
    pub fn count(&self, ord: u64) -> Result<u32> {
        self.ordinal(ord)?;
        match self.f.d.mode {
            MODE_UNIQUE => Ok(1),
            _ => {
                let count = self.f.b.packed(self.src, ord, self.f.d.count_width)?;
                if count > u64::from(self.max_doc) {
                    return damaged(format!("field {}: ordinal {ord} has {count} documents, the segment {}", self.f.d.field_id, self.max_doc));
                }
                Ok(count as u32)
            }
        }
    }

    /// The documents of the id, deleted ones too, in order.
    pub fn list(&self, ord: u64) -> Result<List<'a, S>> {
        self.ordinal(ord)?;
        let id = self.f.d.field_id;
        let mut list = List {
            src: self.src,
            lists: &self.f.c,
            field_id: id,
            max_doc: self.max_doc,
            count: 0,
            given: 0,
            kind: Kind::Short { from: 0, to: 0 },
            docs: [0; RUN as usize],
            first: 0,
            len: 0,
            decoded: 0,
            probes: 0,
        };
        if self.f.d.mode == MODE_UNIQUE {
            let doc = self.f.a.packed(self.src, ord, self.f.d.doc_width)?;
            if doc >= u64::from(self.max_doc) {
                return damaged(format!("field {id}: ordinal {ord} is on document {doc}, the segment has {}", self.max_doc));
            }
            list.count = 1;
            list.docs[0] = doc as u32;
            list.len = 1;
            list.decoded = 1;
            return Ok(list);
        }
        let count = self.count(ord)?;
        let from = self.f.a.packed(self.src, ord, self.f.d.offset_width)?;
        let to = self.f.a.packed(self.src, ord + 1, self.f.d.offset_width)?;
        if from > to || to > self.f.c.len {
            return damaged(format!("field {id}: the list of ordinal {ord} is from byte {from} to {to} of {}", self.f.c.len));
        }
        let bytes = to - from;
        list.count = count;
        if count <= RUN {
            // An id with no document has no byte; a document is 1 to 5 bytes.
            if bytes < u64::from(count) || bytes > u64::from(count) * MAX_VARINT as u64 {
                return damaged(format!("field {id}: ordinal {ord} has {count} documents in {bytes} bytes"));
            }
            list.kind = Kind::Short { from, to };
            return Ok(list);
        }
        let runs = count.div_ceil(RUN);
        let table_len = TABLE_HEAD + CHECKPOINT_LEN * u64::from(runs);
        if bytes < table_len + u64::from(count) || bytes > table_len + u64::from(count) * MAX_VARINT as u64 {
            return damaged(format!("field {id}: ordinal {ord} has {count} documents in {bytes} bytes"));
        }
        let mut head = [0u8; TABLE_HEAD as usize];
        self.f.c.read(self.src, from, &mut head)?;
        if u32::from_le_bytes(head) != runs {
            return damaged(format!("field {id}: ordinal {ord} has {count} documents and a table of {} runs", u32::from_le_bytes(head)));
        }
        list.kind = Kind::Long { table: from + TABLE_HEAD, steps: from + table_len, steps_len: bytes - table_len, runs };
        Ok(list)
    }

    /// The documents of the id that are alive, in order. `alive` is the alive bits of the searcher that the
    /// caller holds: never keep the result for another searcher.
    pub fn live<F: Fn(u32) -> bool>(&self, ord: u64, alive: F) -> Result<Live<'a, S, F>> {
        Ok(Live { list: self.list(ord)?, alive })
    }

    fn verify(&self) -> Result<FieldChecked> {
        let d = &self.f.d;
        let id = d.field_id;
        let mut out = FieldChecked { field_id: id, mode: d.mode, num_terms: d.num_terms, entries: 0, max_count: 0, long_lists: 0, unused: 0 };
        let no_bits_after = |stream: &Stream, values: u64, width: u32| -> Result<()> {
            let used = values * u64::from(width) % 8;
            if used != 0 {
                let mut last = [0u8; 1];
                stream.read(self.src, stream.len - 1, &mut last)?;
                if last[0] >> used != 0 {
                    return damaged(format!("field {id}: bits after the last value of a stream"));
                }
            }
            Ok(())
        };
        match d.mode {
            MODE_EMPTY => {}
            MODE_UNIQUE => {
                for ord in 0..d.num_terms {
                    let doc = self.f.a.packed(self.src, ord, d.doc_width)?;
                    if doc >= u64::from(self.max_doc) {
                        return damaged(format!("field {id}: ordinal {ord} is on document {doc}, the segment has {}", self.max_doc));
                    }
                }
                no_bits_after(&self.f.a, d.num_terms, d.doc_width)?;
                out.entries = d.num_terms;
                out.max_count = 1;
            }
            _ => {
                let mut all_one = true;
                let mut end = 0;
                for ord in 0..d.num_terms {
                    let from = self.f.a.packed(self.src, ord, d.offset_width)?;
                    if from != end {
                        return damaged(format!("field {id}: the list of ordinal {ord} starts at byte {from}, the one before it ends at {end}"));
                    }
                    end = self.f.a.packed(self.src, ord + 1, d.offset_width)?;
                    let mut list = self.list(ord)?;
                    let mut n = 0u32;
                    while list.next()?.is_some() {
                        n += 1;
                    }
                    if n != list.count() {
                        return damaged(format!("field {id}: ordinal {ord} gave {n} documents of {}", list.count()));
                    }
                    out.entries += u64::from(n);
                    out.max_count = out.max_count.max(n);
                    out.long_lists += u64::from(n > RUN);
                    out.unused += u64::from(n == 0);
                    all_one &= n == 1;
                }
                if end != self.f.c.len {
                    return damaged(format!("field {id}: the last list ends at byte {end} of {}", self.f.c.len));
                }
                if out.entries != d.entry_count {
                    return damaged(format!("field {id}: the lists have {} documents, the descriptor says {}", out.entries, d.entry_count));
                }
                if bits(u64::from(out.max_count)) != d.count_width {
                    return damaged(format!("field {id}: the width of the counts is {}, the largest count is {}", d.count_width, out.max_count));
                }
                if all_one {
                    return damaged(format!("field {id}: every id has one document, and the map is not the one of that mode"));
                }
                no_bits_after(&self.f.a, d.num_terms + 1, d.offset_width)?;
                no_bits_after(&self.f.b, d.num_terms, d.count_width)?;
            }
        }
        Ok(out)
    }
}

#[derive(Clone, Copy)]
enum Kind {
    /// At most 128 documents: the steps are the bytes `from..to` of the lists.
    Short { from: u64, to: u64 },
    /// More: `table` is the first row of the table, `steps` the first byte after the table.
    Long { table: u64, steps: u64, steps_len: u64, runs: u32 },
}

/// The documents of one id, deleted ones too, in order: a cursor that only goes on. It holds one run of at most 128
/// documents at a time.
pub struct List<'a, S> {
    src: &'a S,
    lists: &'a Stream,
    field_id: u32,
    max_doc: u32,
    count: u32,
    /// How many documents the cursor has gone over: the place of the next one in the list.
    given: u32,
    kind: Kind,
    /// The run that is read: the documents `first .. first + len` of the list.
    docs: [u32; RUN as usize],
    first: u32,
    len: u32,
    decoded: u64,
    probes: u64,
}

impl<S: Source> List<'_, S> {
    /// How many documents the list has, deleted ones too.
    pub fn count(&self) -> u32 {
        self.count
    }

    /// The work so far: documents read from their bytes, and rows of a table read. For tests of the cost of a seek.
    pub fn work(&self) -> (u64, u64) {
        (self.decoded, self.probes)
    }

    /// The next document, or `None` after the last.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<u32>> {
        if self.given >= self.count {
            return Ok(None);
        }
        if self.given >= self.first + self.len {
            self.load(self.given / RUN)?;
        }
        let doc = self.docs[(self.given - self.first) as usize];
        self.given += 1;
        Ok(Some(doc))
    }

    /// Goes on to the first document that is `target` or more, and gives it; `None` when the list has none. It never
    /// goes back: a target below a document that the cursor went over gives the next document. A long list
    /// reads rows of its table and then one run: at most 128 documents.
    pub fn seek(&mut self, target: u32) -> Result<Option<u32>> {
        if self.given >= self.count {
            return Ok(None);
        }
        if self.len == 0 {
            if let Kind::Short { .. } = self.kind {
                self.load(0)?;
            }
        }
        if self.given < self.first + self.len {
            let run = &self.docs[..self.len as usize];
            if target <= run[run.len() - 1] {
                let from = (self.given - self.first) as usize;
                let at = from + run[from..].partition_point(|doc| *doc < target);
                self.given = self.first + at as u32 + 1;
                return Ok(Some(run[at]));
            }
        }
        let Kind::Long { runs, .. } = self.kind else {
            self.given = self.count;
            return Ok(None);
        };
        // The first run that is not read yet. The run with the next document, when none is read.
        let (mut low, mut high) = (if self.len > 0 { self.first / RUN + 1 } else { 0 }, runs);
        while low < high {
            let middle = low + (high - low) / 2;
            if self.row(middle)?.0 < target {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        if low == runs {
            self.given = self.count;
            return Ok(None);
        }
        self.load(low)?;
        let run = &self.docs[..self.len as usize];
        let at = run.partition_point(|doc| *doc < target);
        if at == run.len() {
            return damaged(format!("field {}: a run of a list ends before the document its table names", self.field_id));
        }
        self.given = self.first + at as u32 + 1;
        Ok(Some(run[at]))
    }

    /// Row `run` of the table of a long list: its last document, the last document before the run, the byte of its
    /// first step (from the first byte after the table).
    fn row(&mut self, run: u32) -> Result<(u32, u32, u64)> {
        let Kind::Long { table, .. } = self.kind else {
            return damaged("a list with no table was asked for a row");
        };
        let mut raw = [0u8; CHECKPOINT_LEN as usize];
        self.lists.read(self.src, table + u64::from(run) * CHECKPOINT_LEN, &mut raw)?;
        self.probes += 1;
        Ok((u32_at(&raw, 0), u32_at(&raw, 4), u64_at(&raw, 8)))
    }

    /// Reads run `run` into `docs`, and checks every byte of it.
    fn load(&mut self, run: u32) -> Result<()> {
        let id = self.field_id;
        let bad = |what: String| -> Result<()> { damaged(format!("field {id}: {what}")) };
        let (at, bytes, n, before, last) = match self.kind {
            Kind::Short { from, to } => {
                if run != 0 {
                    return bad(format!("run {run} of a list with no table"));
                }
                (from, to - from, self.count, 0, None)
            }
            Kind::Long { steps, steps_len, runs, .. } => {
                if run >= runs {
                    return bad(format!("run {run} of a list of {runs} runs"));
                }
                let (last, before, from) = self.row(run)?;
                let to = if run + 1 < runs { self.row(run + 1)?.2 } else { steps_len };
                let n = if run + 1 < runs { RUN } else { self.count - run * RUN };
                if from >= to || to > steps_len || to - from < u64::from(n) || to - from > u64::from(n) * MAX_VARINT as u64 {
                    return bad(format!("run {run} of a list has {n} documents in the bytes {from} to {to} of {steps_len}"));
                }
                if run == 0 && (from != 0 || before != 0) {
                    return bad("the first run of a list does not start at its first byte".into());
                }
                // The run before this one is in `docs` when the cursor walks: its last document is known.
                if run > 0 && self.len == RUN && self.first == (run - 1) * RUN && self.docs[RUN as usize - 1] != before {
                    return bad(format!("run {run} of a list does not go on after the run before it"));
                }
                (steps + from, to - from, n, before, Some(last))
            }
        };
        let mut raw = [0u8; RUN as usize * MAX_VARINT];
        let raw = &mut raw[..bytes as usize];
        self.lists.read(self.src, at, raw)?;
        let mut pos = 0usize;
        let mut doc = u64::from(before);
        for i in 0..n as usize {
            let mut step = 0u64;
            let mut shift = 0;
            loop {
                let Some(&byte) = raw.get(pos) else {
                    return bad(format!("run {run} of a list ends inside a number"));
                };
                pos += 1;
                step |= u64::from(byte & 0x7f) << shift;
                if byte & 0x80 == 0 {
                    // One form for each number: no 0 byte at the end of a number of several bytes.
                    if byte == 0 && shift > 0 {
                        return bad(format!("run {run} of a list has a number with a byte too many"));
                    }
                    break;
                }
                shift += 7;
                if shift >= 7 * MAX_VARINT as u32 {
                    return bad(format!("run {run} of a list has a number of more than {MAX_VARINT} bytes"));
                }
            }
            // The first number of a list is its first document. Every other one is a step, and a step is never 0.
            if step == 0 && (i > 0 || run > 0) {
                return bad(format!("run {run} of a list has a document twice"));
            }
            doc += step;
            if doc >= u64::from(self.max_doc) {
                return bad(format!("run {run} of a list has document {doc}, the segment has {}", self.max_doc));
            }
            self.docs[i] = doc as u32;
        }
        if pos != raw.len() {
            return bad(format!("run {run} of a list has {} bytes after its last document", raw.len() - pos));
        }
        if last.is_some_and(|last| u64::from(last) != doc) {
            return bad(format!("run {run} of a list ends with document {doc}, its table says {}", last.unwrap_or(0)));
        }
        self.first = run * RUN;
        self.len = n;
        self.decoded += u64::from(n);
        Ok(())
    }
}

/// The documents of one id that are alive, in order.
pub struct Live<'a, S, F> {
    list: List<'a, S>,
    alive: F,
}

impl<S: Source, F: Fn(u32) -> bool> Live<'_, S, F> {
    /// How many documents the id has in the segment, deleted ones too (what a word list calls its document frequency).
    pub fn physical_count(&self) -> u32 {
        self.list.count()
    }

    pub fn work(&self) -> (u64, u64) {
        self.list.work()
    }

    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<u32>> {
        while let Some(doc) = self.list.next()? {
            if (self.alive)(doc) {
                return Ok(Some(doc));
            }
        }
        Ok(None)
    }

    /// The first alive document that is `target` or more.
    pub fn seek(&mut self, target: u32) -> Result<Option<u32>> {
        match self.list.seek(target)? {
            Some(doc) if (self.alive)(doc) => Ok(Some(doc)),
            Some(_) => self.next(),
            None => Ok(None),
        }
    }
}
