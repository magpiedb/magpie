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
/// 15: the first schema with packs (release 0.5.0). 16: only in a build with the test feature `test-next-format`.
/// (Until the format step of gate 10 the list began at 14: no release ever wrote such a pack.)
pub const SCHEMAS: &[u32] = if cfg!(feature = "test-next-format") { &[15, 16] } else { &[15] };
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

// The room of THIS writer and of THIS check. Not limits of the format (3.10): a reader tests none of them, and a file
// over one is a right file. They bound the memory of making a pack and of checking it (design 5.2, gate 2: 512 MiB;
// `docs/pack-join-fixes.md`, findings 4 and 5). Which keys are common is free, and so is the number of lists (3.7): the
// writer marks no more common keys than these, and ends its lists at a run that is over the other two. The check
// holds the same things, so it refuses a file over one of them with `Fault::Limit`: no publish, the traces stay live.
/// The common words of a pack, at most, as bytes: a word counts its bytes and `COMMON_WORD` more.
pub const COMMON_WORDS: usize = 32 << 20;
pub const COMMON_WORD: usize = 64;
/// The common keys of all longer lists of a pack together, at most.
pub const COMMON_KEYS: usize = 1 << 19;
/// Entries that the pass of a longer list holds of ONE run, at most: a key with the piece of text that has it (12
/// bytes), and the same for the common keys of the list before (8 bytes). So at most half of this many different
/// ones. A run of 4 MiB has at most 2 million positions, so only a text with two words at most positions (the
/// letters of an escape) can come here.
pub const RUN_ENTRIES: usize = 4 << 20;
/// The different keys of all longer lists together that ONE run has, at most.
pub const RUN_KEYS: usize = RUN_ENTRIES / 2;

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
        // An OLDER number is read: its texts do not depend on the tokenizer (3.12). Its lists, blocks and masks are not
        // used (`Footer::old_words`), and the store makes the pack again. A later number is of a later build.
        if tokenizer > TOKENIZER {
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
    /// The words of this pack were made by older rules than those of this build (3.12): its lists, its blocks and its
    /// masks say nothing here. Its texts are read as they are.
    pub fn old_words(&self) -> bool {
        self.tokenizer != TOKENIZER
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

// ---- one reading of what an open needs (3.2 to 3.9) ----
//
// The reader (`read.rs`) and the check before a publish (`check.rs`) read the same bytes. Until the fixes after the
// review each had its own code for them, and three times the two said different things of one file
// (`docs/pack-join-fixes.md`). Now every rule of FORM stands here once: the parts of the footer, a packed block, the
// start text, the directory, the tables of pages, the keys of a page of names, the numbers of the rows of a key, the
// popular blocks, the rows of a frame. A rule of form that is added to one side only is a bug: add it here.

/// Reads `bytes` bytes of the file from `place` on.
pub type ReadAt<'a> = &'a dyn Fn(u64, usize) -> Res<Vec<u8>>;

pub fn known(foot: &Footer, kind: u16) -> Res<&Piece> {
    match foot.part(kind) {
        Some(p) => Ok(p),
        None => bad(format!("a pack has no part of kind {kind}")),
    }
}
/// A part that is one packed block, unpacked. Its plain bytes are tested against `most` before anything is read.
pub fn block_part(foot: &Footer, kind: u16, most: usize, read: ReadAt) -> Res<Vec<u8>> {
    let p = known(foot, kind)?;
    if p.plain > most as u64 {
        return bad(format!("part {kind} of a pack has {} bytes, over the limit of {most}", p.plain));
    }
    if p.len > packed_bound(p.plain as usize) as u64 {
        return bad(format!("part {kind} of a pack has more packed bytes than {} plain bytes can have", p.plain));
    }
    unpack(&read(p.at, p.len as usize)?, p.crc, p.plain as usize, &[])
}
/// Every byte of the file against the checksum of its part (5.3, step 1), also of a part that no read looks at.
/// `read(place, to)` fills `to`.
pub fn whole(foot: &Footer, mut read: impl FnMut(u64, &mut [u8]) -> Res<()>) -> Res<()> {
    let mut b = vec![0; 64 << 10];
    for p in &foot.parts {
        let (mut crc, mut at) = (crc32fast::Hasher::new(), 0);
        while at < p.len {
            let n = b.len().min((p.len - at) as usize);
            read(p.at + at, &mut b[..n])?;
            crc.update(&b[..n]);
            at += n as u64;
        }
        if crc.finalize() != p.crc {
            return bad(format!("part {} of a pack is damaged: its checksum is another", p.kind));
        }
    }
    Ok(())
}

/// What an open reads of a pack after its footer. No frame and no page of a list is in it.
pub struct Opened {
    /// The start text (3.3). Empty when it was not asked for.
    pub start: Vec<u8>,
    pub frames: Vec<Frame>,
    /// First row of each run, and one more: the rows of the pack.
    pub first_row: Vec<u32>,
    /// For each run where its main tree starts in it.
    pub main: Vec<u32>,
    /// The table of list 1, and of list 2, 3, ..
    pub words: List,
    pub levels: Vec<List>,
    /// The file has lists of longer keys of a kind that this build does not know: they are left out (3.6).
    pub left_out: bool,
    /// The plain bytes of the part of the popular blocks, when the file has one: `popular` reads them.
    pub blocks: Option<Vec<u8>>,
}
/// The start text (3.3): every frame of the pack needs it to unpack, and no list does.
pub fn start_text(foot: &Footer, read: ReadAt) -> Res<Vec<u8>> {
    let start = block_part(foot, START, MAX_START, read)?;
    if start.starts_with(&TRAINED) {
        return bad("the start text of a pack begins as a dictionary of zstd");
    }
    Ok(start)
}
/// The open of a pack, after `Footer::read`: the rules of 3.2 for the parts, then the start text, the directory, the
/// tables of pages and the plain bytes of the popular blocks. `named`: the pack id and the generation that the commit
/// names; another file is refused (3.11). `with_start`: false leaves the start text out (`start_text` reads it).
pub fn opened(foot: &Footer, named: Option<(u64, u32)>, with_start: bool, read: ReadAt) -> Res<Opened> {
    if !SCHEMAS.contains(&foot.schema) {
        return bad(format!("a pack of a store with schema {}, and this build reads {SCHEMAS:?}", foot.schema));
    }
    if let Some((id, generation)) = named {
        if (foot.id, foot.generation) != (id, generation) {
            return bad(format!("this file is pack {} generation {}, not pack {id} generation {generation}", foot.id, foot.generation));
        }
    }
    // 3.2: parts 1 to 6 are always there; 7, 8 and 9 come together or not at all; a part that is not one packed
    // block says 0 plain bytes.
    for kind in FRAMES..=WORD_ROWS {
        known(foot, kind)?;
    }
    let keys = [KEY_PAGES, KEY_NAMES, KEY_ROWS].map(|k| foot.part(k).is_some());
    if keys != [keys[0]; 3] {
        return bad("the parts of the longer keys of a pack are not all there");
    }
    if let Some(p) = [FRAMES, WORD_NAMES, WORD_ROWS, KEY_NAMES, KEY_ROWS].iter().filter_map(|k| foot.part(*k)).find(|p| p.plain != 0) {
        return bad(format!("part {} of a pack is not one packed block, and says plain bytes", p.kind));
    }

    let start = if with_start { start_text(foot, read)? } else { vec![] };
    let (frames, first_row, main) = directory(&block_part(foot, DIRECTORY, MAX_TABLE, read)?, foot)?;

    let t = block_part(foot, WORD_PAGES, MAX_TABLE, read)?;
    let (mut b, mut at) = (t.as_slice(), [0, 0]);
    let parts = [known(foot, WORD_NAMES)?, known(foot, WORD_ROWS)?];
    let words = table(&mut b, parts, &mut at, true)?;
    if !b.is_empty() || at != [parts[0].len, parts[1].len] {
        return bad("the pages of a pack do not fill their part");
    }
    drop(t);
    let (mut levels, mut left_out) = (vec![], false);
    if keys[0] {
        let t = block_part(foot, KEY_PAGES, MAX_TABLE, read)?;
        let (mut b, mut at) = (t.as_slice(), [0, 0]);
        let (n, kind) = (vget(&mut b)?, vget(&mut b)?);
        // Lists of another kind are left out, as a part that is not known: the answers are right without them.
        // Nothing else of them is read, also not how many they are: a later kind can have its own limit.
        if kind == KEY_KIND {
            if n > MAX_LISTS as u64 {
                return bad(format!("a pack has {n} lists, over the limit of {MAX_LISTS}"));
            }
            let parts = [known(foot, KEY_NAMES)?, known(foot, KEY_ROWS)?];
            for _ in 0..n {
                levels.push(table(&mut b, parts, &mut at, false)?)
            }
            if !b.is_empty() || at != [parts[0].len, parts[1].len] {
                return bad("the pages of a pack do not fill their part");
            }
        } else {
            left_out = true
        }
    }
    let blocks = match foot.part(BLOCKS) {
        Some(_) => Some(block_part(foot, BLOCKS, MAX_TABLE, read)?),
        None => None,
    };
    Ok(Opened { start, frames, first_row, main, words, levels, left_out, blocks })
}

/// The popular blocks (3.9), from the plain bytes of their part: `f(how many blocks, the text, its runs, its three
/// streams)` for each. The text is UTF-8 and ends with a plain sign. `runs`: the runs of the pack. The streams are
/// read as those of a word: `next_run`, then ENDS, then `decode`.
pub fn popular<'a>(mut b: &'a [u8], runs: usize, mut f: impl FnMut(usize, &'a str, u64, [&'a [u8]; 3]) -> Res<()>) -> Res<usize> {
    let n = upto(&mut b, MAX_BLOCKS, "popular blocks")?;
    for _ in 0..n {
        let len = upto(&mut b, MAX_TABLE, "bytes in a block")?;
        let Ok(text) = std::str::from_utf8(cut(&mut b, len)?) else { return bad("a popular block of a pack is not UTF-8") };
        if !text.bytes().last().is_some_and(plain) {
            return bad("a popular block of a pack ends inside a word");
        }
        let in_runs = upto(&mut b, runs, "runs of a block")? as u64;
        let l = [upto(&mut b, MAX_TABLE, "bytes of rows")?, upto(&mut b, MAX_TABLE, "bytes of rows")?, upto(&mut b, MAX_TABLE, "bytes of rows")?];
        f(n, text, in_runs, [cut(&mut b, l[0])?, cut(&mut b, l[1])?, cut(&mut b, l[2])?])?;
    }
    if !b.is_empty() {
        return bad("the popular blocks of a pack have bytes too many");
    }
    Ok(n)
}

