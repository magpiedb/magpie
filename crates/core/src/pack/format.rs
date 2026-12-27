//! The pack file, format 1: its numbers, its hard limits and its footer. In words: `docs/pack-design.md`, section 3,
//! the one copy of that page.
//!
//! file = parts, one after the other with no gap, then the footer, then a tail of 16 bytes. Numbers are varints (7
//! bits a byte, the low bits first), but in the footer and for checksums (CRC-32, little-endian). A packed block is
//! one zstd frame.
//!
//! Both the reader and the writer of a pack use this file, and nothing else of each other.

use std::fmt;

pub const MAGIC: &[u8; 8] = b"MAGPACK\0";
pub const FORMAT: u32 = 1;
/// The rules of words and positions (`tokenizer.rs`): the lists, the blocks and the masks of a pack are right for
/// these rules only. It grows with every change of a word or of a position.
pub const TOKENIZER: u32 = 1;
/// The store schemas whose packs this build reads. The number says only which build wrote the file: what the bytes
/// mean is said by `FORMAT` and `TOKENIZER`. A step of the store schema that changes nothing in a pack adds its number
/// here (the test `the_list_of_schemas_ends_at_this_build` fails until somebody did); one that changes the meaning
/// of a pack also raises one of the two.
pub const SCHEMAS: &[u32] = if cfg!(feature = "test-next-format") { &[14, 15] } else { &[14] };
/// Where the start text is: in this file. No other place is known yet.
pub const START_HERE: u32 = 0;

// The hard limits (section 3.10). The writer keeps them, a reader tests each before it reserves memory.
/// Plain bytes of a frame, so also of the largest row.
pub const MAX_FRAME: usize = 4 << 20;
pub const MAX_FRAME_RUNS: usize = 4096;
pub const MAX_RUN_ROWS: usize = 8192;
pub const MAX_PACK_ROWS: usize = 1 << 19;
/// Plain bytes of a page of names or of rows: a page ends after the key that fills it, and the rows of one key take
/// at most 4 bytes for each row of the pack.
pub const MAX_PAGE: usize = 4 * MAX_PACK_ROWS + (64 << 10);
pub const MAX_START: usize = 4 << 20;
/// Plain bytes of the directory, of each part of tables of pages, and of the popular blocks.
pub const MAX_TABLE: usize = 8 << 20;
/// Popular blocks: each has a set of rows in memory.
pub const MAX_BLOCKS: usize = 256;
/// Bytes of sets of rows that one lookup in a list holds. The common keys over it count as keys that are not common.
pub const MAX_SETS: usize = 48 << 20;
/// Lists of longer keys: 2 to 16 words.
pub const MAX_LISTS: usize = 15;
/// Bytes of a word in list 1. The tokenizer leaves out a word of 256 bytes or more BEFORE it makes the letters small,
/// and a small letter can have more bytes (U+023A: 2, its small form: 3): the longest word has 382 (the test
/// `the_longest_word_fits`). The limit is far over it, so new letters of a later Unicode do not make a writer whose
/// file no reader takes.
pub const MAX_WORD: usize = 1023;
/// Bytes of the footer, without the tail.
pub const MAX_FOOTER: usize = 4096;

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
/// A flag of a part: a reader that does not know the part may go on, its answers are right without it.
pub const SKIP: u16 = 1;
/// The second number of KEY_PAGES that this build writes and reads: the lists have the rows of their common keys.
pub const KEY_ROWS_HERE: u64 = 1;
/// The bits of the mask of a frame: a text of it has ß or ẞ (1), İ (2), the Kelvin sign U+212A (4).
pub const SPECIAL: u8 = 7;
/// The first bytes of a dictionary that zstd made itself: a start text that begins so would be read as one.
pub const TRAINED: [u8; 4] = [0x37, 0xA4, 0x30, 0xEC];

