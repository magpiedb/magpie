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
//! refuses. Every such rule is read by a function of `format.rs` that the reader calls too (`opened`, `unpack`,
//! `Names`, `next_run`, `decode`, `key_parts`, `popular`, `parse`): the two had code of their own before, and said
//! different things of three kinds of file (`docs/pack-join-fixes.md`). No line of `write.rs` or `read.rs` is used.
//! One reading is still the check's own: the rows of a common longer key, run by run (`common_rows`).
//!
//! Memory: the check holds the common keys of the file, the entries of one run (or 4 MiB of them), one frame and the
//! keys of one run. A file with more common keys or more keys in a run than the room of `format.rs` is refused with
//! `Fault::Limit`; the writer of this build makes no such file.
//!
//! Step 3 holds little memory. For each (list, key, row) it adds up a hash of 128 bits, once from the lists and
//! once from the texts, run by run. The rows of a longer key are told from the rows of its two parts, so the
//! entries of the common keys go to files on the disk, sorted by run (`Buckets`).

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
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
/// The file is over the room of this check (`format.rs`: `COMMON_WORDS`, `COMMON_KEYS`, `RUN_KEYS`). It can be a right
/// file, and a reader takes it; the writer of this build never makes one. No publish follows.
fn no_room<T>(m: impl std::fmt::Display) -> Res<T> {
    Err(Fault::Limit(format!("the check cannot hold this pack in its memory: {m}")))
}

/// The file `path` must be the pack `id` of this generation, made from `source`. `tmp`: a folder for temporary
/// files; the check makes a folder of its own in it and removes that one.
///
/// `rows`: how many rows the source has. The pack must have exactly these: the check asks the source for the rows of
/// the FILE, so without this number it did not see rows of the source that the pack does not have.
pub fn check(path: &Path, tmp: &Path, id: u64, generation: u32, rows: u32, source: &mut dyn Source) -> Res<Checked> {
    run(path, tmp, Some((id, generation)), Some((rows, source)), false)
}
/// The same with no source: the form of the file, and its lists, blocks and masks against its own texts. Not
/// tested: that a row is the text of its span, the times of the frames, and which rows have no document.
pub fn check_alone(path: &Path, tmp: &Path) -> Res<Checked> {
    run(path, tmp, None, None, false)
}

/// The FORM alone, of the file that a commit names: every rule of section 3 that a reader can test, and that the file
/// is the pack `id` of this generation (3.11). A list, a block or a mask that is wrong in fact is passed over: the
/// other two calls stop at the first fault of either kind, so a `Fault::Differs` of them does not say that the form
/// is right. This call gives `Fault::Wrong` exactly for a file that a reader refuses (the tests `pack_read_write` and
/// `the_check_and_the_reader_agree_on_every_made_file`). Never a check before a publish: use `check`.
pub fn check_named(path: &Path, tmp: &Path, id: u64, generation: u32) -> Res<Checked> {
    run(path, tmp, Some((id, generation)), None, true)
}