/// The next word of a page of list 1 (3.7): `v` bytes that are the same as at the start of the word before it, `v`
/// more bytes, these bytes. `word`: in, the word before it on the page (empty at the start of a page); out, the
/// word. It is 1 to 1,023 bytes of UTF-8 and after the word before it.
pub fn next_word(names: &mut &[u8], word: &mut Vec<u8>) -> Res<()> {
    let (same, n) = (vget(names)?, upto(names, MAX_WORD, "bytes in a word")?);
    if same > word.len() as u64 || same as usize + n > MAX_WORD {
        return bad("a word of a pack has a wrong length");
    }
    let (old, new) = (&word[same as usize..], cut(names, n)?);
    // With an empty word before the first one this also says that no word is empty.
    if new <= old {
        return bad("the words of a pack are not in order");
    }
    // Else the word is UTF-8 as the one before it is.
    let look = !new.is_ascii() || old.first().is_some_and(|c| c & 0xC0 == 0x80);
    word.truncate(same as usize);
    word.extend_from_slice(new);
    if look && std::str::from_utf8(word).is_err() {
        return bad("a word of a pack is not UTF-8");
    }
    Ok(())
}
/// A key (x, y) of list `n` >= 2 (3.7): x and y are numbers of common keys of list n-1, which has `commons` of them;
/// and for n >= 3 the last n-2 words of x are the first n-2 of y, or no text can have the key. `parts`: the two parts
/// of each common key of list n-1 (not looked at for n = 2). Only a read of the whole lists can ask this.
pub fn key_parts(n: usize, key: (u32, u32), commons: usize, parts: &[(u32, u32)]) -> Res<()> {
    if key.0 as usize >= commons || key.1 as usize >= commons {
        return bad("a key of a pack has a part that is not common");
    }
    if n > 2 && parts.get(key.0 as usize).map(|p| p.1) != parts.get(key.1 as usize).map(|p| p.0) {
        return bad(format!("a key of list {n} of a pack has two parts that do not follow each other"));
    }
    Ok(())
}

