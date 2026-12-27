//! The pack file, format 1: its numbers, its hard limits and its footer. In words: `crates/core/docs/pack-design.md`,
//! section 3, the one copy of that page. A place like "3.10" in a comment here is a section of that page.
//!
//! file = parts, one after the other with no gap, then the footer, then the tail. Numbers are varints (7 bits a byte,
//! low first) but in the footer and for checksums (CRC-32, little-endian). A packed block is one zstd frame.
//!
//! THE ONE COPY of every number and limit of the format. The reader (`read.rs`), the writer (`write.rs`) and the check
//! (`check.rs`) use this file and `util.rs`, and nothing else of each other. What the two builders had in two ways, and
//! which one stands: `crates/core/docs/pack-join.md`.
pub use super::util::*;

/// The last 8 bytes of a pack file.
pub const MAGIC: &[u8; 8] = b"MAGPACK\0";
/// What the bytes mean (3.12). A reader takes this number and refuses every other.
pub const FORMAT: u32 = 1;
/// The rules of words and positions (`tokenizer.rs`): the lists, the blocks and the masks are right for these rules
/// only (3.12). OPEN: the design puts this number next to the tokenizer; it moves there with the gate that first
/// changes `tokenizer.rs` for packs.
pub const TOKENIZER: u32 = 1;
/// The store schemas whose packs this build reads (3.12). The number says only which build wrote the file: what the
/// bytes mean is said by `FORMAT` and `TOKENIZER`. A step of the store schema that changes nothing in a pack adds its
/// number here (the test `the_schema_of_this_build_is_the_last_one_of_the_list` fails until somebody did); one that
/// changes the meaning of a pack also raises one of the two. A number after the last one is refused.
/// 14: the schema of today. 15: only in a build with the test feature `test-next-format`.
pub const SCHEMAS: &[u32] = if cfg!(feature = "test-next-format") { &[14, 15] } else { &[14] };
/// Where the start text is: in this file. No other place is known yet (3.13).
pub const START_HERE: u32 = 0;

// The hard limits (3.10). The writer keeps them, the reader tests each before it reserves memory.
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
/// Popular blocks: each has a set of rows.
pub const MAX_BLOCKS: usize = 256;
/// Bytes of sets of rows that one lookup in a list holds. The common keys over it count as keys that are not common.
/// A number for the search (gate 6); the reader of one file holds no set of its own.
pub const MAX_SETS: usize = 48 << 20;
/// Lists of longer keys: 2 to 16 words.
pub const MAX_LISTS: usize = 15;
/// Bytes of a word in list 1. The tokenizer leaves out a word of 256 bytes or more BEFORE it makes the letters small,
/// and a small letter can have more bytes (U+023A: 2, its small letter: 3): the longest word has 382 (the test
/// `the_longest_word_fits`). The limit is far over it, so new letters in a later Unicode do not make a writer whose
/// file no reader takes.
pub const MAX_WORD: usize = 1023;
/// Bytes of the footer, without the tail.
pub const MAX_FOOTER: usize = 4096;

// What a part holds (3.2).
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
/// The flag of a part: a reader that does not know the part may go on, its answers are right without it. Every other
/// flag bit is refused.
pub const SKIP: u16 = 1;
/// The second number of KEY_PAGES that this build writes and reads: the lists give the rows of a common key (3.6).
/// A reader that finds another number leaves the parts 7 to 9 out.
pub const KEY_KIND: u64 = 1;
/// The bits of the special characters that a frame can name (3.5): ß or ẞ (1), İ (2), the Kelvin sign (4). A frame with
/// another bit is refused.
pub const SPECIAL: u8 = 7;
/// The first bytes of a dictionary that zstd made itself: a start text that begins so is refused (3.3).
pub const TRAINED: [u8; 4] = [0x37, 0xA4, 0x30, 0xEC];
/// The first bytes of a zstd frame. A packed block is exactly one (3.1): a skippable frame has other ones.
pub const ZSTD: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