fn run(path: &Path, tmp: &Path, expect: Option<(u64, u32)>, source: Option<(u32, &mut dyn Source)>, form_only: bool) -> Res<Checked> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = tmp.join(format!("pack-check-{}-{}-{nanos:x}.tmp", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::create_dir_all(tmp)?;
    std::fs::create_dir(&dir)?;
    let out = Check::open(path, expect).and_then(|(mut c, opened)| {
        c.form_only = form_only;
        c.all(&dir, source, opened)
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
    dir: PathBuf,
    files: Vec<(PathBuf, BufWriter<File>)>,
    /// The first run of each file.
    starts: Vec<u32>,
    /// Files that were made.
    made: usize,
}
/// Bytes of a file of entries that is read into memory, at most, unless it has the entries of one run only. A larger
/// file is first split by run (`Buckets::load`): a pack with few frames and large lists had all its entries in a few
/// files (`docs/pack-join-fixes.md`, finding 5).
const BUCKET: u64 = 4 << 20;
fn read_v(r: &mut impl Read) -> Res<Option<u64>> {
    let (mut n, mut s, mut c) = (0u64, 0, [0u8]);
    loop {
        if r.read(&mut c)? == 0 {
            return if s == 0 { Ok(None) } else { bad("a file of the check ends inside a number") };
        }
        n |= ((c[0] & 127) as u64) << s;
        if c[0] < 128 {
            return Ok(Some(n));
        }
        s += 7;
        if s > 63 {
            return bad("a file of the check has a number that is too long");
        }
    }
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
    fn file(&mut self) -> Res<(PathBuf, BufWriter<File>)> {
        let p = self.dir.join(format!("runs-{}", self.made));
        self.made += 1;
        Ok((p.clone(), BufWriter::with_capacity(8 << 10, File::create(&p)?)))
    }
    /// The entries of the file that has run `run`, sorted by run, list and number, and the runs of that file. `runs`:
    /// the runs of the pack. A file over `BUCKET` bytes with more than one run is first split into files of fewer
    /// runs, entry by entry, so what is read into memory is at most `BUCKET` bytes or the entries of one run.
    fn load(&mut self, run: u32, runs: u32) -> Res<(std::ops::Range<u32>, (Vec<Entry>, Vec<u8>))> {
        loop {
            let b = self.starts.partition_point(|s| *s <= run) - 1;
            let (from, to) = (self.starts[b], self.starts.get(b + 1).copied().unwrap_or(runs));
            self.files[b].1.flush()?;
            let size = std::fs::metadata(&self.files[b].0)?.len();
            if size <= BUCKET || to - from <= 1 {
                let all = std::fs::read(&self.files[b].0)?;
                std::fs::remove_file(&self.files[b].0)?;
                // An entry takes 5 bytes or more of its file.
                let (mut list, mut buf, mut r) = (Vec::with_capacity(all.len() / 5), Vec::with_capacity(all.len()), all.as_slice());
                while !r.is_empty() {
                    let run = vget(&mut r)? as u32;
                    let l = cut(&mut r, 1)?[0];
                    let (num, e, len) = (vget(&mut r)? as u32, vget(&mut r)?, vget(&mut r)? as usize);
                    list.push(Entry { run, list: l, num, e, at: buf.len() as u32, len: len as u32 });
                    buf.extend_from_slice(cut(&mut r, len)?);
                }
                drop(all);
                list.sort_unstable_by_key(|e| (e.run, e.list, e.num));
                return Ok((from..to, (list, buf)));
            }
            // Split: up to 64 files of the same number of runs each.
            let k = (size / BUCKET + 1).min(64).min((to - from) as u64);
            let starts: Vec<u32> = (0..k).map(|i| from + ((to - from) as u64 * i / k) as u32).collect();
            let mut files = Vec::with_capacity(starts.len());
            for _ in &starts {
                files.push(self.file()?);
            }
            let (mut r, mut one) = (std::io::BufReader::with_capacity(64 << 10, File::open(&self.files[b].0)?), vec![]);
            while let Some(run) = read_v(&mut r)? {
                let mut l = [0u8];
                r.read_exact(&mut l)?;
                let mut num = || read_v(&mut r)?.ok_or_else(|| Fault::Wrong("a file of the check ends inside an entry".into()));
                let (num, e, len) = (num()?, num()?, num()? as usize);
                one.clear();
                vput(&mut one, run);
                one.push(l[0]);
                vput(&mut one, num);
                vput(&mut one, e);
                vput(&mut one, len as u64);
                let head = one.len();
                one.resize(head + len, 0);
                r.read_exact(&mut one[head..])?;
                files[starts.partition_point(|s| *s as u64 <= run) - 1].1.write_all(&one)?;
            }
            drop(r);
            // The file that was split is closed before it is removed.
            let old: Vec<(PathBuf, BufWriter<File>)> = self.files.splice(b..b + 1, files).collect();
            self.starts.splice(b..b + 1, starts);
            for (path, file) in old {
                drop(file);
                std::fs::remove_file(&path)?;
            }
        }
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
    /// The directory, as the one reading of `format.rs` gives it: the frames, the first row of each run and one more,
    /// the main tree of each run.
    frames: Vec<Frame>,
    first_row: Vec<u32>,
    main: Vec<u32>,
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
    fn runs(&self) -> usize {
        self.main.len()
    }
    /// Of a run: its first row, its rows, the row in it where its main tree starts.
    fn run(&self, run: usize) -> (u32, usize, usize) {
        (self.first_row[run], (self.first_row[run + 1] - self.first_row[run]) as usize, self.main[run] as usize)
    }

    /// The footer, step 1 for the parts (every byte of the file against a checksum), and what an open reads. All of it
    /// is the reading of `format.rs`, the same that the reader has.
    fn open(path: &Path, expect: Option<(u64, u32)>) -> Res<(Check, Opened)> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        let read = |at: u64, to: &mut [u8]| -> Res<()> {
            let mut f = &file;
            f.seek(SeekFrom::Start(at))?;
            Ok(f.read_exact(to)?)
        };
        let bytes = |at: u64, n: usize| -> Res<Vec<u8>> {
            let mut b = vec![0; n];
            read(at, &mut b)?;
            Ok(b)
        };
        let foot = Footer::read(size, bytes)?;
        whole(&foot, read)?;
        let opened = opened(&foot, expect, true, &bytes)?;
        Ok((Check { form_only: false, file, foot, frames: vec![], first_row: vec![], main: vec![], common: HashMap::new(), levels: vec![], sum_words: vec![], sum_runs: vec![], out: Checked::default() }, opened))
    }

    fn all(&mut self, dir: &Path, source: Option<(u32, &mut dyn Source)>, opened: Opened) -> Res<Checked> {
        let source = match source {
            Some((rows, _)) if rows != self.foot.rows => return differs(format!("the pack has {} rows, and its source has {rows}", self.foot.rows)),
            Some((_, source)) => Some(source),
            None => None,
        };
        let Opened { start, frames, first_row, main, words, levels, left_out, blocks } = opened;
        (self.frames, self.first_row, self.main) = (frames, first_row, main);
        (self.out.rows, self.out.runs, self.out.frames) = (self.foot.rows, self.foot.runs, self.foot.frames);
        // Lists of a kind that this build does not read: a reader leaves parts 7 to 9 out (section 3.6), and so does
        // the check.
        self.out.lists_not_read = left_out;
        // The tables say how many bytes the entries of the common keys can take.
        let rows_bytes: usize = words.pages.iter().chain(levels.iter().flat_map(|l| &l.pages)).map(|p| p.rows.plain as usize).sum();
        // About 4 MiB of entries in a file (an entry takes about three times its bytes in a page of rows, and in memory
        // four times that), and at most 512 files.
        let files = (rows_bytes * 3 / (4 << 20) + 1).min(512).min(self.frames.len().max(1));
        let text: u64 = self.frames.iter().map(|f| f.plain as u64).sum();
        let (mut starts, mut sum) = (vec![0u32], 0u64);
        for f in &self.frames {
            if sum * files as u64 >= text * starts.len() as u64 && f.first_run > 0 && starts.len() < files {
                starts.push(f.first_run);
            }
            sum += f.plain as u64;
        }
        let mut buckets = Buckets { dir: dir.to_path_buf(), files: vec![], starts, made: 0 };
        for _ in 0..buckets.starts.len() {
            let f = buckets.file()?;
            buckets.files.push(f);
        }
        (self.sum_words, self.sum_runs) = (vec![0; self.runs()], vec![0; self.runs()]);
        self.list_1(&words, &mut buckets)?;
        for (i, list) in levels.iter().enumerate() {
            self.list_n(i + 2, list, &mut buckets)?;
        }
        drop((words, levels));
        let blocks = self.blocks(blocks.as_deref())?;
        self.texts(&start, source, &mut buckets, &blocks)?;
        Ok(self.out.clone())
    }

    /// The two blocks of a page, unpacked: its names, and its three streams of rows.
    fn page(&self, p: &Page) -> Res<(Vec<u8>, Vec<u8>)> {
        let one = |b: &Block| unpack(&self.bytes(b.at, b.len as usize)?, b.crc, b.plain as usize, &[]);
        Ok((one(&p.names)?, one(&p.rows)?))
    }

    /// List 1: its form, the sum of every (word, row) for each run, and the entries of its common words.
    fn list_1(&mut self, list: &List, buckets: &mut Buckets) -> Res<()> {
        let (mut set, mut word_bytes): (Set, usize) = (vec![], 0);
        for (i, p) in list.pages.iter().enumerate() {
            let (names, rows) = self.page(p)?;
            let (c0, c1) = (p.cuts[0] as usize, p.cuts[1] as usize);
            let (mut s0, mut s1, mut s2) = (&rows[..c0], &rows[c0..c0 + c1], &rows[c0 + c1..]);
            let mut keys = Names::new(list, i, true, &names);
            while let Some((in_runs, number)) = keys.next(self.runs())? {
                let (h, mut next) = (word_hash(keys.word()), 0u64);
                for _ in 0..in_runs {
                    let run = next_run(&mut s0, &mut next, self.runs())?;
                    let (_, rows, main) = self.run(run);
                    let (e, before) = (vget(&mut s1)?, s2);
                    set.clear();
                    decode(e, &mut s2, Some((rows, main)), |a, b| set.push((a as u32, b as u32)))?;
                    tidy(&mut set);
                    let sum = &mut self.sum_words[run];
                    for row in set.iter().flat_map(|x| x.0..x.1) {
                        *sum = sum.wrapping_add(with_row(h, row));
                        self.out.word_rows += 1;
                    }
                    if let Some(num) = number {
                        buckets.put(run as u32, 1, num, e, &before[..before.len() - s2.len()])?;
                    }
                }
                if let Some(num) = number {
                    word_bytes += keys.word().len() + COMMON_WORD;
                    if word_bytes > COMMON_WORDS {
                        return no_room(format!("its common words take more than {COMMON_WORDS} bytes"));
                    }
                    self.common.insert(keys.word().into(), num);
                }
                self.out.words += 1;
            }
            if !(s0.is_empty() && s1.is_empty() && s2.is_empty()) {
                return bad("a page of a pack has bytes too many");
            }
        }
        self.out.common_words = self.common.len() as u64;
        Ok(())
    }

    /// List `n` >= 2: its form, the sum of the keys that are not common for each run, the entries of its common keys.
    fn list_n(&mut self, n: usize, list: &List, buckets: &mut Buckets) -> Res<()> {
        let below = if n == 2 { self.common.len() } else { self.levels[n - 3].keys.len() };
        let (mut level, mut sums) = (Level::default(), [0u64; 4]);
        for (i, p) in list.pages.iter().enumerate() {
            let (names, rows) = self.page(p)?;
            let (c0, c1) = (p.cuts[0] as usize, p.cuts[1] as usize);
            let (mut s0, mut s1, mut s2) = (&rows[..c0], &rows[c0..c0 + c1], &rows[c0 + c1..]);
            let mut keys = Names::new(list, i, false, &names);
            while let Some((in_runs, number)) = keys.next(self.runs())? {
                let key = keys.pair();
                // Its two parts are common keys of the list before, and they follow each other.
                key_parts(n, key, below, if n > 2 { &self.levels[n - 3].keys } else { &[] })?;
                let mut next = 0u64;
                for _ in 0..in_runs {
                    let run = next_run(&mut s0, &mut next, self.runs())?;
                    if let Some(num) = number {
                        // Its rows are told from the rows of its parts: they are read run by run, later.
                        let (e, before) = (vget(&mut s1)?, s2);
                        decode(e, &mut s2, None, |_, _| {})?;
                        buckets.put(run as u32, n, num, e, &before[..before.len() - s2.len()])?;
                    } else {
                        let sum = &mut self.sum_runs[run];
                        *sum = sum.wrapping_add(key_hash(2, n, key.0, key.1));
                        sums[3] += 1;
                    }
                }
                if let Some(num) = number {
                    if self.levels.iter().map(|l| l.keys.len()).sum::<usize>() + level.keys.len() == COMMON_KEYS {
                        return no_room(format!("its longer lists have more than {COMMON_KEYS} common keys"));
                    }
                    level.nums.insert(key, num);
                    level.keys.push(key);
                }
                sums[0] += 1;
            }
            if !(s0.is_empty() && s1.is_empty() && s2.is_empty()) {
                return bad("a page of a pack has bytes too many");
            }
        }
        sums[1] = level.keys.len() as u64;
        self.out.lists.push(sums);
        self.levels.push(level);
        Ok(())
    }

    /// The popular blocks: each text with its rows.
    fn blocks(&mut self, part: Option<&[u8]>) -> Res<Vec<(Vec<u8>, Vec<u64>)>> {
        let mut out = vec![];
        let Some(part) = part else { return Ok(out) };
        let mut block_rows = 0u64;
        popular(part, self.runs(), |_, text, in_runs, [mut s0, mut s1, mut s2]| {
            let (mut bits, mut next) = (vec![0u64; (self.foot.rows as usize).div_ceil(64)], 0u64);
            for _ in 0..in_runs {
                let (first, rows, main) = self.run(next_run(&mut s0, &mut next, self.runs())?);
                decode(vget(&mut s1)?, &mut s2, Some((rows, main)), |a, b| (first as usize + a..first as usize + b).for_each(|i| bits[i >> 6] |= 1 << (i & 63)))?;
            }
            if !(s0.is_empty() && s1.is_empty() && s2.is_empty()) {
                return bad("a list of a pack has bytes too many");
            }
            block_rows += bits.iter().map(|w| w.count_ones() as u64).sum::<u64>();
            out.push((text.as_bytes().to_vec(), bits));
            Ok(())
        })?;
        (self.out.blocks, self.out.block_rows) = (out.len() as u32, block_rows);
        Ok(out)
    }

    /// Steps 2 to 5, frame by frame and run by run: the rows against the source, the lists against the words of the
    /// whole texts, the blocks, the masks, the times.
    fn texts(&mut self, start: &[u8], mut source: Option<&mut dyn Source>, buckets: &mut Buckets, blocks: &[(Vec<u8>, Vec<u64>)]) -> Res<()> {
        let mut analyzer = crate::tokenizer::analyzer();
        let depth = self.levels.len() + 1;
        let (mut run, mut loaded, mut entries, mut next): (usize, std::ops::Range<u32>, (Vec<Entry>, Vec<u8>), usize) = (0, 0..0, (vec![], vec![]), 0);
        let mut input: Vec<u8> = vec![];
        // Of one row: the hashes of its words; for each list the numbers of its common keys. Of one run: the keys
        // that are not common.
        // Each with its repeats taken out as it grows (`Once`): a key can stand at every position of a text.
        let (mut row_words, mut row_keys, mut run_keys): (Once<u128>, Vec<Once<u32>>, HashSet<(u8, u32, u32)>) = (Once::default(), (0..=depth).map(|_| Once::default()).collect(), HashSet::new());
        // For each list (0: the words) the common keys that end at the position before, and at this one.
        let (mut prev, mut cur): (Vec<Vec<u32>>, Vec<Vec<u32>>) = (vec![vec![]; depth], vec![vec![]; depth]);
        for f in 0..self.frames.len() {
            let (lo, hi, runs) = { let x = &self.frames[f]; (x.earliest, x.latest, x.runs) };
            // The rows of the frame, by the one reading of `format.rs`, which `Pack::frame` has too: the mask, the heads,
            // the cuts, UTF-8, the main trees.
            let frame = {
                let x = &self.frames[f];
                let plain = unpack(&self.bytes(x.at, x.len as usize)?, x.crc, x.plain as usize, start)?;
                let of = (x.first_run..x.first_run + x.runs).map(|r| (self.first_row[r as usize + 1] - self.first_row[r as usize], self.main[r as usize]));
                parse(plain, x.first_row as usize, (self.first_row[(x.first_run + x.runs) as usize] - x.first_row) as usize, of)?
            };
            let (mask, mut need) = (frame.mask(), 0u8);
            for _ in 0..runs {
                let (first, rows, main) = self.run(run);
                // The entries of the common keys of this run.
                if !loaded.contains(&(run as u32)) {
                    // The entries before are freed first: two files are never in memory at once.
                    drop(std::mem::take(&mut entries));
                    (loaded, entries) = buckets.load(run as u32, self.runs() as u32)?;
                    next = 0;
                }
                let of = next..next + entries.0[next..].iter().take_while(|e| e.run == run as u32).count();
                next = of.end;
                let mut sums = vec![[0u128; 2]; depth + 1]; // for each list: from the list, from the texts
                let mut run_sum = 0u128; // the keys that are not common, from the texts
                let mut word_sum = 0u128;
                run_keys.clear();
                for i in 0..rows {
                    let row = first + i as u32;
                    input.clear();
                    frame.input(row as usize, &mut input);
                    let (text, output) = (std::str::from_utf8(&input)?, std::str::from_utf8(frame.output(row as usize).unwrap_or_default())?);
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
                    row_keys.iter_mut().for_each(Once::clear);
                    for t in [text, output] {
                        need |= special(t);
                        // Position by position: what ends at the position before, and what ends at this one. So the
                        // check holds the keys of two positions, and not one entry for each position of the text.
                        (prev.iter_mut().for_each(Vec::clear), cur.iter_mut().for_each(Vec::clear));
                        let (mut at, mut words) = (None, analyzer.token_stream(t));
                        loop {
                            let more = words.advance();
                            let p = more.then(|| words.token().position);
                            if p != at {
                                if let Some(a) = at {
                                    // All words of position `a` are known: the keys that end there, list by list.
                                    for l in 0..depth - 1 {
                                        let (n, level, (here, longer)) = (l + 2, &self.levels[l], cur.split_at_mut(l + 1));
                                        for &x in &prev[l] {
                                            for &y in &here[l] {
                                                // Two parts of n-1 words have n-2 words in common: with two words at one
                                                // position they can be other ones.
                                                if l > 0 && self.levels[l - 1].keys[x as usize].1 != self.levels[l - 1].keys[y as usize].0 {
                                                    continue;
                                                }
                                                match level.nums.get(&(x, y)) {
                                                    Some(num) => {
                                                        row_keys[n].push(*num);
                                                        longer[0].push(*num);
                                                    }
                                                    None => {
                                                        if run_keys.insert((n as u8, x, y)) {
                                                            run_sum = run_sum.wrapping_add(key_hash(2, n, x, y));
                                                            if run_keys.len() > RUN_KEYS {
                                                                return no_room(format!("run {run} has more than {RUN_KEYS} different keys that are not common"));
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    std::mem::swap(&mut prev, &mut cur);
                                    cur.iter_mut().for_each(Vec::clear);
                                    // Words follow each other when their positions are p, p+1 (3.7).
                                    if p != Some(a + 1) {
                                        prev.iter_mut().for_each(Vec::clear);
                                    }
                                }
                                at = p;
                            }
                            if !more {
                                break;
                            }
                            let w = words.token();
                            row_words.push(word_hash(w.text.as_bytes()));
                            if let Some(c) = self.common.get(w.text.as_bytes()) {
                                cur[0].push(*c);
                            }
                        }
                    }
                    for h in row_words.sorted().unwrap_or_default() {
                        word_sum = word_sum.wrapping_add(with_row(*h, i as u32));
                    }
                    for n in 2..=depth {
                        for num in row_keys[n].sorted().unwrap_or_default() {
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