/// The keys of one page of names (3.7), one after the other, with every rule of a page that the names can show: the
/// first key is the one of the table, the keys rise, a key is in 1 run or more, the page has a key, its last key is
/// before the first key of the next page, and it has as many common keys as the table of the next page says.
pub struct Names<'a> {
    list: &'a List,
    page: usize,
    words: bool,
    rest: &'a [u8],
    any: bool,
    word: Vec<u8>,
    pair: (u32, u32),
    next_common: u32,
}
impl<'a> Names<'a> {
    /// `names`: the plain bytes of the names of page `page` of `list`, a page that the list has. `words`: list 1.
    pub fn new(list: &'a List, page: usize, words: bool, names: &'a [u8]) -> Names<'a> {
        Names { list, page, words, rest: names, any: false, word: vec![], pair: (0, 0), next_common: list.pages[page].commons }
    }
    /// The key that was read last, in list 1: a word, UTF-8.
    pub fn word(&self) -> &[u8] {
        &self.word
    }
    /// The key that was read last, in a list of longer keys.
    pub fn pair(&self) -> (u32, u32) {
        self.pair
    }
    /// No key is left: the next call of `next` tests the end of the page.
    pub fn done(&self) -> bool {
        self.rest.is_empty()
    }
    /// How the key stands to the first key of page `i` as the table has it (None: there is no such page).
    fn to_first(&self, i: usize) -> Option<std::cmp::Ordering> {
        if self.words { (i < self.list.pages.len()).then(|| self.word.as_slice().cmp(self.list.word(i))) } else { self.list.pairs.get(i).map(|f| self.pair.cmp(f)) }
    }
    /// The next key: in how many runs it is, and its number among the common keys of the list when it is common.
    /// None: the page has no more key, and its end is right. `runs`: the runs of the pack.
    pub fn next(&mut self, runs: usize) -> Res<Option<(u64, Option<u32>)>> {
        if self.rest.is_empty() {
            if self.list.pages.get(self.page + 1).is_some_and(|n| n.commons != self.next_common) {
                return bad("a page of a pack has another number of common keys");
            }
            if !self.any || self.to_first(self.page + 1).is_some_and(|o| o.is_ge()) {
                return bad("a page of a pack has a key of the next page, or none");
            }
            return Ok(None);
        }
        if self.words {
            next_word(&mut self.rest, &mut self.word)?
        } else {
            self.pair = next_pair(&mut self.rest, self.pair, self.any)?
        }
        let (in_runs, common) = key_runs(&mut self.rest, runs)?;
        if !self.any && self.to_first(self.page) != Some(std::cmp::Ordering::Equal) {
            return bad("a page of a pack does not start with the key that its table names");
        }
        self.any = true;
        let number = common.then_some(self.next_common);
        self.next_common = self.next_common.checked_add(common as u32).ok_or(Short)?;
        Ok(Some((in_runs, number)))
    }
}

