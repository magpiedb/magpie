//! The check before a publish (`docs/pack-design.md`, section 5.3): opens a finished pack file again and compares
//! it with the texts it was made from.
//!
//! A reader cannot see a list that is right in form and wrong in fact (section 3.11). So the check makes every list
//! again from the WHOLE text of every row, with the plain analyzer of the engine, and compares:
//!
//! 1. every byte against the checksum of its part, of its frame and of its page;
//! 2. every row: input and output are equal to the source;
//! 3. list 1 and every list n >= 2: the same (key, row) pairs as the texts give, both ways; for a key that is not
//!    common: the same runs;
//! 4. each row of a popular block has the text;
//! 5. the times of each frame enclose its rows, and its mask has every bit that its texts need.
//!
//! Step 6 of the design (the documents of the new segment) needs a store: it is not here.
//!
//! It also tests every rule of form that section 3 gives to a reader, so a file that passes is one that no reader
//! refuses. It shares the numbers of `format.rs` with the writer, and nothing else: no line of `write.rs` is used.
//!
//! Step 3 holds little memory. For each (list, key, row) it adds up a hash of 128 bits, once from the lists and
//! once from the texts, run by run. The rows of a longer key are told from the rows of its two parts, so the
//! entries of the common keys go to files on the disk, sorted by run (`Buckets`).

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use tantivy::tokenizer::TokenStream;

use super::format::*;

/// One row of the source: its whole input, its output, the start of its span.
pub struct Text {
    pub input: String,
    pub output: String,
    pub started_at: i64,
}
/// The texts that a pack was made from. `row` is asked once for each row of the pack, in order. None: no document
/// names the row (section 3.14), so it must be empty in the file.
pub trait Source {
    fn row(&mut self, row: u32) -> Res<Option<Text>>;
}
impl<F: FnMut(u32) -> Res<Option<Text>>> Source for F {
    fn row(&mut self, row: u32) -> Res<Option<Text>> {
        self(row)
    }
}

/// What a check counted. Two checks of one file give the same numbers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Checked {
    pub rows: u32,
    /// Rows with no document.
    pub empty_rows: u32,
    pub runs: u32,
    pub frames: u32,
    /// Bytes of the whole texts that were compared and read for words.
    pub whole_text: u64,
    pub words: u64,
    pub common_words: u64,
    /// (word, row) pairs of list 1.
    pub word_rows: u64,
    /// For list 2, 3, ..: its keys, its common keys, the (key, row) pairs of its common keys, the (key, run) pairs of
    /// its other keys.
    pub lists: Vec<[u64; 4]>,
    /// The lists of longer keys are of a kind that this build does not read: they were not compared.
    pub lists_not_read: bool,
    pub blocks: u32,
    /// (block, row) pairs.
    pub block_rows: u64,
}

fn differs<T>(m: impl std::fmt::Display) -> Res<T> {
    Err(Fault::Differs(m.to_string()))
}

/// The file `path` must be the pack `id` of this generation, made from `source`. `tmp`: a folder for temporary
/// files; the check makes a folder of its own in it and removes that one.
pub fn check(path: &Path, tmp: &Path, id: u64, generation: u32, source: &mut dyn Source) -> Res<Checked> {
    run(path, tmp, Some((id, generation)), Some(source), false)
}
/// The same with no source: the form of the file, and its lists, blocks and masks against its own texts. Not
/// tested: that a row is the text of its span, the times of the frames, and which rows have no document.
pub fn check_alone(path: &Path, tmp: &Path) -> Res<Checked> {
    run(path, tmp, None, None, false)
}

/// The FORM alone, of the file that a commit names: every rule of section 3 that a reader can test, and that the file
/// is the pack `id` of this generation (3.11). A list, a block or a mask that is wrong in fact is passed over: the
/// other two calls stop at the first fault of either kind, so a `Fault::Differs` of them does not say that the form
/// is right. This call gives `Fault::Wrong` exactly for a file that a reader refuses (the tests `pack_join` and
/// `the_check_and_the_reader_agree_on_every_made_file`). Never a check before a publish: use `check`.
pub fn check_named(path: &Path, tmp: &Path, id: u64, generation: u32) -> Res<Checked> {
    run(path, tmp, Some((id, generation)), None, true)
}