/// A PLAIN sign (3.5): an ASCII byte that is no letter, no digit and no backslash. After it the tokenizer is in its
/// start state, so no word goes over the place of a cut (the same rule as in `scan_stream.rs`, "PLAIN SIGN").
#[inline]
pub fn plain(b: u8) -> bool {
    b < 0x80 && !b.is_ascii_alphanumeric() && b != b'\\'
}

/// One part, as the footer names it. `plain`: the bytes when it is unpacked; 0: the part is not one packed block.
/// `crc`: of the bytes in the file.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub kind: u16,
    pub flags: u16,
    pub crc: u32,
    pub at: u64,
    pub len: u64,
    pub plain: u64,
}
/// The footer (3.2). `start_in`: the place of the start text (`START_HERE`). `id`: the pack id.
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

/// Bytes of the footer before its parts.
pub const HEAD: usize = 6 * 4 + 8 + 3 * 4;
/// Bytes of one part in the footer.
pub const PIECE: usize = 32;
/// The last bytes of the file: the length of the footer before them, its checksum, the magic.
pub const TAIL: usize = 16;

/// The most bytes that a packed block with this many plain bytes can have: the bound of zstd (3.10).
pub const fn packed_bound(plain: usize) -> usize {
    plain + (plain >> 8) + if plain < (128 << 10) { ((128 << 10) - plain) >> 11 } else { 0 }
}