// ---- the directory and the tables of pages (3.4, 3.6) ----

/// A frame, as the directory names it (3.4). `at`: its place in the file. `earliest`, `latest`: the two times, ms
/// since 1970, that enclose the start of every row of the frame that has a document.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub at: u64,
    pub len: u32,
    pub plain: u32,
    pub crc: u32,
    pub first_run: u32,
    pub runs: u32,
    pub first_row: u32,
    pub earliest: i64,
    pub latest: i64,
}
/// A packed block: its place in the file, its bytes there, its plain bytes, its checksum.
#[derive(Clone, Copy)]
pub struct Block {
    pub at: u64,
    pub len: u32,
    pub plain: u32,
    pub crc: u32,
}
/// A page of a list (3.6): the names of its keys, their rows (three streams, the lengths of the first two), and how
/// many common keys the pages before it have.
pub struct Page {
    pub names: Block,
    pub rows: Block,
    pub cuts: [u32; 2],
    pub commons: u32,
}
/// The table of one list: its pages, and the first key of each. For list 1 the first words stand one after the other
/// in `words`, and `ends` has the end of each; for a longer list `pairs` has them.
#[derive(Default)]
pub struct List {
    pub pages: Vec<Page>,
    pub words: Vec<u8>,
    pub ends: Vec<u32>,
    pub pairs: Vec<(u32, u32)>,
}
impl List {
    /// The first word of page `i` of list 1.
    pub fn word(&self, i: usize) -> &[u8] {
        &self.words[if i == 0 { 0 } else { self.ends[i - 1] as usize }..self.ends[i] as usize]
    }
    pub fn memory(&self) -> usize {
        self.pages.capacity() * size_of::<Page>() + self.words.capacity() + self.ends.capacity() * 4 + self.pairs.capacity() * 8
    }
}
/// The directory (3.4): the frames, the first row of each run and one more, the main tree of each run.
pub fn directory(dir: &[u8], foot: &Footer) -> Res<(Vec<Frame>, Vec<u32>, Vec<u32>)> {
    let text = known(foot, FRAMES)?;
    let mut b = dir;
    // A frame takes 9 bytes or more of the directory and a run 2: no list is reserved for more than the bytes have.
    let (mut at, mut run, mut time, mut frames) = (0u64, 0u32, 0i64, Vec::with_capacity((foot.frames as usize).min(b.len() / 9)));
    for _ in 0..foot.frames {
        let (len, plain, runs) = (vget(&mut b)?, upto(&mut b, MAX_FRAME, "bytes in a frame")?, upto(&mut b, MAX_FRAME_RUNS, "runs in a frame")? as u32);
        let earliest = time.wrapping_add(zag(vget(&mut b)?));
        let latest = earliest.wrapping_add(vget(&mut b)? as i64);
        let crc = get32(&mut b)?;
        if runs == 0 || latest < earliest || len > packed_bound(plain) as u64 || len > text.len - at {
            return bad("a frame of a pack has wrong numbers");
        }
        time = earliest;
        frames.push(Frame { at: text.at + at, len: len as u32, plain: plain as u32, crc, first_run: run, runs, first_row: 0, earliest, latest });
        (at, run) = (at + len, run.checked_add(runs).ok_or(Short)?);
    }
    if at != text.len || run != foot.runs {
        return bad("the frames of a pack do not fit its footer");
    }
    let n = (run as usize).min(b.len() / 2);
    let (mut first_row, mut main, mut rows) = (Vec::with_capacity(n + 1), Vec::with_capacity(n), 0u32);
    first_row.push(0);
    for _ in 0..run {
        let n = upto(&mut b, MAX_RUN_ROWS, "rows in a run")? as u32;
        let m = vget(&mut b)?;
        if m >= n as u64 {
            return bad("a run of a pack has wrong numbers");
        }
        rows = rows.checked_add(n).filter(|r| *r <= foot.rows).ok_or(Short)?;
        main.push(m as u32);
        first_row.push(rows);
    }
    if rows != foot.rows || !b.is_empty() {
        return bad("the directory of a pack does not fit its footer");
    }
    for f in &mut frames {
        f.first_row = first_row[f.first_run as usize]
    }
    Ok((frames, first_row, main))
}

