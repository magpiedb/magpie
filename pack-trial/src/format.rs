//! The pack file, format 1: its numbers, its hard limits and its footer. In words: crates/core/docs/pack-design.md,
//! "The format", the one copy of that page.
//!
//! file = parts, one after the other with no gap, then the footer. Numbers are varints (7 bits a byte, low first) but
//! in the footer and for checksums (CRC-32, little-endian). A packed block is one zstd frame.
use crate::util::*;

pub const MAGIC: &[u8; 8] = b"MAGPACK\0";
pub const FORMAT: u32 = 1;
/// The rules of words and positions (tokenizer.rs of the engine): the lists are right for these rules only. In the
/// product this number stands next to the tokenizer.
pub const TOKENIZER: u32 = 1;
/// The store schemas whose packs this program reads. The number says only which build wrote the file: what the bytes mean
/// is said by `FORMAT` and `TOKENIZER`. A step of the store schema that changes nothing in a pack adds its number here
/// (the test `schemas` fails until somebody did); one that changes the meaning of a pack also raises one of the two.
/// 14: the schema of this engine; 15: its next one (the feature `test-next-format`), so the trial has two.
pub const SCHEMAS: &[u32] = &[14, 15];
/// Where the start text is: in this file. No other place is known yet.
pub const START_HERE: u32 = 0;

// The hard limits. The writer keeps them, the reader tests each before it reserves memory.
/// Plain bytes of a frame, so also of the largest row.
pub const MAX_FRAME: usize = 4 << 20;
pub const MAX_FRAME_RUNS: usize = 4096;
pub const MAX_RUN_ROWS: usize = 8192;
pub const MAX_PACK_ROWS: usize = 1 << 19;
/// Plain bytes of a page of names or of rows: a page ends after the key that fills it, and the rows of one key take
/// at most 4 bytes for each row of the pack.
pub const MAX_PAGE: usize = 4 * MAX_PACK_ROWS + (64 << 10);
pub const MAX_START: usize = 4 << 20;
/// Plain bytes of the directory, of each table of pages, and of the popular blocks.
pub const MAX_TABLE: usize = 8 << 20;
/// Popular blocks: each has a set of rows in memory.
pub const MAX_BLOCKS: usize = 256;
/// Bytes of sets of rows that one lookup in a list holds. The common keys over it count as keys that are not common.
pub const MAX_SETS: usize = 48 << 20;
/// Lists of longer keys: 2 to 16 words.
pub const MAX_LISTS: usize = 15;
/// Bytes of a word in list 1. The tokenizer leaves out a word of 256 bytes or more BEFORE it makes the letters small, and
/// a small letter can have more bytes (`Ⱥ` 2, `ⱥ` 3): the longest word has 382 (the test `longest_word`). The limit is far
/// over it, so new letters in a later Unicode do not make a writer whose file no reader takes.
pub const MAX_WORD: usize = 1023;
const MAX_FOOTER: usize = 4096;

/// What a part holds.
pub const FRAMES: u16 = 1;
pub const START: u16 = 2;
pub const DIRECTORY: u16 = 3;
pub const WORD_PAGES: u16 = 4;
pub const WORD_NAMES: u16 = 5;
pub const WORD_ROWS: u16 = 6;
pub const KEY_PAGES: u16 = 7;
pub const KEY_NAMES: u16 = 8;
pub const KEY_ROWS: u16 = 9;
pub const BLOCKS: u16 = 10;
/// A reader that does not know the part may go on: its answers are right without it.
pub const SKIP: u16 = 1;
/// The bits of the special characters that a frame can name (`runs.rs` `special`).
pub const SPECIAL: u8 = 7;
/// The first bytes of a dictionary that zstd made itself: a start text that begins so would be read as one.
pub const TRAINED: [u8; 4] = [0x37, 0xA4, 0x30, 0xEC];

/// `plain`: the bytes when it is unpacked; 0: the part is not one packed block. `crc`: of the bytes in the file.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece { pub kind: u16, pub flags: u16, pub crc: u32, pub at: u64, pub len: u64, pub plain: u64 }
#[derive(Clone, Debug, PartialEq)]
pub struct Footer { pub format: u32, pub schema: u32, pub tokenizer: u32, pub start_in: u32, pub id: u64, pub generation: u32, pub rows: u32, pub runs: u32, pub frames: u32, pub parts: Vec<Piece> }

const HEAD: usize = 6 * 4 + 8 + 3 * 4;
const PIECE: usize = 32;
/// The last bytes of the file: the length of the footer before them, its checksum, the magic.
pub const TAIL: usize = 16;