fn run(path: &Path, tmp: &Path, expect: Option<(u64, u32)>, source: Option<&mut dyn Source>, form_only: bool) -> Res<Checked> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = tmp.join(format!("pack-check-{}-{}-{nanos:x}.tmp", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::create_dir_all(tmp)?;
    std::fs::create_dir(&dir)?;
    let out = Check::open(path, expect).and_then(|mut c| {
        c.form_only = form_only;
        c.all(&dir, source)
    });
    let _ = std::fs::remove_dir_all(&dir);
    out
}

// ---- hashes ----

#[inline]
fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}
/// A hash of 128 bits of a word.
fn word_hash(b: &[u8]) -> u128 {
    let (mut x, mut y) = (0x243F_6A88_85A3_08D3u64 ^ b.len() as u64, 0x1319_8A2E_0370_7344u64);
    for c in b.chunks(8) {
        let mut v = [0u8; 8];
        v[..c.len()].copy_from_slice(c);
        let v = u64::from_le_bytes(v);
        x = mix(x ^ v);
        y = mix(y.wrapping_add(v).rotate_left(23) ^ x.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    }
    (mix(x ^ y.rotate_left(32)) as u128) << 64 | mix(y.wrapping_add(x)) as u128
}
/// A hash of a key of list `list` >= 2. `kind`: 1 = by its number of a common key, 2 = by its two parts.
fn key_hash(kind: u64, list: usize, a: u32, b: u32) -> u128 {
    let x = mix(kind << 56 | (list as u64) << 48 | a as u64);
    let y = mix(x ^ (b as u64 + 1).wrapping_mul(0xD6E8_FEB8_6659_FD93));
    (x as u128) << 64 | y as u128
}
/// A hash of (key, row in its run).
#[inline]
fn with_row(k: u128, row: u32) -> u128 {
    let r = row as u64 + 1;
    (mix((k >> 64) as u64 ^ r.wrapping_mul(0x9E37_79B9_7F4A_7C15)) as u128) << 64 | mix((k as u64).wrapping_add(r.wrapping_mul(0xD6E8_FEB8_6659_FD93))) as u128
}

// ---- packed blocks ----

/// Unpacks one packed block: exactly one zstd frame of `plain` bytes, with no dictionary id and nothing after it.
fn unpack(z: &[u8], plain: usize, with: &mut zstd::bulk::Decompressor) -> Res<Vec<u8>> {
    if z.len() > packed_bound(plain) {
        return bad("a packed block of a pack has more bytes than zstd makes");
    }
    if z.len() < 4 || z[..4] != ZSTD {
        return bad("a packed block of a pack is no zstd frame");
    }
    if zstd::zstd_safe::find_frame_compressed_size(z).ok() != Some(z.len()) {
        return bad("a packed block of a pack is not exactly one zstd frame");
    }
    if zstd::zstd_safe::get_dict_id_from_frame(z).is_some() {
        return bad("a packed block of a pack names a dictionary");
    }
    match zstd::zstd_safe::get_frame_content_size(z) {
        Ok(Some(n)) if n != plain as u64 => return bad("a packed block of a pack has another size than its table says"),
        Err(_) => return bad("a packed block of a pack has a wrong header"),
        _ => {}
    }
    let Ok(p) = with.decompress(z, plain) else { return bad("a packed block of a pack does not unpack") };
    if p.len() != plain {
        return bad("a packed block of a pack has another size than its table says");
    }
    Ok(p)
}

// ---- the directory ----

struct Frame {
    packed: usize,
    plain: usize,
    runs: usize,
    lo: i64,
    hi: i64,
    crc: u32,
}
struct Run {
    first: u32,
    rows: u32,
    main: u32,
}

/// One page of a list, as its table names it.
struct Page {
    /// Its first key: of list 1 the word, of a longer list the two numbers.
    word: Vec<u8>,
    pair: (u32, u32),
    before: u64,
    names: (usize, usize),
    rows: (usize, usize),
    cuts: (usize, usize),
    crcs: (u32, u32),
}
/// The table of the pages of one list, read from the front of `t`.
fn table(t: &mut &[u8], words: bool) -> Res<Vec<Page>> {
    let n = upto(t, t.len() / 17, "pages of a list")?;
    let mut pages = Vec::with_capacity(n);
    for _ in 0..n {
        let (mut word, mut pair) = (vec![], (0, 0));
        if words {
            if vget(t)? != 0 {
                return bad("the first word of a page of a pack does not start at its first byte");
            }
            let len = upto(t, MAX_WORD, "bytes in a word")?;
            word = cut(t, len)?.to_vec();
        } else {
            pair = (upto(t, u32::MAX as usize, "common keys")? as u32, upto(t, u32::MAX as usize, "common keys")? as u32);
        }
        let before = vget(t)?;
        let mut size = |what: &str| -> Res<(usize, usize)> {
            let (z, p) = (vget(t)?, upto(t, MAX_PAGE, what)?);
            if z > packed_bound(p) as u64 {
                return bad("a packed page of a pack has more bytes than zstd makes");
            }
            Ok((z as usize, p))
        };
        let (names, rows) = (size("bytes in a page of names")?, size("bytes in a page of rows")?);
        let cuts = (upto(t, rows.1, "bytes in the first stream of a page")?, upto(t, rows.1, "bytes in the second stream of a page")?);
        if cuts.0 + cuts.1 > rows.1 {
            return bad("the streams of a page of a pack are longer than the page");
        }
        pages.push(Page { word, pair, before, names, rows, cuts, crcs: (get32(t)?, get32(t)?) });
    }
    Ok(pages)
}

// ---- the entries of the common keys, by run ----

/// One (common key, run) of a list: the number of ENDS, and its bytes of OTHERS in `Bucket::buf`.
struct Entry {
    run: u32,
    list: u8,
    num: u32,
    e: u64,
    at: u32,
    len: u32,
}
/// The lists are in the order of the keys, and the rows of a longer key are told from the rows of its two parts in
/// the same run. So every entry of a common key goes to the file of the runs it belongs to, and is read again run by
/// run. Each file has the runs of some frames that follow each other.
struct Buckets {
    files: Vec<(PathBuf, BufWriter<File>)>,
    /// The first run of each file.
    starts: Vec<u32>,
}
impl Buckets {
    fn put(&mut self, run: u32, list: usize, num: u32, e: u64, others: &[u8]) -> Res<()> {
        let b = self.starts.partition_point(|s| *s <= run) - 1;
        let mut head = Vec::with_capacity(24);
        vput(&mut head, run as u64);
        head.push(list as u8);
        vput(&mut head, num as u64);
        vput(&mut head, e);
        vput(&mut head, others.len() as u64);
        let f = &mut self.files[b].1;
        f.write_all(&head)?;
        Ok(f.write_all(others)?)
    }
    /// The entries of file `b`, sorted by run, list and number.
    fn load(&mut self, b: usize) -> Res<(Vec<Entry>, Vec<u8>)> {
        self.files[b].1.flush()?;
        let all = std::fs::read(&self.files[b].0)?;
        std::fs::remove_file(&self.files[b].0)?;
        let (mut list, mut buf, mut r) = (vec![], Vec::with_capacity(all.len() / 2), all.as_slice());
        while !r.is_empty() {
            let run = vget(&mut r)? as u32;
            let l = cut(&mut r, 1)?[0];
            let (num, e, len) = (vget(&mut r)? as u32, vget(&mut r)?, vget(&mut r)? as usize);
            list.push(Entry { run, list: l, num, e, at: buf.len() as u32, len: len as u32 });
            buf.extend_from_slice(cut(&mut r, len)?);
        }
        list.sort_unstable_by_key(|e| (e.run, e.list, e.num));
        Ok((list, buf))
    }
}

/// Sorted intervals of rows that do not touch.
type Set = Vec<(u32, u32)>;
fn tidy(s: &mut Set) {
    s.sort_unstable();
    let mut n = 0;
    for i in 0..s.len() {
        if n > 0 && s[i].0 <= s[n - 1].1 {
            s[n - 1].1 = s[n - 1].1.max(s[i].1);
        } else {
            s[n] = s[i];
            n += 1;
        }
    }
    s.truncate(n);
}
fn both(a: &Set, b: &Set) -> Set {
    let (mut out, mut i, mut j) = (vec![], 0, 0);
    while i < a.len() && j < b.len() {
        let (lo, hi) = (a[i].0.max(b[j].0), a[i].1.min(b[j].1));
        if lo < hi {
            out.push((lo, hi));
        }
        if a[i].1 < b[j].1 {
            i += 1
        } else {
            j += 1
        }
    }
    out
}

/// The common keys of a list n >= 2 of the file: number -> its two parts, and back.
#[derive(Default)]
struct Level {
    keys: Vec<(u32, u32)>,
    nums: HashMap<(u32, u32), u32>,
}

struct Check {
    /// Only the form is asked (`check_named`): a difference of fact is passed over, so that a fault of form after it
    /// is still found.
    form_only: bool,
    file: File,
    foot: Footer,
    frames: Vec<Frame>,
    runs: Vec<Run>,
    /// The common words of list 1 with their numbers, and the common keys of each longer list.
    common: HashMap<Box<[u8]>, u32>,
    levels: Vec<Level>,
    /// From the lists, for each run: the sum of every (word, row); the sum of every key that is not common.
    sum_words: Vec<u128>,
    sum_runs: Vec<u128>,
    out: Checked,
}

impl Check {
    fn bytes(&self, at: u64, n: usize) -> Res<Vec<u8>> {
        let mut b = vec![0; n];
        let mut f = &self.file;
        f.seek(SeekFrom::Start(at))?;
        f.read_exact(&mut b)?;
        Ok(b)
    }
    fn part(&self, kind: u16) -> Res<&Piece> {
        match self.foot.part(kind) {
            Some(p) => Ok(p),
            None => bad(format!("a pack has no part of kind {kind}")),
        }
    }
    /// A part that is one packed block.
    fn block(&self, kind: u16, most: usize, what: &str) -> Res<Vec<u8>> {
        let p = self.part(kind)?;
        if p.plain > most as u64 {
            return bad(format!("a pack has {} {what}, over the limit of {most}", p.plain));
        }
        if p.len > packed_bound(p.plain as usize) as u64 {
            return bad("a packed block of a pack has more bytes than zstd makes");
        }
        unpack(&self.bytes(p.at, p.len as usize)?, p.plain as usize, &mut zstd::bulk::Decompressor::new()?)
    }

    /// The footer, and step 1 for the parts: every byte of the file against a checksum.
    fn open(path: &Path, expect: Option<(u64, u32)>) -> Res<Check> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        let foot = Footer::read(size, |at, n| {
            let mut b = vec![0; n];
            let mut f = &file;
            f.seek(SeekFrom::Start(at))?;
            f.read_exact(&mut b)?;
            Ok(b)
        })?;
        if !SCHEMAS.contains(&foot.schema) {
            return bad(format!("a pack of the store schema {}, and this build reads {SCHEMAS:?}", foot.schema));
        }
        if let Some((id, generation)) = expect {
            if (foot.id, foot.generation) != (id, generation) {
                return bad(format!("this file is pack {} of generation {}, not pack {id} of generation {generation}", foot.id, foot.generation));
            }
        }
        for kind in FRAMES..=WORD_ROWS {
            if foot.part(kind).is_none() {
                return bad(format!("a pack has no part of kind {kind}"));
            }
        }
        // 3.2: the plain bytes of a part that is not one packed block are 0.
        if let Some(p) = [FRAMES, WORD_NAMES, WORD_ROWS, KEY_NAMES, KEY_ROWS].iter().filter_map(|k| foot.part(*k)).find(|p| p.plain != 0) {
            return bad(format!("part {} of a pack is not one packed block, and says plain bytes", p.kind));
        }
        let longer = [KEY_PAGES, KEY_NAMES, KEY_ROWS].map(|k| foot.part(k).is_some());
        if longer != [longer[0]; 3] {
            return bad("a pack has some parts of its longer lists and not all three");
        }
        let c = Check { form_only: false, file, foot, frames: vec![], runs: vec![], common: HashMap::new(), levels: vec![], sum_words: vec![], sum_runs: vec![], out: Checked::default() };
        let mut b = vec![0u8; 1 << 20];
        for p in &c.foot.parts {
            let (mut crc, mut left, mut f) = (crc32fast::Hasher::new(), p.len, &c.file);
            f.seek(SeekFrom::Start(p.at))?;
            while left > 0 {
                let n = left.min(b.len() as u64) as usize;
                f.read_exact(&mut b[..n])?;
                crc.update(&b[..n]);
                left -= n as u64;
            }
            if crc.finalize() != p.crc {
                return bad(format!("the part of kind {} of a pack is damaged: its checksum is another", p.kind));
            }
        }
        Ok(c)
    }

    fn all(&mut self, dir: &Path, source: Option<&mut dyn Source>) -> Res<Checked> {
        let start = self.block(START, MAX_START, "bytes in the start text")?;
        if start.starts_with(&TRAINED) {
            return bad("the start text of a pack begins as a dictionary that zstd made");
        }
        self.directory()?;
        // The tables first: they say how many bytes the entries of the common keys can take.
        let words = self.block(WORD_PAGES, MAX_TABLE, "bytes in a table of pages")?;
        let mut t = words.as_slice();
        let word_pages = table(&mut t, true)?;
        if !t.is_empty() {
            return bad("the table of the pages of list 1 has bytes too many");
        }
        let mut key_pages: Vec<Vec<Page>> = vec![];
        if self.foot.part(KEY_PAGES).is_some() {
            let keys = self.block(KEY_PAGES, MAX_TABLE, "bytes in a table of pages")?;
            let mut t = keys.as_slice();
            let lists = vget(&mut t)?;
            if vget(&mut t)? != KEY_KIND {
                // A kind of list that this build does not read: a reader leaves parts 7 to 9 out (section 3.6), and
                // tests nothing of them, also not how many lists they say: the limit of 15 is of the kind 1.
                self.out.lists_not_read = true;
            } else {
                if lists > MAX_LISTS as u64 {
                    return bad(format!("a pack has {lists} lists of longer keys, over the limit of {MAX_LISTS}"));
                }
                for _ in 0..lists {
                    key_pages.push(table(&mut t, false)?);
                }
                if !t.is_empty() {
                    return bad("the tables of the pages of the longer lists have bytes too many");
                }
            }
        }
        let rows_bytes: usize = word_pages.iter().chain(key_pages.iter().flatten()).map(|p| p.rows.1).sum();
        // About 4 MiB of entries in a file (an entry takes about three times its bytes in a page of rows, and in memory
        // four times that), and at most 512 files.
        let files = (rows_bytes * 3 / (4 << 20) + 1).min(512).min(self.frames.len().max(1));
        let text: u64 = self.frames.iter().map(|f| f.plain as u64).sum();
        let (mut starts, mut run, mut sum) = (vec![0u32], 0u32, 0u64);
        for f in &self.frames {
            if sum * files as u64 >= text * starts.len() as u64 && run > 0 && starts.len() < files {
                starts.push(run);
            }
            (run, sum) = (run + f.runs as u32, sum + f.plain as u64);
        }
        let mut buckets = Buckets { files: vec![], starts };
        for i in 0..buckets.starts.len() {
            let p = dir.join(format!("runs-{i}"));
            buckets.files.push((p.clone(), BufWriter::with_capacity(8 << 10, File::create(&p)?)));
        }
        (self.sum_words, self.sum_runs) = (vec![0; self.runs.len()], vec![0; self.runs.len()]);
        self.list_1(&word_pages, &mut buckets)?;
        if !self.out.lists_not_read && self.foot.part(KEY_PAGES).is_some() {
            let (mut at, parts) = ([0u64; 2], [self.part(KEY_NAMES)?.clone(), self.part(KEY_ROWS)?.clone()]);
            for (i, pages) in key_pages.iter().enumerate() {
                self.list_n(i + 2, pages, &parts, &mut at, &mut buckets)?;
            }
            if at != [parts[0].len, parts[1].len] {
                return bad("the pages of the longer lists do not fill their parts");
            }
        }
        let blocks = self.blocks()?;
        self.texts(&start, source, &mut buckets, &blocks)?;
        Ok(self.out.clone())
    }

    fn directory(&mut self) -> Res<()> {
        let d = self.block(DIRECTORY, MAX_TABLE, "bytes in the directory")?;
        let (mut d, mut time, mut packed, mut runs) = (d.as_slice(), 0i64, 0u64, 0u64);
        for _ in 0..self.foot.frames {
            let (z, p, q) = (vget(&mut d)?, upto(&mut d, MAX_FRAME, "plain bytes in a frame")?, upto(&mut d, MAX_FRAME_RUNS, "runs in a frame")?);
            if q == 0 {
                return bad("a frame of a pack has no run");
            }
            if z > packed_bound(p) as u64 {
                return bad("a packed frame of a pack has more bytes than zstd makes");
            }
            time = time.wrapping_add(zag(vget(&mut d)?));
            let hi = time.wrapping_add(vget(&mut d)? as i64);
            // 3.4: the sum of the earliest starts wraps. The latest start does not: it is never before the earliest.
            if hi < time {
                return bad("a frame of a pack ends before it starts");
            }
            self.frames.push(Frame { packed: z as usize, plain: p, runs: q, lo: time, hi, crc: get32(&mut d)? });
            (packed, runs) = (packed + z, runs + q as u64);
        }
        if packed != self.part(FRAMES)?.len || runs != self.foot.runs as u64 {
            return bad("the frames of the directory of a pack are not those of its file");
        }
        let mut first = 0u64;
        for _ in 0..self.foot.runs {
            let (rows, main) = (upto(&mut d, MAX_RUN_ROWS, "rows in a run")?, vget(&mut d)?);
            if rows == 0 || main >= rows as u64 {
                return bad("a run of a pack has no row, or its main tree is not in it");
            }
            self.runs.push(Run { first: first as u32, rows: rows as u32, main: main as u32 });
            first += rows as u64;
        }
        if first != self.foot.rows as u64 || !d.is_empty() {
            return bad("the runs of the directory of a pack are not those of its footer");
        }
        (self.out.rows, self.out.runs, self.out.frames) = (self.foot.rows, self.foot.runs, self.foot.frames);
        Ok(())
    }

    /// The two blocks of a page, unpacked: its names, and its three streams of rows.
    fn page(&self, p: &Page, parts: &[Piece; 2], at: &mut [u64; 2], zip: &mut zstd::bulk::Decompressor) -> Res<(Vec<u8>, Vec<u8>)> {
        let mut one = |i: usize, (z, plain): (usize, usize), crc: u32| -> Res<Vec<u8>> {
            if at[i] + z as u64 > parts[i].len {
                return bad("a page of a pack ends after its part");
            }
            let b = self.bytes(parts[i].at + at[i], z)?;
            at[i] += z as u64;
            if crc32fast::hash(&b) != crc {
                return bad("a page of a pack is damaged: its checksum is another");
            }
            unpack(&b, plain, zip)
        };
        Ok((one(0, p.names, p.crcs.0)?, one(1, p.rows, p.crcs.1)?))
    }

    /// List 1: its form, the sum of every (word, row) for each run, and the entries of its common words.
    fn list_1(&mut self, pages: &[Page], buckets: &mut Buckets) -> Res<()> {
        let (mut at, parts) = ([0u64; 2], [self.part(WORD_NAMES)?.clone(), self.part(WORD_ROWS)?.clone()]);
        let mut zip = zstd::bulk::Decompressor::new()?;
        let (mut last, mut any, mut set): (Vec<u8>, bool, Set) = (vec![], false, vec![]);
        for p in pages {
            if p.before != self.common.len() as u64 {
                return bad("a page of list 1 of a pack has another number of common words before it than its table says");
            }
            let (names, rows) = self.page(p, &parts, &mut at, &mut zip)?;
            let (mut names, mut s0, mut s1, mut s2) = (names.as_slice(), &rows[..p.cuts.0], &rows[p.cuts.0..p.cuts.0 + p.cuts.1], &rows[p.cuts.0 + p.cuts.1..]);
            if names.is_empty() {
                return bad("a page of a list of a pack has no key");
            }
            let (mut word, mut first): (Vec<u8>, bool) = (vec![], true);
            while !names.is_empty() {
                let same = upto(&mut names, word.len(), "bytes of the word before")?;
                let more = upto(&mut names, MAX_WORD, "bytes in a word")?;
                word.truncate(same);
                word.extend_from_slice(cut(&mut names, more)?);
                if word.is_empty() || word.len() > MAX_WORD {
                    return bad("a word of a pack has no byte, or too many");
                }
                std::str::from_utf8(&word)?;
                if any && word <= last {
                    return bad("the words of list 1 of a pack do not rise");
                }
                if first && word != p.word {
                    return bad("the first word of a page of a pack is not the one of its table");
                }
                (first, any) = (false, true);
                last.clear();
                last.extend_from_slice(&word);
                let c = vget(&mut names)?;
                if c >> 1 == 0 {
                    return bad("a key of a pack is in no run");
                }
                let (h, num) = (word_hash(&word), self.common.len() as u32);
                let mut run = 0u64;
                for _ in 0..c >> 1 {
                    run += vget(&mut s0)?;
                    let Some(r) = self.runs.get(run as usize) else { return bad("a list of a pack names a run that the pack does not have") };
                    let (e, before) = (vget(&mut s1)?, s2);
                    set.clear();
                    decode(e, &mut s2, Some((r.rows as usize, r.main as usize)), |a, b| set.push((a as u32, b as u32)))?;
                    tidy(&mut set);
                    let sum = &mut self.sum_words[run as usize];
                    for row in set.iter().flat_map(|x| x.0..x.1) {
                        *sum = sum.wrapping_add(with_row(h, row));
                        self.out.word_rows += 1;
                    }
                    if set.is_empty() {
                        return bad("a list of a pack names a run for a key and no row of it");
                    }
                    if c & 1 == 1 {
                        buckets.put(run as u32, 1, num, e, &before[..before.len() - s2.len()])?;
                    }
                    run += 1;
                }
                if c & 1 == 1 {
                    self.common.insert(word.as_slice().into(), num);
                }
                self.out.words += 1;
            }
            if !(s0.is_empty() && s1.is_empty() && s2.is_empty()) {
                return bad("the streams of a page of a pack are longer than its keys");
            }
        }
        if at != [parts[0].len, parts[1].len] {
            return bad("the pages of list 1 do not fill their parts");
        }
        self.out.common_words = self.common.len() as u64;
        Ok(())
    }

    /// List `n` >= 2: its form, the sum of the keys that are not common for each run, the entries of its common keys.
    fn list_n(&mut self, n: usize, pages: &[Page], parts: &[Piece; 2], at: &mut [u64; 2], buckets: &mut Buckets) -> Res<()> {
        let mut zip = zstd::bulk::Decompressor::new()?;
        let below = if n == 2 { self.common.len() } else { self.levels[n - 3].keys.len() };
        let (mut level, mut last, mut sums) = (Level::default(), None, [0u64; 4]);
        for p in pages {
            if p.before != level.keys.len() as u64 {
                return bad(format!("a page of list {n} of a pack has another number of common keys before it than its table says"));
            }
            let (names, rows) = self.page(p, parts, at, &mut zip)?;
            let (mut names, mut s0, mut s1, mut s2) = (names.as_slice(), &rows[..p.cuts.0], &rows[p.cuts.0..p.cuts.0 + p.cuts.1], &rows[p.cuts.0 + p.cuts.1..]);
            if names.is_empty() {
                return bad("a page of a list of a pack has no key");
            }
            let (mut key, mut first) = ((0u32, 0u32), true);
            while !names.is_empty() {
                let (dx, dy) = (vget(&mut names)?, vget(&mut names)?);
                let x = key.0 as u64 + dx;
                let y = if dx == 0 { key.1 as u64 + dy } else { dy };
                if x >= below as u64 || y >= below as u64 {
                    return bad(format!("a key of list {n} of a pack names a common key that list {} does not have", n - 1));
                }
                key = (x as u32, y as u32);
                if last.is_some_and(|l| key <= l) {
                    return bad(format!("the keys of list {n} of a pack do not rise"));
                }
                if first && key != p.pair {
                    return bad("the first key of a page of a pack is not the one of its table");
                }
                (first, last) = (false, Some(key));
                // The two parts of n-1 words must have n-2 words in common, or no text can have the key.
                if n > 2 && self.levels[n - 3].keys[key.0 as usize].1 != self.levels[n - 3].keys[key.1 as usize].0 {
                    return bad(format!("a key of list {n} of a pack has two parts that do not follow each other"));
                }
                let c = vget(&mut names)?;
                if c >> 1 == 0 {
                    return bad("a key of a pack is in no run");
                }
                let (num, mut run) = (level.keys.len() as u32, 0u64);
                for _ in 0..c >> 1 {
                    run += vget(&mut s0)?;
                    if run >= self.runs.len() as u64 {
                        return bad("a list of a pack names a run that the pack does not have");
                    }
                    if c & 1 == 1 {
                        // Its rows are told from the rows of its parts: they are read run by run, later.
                        let (e, before) = (vget(&mut s1)?, s2);
                        decode(e, &mut s2, None, |_, _| {})?;
                        buckets.put(run as u32, n, num, e, &before[..before.len() - s2.len()])?;
                    } else {
                        let sum = &mut self.sum_runs[run as usize];
                        *sum = sum.wrapping_add(key_hash(2, n, key.0, key.1));
                        sums[3] += 1;
                    }
                    run += 1;
                }
                if c & 1 == 1 {
                    level.nums.insert(key, num);
                    level.keys.push(key);
                }
                sums[0] += 1;
            }
            if !(s0.is_empty() && s1.is_empty() && s2.is_empty()) {
                return bad("the streams of a page of a pack are longer than its keys");
            }
        }
        sums[1] = level.keys.len() as u64;
        self.out.lists.push(sums);
        self.levels.push(level);
        Ok(())
    }

    /// The popular blocks: each text with its rows.
    fn blocks(&mut self) -> Res<Vec<(Vec<u8>, Vec<u64>)>> {
        let mut out = vec![];
        if self.foot.part(BLOCKS).is_none() {
            return Ok(out);
        }
        let b = self.block(BLOCKS, MAX_TABLE, "bytes of popular blocks")?;
        let mut b = b.as_slice();
        for _ in 0..upto(&mut b, MAX_BLOCKS, "popular blocks")? {
            let all = b.len();
            let len = upto(&mut b, all, "bytes in a popular block")?;
            let text = cut(&mut b, len)?;
            std::str::from_utf8(text)?;
            if !text.last().is_some_and(|c| plain(*c)) {
                return bad("a popular block of a pack does not end with a plain sign");
            }
            let runs = vget(&mut b)?;
            let l = [upto(&mut b, all, "bytes in a stream")?, upto(&mut b, all, "bytes in a stream")?, upto(&mut b, all, "bytes in a stream")?];
            let (mut s0, mut s1, mut s2) = (cut(&mut b, l[0])?, cut(&mut b, l[1])?, cut(&mut b, l[2])?);
            let (mut bits, mut run) = (vec![0u64; (self.foot.rows as usize).div_ceil(64)], 0u64);
            for _ in 0..runs {
                run += vget(&mut s0)?;
                let Some(r) = self.runs.get(run as usize) else { return bad("a popular block of a pack names a run that the pack does not have") };
                let (e, mut any) = (vget(&mut s1)?, false);
                decode(e, &mut s2, Some((r.rows as usize, r.main as usize)), |a, b| {
                    any |= a < b;
                    (r.first as usize + a..r.first as usize + b).for_each(|i| bits[i >> 6] |= 1 << (i & 63))
                })?;
                if !any {
                    return bad("a popular block of a pack names a run and no row of it");
                }
                run += 1;
            }
            if !(s0.is_empty() && s1.is_empty() && s2.is_empty()) {
                return bad("the streams of a popular block of a pack are longer than its runs");
            }
            self.out.block_rows += bits.iter().map(|w| w.count_ones() as u64).sum::<u64>();
            out.push((text.to_vec(), bits));
        }
        if !b.is_empty() {
            return bad("the popular blocks of a pack have bytes too many");
        }
        self.out.blocks = out.len() as u32;
        Ok(out)
    }

    /// Steps 2 to 5, frame by frame and run by run: the rows against the source, the lists against the words of the
    /// whole texts, the blocks, the masks, the times.
    fn texts(&mut self, start: &[u8], mut source: Option<&mut dyn Source>, buckets: &mut Buckets, blocks: &[(Vec<u8>, Vec<u64>)]) -> Res<()> {
        let mut zip = if start.is_empty() { zstd::bulk::Decompressor::new()? } else { zstd::bulk::Decompressor::with_dictionary(start)? };
        let at = self.part(FRAMES)?.at;
        let mut file = BufReader::with_capacity(1 << 20, &self.file);
        file.seek(SeekFrom::Start(at))?;
        let mut analyzer = crate::tokenizer::analyzer();
        let depth = self.levels.len() + 1;
        let (mut run, mut bucket, mut entries, mut next): (usize, usize, (Vec<Entry>, Vec<u8>), usize) = (0, usize::MAX, (vec![], vec![]), 0);
        let (mut z, mut input): (Vec<u8>, Vec<u8>) = (vec![], vec![]);
        // Of one row: the hashes of its words; for each list the numbers of its common keys. Of one run: the keys
        // that are not common.
        let (mut row_words, mut row_keys, mut run_keys): (Vec<u128>, Vec<Vec<u32>>, HashSet<(u8, u32, u32)>) = (vec![], vec![vec![]; depth + 1], HashSet::new());
        let (mut cur, mut up): (Vec<(u32, u32)>, Vec<(u32, u32)>) = (vec![], vec![]);
        for f in 0..self.frames.len() {
            let (packed, plain_len, runs, lo, hi, crc) = { let f = &self.frames[f]; (f.packed, f.plain, f.runs, f.lo, f.hi, f.crc) };
            z.resize(packed, 0);
            file.read_exact(&mut z)?;
            if crc32fast::hash(&z) != crc {
                return bad(format!("frame {f} of a pack is damaged: its checksum is another"));
            }
            let bytes = unpack(&z, plain_len, &mut zip)?;
            let mut b = bytes.as_slice();
            let mask = cut(&mut b, 1)?[0];
            if mask & !SPECIAL != 0 {
                return bad("a frame of a pack names special characters that are not known");
            }
            let (h, t) = (upto(&mut b, bytes.len(), "bytes in a frame")?, upto(&mut b, bytes.len(), "bytes in a frame")?);
            let (mut heads, rests, outs) = (cut(&mut b, h)?, cut(&mut b, t)?, b);
            let (mut rest_at, mut out_at, mut need) = (0usize, 0usize, 0u8);
            for _ in 0..runs {
                let (first, rows, main) = { let r = &self.runs[run]; (r.first, r.rows as usize, r.main as usize) };
                // The heads of the run. Per row: the distance, the bytes it shares, the place and the length of its rest
                // and of its output.
                let mut head: Vec<(usize, usize, usize, usize, usize, usize)> = Vec::with_capacity(rows);
                let mut root = None;
                for i in 0..rows {
                    let d = upto(&mut heads, i, "rows between a row and its earlier row")?;
                    let keep = if d > 0 {
                        let (up, less) = (&head[i - d], vget(&mut heads)?);
                        match ((up.1 + up.3) as u64).checked_sub(less) {
                            Some(k) => k as usize,
                            None => return bad("a row of a pack shares more than its earlier row has"),
                        }
                    } else {
                        root = Some(i);
                        0
                    };
                    let x = upto(&mut heads, rests.len() - rest_at, "bytes in a row")?;
                    let y = upto(&mut heads, outs.len() - out_at, "bytes in a row")?;
                    if keep > 0 {
                        // The rule that the whole search stands on: a shared part ends right after a plain sign, or is all
                        // of two equal inputs. Its last byte is in the rest of an earlier row.
                        let (mut j, up) = (i - d, &head[i - d]);
                        while keep <= head[j].1 {
                            j -= head[j].0;
                        }
                        let last = rests[head[j].2 + keep - 1 - head[j].1];
                        if !plain(last) && !(keep == up.1 + up.3 && x == 0) {
                            return bad("a row of a pack shares a part that ends inside a word");
                        }
                    }
                    std::str::from_utf8(&rests[rest_at..rest_at + x])?;
                    std::str::from_utf8(&outs[out_at..out_at + y])?;
                    head.push((d, keep, rest_at, x, out_at, y));
                    (rest_at, out_at) = (rest_at + x, out_at + y);
                }
                if root != Some(main) {
                    return bad("the main tree of a run of a pack is not where its directory says");
                }
                // The entries of the common keys of this run.
                let b = buckets.starts.partition_point(|s| *s <= run as u32) - 1;
                if b != bucket {
                    (bucket, entries, next) = (b, buckets.load(b)?, 0);
                }
                let of = next..next + entries.0[next..].iter().take_while(|e| e.run == run as u32).count();
                next = of.end;
                let mut sums = vec![[0u128; 2]; depth + 1]; // for each list: from the list, from the texts
                let mut run_sum = 0u128; // the keys that are not common, from the texts
                let mut word_sum = 0u128;
                run_keys.clear();
                for i in 0..rows {
                    let (row, (d, keep, at, x, out, y)) = (first + i as u32, head[i]);
                    // The input: its shared part from the rests of earlier rows, then its own rest.
                    input.clear();
                    input.resize(keep + x, 0);
                    input[keep..].copy_from_slice(&rests[at..at + x]);
                    let (mut j, mut end) = (i.wrapping_sub(d), keep);
                    while end > 0 {
                        let (_, k, at, _, _, _) = head[j];
                        if end > k {
                            input[k..end].copy_from_slice(&rests[at..at + end - k]);
                            end = k;
                        }
                        j = j.wrapping_sub(head[j].0);
                    }
                    let (text, output) = (std::str::from_utf8(&input)?, std::str::from_utf8(&outs[out..out + y])?);
                    let mut live = true;
                    if let Some(source) = source.as_deref_mut() {
                        match source.row(row)? {
                            Some(s) => {
                                if s.input != text {
                                    if !self.form_only {
                                        return differs(format!("row {row}: its input is not the one of its source"));
                                    }
                                }
                                if s.output != output {
                                    if !self.form_only {
                                        return differs(format!("row {row}: its output is not the one of its source"));
                                    }
                                }
                                if s.started_at < lo || s.started_at > hi {
                                    if !self.form_only {
                                        return differs(format!("row {row}: its start is not between the two times of frame {f}"));
                                    }
                                }
                            }
                            None => {
                                if !(text.is_empty() && output.is_empty()) {
                                    if !self.form_only {
                                        return differs(format!("row {row} has no document and has a text"));
                                    }
                                }
                                live = false;
                                self.out.empty_rows += 1;
                            }
                        }
                    }
                    if !live {
                        continue;
                    }
                    self.out.whole_text += (text.len() + output.len()) as u64;
                    for (b, (block, bits)) in blocks.iter().enumerate() {
                        if bits[row as usize >> 6] >> (row & 63) & 1 == 1 && !has_block(text, block) {
                            if !self.form_only {
                                return differs(format!("row {row} is a row of the popular block {b} and has not its text"));
                            }
                        }
                    }
                    // The words of the whole texts, by the plain analyzer of the engine.
                    row_words.clear();
                    row_keys.iter_mut().for_each(Vec::clear);
                    for t in [text, output] {
                        need |= special(t);
                        cur.clear();
                        let mut words = analyzer.token_stream(t);
                        while words.advance() {
                            let w = words.token();
                            row_words.push(word_hash(w.text.as_bytes()));
                            if let Some(c) = self.common.get(w.text.as_bytes()) {
                                cur.push((w.position as u32, *c));
                            }
                        }
                        // List by list: the keys that start at each position.
                        for n in 2..=depth {
                            let level = &self.levels[n - 2];
                            up.clear();
                            let (mut a, mut b) = (0, 0);
                            while a < cur.len() {
                                let p = cur[a].0;
                                let e = a + cur[a..].iter().take_while(|x| x.0 == p).count();
                                while b < cur.len() && cur[b].0 <= p {
                                    b += 1;
                                }
                                let e2 = b + cur[b..].iter().take_while(|x| x.0 == p + 1).count();
                                for &(_, c) in &cur[a..e] {
                                    for &(_, d) in &cur[b..e2] {
                                        if n > 2 && self.levels[n - 3].keys[c as usize].1 != self.levels[n - 3].keys[d as usize].0 {
                                            continue;
                                        }
                                        match level.nums.get(&(c, d)) {
                                            Some(num) => {
                                                row_keys[n].push(*num);
                                                up.push((p, *num));
                                            }
                                            None => {
                                                if run_keys.insert((n as u8, c, d)) {
                                                    run_sum = run_sum.wrapping_add(key_hash(2, n, c, d));
                                                }
                                            }
                                        }
                                    }
                                }
                                a = e;
                            }
                            std::mem::swap(&mut cur, &mut up);
                        }
                    }
                    row_words.sort_unstable();
                    row_words.dedup();
                    for h in &row_words {
                        word_sum = word_sum.wrapping_add(with_row(*h, i as u32));
                    }
                    for n in 2..=depth {
                        let l = &mut row_keys[n];
                        l.sort_unstable();
                        l.dedup();
                        for num in l.iter() {
                            sums[n][1] = sums[n][1].wrapping_add(with_row(key_hash(1, n, *num, 0), i as u32));
                        }
                    }
                }
                if word_sum != self.sum_words[run] {
                    if !self.form_only {
                        return differs(format!("list 1 is not what the texts of run {run} give: a word with a row too many or too few"));
                    }
                }
                // List 1 is right for this run, so the rows of its common words are those that list 2 counts from.
                common_rows(&self.levels, &mut self.out.lists, &entries.0[of], &entries.1, rows, main, &mut sums, self.form_only)?;
                for n in 2..=depth {
                    if sums[n][0] != sums[n][1] {
                        if !self.form_only {
                            return differs(format!("list {n} is not what the texts of run {run} give: a common key with a row too many or too few"));
                        }
                    }
                }
                if run_sum != self.sum_runs[run] {
                    if !self.form_only {
                        return differs(format!("a list of longer keys is not what the texts of run {run} give: a key that is not common too many or too few"));
                    }
                }
                run += 1;
            }
            if !heads.is_empty() || rest_at != rests.len() || out_at != outs.len() {
                return bad("a frame of a pack has bytes too many");
            }
            if need & !mask != 0 {
                if !self.form_only {
                    return differs(format!("the mask of frame {f} is {mask}, and its texts need {need}"));
                }
            }
        }
        Ok(())
    }
}