/// The table of the pages of one list (3.6). `at`: where the next page is in the part of the names and in the one of
/// the rows.
pub fn table(b: &mut &[u8], parts: [&Piece; 2], at: &mut [u64; 2], words: bool) -> Res<List> {
    let n = vget(b)?;
    // A page takes 17 bytes or more of its table.
    let most = (b.len() / 17).min(usize::try_from(n).unwrap_or(usize::MAX));
    let mut l = List { pages: Vec::with_capacity(most), ..List::default() };
    if words {
        l.ends.reserve_exact(most);
        l.words.reserve_exact(b.len().saturating_sub(17 * most));
    } else {
        l.pairs.reserve_exact(most);
    }
    for i in 0..n {
        if words {
            if vget(b)? != 0 {
                return bad("the first word of a page has no start");
            }
            let n = upto(b, MAX_WORD, "bytes in a word")?;
            let (first, last) = (cut(b, n)?, if i == 0 { &[][..] } else { l.word(i as usize - 1) });
            // The word before the first one is the empty word, so this also says that no first word is empty.
            if first <= last {
                return bad("the pages of a list are not in order");
            }
            l.words.extend_from_slice(first);
            l.ends.push(l.words.len() as u32);
        } else {
            let first = (small(vget(b)?)?, small(vget(b)?)?);
            if l.pairs.last().is_some_and(|l| *l >= first) {
                return bad("the pages of a list are not in order");
            }
            l.pairs.push(first);
        }
        let commons = small(vget(b)?)?;
        // The common keys before a page: none before the first, and never fewer than before the page before.
        if l.pages.last().map_or(0, |p: &Page| p.commons) > commons || (i == 0 && commons != 0) {
            return bad("a page of a pack has another number of common keys");
        }
        let mut size = |i: usize| -> Res<Block> {
            let (len, plain) = (vget(b)?, upto(b, MAX_PAGE, "bytes in a page")?);
            if len > packed_bound(plain) as u64 || len > parts[i].len - at[i] {
                return bad("a page of a pack has a wrong length");
            }
            at[i] += len;
            Ok(Block { at: parts[i].at + at[i] - len, len: len as u32, plain: plain as u32, crc: 0 })
        };
        let (mut names, mut rows) = (size(0)?, size(1)?);
        let cuts = [vget(b)?, vget(b)?];
        if cuts[0].saturating_add(cuts[1]) > rows.plain as u64 {
            return bad("a page of a pack has wrong streams");
        }
        (names.crc, rows.crc) = (get32(b)?, get32(b)?);
        l.pages.push(Page { names, rows, cuts: cuts.map(|c| c as u32), commons });
    }
    Ok(l)
}

