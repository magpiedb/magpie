//! Reads ONE pack file (format 1; `crates/core/docs/pack-design.md`, section 3).
//!
//! Every number of the file is tested before it is used: a wrong file is an error (`Fault::Wrong`), never a panic.
//! Memory: a number is tested against its limit of `format.rs` (3.10) before anything is reserved for it, and a list
//! that is read from a part is never reserved for more entries than the bytes of that part can hold. `Pack::memory`
//! says what an open pack holds; `tests/pack_read.rs` counts both with an allocator.
//!
//! Who finds which fault (3.11): `Pack::open` the tail, the footer, the start text, the directory, the tables of
//! pages and the popular blocks; `Pack::frame` a frame; `Pack::page` a page of a list. What is right in form and
//! wrong in fact (a list, a mark "common", a block, a mask, a time) no reader finds: that is the check before a
//! publish (5.3).
use super::format::*;
use std::io;
use std::ops::Range;

/// The bytes of a pack file: a file, a map, a bucket.
pub trait Source: Send + Sync {
    /// Bytes of the file.
    fn len(&self) -> io::Result<u64>;
    /// Fills `to` with the bytes from `at` on. Fewer bytes than asked for are an error.
    fn read(&self, at: u64, to: &mut [u8]) -> io::Result<()>;
}
impl Source for Vec<u8> {
    fn len(&self) -> io::Result<u64> {
        Ok(<[u8]>::len(self) as u64)
    }
    fn read(&self, at: u64, to: &mut [u8]) -> io::Result<()> {
        let from = usize::try_from(at).ok().and_then(|a| self.get(a..)?.get(..to.len()));
        to.copy_from_slice(from.ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "a read after the end of a pack file"))?);
        Ok(())
    }
}
impl Source for std::fs::File {
    fn len(&self) -> io::Result<u64> {
        Ok(self.metadata()?.len())
    }
    #[cfg(unix)]
    fn read(&self, at: u64, to: &mut [u8]) -> io::Result<()> {
        std::os::unix::fs::FileExt::read_exact_at(self, to, at)
    }
    #[cfg(windows)]
    fn read(&self, mut at: u64, mut to: &mut [u8]) -> io::Result<()> {
        while !to.is_empty() {
            match std::os::windows::fs::FileExt::seek_read(self, to, at) {
                Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "a read after the end of a pack file")),
                Ok(n) => (at, to) = (at + n as u64, &mut to[n..]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }    #[cfg(not(any(unix, windows)))]
    fn read(&self, _: u64, _: &mut [u8]) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "no read at a place of a file on this system"))
    }
}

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
struct Block {
    at: u64,
    len: u32,
    plain: u32,
    crc: u32,
}
/// A page of a list (3.6): the names of its keys, their rows (three streams, the lengths of the first two), and how
/// many common keys the pages before it have.
struct Page {
    names: Block,
    rows: Block,
    cuts: [u32; 2],
    commons: u32,
}
/// The table of one list: its pages, and the first key of each. For list 1 the first words stand one after the other
/// in `words`, and `ends` has the end of each; for a longer list `pairs` has them.
#[derive(Default)]
struct List {
    pages: Vec<Page>,
    words: Vec<u8>,
    ends: Vec<u32>,
    pairs: Vec<(u32, u32)>,
}
impl List {
    fn word(&self, i: usize) -> &[u8] {
        &self.words[if i == 0 { 0 } else { self.ends[i - 1] as usize }..self.ends[i] as usize]
    }
    fn memory(&self) -> usize {
        self.pages.capacity() * size_of::<Page>() + self.words.capacity() + self.ends.capacity() * 4 + self.pairs.capacity() * 8
    }
}
/// A popular block (3.9): its text, and the place of its three streams in `Pack::block_rows`.
struct Popular {
    text: Box<str>,
    runs: u32,
    streams: [Range<u32>; 3],
}

/// An open pack file.
pub struct Pack {
    src: Box<dyn Source>,
    foot: Footer,
    frames: Vec<Frame>,
    /// First row of each run, and one more: the rows of the pack.
    first_row: Vec<u32>,
    /// For each run where its main tree starts in it.
    main: Vec<u32>,
    start: Vec<u8>,
    words: List,
    /// List 2, 3, ..
    levels: Vec<List>,
    /// The file has lists of longer keys of a kind that this build does not know: they are left out (3.6).
    left_out: bool,
    popular: Vec<Popular>,
    block_rows: Vec<u8>,
}