/// The most bytes that a packed block with this many plain bytes can have.
pub fn packed_bound(plain: usize) -> usize { zstd::zstd_safe::compress_bound(plain) }

impl Footer {
    pub fn bytes(&self) -> Vec<u8> {
        let mut b = vec![];
        for x in [self.format, self.schema, self.tokenizer, self.start_in] { b.extend(x.to_le_bytes()) }
        b.extend(self.id.to_le_bytes());
        for x in [self.generation, self.rows, self.runs, self.frames, self.parts.len() as u32] { b.extend(x.to_le_bytes()) }
        for p in &self.parts {
            for x in [p.kind, p.flags] { b.extend(x.to_le_bytes()) }
            b.extend(p.crc.to_le_bytes());
            for x in [p.at, p.len, p.plain] { b.extend(x.to_le_bytes()) }
        }
        let (n, crc) = (b.len() as u32, crc32fast::hash(&b));
        b.extend(n.to_le_bytes());
        b.extend(crc.to_le_bytes());
        b.extend(MAGIC);
        b
    }
    /// The footer of a file of `size` bytes. `read(place, bytes)`.
    pub fn read(size: u64, read: impl Fn(u64, usize) -> Res<Vec<u8>>) -> Res<Footer> {
        let Some(end) = size.checked_sub(TAIL as u64) else { return bad("a pack file is too short") };
        let t = read(end, TAIL)?;
        let mut t = t.as_slice();
        let (n, crc) = (get32(&mut t)? as usize, get32(&mut t)?);
        if t != MAGIC { return bad("this file is no pack, or its end is damaged") }
        if n > MAX_FOOTER || n < HEAD || n as u64 > end { return bad("the footer of a pack has a wrong length") }
        let b = read(end - n as u64, n)?;
        if crc32fast::hash(&b) != crc { return bad("the footer of a pack is damaged") }
        let mut b = b.as_slice();
        let get64 = |b: &mut &[u8]| -> Res<u64> { Ok(u64::from_le_bytes(cut(b, 8)?.try_into()?)) };
        let format = get32(&mut b)?;
        if format != FORMAT { return bad(format!("a pack of format {format}, and this program reads format {FORMAT}")) }
        let (schema, tokenizer, start_in, id) = (get32(&mut b)?, get32(&mut b)?, get32(&mut b)?, get64(&mut b)?);
        if tokenizer != TOKENIZER { return bad(format!("the lists of a pack are made with tokenizer {tokenizer}, and this program has {TOKENIZER}")) }
        if start_in != START_HERE { return bad(format!("the start text of a pack is in a place that is not known: {start_in}")) }
        let (generation, rows, runs, frames, parts) = (get32(&mut b)?, get32(&mut b)?, get32(&mut b)?, get32(&mut b)?, get32(&mut b)? as usize);
        if rows as usize > MAX_PACK_ROWS || runs > rows || frames > runs { return bad("the footer of a pack has wrong numbers of rows") }
        if b.len() != parts * PIECE { return bad("the footer of a pack has another number of parts") }
        let (mut list, mut next) = (vec![], 0u64);
        for _ in 0..parts {
            let k = get32(&mut b)?;
            let p = Piece { kind: k as u16, flags: (k >> 16) as u16, crc: get32(&mut b)?, at: get64(&mut b)?, len: get64(&mut b)?, plain: get64(&mut b)? };
            if p.flags & !SKIP != 0 { return bad(format!("a part of a pack has a flag that is not known: {}", p.flags)) }
            if p.at != next || p.len > end - n as u64 - next { return bad("the parts of a pack do not follow each other") }
            if !(FRAMES..=BLOCKS).contains(&p.kind) && p.flags & SKIP == 0 { return bad(format!("a pack has a part of kind {} that this program must know", p.kind)) }
            if list.iter().any(|q: &Piece| q.kind == p.kind) { return bad("a pack has two parts of one kind") }
            next += p.len;
            list.push(p);
        }
        if next != end - n as u64 { return bad("the parts of a pack do not fill its file") }
        Ok(Footer { format, schema, tokenizer, start_in, id, generation, rows, runs, frames, parts: list })
    }
    pub fn part(&self, kind: u16) -> Option<&Piece> { self.parts.iter().find(|p| p.kind == kind) }
}

// ---- the rows of one run that have a key ----
//
// Of the `n` rows that can have it (every row of the run; for a list of longer keys the rows that have both parts of
// the key) the main tree starts at the `m`th (the largest tree of inputs, `runs.rs` `tree_order`). Most sets are "all
// of them" or "from row k of the main tree to the end".
// `ends`: 0: all of them. Else (0: no row at the end; or 1 + where in the main tree the last rows start) * 2 + (there
// are other rows). `others`: how many intervals, one less; for each the rows between * 2 + (longer than one row), and
// for a longer one its length less 2.