// ---- a frame (3.5) ----

/// The texts of one frame, unpacked (3.5). Rows have their numbers of the pack.
pub struct Unpacked {
    plain: Vec<u8>,
    rows: Vec<Row>,
    first_row: usize,
    mask: u8,
}
/// A row of a frame. Its input is the first `keep` bytes of the input of row `up` (a number in the frame; nothing
/// when `keep` is 0), then its own rest. Places are in the plain bytes of the frame.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub up: u32,
    pub keep: u32,
    pub rest: u32,
    pub rest_len: u32,
    pub out: u32,
    pub out_len: u32,
}
impl Unpacked {
    /// The rows of the frame, as numbers of the pack.
    pub fn rows(&self) -> std::ops::Range<usize> {
        self.first_row..self.first_row + self.rows.len()
    }
    /// The bits of the special characters that a text of the frame can have (`SPECIAL`).
    pub fn mask(&self) -> u8 {
        self.mask
    }
    /// None: the frame has no such row.
    pub fn row(&self, row: usize) -> Option<&Row> {
        self.rows.get(row.checked_sub(self.first_row)?)
    }
    /// Bytes of the input of a row.
    pub fn input_len(&self, row: usize) -> Option<usize> {
        self.row(row).map(|r| (r.keep + r.rest_len) as usize)
    }
    /// The row's own rest of its input: UTF-8.
    pub fn rest(&self, row: usize) -> Option<&[u8]> {
        self.row(row).map(|r| &self.plain[r.rest as usize..(r.rest + r.rest_len) as usize])
    }
    /// The output of a row: UTF-8.
    pub fn output(&self, row: usize) -> Option<&[u8]> {
        self.row(row).map(|r| &self.plain[r.out as usize..(r.out + r.out_len) as usize])
    }
    /// Adds the whole input of a row to `to`: UTF-8, at most the plain bytes of the frame. False: no such row.
    pub fn input(&self, row: usize, to: &mut Vec<u8>) -> bool {
        let Some(r) = self.row(row) else { return false };
        // The pieces, from the last one back: the own rest, then of each earlier row what is under `need`.
        let (from, mut need, mut up) = (to.len(), r.keep, r.up);
        to.resize(from + (r.keep + r.rest_len) as usize, 0);
        to[from + need as usize..].copy_from_slice(&self.plain[r.rest as usize..(r.rest + r.rest_len) as usize]);
        while need > 0 {
            let a = &self.rows[up as usize];
            if need > a.keep {
                to[from + a.keep as usize..from + need as usize].copy_from_slice(&self.plain[a.rest as usize..(a.rest + need - a.keep) as usize]);
                need = a.keep;
            }
            up = a.up;
        }
        true
    }
    /// Bytes that the unpacked frame holds.
    pub fn memory(&self) -> usize {
        self.plain.capacity() + self.rows.capacity() * size_of::<Row>()
    }
}
/// `Row::up` of a row that shares nothing.
pub const NONE: u32 = u32::MAX;