/// The rows of the common keys of one run, list by list, from their entries: for each list the sum of every (key,
/// row) goes to `sums[list][0]`. The rows of a key of list n are told from the rows that have both of its parts.
fn common_rows(levels: &[Level], lists: &mut [[u64; 4]], entries: &[Entry], buf: &[u8], rows: usize, main: usize, sums: &mut [[u128; 2]], form_only: bool) -> Res<()> {
    let none: Set = vec![];
    let (mut below, mut here): (HashMap<u32, Set>, HashMap<u32, Set>) = Default::default();
    let (mut list, mut ranks): (u8, Set) = (1, vec![]);
    for e in entries {
        let n = e.list as usize;
        if e.list != list {
            below = if e.list == list + 1 { std::mem::take(&mut here) } else { HashMap::new() };
            here.clear();
            list = e.list;
        }
        let mut others = &buf[e.at as usize..(e.at + e.len) as usize];
        let mut set: Set = vec![];
        if n == 1 {
            decode(e.e, &mut others, Some((rows, main)), |a, b| set.push((a as u32, b as u32)))?;
            tidy(&mut set);
        } else {
            let (x, y) = levels[n - 2].keys[e.num as usize];
            // With only the form asked, a part with no row in the run is an empty set, as a reader has it.
            let (a, b) = match (below.get(&x), below.get(&y)) {
                (Some(a), Some(b)) => (a, b),
                _ if form_only => (&none, &none),
                _ => return differs(format!("list {n} names a run for a common key, and list {} has not both of its parts in that run", n - 1)),
            };
            // The rows that can have the key, and how many of them are before the main tree.
            let can = both(a, b);
            let total: u32 = can.iter().map(|c| c.1 - c.0).sum();
            let m: u32 = can.iter().map(|c| c.1.min(main as u32).saturating_sub(c.0)).sum();
            ranks.clear();
            decode(e.e, &mut others, Some((total as usize, m as usize)), |a, b| ranks.push((a as u32, b as u32)))?;
            tidy(&mut ranks);
            // From the place among the rows that can have it to the row.
            let (mut c, mut before) = (0, 0);
            for &(a, b) in ranks.iter() {
                let mut a = a;
                while a < b {
                    while before + (can[c].1 - can[c].0) <= a {
                        before += can[c].1 - can[c].0;
                        c += 1;
                    }
                    let to = b.min(before + can[c].1 - can[c].0);
                    set.push((can[c].0 + a - before, can[c].0 + to - before));
                    a = to;
                }
            }
            tidy(&mut set);
            let h = key_hash(1, n, e.num, 0);
            for row in set.iter().flat_map(|x| x.0..x.1) {
                sums[n][0] = sums[n][0].wrapping_add(with_row(h, row));
                lists[n - 2][2] += 1;
            }
        }
        if set.is_empty() {
            return bad("a list of a pack names a run for a key and no row of it");
        }
        if !others.is_empty() {
            return bad("an entry of a list of a pack has bytes too many");
        }
        here.insert(e.num, set);
    }
    Ok(())
}

/// Has the input this text at its start or right after a plain sign (section 3.9)?
fn has_block(input: &str, block: &[u8]) -> bool {
    let (t, mut from) = (input.as_bytes(), 0);
    while from + block.len() <= t.len() {
        // The first byte, then the whole text.
        let Some(i) = t[from..=t.len() - block.len()].iter().position(|c| *c == block[0]) else { return false };
        let at = from + i;
        if (at == 0 || plain(t[at - 1])) && t[at..at + block.len()] == *block {
            return true;
        }
        from = at + 1;
    }
    false
}
/// The bits of the mask of a frame that this text needs (section 3.5).
fn special(s: &str) -> u8 {
    if s.is_ascii() {
        return 0;
    }
    s.chars().fold(0, |m, c| m | match c { 'ß' | 'ẞ' => 1, 'İ' => 2, '\u{212A}' => 4, _ => 0 })
}