/// What went wrong with a pack.
#[derive(Debug)]
pub enum Fault {
    /// The system refused a read or a write.
    Io(std::io::Error),
    /// A file is not what the format says: damaged, cut, of another format, or made by a wrong writer.
    Wrong(String),
    /// A file is right in form and says something else than its source (the check before a publish).
    Differs(String),
    /// A pack cannot be made inside the limits of the format. No file is left, and its traces stay live.
    Limit(String),
}
impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Fault::Io(e) => write!(f, "pack: io: {e}"),
            Fault::Wrong(m) | Fault::Differs(m) | Fault::Limit(m) => write!(f, "pack: {m}"),
        }
    }
}
impl std::error::Error for Fault {}
impl From<std::io::Error> for Fault {
    fn from(e: std::io::Error) -> Fault {
        Fault::Io(e)
    }
}
impl From<Short> for Fault {
    fn from(e: Short) -> Fault {
        Fault::Wrong(e.to_string())
    }
}
impl From<std::str::Utf8Error> for Fault {
    fn from(_: std::str::Utf8Error) -> Fault {
        Fault::Wrong("a text of a pack is not UTF-8".into())
    }
}

pub type Res<T> = std::result::Result<T, Fault>;
/// A file that is not what the format says.
pub fn bad<T>(m: impl fmt::Display) -> Res<T> {
    Err(Fault::Wrong(m.to_string()))
}

// ---- numbers ----

pub fn vput(b: &mut Vec<u8>, mut n: u64) {
    while n >= 128 {
        b.push(n as u8 | 128);
        n >>= 7;
    }
    b.push(n as u8);
}
/// The bytes of a part of a file end before its content does, or a number is not in its one form (`vget`).
#[derive(Debug)]
pub struct Short;
impl fmt::Display for Short {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a part of a pack ends too early, or has a number that is too long")
    }
}
impl std::error::Error for Short {}
/// Reads a number from the front of `b`. A wrong file is an error, never a panic. Each number has one form, the
/// shortest: its last byte is 0 only when it is its only byte, and it has no bit over 64.
#[inline]
pub fn vget(b: &mut &[u8]) -> Result<u64, Short> {
    let (mut n, mut s) = (0u64, 0);
    for (i, c) in b.iter().take(10).enumerate() {
        n |= ((c & 127) as u64) << s;
        if *c < 128 {
            if (i > 0 && *c == 0) || (i == 9 && *c > 1) {
                return Err(Short);
            }
            *b = &b[i + 1..];
            return Ok(n);
        }
        s += 7;
    }
    Err(Short)
}
/// A number of the file that must not be over a limit.
pub fn upto(b: &mut &[u8], most: usize, what: &str) -> Res<usize> {
    let n = vget(b)?;
    if n > most as u64 {
        return bad(format!("a pack has {n} {what}, over the limit of {most}"));
    }
    Ok(n as usize)
}
/// The first `n` bytes of `b`, taken off it.
pub fn cut<'a>(b: &mut &'a [u8], n: usize) -> Result<&'a [u8], Short> {
    if n > b.len() {
        return Err(Short);
    }
    let (a, z) = b.split_at(n);
    *b = z;
    Ok(a)
}
pub fn get32(b: &mut &[u8]) -> Result<u32, Short> {
    Ok(u32::from_le_bytes(cut(b, 4)?.try_into().expect("4 bytes")))
}
pub fn get64(b: &mut &[u8]) -> Result<u64, Short> {
    Ok(u64::from_le_bytes(cut(b, 8)?.try_into().expect("8 bytes")))
}
pub fn zig(n: i64) -> u64 {
    ((n << 1) ^ (n >> 63)) as u64
}
pub fn zag(n: u64) -> i64 {
    (n >> 1) as i64 ^ -((n & 1) as i64)
}

/// A sign after which the tokenizer is in its start state, whatever comes next: an ASCII byte that is no letter, no
/// digit and no backslash. A shared part of an input ends with one (section 3.5), and so does a popular block.
#[inline]
pub fn plain(b: u8) -> bool {
    b < 0x80 && !b.is_ascii_alphanumeric() && b != b'\\'
}