/// The plain bytes of a frame (3.5) become its rows. `runs`: how many rows each run has, and the first row of its
/// main tree, as the directory says; `n`: the rows of them all.
pub fn parse(plain: Vec<u8>, first_row: usize, n: usize, runs: impl Iterator<Item = (u32, u32)>) -> Res<Unpacked> {
    let mut b = plain.as_slice();
    let mask = cut(&mut b, 1)?[0];
    if mask & !SPECIAL != 0 {
        return bad("a frame of a pack names special characters that are not known");
    }
    let (h, t) = (upto(&mut b, plain.len(), "bytes of heads in a frame")?, upto(&mut b, plain.len(), "bytes of rests in a frame")?);
    let (mut head, rests_at) = (cut(&mut b, h)?, plain.len() - b.len());
    let rests = cut(&mut b, t)?;
    let outs_at = plain.len() - b.len();
    // Every piece of a text starts and ends between two characters: tested here, so a later read has no error.
    let (Ok(rests), Ok(outs)) = (std::str::from_utf8(rests), std::str::from_utf8(b)) else { return bad("a text of a pack is not UTF-8") };
    // A row takes 3 bytes or more of the heads.
    let mut rows: Vec<Row> = Vec::with_capacity(n.min(h / 3));
    let (mut t, mut o) = (0usize, 0usize);
    for (n, main) in runs {
        let (base, mut tree) = (rows.len(), None);
        for i in 0..n as usize {
            let d = upto(&mut head, i, "rows between a row and its earlier row")?;
            let (up, keep) = if d > 0 {
                let p = &rows[base + i - d];
                let Some(keep) = ((p.keep + p.rest_len) as u64).checked_sub(vget(&mut head)?) else { return bad("a row of a pack shares more than the earlier row has") };
                (base + i - d, keep as u32)
            } else {
                tree = Some(i as u32);
                (0, 0)
            };
            let (x, y) = (upto(&mut head, rests.len() - t, "bytes in a row")?, upto(&mut head, outs.len() - o, "bytes in a row")?);
            if !rests.is_char_boundary(t + x) || !outs.is_char_boundary(o + y) {
                return bad("a text of a pack is cut inside a character");
            }
            // The rule that the whole search stands on: a shared part ends right after a plain sign, or is all of two
            // equal inputs. So the place of the cut is between two characters too.
            if keep > 0 && !(keep == rows[up].keep + rows[up].rest_len && x == 0) {
                // The row whose own rest has the last shared byte: a row with no earlier row keeps 0, so this ends.
                let mut a = &rows[up];
                while keep <= a.keep {
                    a = &rows[a.up as usize]
                }
                if !super::format::plain(plain[(a.rest + keep - a.keep - 1) as usize]) {
                    return bad("a row of a pack shares a part that ends inside a word");
                }
            }
            rows.push(Row { up: if keep > 0 { up as u32 } else { NONE }, keep, rest: (rests_at + t) as u32, rest_len: x as u32, out: (outs_at + o) as u32, out_len: y as u32 });
            (t, o) = (t + x, o + y);
        }
        if tree != Some(main) {
            return bad("the main tree of a run is not where the directory says");
        }
    }
    if !head.is_empty() || t != rests.len() || o != outs.len() {
        return bad("a frame of a pack has bytes too many");
    }
    Ok(Unpacked { plain, rows, first_row, mask })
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