pub fn code(has: &[bool], m: usize, ends: &mut Vec<u8>, others: &mut Vec<u8>) {
    if has.iter().all(|x| *x) { ends.push(0); return }
    let (mut k, mut c) = (has.len(), 0);
    while k > m && has[k - 1] { k -= 1 }
    if k < has.len() { c = k - m + 1 }
    let (mut l, mut i) = (vec![], 0);
    while i < k {
        if !has[i] { i += 1; continue }
        let a = i;
        while i < k && has[i] { i += 1 }
        l.push((a, i));
    }
    vput(ends, c as u64 * 2 + !l.is_empty() as u64);
    if l.is_empty() { return }
    vput(others, l.len() as u64 - 1);
    let mut last = 0;
    for (a, b) in l {
        vput(others, (a - last) as u64 * 2 + (b - a > 1) as u64);
        if b - a > 1 { vput(others, (b - a - 2) as u64) }
        last = b;
    }
}
/// Reads what `code` wrote, but for its first number `e`: `put(a, b)` for each interval. `put` None: goes past it.
#[inline]
pub fn decode(e: u64, others: &mut &[u8], nm: Option<(usize, usize)>, mut put: impl FnMut(usize, usize)) -> Res<()> {
    let wrong = || bad("a list of a pack names rows that its run does not have");
    if e == 0 { if let Some((n, _)) = nm { put(0, n) } return Ok(()) }
    if let (Some((n, m)), true) = (nm, e > 1) {
        let k = m as u64 + (e >> 1) - 1;
        if k >= n as u64 { return wrong() }
        put(k as usize, n);
    }
    if e & 1 == 0 { return Ok(()) }
    let mut at = 0u64;
    for _ in 0..=vget(others)? {
        let x = vget(others)?;
        at = at.saturating_add(x >> 1);
        let to = at.saturating_add(1 + if x & 1 == 1 { vget(others)?.saturating_add(1) } else { 0 });
        if let Some((n, _)) = nm { if to > n as u64 { return wrong() } put(at as usize, to as usize) }
        at = to;
    }
    Ok(())
}

/// The longest word that the tokenizer can give fits (`gate0 unit`): each character that becomes longer when its letter
/// is made small, in words of the most bytes; and this program's own schema is one that it reads.
pub fn longest_word() {
    let (mut most, mut chars) = (0, 0);
    for c in '\0'..=char::MAX {
        let (a, b) = (c.len_utf8(), c.to_lowercase().map(char::len_utf8).sum::<usize>());
        assert!(2 * b <= 3 * a, "{:x} grows from {a} to {b} bytes", c as u32);
        if b <= a { continue }
        chars += 1;
        let k = (crate::tokenizer::MAX_WORD_BYTES - 1) / a;
        let w = c.to_string().repeat(k) + &"a".repeat(crate::tokenizer::MAX_WORD_BYTES - 1 - k * a);
        for (_, w) in crate::rules::tokenize(&w) { most = most.max(w.len()) }
    }
    assert!(most == 382 && most <= MAX_WORD, "the longest word has {most} bytes");
    println!("the longest word has {most} bytes; {chars} characters grow, Unicode {:?}", char::UNICODE_VERSION);
}
pub fn schemas() {
    assert!(SCHEMAS.windows(2).all(|w| w[0] < w[1]) && SCHEMAS.contains(&magpiedb::internals::SCHEMA_VERSION), "decide what the new schema of the store means for a pack");
}

pub fn rows_of_a_run() {
    let mut r = crate::synth::Rng(5);
    for i in 0..20_000 {
        let n = 1 + r.below(if i % 10 == 0 { 400 } else { 12 });
        let (m, p) = (r.below(n + 1), 1 + r.below(4));
        let mut has: Vec<bool> = (0..n).map(|_| r.one_in(p)).collect();
        if r.one_in(2) { let k = r.below(n); has[k..].fill(true) }
        if !has.contains(&true) { continue }
        let (mut a, mut b) = (vec![], vec![]);
        code(&has, m, &mut a, &mut b);
        let (mut got, mut s, mut t) = (vec![false; n], a.as_slice(), b.as_slice());
        let e = vget(&mut s).unwrap();
        decode(e, &mut t, Some((n, m)), |a, b| got[a..b].fill(true)).unwrap();
        assert!(got == has && s.is_empty() && t.is_empty());
        let mut t = b.as_slice();
        decode(e, &mut t, None, |_, _| panic!()).unwrap();
        assert!(t.is_empty());
    }
}