/// The most bytes that a packed block with this many plain bytes can have: the bound of zstd (section 3.10).
pub fn packed_bound(plain: usize) -> usize {
    plain + (plain >> 8) + if plain < (128 << 10) { ((128 << 10) - plain) >> 11 } else { 0 }
}

// ---- the footer ----

/// One part, as the footer names it. `plain`: its bytes when it is unpacked; 0: the part is not one packed block.
/// `crc`: of its bytes in the file.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub kind: u16,
    pub flags: u16,
    pub crc: u32,
    pub at: u64,
    pub len: u64,
    pub plain: u64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Footer {
    pub format: u32,
    pub schema: u32,
    pub tokenizer: u32,
    pub start_in: u32,
    pub id: u64,
    pub generation: u32,
    pub rows: u32,
    pub runs: u32,
    pub frames: u32,
    pub parts: Vec<Piece>,
}

/// Bytes of the footer before its parts, and of each part in it.
const HEAD: usize = 6 * 4 + 8 + 3 * 4;
const PIECE: usize = 32;
/// The last bytes of the file: the length of the footer before them, its checksum, the magic.
pub const TAIL: usize = 16;

impl Footer {
    /// The footer and the tail, as they stand at the end of the file.
    pub fn bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(HEAD + PIECE * self.parts.len() + TAIL);
        for x in [self.format, self.schema, self.tokenizer, self.start_in] {
            b.extend(x.to_le_bytes());
        }
        b.extend(self.id.to_le_bytes());
        for x in [self.generation, self.rows, self.runs, self.frames, self.parts.len() as u32] {
            b.extend(x.to_le_bytes());
        }
        for p in &self.parts {
            for x in [p.kind, p.flags] {
                b.extend(x.to_le_bytes());
            }
            b.extend(p.crc.to_le_bytes());
            for x in [p.at, p.len, p.plain] {
                b.extend(x.to_le_bytes());
            }
        }
        let (n, crc) = (b.len() as u32, crc32fast::hash(&b));
        b.extend(n.to_le_bytes());
        b.extend(crc.to_le_bytes());
        b.extend(MAGIC);
        b
    }
    /// The footer of a file of `size` bytes. `read(place, bytes)` gives bytes of the file. Tested here: the tail, the
    /// checksum, the format and the tokenizer, the place of the start text, the numbers of rows, and that the parts
    /// fill the file in their order with known flags and no kind twice. Not tested here: the schema (`SCHEMAS`),
    /// the pack id and the generation, and which kinds are there.
    pub fn read(size: u64, read: impl Fn(u64, usize) -> Res<Vec<u8>>) -> Res<Footer> {
        let Some(end) = size.checked_sub(TAIL as u64) else { return bad("a pack file is too short") };
        let t = read(end, TAIL)?;
        let mut t = t.as_slice();
        let (n, crc) = (get32(&mut t)? as usize, get32(&mut t)?);
        if t != MAGIC {
            return bad("this file is no pack, or its end is damaged");
        }
        if n > MAX_FOOTER || n < HEAD || n as u64 > end {
            return bad("the footer of a pack has a wrong length");
        }
        let b = read(end - n as u64, n)?;
        if b.len() != n || crc32fast::hash(&b) != crc {
            return bad("the footer of a pack is damaged");
        }
        let mut b = b.as_slice();
        let format = get32(&mut b)?;
        if format != FORMAT {
            return bad(format!("a pack of format {format}, and this build reads format {FORMAT}"));
        }
        let (schema, tokenizer, start_in, id) = (get32(&mut b)?, get32(&mut b)?, get32(&mut b)?, get64(&mut b)?);
        if tokenizer != TOKENIZER {
            return bad(format!("the lists of a pack are made with tokenizer {tokenizer}, and this build has {TOKENIZER}"));
        }
        if start_in != START_HERE {
            return bad(format!("the start text of a pack is in a place that is not known: {start_in}"));
        }
        let (generation, rows, runs, frames, parts) = (get32(&mut b)?, get32(&mut b)?, get32(&mut b)?, get32(&mut b)?, get32(&mut b)? as usize);
        if rows as usize > MAX_PACK_ROWS || runs > rows || frames > runs {
            return bad("the footer of a pack has wrong numbers of rows");
        }
        if b.len() != parts * PIECE {
            return bad("the footer of a pack has another number of parts");
        }
        let (mut list, mut next) = (Vec::with_capacity(parts), 0u64);
        for _ in 0..parts {
            let k = get32(&mut b)?;
            let p = Piece { kind: k as u16, flags: (k >> 16) as u16, crc: get32(&mut b)?, at: get64(&mut b)?, len: get64(&mut b)?, plain: get64(&mut b)? };
            if p.flags & !SKIP != 0 {
                return bad(format!("a part of a pack has a flag that is not known: {}", p.flags));
            }
            if p.at != next || p.len > end - n as u64 - next {
                return bad("the parts of a pack do not follow each other");
            }
            if !(FRAMES..=BLOCKS).contains(&p.kind) && p.flags & SKIP == 0 {
                return bad(format!("a pack has a part of kind {} that this build must know", p.kind));
            }
            if list.iter().any(|q: &Piece| q.kind == p.kind) {
                return bad("a pack has two parts of one kind");
            }
            next += p.len;
            list.push(p);
        }
        if next != end - n as u64 {
            return bad("the parts of a pack do not fill its file");
        }
        Ok(Footer { format, schema, tokenizer, start_in, id, generation, rows, runs, frames, parts: list })
    }
    pub fn part(&self, kind: u16) -> Option<&Piece> {
        self.parts.iter().find(|p| p.kind == kind)
    }
}