/// Where a walk over the keys of a page stands (`Pack::page`).
pub struct Walk<'a> {
    pack: &'a Pack,
    /// The list: 1 = words.
    list: usize,
    /// A key was read.
    any: bool,
    names: &'a [u8],
    rows: Option<[&'a [u8]; 3]>,
    /// Of the runs of the key: how many were not read yet.
    left: u64,
    runs: u32,
    next_common: u32,
    common: Option<u32>,
    word: Vec<u8>,
    pair: (u32, u32),
}
impl Walk<'_> {
    /// The key, in list 1: a word, UTF-8.
    pub fn word(&self) -> &[u8] {
        &self.word
    }
    /// The key, in a list of longer keys: two numbers of common keys of the list before.
    pub fn pair(&self) -> (u32, u32) {
        self.pair
    }
    /// The number of the key among the common keys of its list, when it is common.
    pub fn common(&self) -> Option<u32> {
        self.common
    }
    /// How many runs have the key.
    pub fn runs(&self) -> u32 {
        self.runs
    }
    /// Does the list say which rows have the key? Every word, and a common longer key. Of another longer key it
    /// says only the runs (3.8).
    pub fn exact(&self) -> bool {
        self.list == 1 || self.common.is_some()
    }
    /// Adds the rows of the key to `rows`, once for a key. Only inside the second closure of `Pack::page`.
    ///
    /// A word: `within` is None, and the rows are the ones that have it. A longer key (x, y): `within` is the rows of
    /// x and the rows of y, as the list before gave them; the rows are the ones that have the key when it is common,
    /// and else the rows of its runs that have x and y: each MAY have the key, its text must be looked at. A longer
    /// key with `within` None: every row of its runs, which also may have it.
    pub fn take(&mut self, within: Option<[&Bits; 2]>, rows: &mut Bits) -> Res<()> {
        let words = self.pack.rows().div_ceil(64);
        if rows.0.len() < words || within.is_some_and(|w| w.iter().any(|b| b.0.len() < words)) {
            return bad("a set of rows is too small for this pack");
        }
        if self.list == 1 && within.is_some() {
            return bad("a word has no parts");
        }
        self.read(within, Sink::Rows(rows))
    }
    fn read(&mut self, within: Option<[&Bits; 2]>, sink: Sink) -> Res<()> {
        let n = std::mem::take(&mut self.left);
        let Some(s) = self.rows.as_mut() else { return bad("the rows of a key are read only when it was asked for") };
        // A longer key that is not common has RUNS alone; and with no sets of its parts only the runs can be told.
        let only_runs = self.list > 1 && (self.common.is_none() || (within.is_none() && !matches!(sink, Sink::Skip)));
        let streams = if self.list > 1 && self.common.is_none() { Streams::Runs } else { Streams::All };
        self.pack.list(n, s, streams, within, only_runs, sink)
    }
}
/// What a read of the rows of a key does with them.
enum Sink<'a> {
    /// Goes past them: only the form of the numbers is tested.
    Skip,
    /// Tests that each run and each row is there.
    Check,
    Rows(&'a mut Bits),
}
/// Which streams a key has.
#[derive(Clone, Copy, PartialEq)]
enum Streams {
    Runs,
    All,
}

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
    pub fn rows(&self) -> Range<usize> {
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

impl Pack {
    /// Opens a pack. `id`, `generation`: the file that the commit names; another one is refused.
    ///
    /// It reads the end of the file once (the tail and the footer), then the start text, the directory, the tables of
    /// pages and the popular blocks. No frame and no page of a list is read.
    pub fn open(src: Box<dyn Source>, id: u64, generation: u32) -> Res<Pack> {
        let size = src.len()?;
        let from = size.saturating_sub((MAX_FOOTER + TAIL) as u64);
        let mut end = vec![0; (size - from) as usize];
        src.read(from, &mut end)?;
        let foot = Footer::read(size, |at, n| {
            let b = at.checked_sub(from).and_then(|a| end.get(a as usize..)?.get(..n));
            Ok(b.ok_or(Short)?.to_vec())
        })?;
        drop(end);
        if !SCHEMAS.contains(&foot.schema) {
            return bad(format!("a pack of a store with schema {}, and this build reads {SCHEMAS:?}", foot.schema));
        }
        if (foot.id, foot.generation) != (id, generation) {
            return bad(format!("this file is pack {} generation {}, not pack {id} generation {generation}", foot.id, foot.generation));
        }
        // 3.2: parts 1 to 6 are always there; 7, 8 and 9 come together or not at all; a part that is not one packed
        // block says 0 plain bytes.
        for kind in FRAMES..=WORD_ROWS {
            known(&foot, kind)?;
        }
        let keys = [KEY_PAGES, KEY_NAMES, KEY_ROWS].map(|k| foot.part(k).is_some());
        if keys != [keys[0]; 3] {
            return bad("the parts of the longer keys of a pack are not all there");
        }
        if let Some(p) = [FRAMES, WORD_NAMES, WORD_ROWS, KEY_NAMES, KEY_ROWS].iter().filter_map(|k| foot.part(*k)).find(|p| p.plain != 0) {
            return bad(format!("part {} of a pack is not one packed block, and says plain bytes", p.kind));
        }

        let start = load(&*src, &foot, START, MAX_START)?;
        if start.starts_with(&TRAINED) {
            return bad("the start text of a pack begins as a dictionary of zstd");
        }
        let (frames, first_row, main) = directory(&load(&*src, &foot, DIRECTORY, MAX_TABLE)?, &foot)?;

        let t = load(&*src, &foot, WORD_PAGES, MAX_TABLE)?;
        let (mut b, mut at) = (t.as_slice(), [0, 0]);
        let parts = [known(&foot, WORD_NAMES)?, known(&foot, WORD_ROWS)?];
        let words = table(&mut b, parts, &mut at, true)?;
        if !b.is_empty() || at != [parts[0].len, parts[1].len] {
            return bad("the pages of a pack do not fill their part");
        }
        drop(t);
        let (mut levels, mut left_out) = (vec![], false);
        if keys[0] {
            let t = load(&*src, &foot, KEY_PAGES, MAX_TABLE)?;
            let (mut b, mut at) = (t.as_slice(), [0, 0]);
            let (n, kind) = (vget(&mut b)?, vget(&mut b)?);
            // Lists of another kind are left out, as a part that is not known: the answers are right without them.
            // Nothing else of them is read, also not how many they are: a later kind can have its own limit.
            if kind == KEY_KIND {
                if n > MAX_LISTS as u64 {
                    return bad(format!("a pack has {n} lists, over the limit of {MAX_LISTS}"));
                }
                let parts = [known(&foot, KEY_NAMES)?, known(&foot, KEY_ROWS)?];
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
        let (mut popular, mut block_rows) = (vec![], vec![]);
        if foot.part(BLOCKS).is_some() {
            let t = load(&*src, &foot, BLOCKS, MAX_TABLE)?;
            let mut b = t.as_slice();
            let n = upto(&mut b, MAX_BLOCKS, "popular blocks")?;
            // The texts are kept as texts, the streams in one buffer: together at most the bytes of the part.
            popular.reserve_exact(n);
            block_rows.reserve_exact(b.len());
            for _ in 0..n {
                let len = upto(&mut b, MAX_TABLE, "bytes in a block")?;
                let Ok(text) = std::str::from_utf8(cut(&mut b, len)?) else { return bad("a popular block of a pack is not UTF-8") };
                if !text.bytes().last().is_some_and(plain) {
                    return bad("a popular block of a pack ends inside a word");
                }
                let runs = upto(&mut b, main.len(), "runs of a block")?;
                let l = [upto(&mut b, MAX_TABLE, "bytes of rows")?, upto(&mut b, MAX_TABLE, "bytes of rows")?, upto(&mut b, MAX_TABLE, "bytes of rows")?];
                let mut s = [cut(&mut b, l[0])?, cut(&mut b, l[1])?, cut(&mut b, l[2])?];
                let at = block_rows.len() as u32;
                let streams = [at..at + l[0] as u32, at + l[0] as u32..at + (l[0] + l[1]) as u32, at + (l[0] + l[1]) as u32..at + (l[0] + l[1] + l[2]) as u32];
                s.iter().for_each(|s| block_rows.extend_from_slice(s));
                list(&first_row, &main, runs as u64, &mut s, Streams::All, None, false, Sink::Check)?;
                if s.iter().any(|s| !s.is_empty()) {
                    return bad("a list of a pack has bytes too many");
                }
                popular.push(Popular { text: text.into(), runs: runs as u32, streams });
            }
            if !b.is_empty() {
                return bad("the popular blocks of a pack have bytes too many");
            }
        }
        Ok(Pack { src, foot, frames, first_row, main, start, words, levels, left_out, popular, block_rows })
    }

    pub fn footer(&self) -> &Footer {
        &self.foot
    }
    /// Bytes that the open pack holds, nearly all of it the start text.
    pub fn memory(&self) -> usize {
        let lists = self.words.memory() + self.levels.capacity() * size_of::<List>() + self.levels.iter().map(List::memory).sum::<usize>();
        let blocks = self.popular.capacity() * size_of::<Popular>() + self.popular.iter().map(|p| p.text.len()).sum::<usize>() + self.block_rows.capacity();
        size_of::<Pack>() + self.foot.parts.capacity() * size_of::<Piece>() + self.start.capacity() + self.frames.capacity() * size_of::<Frame>() + (self.first_row.capacity() + self.main.capacity()) * 4 + lists + blocks
    }
    /// Every byte of the file against the checksum of its part (5.3, step 1), also of a part that no read looks at.
    pub fn whole(&self) -> Res<()> {
        let mut b = vec![0; 64 << 10];
        for p in &self.foot.parts {
            let (mut crc, mut at) = (crc32fast::Hasher::new(), 0);
            while at < p.len {
                let n = b.len().min((p.len - at) as usize);
                self.src.read(p.at + at, &mut b[..n])?;
                crc.update(&b[..n]);
                at += n as u64;
            }
            if crc.finalize() != p.crc {
                return bad(format!("part {} of a pack is damaged", p.kind));
            }
        }
        Ok(())
    }
    pub fn rows(&self) -> usize {
        self.foot.rows as usize
    }
    pub fn runs(&self) -> usize {
        self.main.len()
    }
    pub fn frames(&self) -> &[Frame] {
        &self.frames
    }
    /// The start text (3.3).
    pub fn start(&self) -> &[u8] {
        &self.start
    }
    // The reads below take a number of a run, a frame, a page or a block that the pack has (`runs`, `frames`,
    // `pages`, `blocks`). Another number is a fault of the caller, and a panic.
    /// The rows of a run.
    pub fn run_rows(&self, run: usize) -> Range<usize> {
        self.first_row[run] as usize..self.first_row[run + 1] as usize
    }
    /// The row of a run at which its main tree starts (3.5).
    pub fn main_row(&self, run: usize) -> usize {
        (self.first_row[run] + self.main[run]) as usize
    }
    pub fn run_of(&self, row: usize) -> Option<usize> {
        (row < self.rows()).then(|| self.first_row.partition_point(|f| *f as usize <= row) - 1)
    }
    pub fn frame_rows(&self, i: usize) -> Range<usize> {
        let f = &self.frames[i];
        f.first_row as usize..self.first_row[(f.first_run + f.runs) as usize] as usize
    }
    pub fn frame_of(&self, row: usize) -> Option<usize> {
        (row < self.rows()).then(|| self.frames.partition_point(|f| f.first_row as usize <= row) - 1)
    }

    /// The most bytes that `frame(i)` holds at once: the packed bytes and the plain bytes of the frame, and 24 bytes
    /// for each row. Known before a byte of the frame is read, so a caller can reserve first. zstd's own context is
    /// not in it (about 100 KB, in the C heap).
    pub fn frame_memory(&self, i: usize) -> usize {
        let f = &self.frames[i];
        f.len as usize + f.plain as usize + self.frame_rows(i).len() * size_of::<Row>()
    }
    /// The texts of frame `i`. What it holds at most: `frame_memory`.
    pub fn frame(&self, i: usize) -> Res<Unpacked> {
        let Some(x) = self.frames.get(i) else { return bad("a pack has no such frame") };
        let z = self.bytes(x.at, x.len as usize)?;
        let plain = unpack(&z, x.crc, x.plain as usize, &self.start)?;
        drop(z);
        let runs = (x.first_run..x.first_run + x.runs).map(|r| (self.first_row[r as usize + 1] - self.first_row[r as usize], self.main[r as usize]));
        parse(plain, x.first_row as usize, self.frame_rows(i).len(), runs)
    }
    fn bytes(&self, at: u64, n: usize) -> Res<Vec<u8>> {
        let mut z = vec![0; n];
        self.src.read(at, &mut z)?;
        Ok(z)
    }
    fn block(&self, b: &Block) -> Res<Vec<u8>> {
        unpack(&self.bytes(b.at, b.len as usize)?, b.crc, b.plain as usize, &[])
    }

    // ---- the lists ----

    /// How many lists the reader has: 1 (the words) and the lists of longer keys, 2, 3, ..
    pub fn lists(&self) -> usize {
        self.levels.len() + 1
    }
    /// The file has lists of longer keys of a kind that this build does not know. They are left out: `lists` is 1.
    pub fn lists_left_out(&self) -> bool {
        self.left_out
    }
    fn table(&self, list: usize) -> Option<&List> {
        if list == 1 { Some(&self.words) } else { self.levels.get(list.checked_sub(2)?) }
    }
    /// The pages of a list. A list that is not there has none.
    pub fn pages(&self, list: usize) -> usize {
        self.table(list).map_or(0, |l| l.pages.len())
    }
    /// The first word of a page of list 1, as the table says it.
    pub fn first_word(&self, page: usize) -> &[u8] {
        self.words.word(page)
    }
    /// The first key of a page of a list of longer keys, as the table says it.
    pub fn first_pair(&self, list: usize, page: usize) -> (u32, u32) {
        self.levels[list - 2].pairs[page]
    }
    /// The page of list 1 that can have the word. None: the word is before the first word of the list.
    pub fn page_of_word(&self, word: &[u8]) -> Option<usize> {
        let (mut lo, mut hi) = (0, self.words.pages.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.words.word(mid) <= word { lo = mid + 1 } else { hi = mid }
        }
        lo.checked_sub(1)
    }

    /// The most bytes that `page(list, page, ..)` holds at once: the names packed and plain, the rows packed and
    /// plain, a byte for each key, a word, and the rows of one run that can have a key. Known before a byte of the
    /// page is read. None: no such page.
    pub fn page_memory(&self, list: usize, page: usize) -> Option<usize> {
        let p = self.table(list)?.pages.get(page)?;
        Some(p.names.len as usize + 2 * p.names.plain as usize + p.rows.len as usize + p.rows.plain as usize + 2 * MAX_WORD + 16 * MAX_RUN_ROWS)
    }
    /// Goes twice over the keys of page `page` of list `list` (3.7, 3.8). `want` looks at each key: Some(true): `f`
    /// gets it, and can take its rows (`Walk::take`); None: no later key is wanted. With no wanted key the rows of
    /// the page are not read.
    ///
    /// The page is held unpacked: its names and its rows, each at most `MAX_PAGE` bytes and its packed bytes, and one
    /// byte for each key. What is found (3.11): the checksums and lengths, the order of the keys, the first key of
    /// the table, the first key of the next page and the number of common keys when the walk came to the end of the
    /// names; streams of rows that are too short or too long when every key was wanted, else up to the last wanted
    /// key.
    pub fn page(&self, list: usize, page: usize, mut want: impl FnMut(&Walk) -> Option<bool>, mut f: impl FnMut(&mut Walk) -> Res<()>) -> Res<()> {
        let Some(p) = self.table(list).and_then(|l| l.pages.get(page)) else { return bad("a pack has no such page") };
        let table = self.table(list).expect("the list of the page");
        // How the key of the walk stands to the first key of page `i` as the table has it (None: there is no such page).
        let to_first = |w: &Walk, i: usize| if list == 1 { (i < table.pages.len()).then(|| w.word.as_slice().cmp(table.word(i))) } else { table.pairs.get(i).map(|f| w.pair.cmp(f)) };
        let names = self.block(&p.names)?;
        let start = || Walk { pack: self, list, any: false, names: &names, rows: None, left: 0, runs: 0, next_common: p.commons, common: None, word: vec![], pair: (0, 0) };
        let (mut w, mut wanted, mut last) = (start(), vec![], 0);
        loop {
            if !self.next(&mut w)? {
                if table.pages.get(page + 1).is_some_and(|n| n.commons != w.next_common) {
                    return bad("a page of a pack has another number of common keys");
                }
                if !w.any || to_first(&w, page + 1).is_some_and(|o| o.is_ge()) {
                    return bad("a page of a pack has a key of the next page, or none");
                }
                break;
            }
            if wanted.is_empty() && to_first(&w, page) != Some(std::cmp::Ordering::Equal) {
                return bad("a page of a pack does not start with the key that its table names");
            }
            let Some(yes) = want(&w) else { break };
            wanted.push(yes);
            if yes {
                last = wanted.len()
            }
        }
        if last == 0 {
            return Ok(());
        }
        let rows = self.block(&p.rows)?;
        let (a, b) = rows.split_at(p.cuts[0] as usize);
        let (b, c) = b.split_at(p.cuts[1] as usize);
        w = Walk { rows: Some([a, b, c]), ..start() };
        for yes in &wanted[..last] {
            self.next(&mut w)?;
            if *yes {
                f(&mut w)?
            }
        }
        // A page that was asked for every key must end here.
        if last == wanted.len() && w.names.is_empty() {
            self.next(&mut w)?;
        }
        Ok(())
    }
    /// Goes to the next key of a page and says if there is one.
    fn next(&self, w: &mut Walk) -> Res<bool> {
        if w.left > 0 && w.rows.is_some() {
            w.read(None, Sink::Skip)?
        }
        if w.names.is_empty() {
            if w.rows.is_some_and(|s| s.iter().any(|s| !s.is_empty())) {
                return bad("a page of a pack has bytes too many");
            }
            return Ok(false);
        }
        if w.list == 1 {
            let (same, n) = (vget(&mut w.names)?, upto(&mut w.names, MAX_WORD, "bytes in a word")?);
            if same > w.word.len() as u64 || same as usize + n > MAX_WORD {
                return bad("a word of a pack has a wrong length");
            }
            let (old, new) = (&w.word[same as usize..], cut(&mut w.names, n)?);
            // With an empty word before the first one this also says that no word is empty.
            if new <= old {
                return bad("the words of a pack are not in order");
            }
            // Else the word is UTF-8 as the one before it is.
            let look = !new.is_ascii() || old.first().is_some_and(|c| c & 0xC0 == 0x80);
            w.word.truncate(same as usize);
            w.word.extend_from_slice(new);
            if look && std::str::from_utf8(&w.word).is_err() {
                return bad("a word of a pack is not UTF-8");
            }
        } else {
            let (d, e) = (small(vget(&mut w.names)?)?, small(vget(&mut w.names)?)?);
            if w.any && (d, e) == (0, 0) {
                return bad("the keys of a pack are not in order");
            }
            w.pair = (w.pair.0.checked_add(d).ok_or(Short)?, if d == 0 { w.pair.1.checked_add(e).ok_or(Short)? } else { e });
        }
        w.any = true;
        let x = vget(&mut w.names)?;
        w.common = (x & 1 == 1).then_some(w.next_common);
        w.next_common = w.next_common.checked_add((x & 1) as u32).ok_or(Short)?;
        w.left = x >> 1;
        if w.left > self.runs() as u64 {
            return bad("a list of a pack has more runs than the pack");
        }
        w.runs = w.left as u32;
        Ok(true)
    }
    fn list(&self, n: u64, s: &mut [&[u8]; 3], streams: Streams, within: Option<[&Bits; 2]>, only_runs: bool, sink: Sink) -> Res<()> {
        list(&self.first_row, &self.main, n, s, streams, within, only_runs, sink)
    }

    /// One whole word: adds its rows to `rows`, and gives its number when it is common. None: no row has the word.
    pub fn word(&self, word: &[u8], rows: &mut Bits) -> Res<Option<Option<u32>>> {
        let (Some(page), mut found) = (self.page_of_word(word), None) else { return Ok(None) };
        self.page(1, page, |w| (w.word() <= word).then(|| w.word() == word), |w| {
            found = Some(w.common());
            w.take(None, rows)
        })?;
        Ok(found)
    }
    /// All lists whole, for a check and for tests: `word(word, its rows, its number when it is common)`, then
    /// `key(list, key, its rows, are they exact, its number when it is common)`. The rows of a longer key that is not
    /// common are the rows of its runs that have both parts. It holds one set of rows for each common key of a list:
    /// no bound but the size of the lists.
    pub fn all_lists(&self, mut word: impl FnMut(&[u8], &Bits, Option<u32>), mut key: impl FnMut(usize, (u32, u32), &Bits, bool, Option<u32>)) -> Res<()> {
        let mut commons: Vec<Bits> = vec![];
        for i in 0..self.pages(1) {
            self.page(1, i, |_| Some(true), |w| {
                let mut rows = Bits::new(self.rows());
                w.take(None, &mut rows)?;
                word(w.word(), &rows, w.common());
                if w.common().is_some() {
                    commons.push(rows)
                }
                Ok(())
            })?;
        }
        // The two parts of each common key of the list before: 8 bytes a key.
        let mut parts: Vec<(u32, u32)> = vec![];
        for n in 2..=self.lists() {
            let (mut next, mut next_parts) = (vec![], vec![]);
            for i in 0..self.pages(n) {
                self.page(n, i, |_| Some(true), |w| {
                    let mut rows = Bits::new(self.rows());
                    let of = |x: u32| commons.get(x as usize).ok_or_else(|| Fault::Wrong("a key of a pack has a part that is not common".into()));
                    let (x, y) = w.pair();
                    // 3.7: a key is n words that follow each other, x the first n-1 and y the last n-1. So the last
                    // n-2 words of x are the first n-2 of y. Only a read of the whole lists can see it.
                    if n > 2 && parts.get(x as usize).map(|p| p.1) != parts.get(y as usize).map(|p| p.0) {
                        return bad(format!("a key of list {n} of a pack has two parts that do not follow each other"));
                    }
                    w.take(Some([of(x)?, of(y)?]), &mut rows)?;
                    key(n, w.pair(), &rows, w.exact(), w.common());
                    if w.common().is_some() {
                        next.push(rows);
                        next_parts.push((x, y))
                    }
                    Ok(())
                })?;
            }
            (commons, parts) = (next, next_parts);
        }
        Ok(())
    }

    // ---- the popular blocks (3.9) ----

    pub fn blocks(&self) -> usize {
        self.popular.len()
    }
    /// The text of a popular block: it ends with a plain sign.
    pub fn block_text(&self, i: usize) -> &str {
        &self.popular[i].text
    }
    /// Adds the rows of a popular block: in each the input has the text at its start or right after a plain sign.
    pub fn block_rows(&self, i: usize, rows: &mut Bits) -> Res<()> {
        if rows.0.len() < self.rows().div_ceil(64) {
            return bad("a set of rows is too small for this pack");
        }
        let p = &self.popular[i];
        let mut s = p.streams.clone().map(|r| &self.block_rows[r.start as usize..r.end as usize]);
        self.list(p.runs as u64, &mut s, Streams::All, None, false, Sink::Rows(rows))
    }
}

fn small(n: u64) -> Res<u32> {
    u32::try_from(n).or_else(|_| bad("a key of a pack has a number that is too large"))
}
fn known(foot: &Footer, kind: u16) -> Res<&Piece> {
    match foot.part(kind) {
        Some(p) => Ok(p),
        None => bad(format!("a pack has no part of kind {kind}")),
    }
}
/// A part that is one packed block.
fn load(src: &dyn Source, foot: &Footer, kind: u16, most: usize) -> Res<Vec<u8>> {
    let p = known(foot, kind)?;
    if p.plain > most as u64 {
        return bad(format!("part {kind} of a pack has {} bytes, over the limit of {most}", p.plain));
    }
    if p.len > packed_bound(p.plain as usize) as u64 {
        return bad(format!("part {kind} of a pack has more packed bytes than {} plain bytes can have", p.plain));
    }
    let mut z = vec![0; p.len as usize];
    src.read(p.at, &mut z)?;
    unpack(&z, p.crc, p.plain as usize, &[])
}
/// Unpacks a packed block (3.1): exactly one zstd frame (zstd itself would read several, one after the other, and
/// would pass over a skippable one), with no dictionary id in its header. `start`: the start text of a frame of
/// texts, as raw content, never as a dictionary that zstd made; empty: none.
///
/// `plain` was tested against its limit by the caller. A frame that says another content size is refused before
/// the plain bytes are reserved; zstd never writes more than the bytes that are reserved.
fn unpack(z: &[u8], crc: u32, plain: usize, start: &[u8]) -> Res<Vec<u8>> {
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

/// The directory (3.4): the frames, the first row of each run and one more, the main tree of each run.
fn directory(dir: &[u8], foot: &Footer) -> Res<(Vec<Frame>, Vec<u32>, Vec<u32>)> {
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
fn table(b: &mut &[u8], parts: [&Piece; 2], at: &mut [u64; 2], words: bool) -> Res<List> {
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

/// Reads the rows of one key, `n` runs (3.8). `within`: the rows that can have the key (None: every row of a run).
/// `only_runs`: the answer is every such row of each run of the key.
#[allow(clippy::too_many_arguments)]
fn list(first_row: &[u32], main: &[u32], n: u64, [a, b, c]: &mut [&[u8]; 3], streams: Streams, within: Option<[&Bits; 2]>, only_runs: bool, mut sink: Sink) -> Res<()> {
    let (mut run, mut can) = (0usize, vec![]);
    for _ in 0..n {
        run = run.saturating_add(usize::try_from(vget(a)?).unwrap_or(usize::MAX));
        if run >= main.len() {
            return bad("a list of a pack names a run that is not there");
        }
        let (r, m) = (first_row[run] as usize..first_row[run + 1] as usize, main[run] as usize);
        run += 1;
        let e = if streams == Streams::All { vget(b)? } else { 0 };
        if only_runs {
            // The numbers of the rows are passed over, when the key has them.
            if streams == Streams::All {
                decode(e, c, None, |_, _| ())?
            }
            if let Sink::Rows(rows) = &mut sink {
                match within {
                    Some([x, y]) => rows.or_both(x, y, r.start, r.end),
                    None => rows.fill(r.start, r.end),
                }
            }
            continue;
        }
        let rows = match &mut sink {
            Sink::Skip => {
                decode(e, c, None, |_, _| ())?;
                continue;
            }
            Sink::Check => None,
            Sink::Rows(rows) => Some(rows),
        };
        let Some([x, y]) = within else {
            match rows {
                Some(rows) => decode(e, c, Some((r.len(), m)), |a, b| rows.fill(r.start + a, r.start + b))?,
                None => decode(e, c, Some((r.len(), m)), |_, _| ())?,
            }
            continue;
        };
        let Some(rows) = rows else { return bad("the rows of a key are not asked for") };
        if e == 0 {
            // "All rows that can have the key", and no row of the run has both parts: RUNS names a run that has not
            // the key (3.8). The check before a publish refuses the same file (`check.rs`).
            if !x.iter(r.start, r.end).any(|i| y.has(i)) {
                return bad("a list of a pack names a run for a key and no row of it");
            }
            rows.or_both(x, y, r.start, r.end);
            continue;
        }
        can.clear();
        can.extend(x.iter(r.start, r.end).filter(|i| y.has(*i)));
        let m = can.partition_point(|i| *i < r.start + m);
        decode(e, c, Some((can.len(), m)), |a, b| can[a..b].iter().for_each(|i| rows.set(*i)))?;
    }
    Ok(())
}

/// The plain bytes of a frame (3.5) become its rows. `runs`: how many rows each run has, and the first row of its
/// main tree, as the directory says; `n`: the rows of them all.
fn parse(plain: Vec<u8>, first_row: usize, n: usize, runs: impl Iterator<Item = (u32, u32)>) -> Res<Unpacked> {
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