impl Footer {
    /// The footer and the tail, as they stand at the end of a file.
    pub fn bytes(&self) -> Vec<u8> {
        let mut b = vec![];
        for x in [self.format, self.schema, self.tokenizer, self.start_in] {
            b.extend(x.to_le_bytes())
        }
        b.extend(self.id.to_le_bytes());
        for x in [self.generation, self.rows, self.runs, self.frames, self.parts.len() as u32] {
            b.extend(x.to_le_bytes())
        }
        for p in &self.parts {
            for x in [p.kind, p.flags] {
                b.extend(x.to_le_bytes())
            }
            b.extend(p.crc.to_le_bytes());
            for x in [p.at, p.len, p.plain] {
                b.extend(x.to_le_bytes())
            }
        }
        let (n, crc) = (b.len() as u32, crc32fast::hash(&b));
        b.extend(n.to_le_bytes());
        b.extend(crc.to_le_bytes());
        b.extend(MAGIC);
        b
    }
    /// The footer of a file of `size` bytes. `read(place, bytes)` gives bytes of the file: the tail, then the footer
    /// (at most `MAX_FOOTER` bytes).
    ///
    /// It refuses (3.2, 3.10, 3.12): a file shorter than its tail, another magic, a footer over 4 KiB or longer than
    /// the file or with another checksum, a format that is not 1, another tokenizer, an unknown place of the start
    /// text, rows over the limit, more runs than rows or more frames than runs, a length that does not fit the number
    /// of parts, a flag bit that is not SKIP, an unknown kind with no SKIP flag, two parts of one kind, and parts that
    /// do not follow each other from byte 0 to the footer. The schema number, the pack id and the generation are for
    /// the caller: it knows the list and the file that the commit names.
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
            let (kind, flags) = (u16::from_le_bytes(cut(&mut b, 2)?.try_into().expect("2 bytes")), u16::from_le_bytes(cut(&mut b, 2)?.try_into().expect("2 bytes")));
            let p = Piece { kind, flags, crc: get32(&mut b)?, at: get64(&mut b)?, len: get64(&mut b)?, plain: get64(&mut b)? };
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

// ---- the rows of one run that have a key (3.8) ----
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
/// Reads what `code` wrote, but for its first number: the rows of one run of a key. `e`: its number of ENDS. `others`: the stream OTHERS, at this run. `nm`: the
/// rows that can have the key and how many of them are before the main tree: `put(a, b)` gets each interval [a, b) of
/// them. `nm` None: goes past the run, and tests only the form of the numbers.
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
        let k = (m as u64).saturating_add((e >> 1) - 1);
        if k >= n as u64 {
            return wrong();
        }
        put(k as usize, n);
    }
    if e & 1 == 0 {
        return Ok(());
    }
    // Each interval takes a byte or more, so the work is bounded by the bytes of the stream.
    let (mut at, intervals) = (0u64, vget(others)?);
    for _ in 0..=intervals {
        let x = vget(others)?;
        at = at.saturating_add(x >> 1);
        let to = at.saturating_add(1).saturating_add(if x & 1 == 1 { vget(others)?.saturating_add(1) } else { 0 });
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

// ---- a packed block (3.1) ----

/// Unpacks a packed block (3.1): exactly one zstd frame (zstd itself would read several, one after the other, and
/// would pass over a skippable one), with no dictionary id in its header. `start`: the start text of a frame of
/// texts, as raw content, never as a dictionary that zstd made; empty: none.
///
/// ONE function for the reader and for the check before a publish. Before, each had its own: the check asked zstd for
/// the dictionary id, and zstd says "none" for a field that is there and holds 0, so it passed a header that the reader
/// refuses (`docs/pack-join-fixes.md`, finding 2). The test here is the one of the page: the two bits of the header that
/// say how many bytes the field has must be 0.
///
/// `plain` was tested against its limit by the caller. A frame that says another content size is refused before
/// the plain bytes are reserved; zstd never writes more than the bytes that are reserved.
pub fn unpack(z: &[u8], crc: u32, plain: usize, start: &[u8]) -> Res<Vec<u8>> {
    use std::io;
    use zstd::zstd_safe;
    if crc32fast::hash(z) != crc {
        return bad("a block of a pack is damaged");
    }
    if z.len() < 5 || z[..4] != ZSTD || zstd_safe::find_frame_compressed_size(z) != Ok(z.len()) {
        return bad("a block of a pack is not one zstd frame");
    }
    if z[4] & 3 != 0 {
        return bad("a block of a pack names a dictionary");
    }
    match zstd_safe::get_frame_content_size(z) {
        Ok(Some(n)) if n != plain as u64 => return bad("a block of a pack has another length"),
        Err(_) => return bad("a block of a pack is not one zstd frame"),
        _ => {}
    }
    let mut out = Vec::new();
    out.try_reserve_exact(plain).map_err(|_| io::Error::new(io::ErrorKind::OutOfMemory, "no memory for a block of a pack"))?;
    let mut d = zstd_safe::DCtx::try_create().ok_or_else(|| io::Error::new(io::ErrorKind::OutOfMemory, "no memory for zstd"))?;
    let wrong = |c| Fault::Wrong(format!("a block of a pack does not unpack: {}", zstd_safe::get_error_name(c)));
    if !start.is_empty() {
        d.ref_prefix(start).map_err(wrong)?;
    }
    d.decompress(&mut out, z).map_err(wrong)?;
    if out.len() != plain {
        return bad("a block of a pack has another length");
    }
    Ok(out)
}

// ---- one reading of the numbers of a list (3.7, 3.8) ----
//
// The reader and the check before a publish both call these, and neither adds or tests such a number by itself. Before,
// each side had its own sum: the check's wrapped at 64 bits and passed runs in the wrong order, which the reader refused
// (`docs/pack-join-fixes.md`, finding 1). A sum of numbers of a file never wraps here: it stops at the largest number,
// and that one is over every limit.

/// A number of a common key in a longer key: at most 32 bits.
pub fn small(n: u64) -> Res<u32> {
    u32::try_from(n).or_else(|_| bad("a key of a pack has a number that is too large"))
}
/// The number that ends a key in a page of names (3.7): runs * 2 + (1 if common). Gives the runs and "common". `of`:
/// the runs of the pack. A key is in 1 run or more: a key in no run is refused (the reader took it before, the check
/// did not: finding 3), and so is one in more runs than the pack has.
#[inline]
pub fn key_runs(names: &mut &[u8], of: usize) -> Res<(u64, bool)> {
    let x = vget(names)?;
    if x >> 1 == 0 {
        return bad("a key of a pack is in no run");
    }
    if x >> 1 > of as u64 {
        return bad("a list of a pack has more runs than the pack");
    }
    Ok((x >> 1, x & 1 == 1))
}
/// The next run of a key, from the stream RUNS (3.8): the number there is the runs left out since the last one.
/// `next`: one more than the last run of the key (0 before its first run). `of`: the runs of the pack. The runs of a
/// key rise strictly; a step that would leave the pack, or go over 64 bits, is refused.
#[inline]
pub fn next_run(runs: &mut &[u8], next: &mut u64, of: usize) -> Res<usize> {
    let run = next.saturating_add(vget(runs)?);
    if run >= of as u64 {
        return bad("a list of a pack names a run that is not there");
    }
    *next = run + 1;
    Ok(run as usize)
}
/// The next key of a page of a longer list (3.7): `v` x less the x before it, `v` y, less the y before it when x is the
/// same. `last`: the key before it on the page, (0, 0) at the start of a page. `any`: the page had a key before this
/// one; then the key must be after it.
#[inline]
pub fn next_pair(names: &mut &[u8], last: (u32, u32), any: bool) -> Res<(u32, u32)> {
    let (d, e) = (small(vget(names)?)?, small(vget(names)?)?);
    if any && (d, e) == (0, 0) {
        return bad("the keys of a pack are not in order");
    }
    Ok((last.0.checked_add(d).ok_or(Short)?, if d == 0 { last.1.checked_add(e).ok_or(Short)? } else { e }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn footer() -> Footer {
        let parts = (FRAMES..=WORD_ROWS).map(|kind| Piece { kind, flags: 0, crc: kind as u32, at: (kind as u64 - 1) * 10, len: 10, plain: 0 }).collect();
        Footer { format: FORMAT, schema: SCHEMAS[0], tokenizer: TOKENIZER, start_in: START_HERE, id: 7, generation: 3, rows: 5, runs: 2, frames: 1, parts }
    }
    fn file(f: &Footer) -> Vec<u8> {
        [vec![0; f.parts.iter().map(|p| p.len as usize).sum()], f.bytes()].concat()
    }
    fn read(b: &[u8]) -> Res<Footer> {
        Footer::read(b.len() as u64, |at, n| Ok(b[at as usize..at as usize + n].to_vec()))
    }

    #[test]
    fn a_footer_comes_back_as_it_was_written() {
        let f = footer();
        let b = file(&f);
        assert_eq!(b.len(), 60 + HEAD + 6 * PIECE + TAIL);
        assert_eq!(read(&b).unwrap(), f);
    }

    /// Each rule of the footer (3.2, 3.10, 3.12), with a footer that breaks it and has a right checksum.
    #[test]
    fn a_footer_against_a_rule_is_refused() {
        let cases: Vec<(&str, fn(&mut Footer), &str)> = vec![
            ("format 2", |f| f.format = 2, "format 2"),
            ("another tokenizer", |f| f.tokenizer += 1, "tokenizer"),
            ("the start text in another place", |f| f.start_in = 1, "start text"),
            ("rows over the limit", |f| f.rows = MAX_PACK_ROWS as u32 + 1, "numbers of rows"),
            ("more runs than rows", |f| f.runs = f.rows + 1, "numbers of rows"),
            ("more frames than runs", |f| f.frames = f.runs + 1, "numbers of rows"),
            ("flag bit 1", |f| f.parts[2].flags = 2, "flag"),
            ("flag bit 15 with SKIP", |f| f.parts[2].flags = 0x8001, "flag"),
            ("a gap", |f| f.parts[1].at += 1, "follow each other"),
            ("a part longer than the file", |f| f.parts[1].len = 1 << 60, "follow each other"),
            ("a first part that is not at 0", |f| f.parts.iter_mut().for_each(|p| p.at += 1), "follow each other"),
            ("an unknown kind with no SKIP", |f| f.parts[5].kind = 11, "must know"),
            ("kind 0 with no SKIP", |f| f.parts[5].kind = 0, "must know"),
            ("two parts of one kind", |f| f.parts[5].kind = 1, "two parts"),
            ("parts that end before the footer", |f| { f.parts.pop(); }, "do not fill"),
        ];
        for (name, change, says) in cases {
            let mut f = footer();
            change(&mut f);
            let b = [vec![0; 60], f.bytes()].concat();
            match read(&b) {
                Err(Fault::Wrong(m)) => assert!(m.contains(says), "{name}: {m}"),
                other => panic!("{name}: {other:?}"),
            }
        }
        // What is right: the SKIP flag on a known part, an unknown kind with it, the limit of rows itself.
        let mut f = footer();
        f.parts[0].flags = SKIP;
        f.parts[5].kind = 77;
        f.parts[5].flags = SKIP;
        (f.rows, f.runs, f.frames) = (MAX_PACK_ROWS as u32, MAX_PACK_ROWS as u32, MAX_PACK_ROWS as u32);
        assert_eq!(read(&file(&f)).unwrap(), f);
    }

    /// The tail and the lengths, where the checksum does not help: these bytes are made wrong after the footer is made.
    #[test]
    fn a_wrong_end_of_the_file_is_refused() {
        let good = file(&footer());
        let n = good.len();
        for len in 0..TAIL + HEAD {
            assert!(read(&good[n - len..]).is_err(), "a file of {len} bytes");
        }
        for at in n - (HEAD + 6 * PIECE + TAIL)..n {
            for bit in 0..8 {
                let mut b = good.clone();
                b[at] ^= 1 << bit;
                assert!(read(&b).is_err(), "bit {bit} of byte {at}");
            }
        }
        // A footer with a right checksum and one byte too many, or too few, for its number of parts.
        for change in [1i32, -1] {
            let f = footer();
            let mut foot = f.bytes();
            foot.truncate(foot.len() - TAIL);
            if change > 0 { foot.push(0) } else { foot.pop(); }
            let tail = [(foot.len() as u32).to_le_bytes().to_vec(), crc32fast::hash(&foot).to_le_bytes().to_vec(), MAGIC.to_vec()].concat();
            assert!(matches!(read(&[vec![0; 60], foot, tail].concat()), Err(Fault::Wrong(_))));
        }
        // A footer over 4 KiB: 127 parts.
        let mut f = footer();
        f.parts = (0..127).map(|i| Piece { kind: 100 + i, flags: SKIP, crc: 0, at: 0, len: 0, plain: 0 }).collect();
        assert!(matches!(read(&f.bytes()), Err(Fault::Wrong(m)) if m.contains("wrong length")));
        f.parts.pop();
        assert!(read(&f.bytes()).is_ok(), "126 parts are 4,076 bytes");
    }

    #[test]
    fn the_bound_of_a_packed_block_is_the_one_of_zstd() {
        for n in [0, 1, 100, 2047, 2048, 65_536, (128 << 10) - 1, 128 << 10, (128 << 10) + 1, MAX_PAGE, MAX_FRAME, MAX_TABLE, 1 << 30] {
            assert_eq!(packed_bound(n), zstd::zstd_safe::compress_bound(n), "{n}");
        }
    }

    /// 3.12: each step of the store schema must decide what it means for a pack.
    #[test]
    fn the_schema_of_this_build_is_the_last_one_of_the_list() {
        assert!(SCHEMAS.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(SCHEMAS.last(), Some(&crate::span::SCHEMA_VERSION), "decide what the new schema of the store means for a pack");
    }

    /// 3.10, "Why 1,023": each character that becomes longer when its letter is made small, in words of the most bytes.
    #[test]
    fn the_longest_word_fits() {
        use tantivy::tokenizer::TokenStream;
        let (mut most, mut chars, mut a) = (0, 0, crate::tokenizer::analyzer());
        for c in '\0'..=char::MAX {
            let (before, after) = (c.len_utf8(), c.to_lowercase().map(char::len_utf8).sum::<usize>());
            assert!(2 * after <= 3 * before, "{:x} grows from {before} to {after} bytes", c as u32);
            if after <= before {
                continue;
            }
            chars += 1;
            let k = (crate::tokenizer::MAX_WORD_BYTES - 1) / before;
            let w = c.to_string().repeat(k) + &"a".repeat(crate::tokenizer::MAX_WORD_BYTES - 1 - k * before);
            let mut ts = a.token_stream(&w);
            while ts.advance() {
                most = most.max(ts.token().text.len())
            }
        }
        assert!(chars > 0 && most == 382 && most <= MAX_WORD, "the longest word has {most} bytes; {chars} characters grow");
    }

    /// What 3.8 says of ENDS and OTHERS, on the example of 3.15 and by hand.
    #[test]
    fn the_rows_of_a_run() {
        let rows = |e: u64, others: &[u8], n: usize, m: usize| -> Res<Vec<usize>> {
            let (mut got, mut o) = (vec![], others);
            decode(e, &mut o, Some((n, m)), |a, b| got.extend(a..b))?;
            assert!(o.is_empty(), "bytes of OTHERS left");
            // The same run, passed over: the same bytes are taken.
            let mut o = others;
            decode(e, &mut o, None, |_, _| panic!("no rows are asked for"))?;
            assert!(o.is_empty());
            got.sort_unstable();
            Ok(got)
        };
        // 3.15: big = 7 with OTHERS 00 00: row 2 to the end, and row 0. fox = 0: all. no = 6: row 2.
        assert_eq!(rows(7, &[0, 0], 3, 0).unwrap(), [0, 2]);
        assert_eq!(rows(0, &[], 3, 0).unwrap(), [0, 1, 2]);
        assert_eq!(rows(6, &[], 3, 0).unwrap(), [2]);
        // old = 1 with OTHERS 00 02: one interval, 1 row left out: row 1. yes = 1 with 00 00: row 0.
        assert_eq!(rows(1, &[0, 2], 3, 0).unwrap(), [1]);
        assert_eq!(rows(1, &[0, 0], 3, 0).unwrap(), [0]);
        // A main tree at row 4 of 10: e = 3 is from row 4 + 3 - 1. Two intervals: rows 1..4 (longer, 3 rows), then row 5.
        assert_eq!(rows(3 * 2 + 1, &[1, 1 * 2 + 1, 1, 1 * 2], 10, 4).unwrap(), [1, 2, 3, 5, 6, 7, 8, 9]);
        // Rows that the run does not have.
        assert!(rows(2 * 4, &[], 3, 0).is_err(), "the end starts after the last row");
        assert!(rows(2, &[], 3, 3).is_err(), "a main tree after the last row");
        assert!(rows(1, &[0, 3 * 2], 3, 0).is_err(), "an interval after the last row");
        assert_eq!(rows(1, &[0, 1, 1], 3, 0).unwrap(), [0, 1, 2]);
        assert!(rows(1, &[0, 1, 2], 3, 0).is_err(), "an interval longer than the run");
        assert!(rows(1, &[1, 0], 3, 0).is_err(), "OTHERS ends early");
        // The largest numbers: no sum goes over 64 bits (a debug build would stop there).
        let max = [255, 255, 255, 255, 255, 255, 255, 255, 255, 1];
        assert!(rows(1, &[&[0, 1][..], &max].concat(), 3, 0).is_err() && rows(1, &[&[0][..], &max, &max].concat(), 3, 0).is_err());
        assert!(rows(u64::MAX, &[], 3, 2).is_err() && rows(u64::MAX - 1, &[], 3, usize::MAX).is_err());
        assert!(decode(1, &mut &[&[0, 1][..], &max].concat()[..], None, |_, _| ()).is_ok());
        assert!(rows(u64::MAX, &[0, 0], 3, 0).is_err() && rows(1, &[0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 1, 255, 255, 255, 255, 255, 255, 255, 255, 255, 1], 3, 0).is_err());
    }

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

    /// The same as `the_longest_word_fits`, with the words as the WRITER gets them (`each_word`, not the analyzer).
    #[test]
    fn the_longest_word_of_the_writer_fits() {
        use crate::tokenizer::{each_word, MAX_WORD_BYTES};
        let (mut most, mut room) = (0, Default::default());
        for c in '\0'..=char::MAX {
            let (a, b) = (c.len_utf8(), c.to_lowercase().map(char::len_utf8).sum::<usize>());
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

    // ---- the tests of the writer (gate 2): a footer with a SKIP part, an unknown kind and an empty part ----

    fn footer_w() -> Footer {
        let mut f = Footer { format: FORMAT, schema: 14, tokenizer: TOKENIZER, start_in: START_HERE, id: 7, generation: 2, rows: 5, runs: 3, frames: 2, parts: vec![] };
        let mut at = 0;
        for (kind, len) in [(FRAMES, 100u64), (WORD_NAMES, 0), (KEY_PAGES, 9), (77, 4)] {
            f.parts.push(Piece { kind, flags: if kind > WORD_ROWS { SKIP } else { 0 }, crc: kind as u32 * 3, at, len, plain: if kind == KEY_PAGES { 2 } else { 0 } });
            at += len;
        }
        f
    }
    fn file_w(f: &Footer) -> Vec<u8> {
        let mut b = vec![0u8; f.parts.iter().map(|p| p.len).sum::<u64>() as usize];
        b.extend(f.bytes());
        b
    }
    fn read_w(b: &[u8]) -> Res<Footer> {
        Footer::read(b.len() as u64, |at, n| Ok(b.get(at as usize..at as usize + n).ok_or(Short)?.to_vec()))
    }

    #[test]
    fn a_footer_with_other_parts_comes_back() {
        let f = footer_w();
        let b = file_w(&f);
        assert_eq!(read_w(&b).unwrap(), f);
        assert_eq!(f.bytes().len(), 44 + 32 * 4 + 16);
        assert_eq!(f.part(KEY_PAGES).unwrap().at, 100);
        assert!(f.part(START).is_none());
    }

    #[test]
    fn a_wrong_footer_is_refused() {
        let wrong = |change: &dyn Fn(&mut Footer), words: &str| {
            let mut f = footer_w();
            change(&mut f);
            let e = read_w(&file_w(&f)).unwrap_err().to_string();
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
        let good = file_w(&footer_w());
        for bit in (good.len() - 44 - 32 * 4 - 16) * 8..good.len() * 8 {
            let mut b = good.clone();
            b[bit / 8] ^= 1 << (bit % 8);
            assert!(read_w(&b).is_err(), "bit {bit}");
        }
        for n in 0..good.len() {
            assert!(read_w(&good[..n]).is_err() && read_w(&good[good.len() - n..]).is_err(), "cut at {n}");
        }
        // A footer over its limit: 127 parts of no bytes are 4,108 bytes.
        let mut f = footer_w();
        f.parts = (0..127).map(|i| Piece { kind: 100 + i, flags: SKIP, crc: 0, at: 0, len: 0, plain: 0 }).collect();
        assert!(read_w(&file_w(&f)).unwrap_err().to_string().contains("wrong length"));
        f.parts.pop();
        assert!(read_w(&file_w(&f)).is_ok());
    }
}