// ---- the rows of one run that have a key (section 3.8) ----
//
// Of the `n` rows that can have it (every row of the run; for a list of longer keys the rows that have both parts of
// the key) the main tree starts at the `m`th. Most sets are "all of them" or "from row k of the main tree to the end".
// ENDS: 0: all of them. Else (0: no row at the end; or 1 + where in the main tree the last rows start) * 2 + (there
// are other rows). OTHERS: how many intervals, one less; for each the rows between * 2 + (longer than one row), and
// for a longer one its length less 2.

/// Writes the rows `has` (one for each row that can have the key, at least one of them true) to ENDS and OTHERS.
pub fn code(has: &[bool], m: usize, ends: &mut Vec<u8>, others: &mut Vec<u8>) {
    if has.iter().all(|x| *x) {
        ends.push(0);
        return;
    }
    let (mut k, mut c) = (has.len(), 0);
    while k > m && has[k - 1] {
        k -= 1;
    }
    if k < has.len() {
        c = k - m + 1;
    }
    let (mut l, mut i) = (vec![], 0);
    while i < k {
        if !has[i] {
            i += 1;
            continue;
        }
        let a = i;
        while i < k && has[i] {
            i += 1;
        }
        l.push((a, i));
    }
    vput(ends, c as u64 * 2 + !l.is_empty() as u64);
    if l.is_empty() {
        return;
    }
    vput(others, l.len() as u64 - 1);
    let mut last = 0;
    for (a, b) in l {
        vput(others, (a - last) as u64 * 2 + (b - a > 1) as u64);
        if b - a > 1 {
            vput(others, (b - a - 2) as u64);
        }
        last = b;
    }
}
/// Reads what `code` wrote, but for its first number `e` (the number of ENDS): `put(a, b)` for each interval of rows.
/// `nm`: the rows that can have the key, and how many of them are before the main tree. None: it only goes past the
/// numbers of this run in OTHERS.
#[inline]
pub fn decode(e: u64, others: &mut &[u8], nm: Option<(usize, usize)>, mut put: impl FnMut(usize, usize)) -> Res<()> {
    let wrong = || bad("a list of a pack names rows that its run does not have");
    if e == 0 {
        if let Some((n, _)) = nm {
            put(0, n)
        }
        return Ok(());
    }
    if let (Some((n, m)), true) = (nm, e > 1) {
        let k = m as u64 + (e >> 1) - 1;
        if k >= n as u64 {
            return wrong();
        }
        put(k as usize, n);
    }
    if e & 1 == 0 {
        return Ok(());
    }
    let mut at = 0u64;
    for _ in 0..=vget(others)? {
        let x = vget(others)?;
        at = at.saturating_add(x >> 1);
        let to = at.saturating_add(1 + if x & 1 == 1 { vget(others)?.saturating_add(1) } else { 0 });
        if let Some((n, _)) = nm {
            if to > n as u64 {
                return wrong();
            }
            put(at as usize, to as usize)
        }
        at = to;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// splitmix64
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
    }

    #[test]
    fn a_number_has_one_form() {
        for n in [0, 1, 127, 128, 16_383, 16_384, u64::MAX, 1 << 63] {
            let mut b = vec![];
            vput(&mut b, n);
            assert_eq!(vget(&mut b.as_slice()).unwrap(), n);
            b.pop();
            assert!(vget(&mut b.as_slice()).is_err());
        }
        // Another form of a number is an error: one byte more than it needs, or bits over 64.
        for b in [&[128, 0][..], &[129, 0], &[255, 128, 0], &[255, 255, 255, 255, 255, 255, 255, 255, 255, 2], &[128, 128, 128, 128, 128, 128, 128, 128, 128, 0], &[255; 11]] {
            assert!(vget(&mut &b[..]).is_err(), "{b:?}");
        }
        for n in [0, 1, -1, 1000, i64::MIN, i64::MAX] {
            assert_eq!(zag(zig(n)), n);
        }
        assert_eq!((zig(0), zig(-1), zig(1), zig(1000)), (0, 1, 2, 2000));
    }

    #[test]
    fn the_rows_of_a_run_come_back() {
        let mut r = Rng(5);
        for i in 0..20_000 {
            let n = 1 + r.below(if i % 10 == 0 { 400 } else { 12 });
            let (m, p) = (r.below(n + 1), 1 + r.below(4));
            let mut has: Vec<bool> = (0..n).map(|_| r.below(p) == 0).collect();
            if r.below(2) == 0 {
                let k = r.below(n);
                has[k..].fill(true)
            }
            if !has.contains(&true) {
                continue;
            }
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

    /// The example of section 3.15: the rows of `big` (rows 0 and 2 of 3, the main tree at 0), `no` and `old`.
    #[test]
    fn the_rows_of_the_example_of_the_page() {
        for (has, ends, others) in [([true, false, true], vec![7], vec![0, 0]), ([false, false, true], vec![6], vec![]), ([false, true, false], vec![1], vec![0, 2])] {
            let (mut a, mut b) = (vec![], vec![]);
            code(&has, 0, &mut a, &mut b);
            assert_eq!((a, b), (ends, others));
        }
    }

    /// The longest word that the tokenizer can give fits: each character that becomes longer when its letter is made
    /// small, in words of the most bytes.
    #[test]
    fn the_longest_word_fits() {
        use crate::tokenizer::{each_word, MAX_WORD_BYTES};
        let (mut most, mut room) = (0, Default::default());
        for c in '\0'..=char::MAX {
            let (a, b) = (c.len_utf8(), c.to_lowercase().map(char::len_utf8).sum::<usize>());
            assert!(2 * b <= 3 * a, "{:x} grows from {a} to {b} bytes", c as u32);
            if b <= a {
                continue;
            }
            let k = (MAX_WORD_BYTES - 1) / a;
            let w = c.to_string().repeat(k) + &"a".repeat(MAX_WORD_BYTES - 1 - k * a);
            each_word::<()>(&w, &mut room, |_, w| {
                most = most.max(w.len());
                Ok(())
            })
            .unwrap();
        }
        assert!(most == 382 && most <= MAX_WORD, "the longest word has {most} bytes");
    }

    #[test]
    fn the_list_of_schemas_ends_at_this_build() {
        assert!(SCHEMAS.windows(2).all(|w| w[0] < w[1]) && SCHEMAS.last() == Some(&crate::span::SCHEMA_VERSION), "decide what the new schema of the store means for a pack");
    }

    #[test]
    fn the_bound_of_a_packed_block_is_the_one_of_zstd() {
        for n in [0, 1, 100, 2047, 2048, 65_536, (128 << 10) - 1, 128 << 10, (128 << 10) + 1, MAX_FRAME, MAX_TABLE, MAX_PAGE] {
            assert_eq!(packed_bound(n), zstd::zstd_safe::compress_bound(n), "{n}");
        }
    }

    fn footer() -> Footer {
        let mut f = Footer { format: FORMAT, schema: 14, tokenizer: TOKENIZER, start_in: START_HERE, id: 7, generation: 2, rows: 5, runs: 3, frames: 2, parts: vec![] };
        let mut at = 0;
        for (kind, len) in [(FRAMES, 100u64), (WORD_NAMES, 0), (KEY_PAGES, 9), (77, 4)] {
            f.parts.push(Piece { kind, flags: if kind > WORD_ROWS { SKIP } else { 0 }, crc: kind as u32 * 3, at, len, plain: if kind == KEY_PAGES { 2 } else { 0 } });
            at += len;
        }
        f
    }
    fn file(f: &Footer) -> Vec<u8> {
        let mut b = vec![0u8; f.parts.iter().map(|p| p.len).sum::<u64>() as usize];
        b.extend(f.bytes());
        b
    }
    fn read(b: &[u8]) -> Res<Footer> {
        Footer::read(b.len() as u64, |at, n| Ok(b.get(at as usize..at as usize + n).ok_or(Short)?.to_vec()))
    }

    #[test]
    fn a_footer_comes_back() {
        let f = footer();
        let b = file(&f);
        assert_eq!(read(&b).unwrap(), f);
        assert_eq!(f.bytes().len(), 44 + 32 * 4 + 16);
        assert_eq!(f.part(KEY_PAGES).unwrap().at, 100);
        assert!(f.part(START).is_none());
    }

    #[test]
    fn a_wrong_footer_is_refused() {
        let wrong = |change: &dyn Fn(&mut Footer), words: &str| {
            let mut f = footer();
            change(&mut f);
            let e = read(&file(&f)).unwrap_err().to_string();
            assert!(e.contains(words), "{e}");
        };
        wrong(&|f| f.format = 2, "format 2");
        wrong(&|f| f.tokenizer = 2, "tokenizer 2");
        wrong(&|f| f.start_in = 1, "place that is not known");
        wrong(&|f| f.rows = MAX_PACK_ROWS as u32 + 1, "wrong numbers of rows");
        wrong(&|f| f.runs = 6, "wrong numbers of rows");
        wrong(&|f| f.frames = 4, "wrong numbers of rows");
        wrong(&|f| f.parts[1].flags = 2, "a flag that is not known");
        wrong(&|f| f.parts[3].flags = 0, "of kind 77");
        wrong(&|f| f.parts[2].kind = FRAMES, "two parts of one kind");
        wrong(&|f| f.parts[2].at = 99, "do not follow each other");
        wrong(&|f| f.parts[1].len = 5, "do not follow each other");
        // Every changed bit of the footer and of the tail, and every cut of the file.
        let good = file(&footer());
        for bit in (good.len() - 44 - 32 * 4 - 16) * 8..good.len() * 8 {
            let mut b = good.clone();
            b[bit / 8] ^= 1 << (bit % 8);
            assert!(read(&b).is_err(), "bit {bit}");
        }
        for n in 0..good.len() {
            assert!(read(&good[..n]).is_err() && read(&good[good.len() - n..]).is_err(), "cut at {n}");
        }
        // A footer over its limit: 127 parts of no bytes are 4,108 bytes.
        let mut f = footer();
        f.parts = (0..127).map(|i| Piece { kind: 100 + i, flags: SKIP, crc: 0, at: 0, len: 0, plain: 0 }).collect();
        assert!(read(&file(&f)).unwrap_err().to_string().contains("wrong length"));
        f.parts.pop();
        assert!(read(&file(&f)).is_ok());
    }
}
