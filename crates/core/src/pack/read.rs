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
pub use super::format::{Frame, Row, Unpacked, NONE};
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
    /// None: the owner of the pack keeps the start text itself (`Pack::open_no_start`).
    start: Option<Vec<u8>>,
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
    /// The keys of the page: the one reading of `format.rs`.
    keys: Names<'a>,
    rows: Option<[&'a [u8]; 3]>,
    /// Of the runs of the key: how many were not read yet.
    left: u64,
    runs: u32,
    common: Option<u32>,
}
impl Walk<'_> {
    /// The key, in list 1: a word, UTF-8.
    pub fn word(&self) -> &[u8] {
        self.keys.word()
    }
    /// The key, in a list of longer keys: two numbers of common keys of the list before.
    pub fn pair(&self) -> (u32, u32) {
        self.keys.pair()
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

impl Pack {
    /// Opens a pack. `id`, `generation`: the file that the commit names; another one is refused.
    ///
    /// It reads the end of the file once (the tail and the footer), then the start text, the directory, the tables of
    /// pages and the popular blocks. No frame and no page of a list is read.
    pub fn open(src: Box<dyn Source>, id: u64, generation: u32) -> Res<Pack> {
        Pack::open_with(src, id, generation, true)
    }
    /// The same with no start text: nearly all bytes of an open pack are its start text, and only a frame needs it.
    /// Its frames are read with `frame_with`, and `read_start` gives the text.
    pub fn open_no_start(src: Box<dyn Source>, id: u64, generation: u32) -> Res<Pack> {
        Pack::open_with(src, id, generation, false)
    }
    fn open_with(src: Box<dyn Source>, id: u64, generation: u32, with_start: bool) -> Res<Pack> {
        let size = src.len()?;
        let from = size.saturating_sub((MAX_FOOTER + TAIL) as u64);
        let mut end = vec![0; (size - from) as usize];
        src.read(from, &mut end)?;
        let foot = Footer::read(size, |at, n| {
            let b = at.checked_sub(from).and_then(|a| end.get(a as usize..)?.get(..n));
            Ok(b.ok_or(Short)?.to_vec())
        })?;
        drop(end);
        // The parts, the start text, the directory, the tables: the one reading of `format.rs`, which the check before
        // a publish has too.
        let Opened { start, frames, first_row, main, words, levels, left_out, blocks } = opened(&foot, Some((id, generation)), with_start, &|at, n| {
            let mut z = vec![0; n];
            src.read(at, &mut z)?;
            Ok(z)
        })?;
        let (mut popular, mut block_rows) = (vec![], vec![]);
        if let Some(t) = &blocks {
            // The texts are kept as texts, the streams in one buffer: together at most the bytes of the part.
            block_rows.reserve_exact(t.len());
            super::format::popular(t, main.len(), |n, text, runs, mut s| {
                if popular.capacity() < n {
                    popular.reserve_exact(n);
                }
                let (at, l) = (block_rows.len() as u32, s.map(|s| s.len() as u32));
                let streams = [at..at + l[0], at + l[0]..at + l[0] + l[1], at + l[0] + l[1]..at + l[0] + l[1] + l[2]];
                s.iter().for_each(|s| block_rows.extend_from_slice(s));
                list(&first_row, &main, runs, &mut s, Streams::All, None, false, Sink::Check)?;
                if s.iter().any(|s| !s.is_empty()) {
                    return bad("a list of a pack has bytes too many");
                }
                popular.push(Popular { text: text.into(), runs: runs as u32, streams });
                Ok(())
            })?;
        }
        drop(blocks);
        Ok(Pack { src, foot, frames, first_row, main, start: with_start.then_some(start), words, levels, left_out, popular, block_rows })
    }

    pub fn footer(&self) -> &Footer {
        &self.foot
    }
    /// Bytes that the open pack holds, with the start text when it has it: then nearly all of it is that text.
    pub fn memory(&self) -> usize {
        let lists = self.words.memory() + self.levels.capacity() * size_of::<List>() + self.levels.iter().map(List::memory).sum::<usize>();
        let blocks = self.popular.capacity() * size_of::<Popular>() + self.popular.iter().map(|p| p.text.len()).sum::<usize>() + self.block_rows.capacity();
        size_of::<Pack>() + self.foot.parts.capacity() * size_of::<Piece>() + self.start.as_ref().map_or(0, Vec::capacity) + self.frames.capacity() * size_of::<Frame>() + (self.first_row.capacity() + self.main.capacity()) * 4 + lists + blocks
    }
    /// Every byte of the file against the checksum of its part (5.3, step 1), also of a part that no read looks at.
    pub fn whole(&self) -> Res<()> {
        whole(&self.foot, |at, to| Ok(self.src.read(at, to)?))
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
    /// The start text (3.3). Empty when this pack was opened with none.
    pub fn start(&self) -> &[u8] {
        self.start.as_deref().unwrap_or_default()
    }
    /// Reads the start text of the file.
    pub fn read_start(&self) -> Res<Vec<u8>> {
        start_text(&self.foot, &|at, n| self.bytes(at, n))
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
        let Some(start) = &self.start else { return bad("a frame was asked of a pack that was opened with no start text") };
        self.frame_with(start, i)
    }
    /// The same with the start text of the pack in the hands of the caller.
    pub fn frame_with(&self, start: &[u8], i: usize) -> Res<Unpacked> {
        let Some(x) = self.frames.get(i) else { return bad("a pack has no such frame") };
        let z = self.bytes(x.at, x.len as usize)?;
        let plain = unpack(&z, x.crc, x.plain as usize, start)?;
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
        let Some((table, p)) = self.table(list).and_then(|l| Some((l, l.pages.get(page)?))) else { return bad("a pack has no such page") };
        let names = self.block(&p.names)?;
        let start = || Walk { pack: self, list, keys: Names::new(table, page, list == 1, &names), rows: None, left: 0, runs: 0, common: None };
        let (mut w, mut wanted, mut last) = (start(), vec![], 0);
        // The first key of the table, the order of the keys, the first key of the next page and the number of common
        // keys are tested by `Names`, the last two when the walk comes to the end of the names.
        while self.next(&mut w)? {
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
        if last == wanted.len() && w.keys.done() {
            self.next(&mut w)?;
        }
        Ok(())
    }
    /// Goes to the next key of a page and says if there is one.
    fn next(&self, w: &mut Walk) -> Res<bool> {
        if w.left > 0 && w.rows.is_some() {
            w.read(None, Sink::Skip)?
        }
        if w.keys.done() && w.rows.is_some_and(|s| s.iter().any(|s| !s.is_empty())) {
            return bad("a page of a pack has bytes too many");
        }
        let Some((runs, common)) = w.keys.next(self.runs())? else { return Ok(false) };
        (w.left, w.runs, w.common) = (runs, runs as u32, common);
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
                    let (x, y) = w.pair();
                    // 3.7: a key is n words that follow each other, x the first n-1 and y the last n-1. So both are
                    // common keys of the list before, and the last n-2 words of x are the first n-2 of y. Only a read
                    // of the whole lists can see it.
                    key_parts(n, (x, y), commons.len(), &parts)?;
                    w.take(Some([&commons[x as usize], &commons[y as usize]]), &mut rows)?;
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

/// Reads the rows of one key, `n` runs (3.8). `within`: the rows that can have the key (None: every row of a run).
/// `only_runs`: the answer is every such row of each run of the key.
#[allow(clippy::too_many_arguments)]
fn list(first_row: &[u32], main: &[u32], n: u64, [a, b, c]: &mut [&[u8]; 3], streams: Streams, within: Option<[&Bits; 2]>, only_runs: bool, mut sink: Sink) -> Res<()> {
    let (mut next, mut can) = (0u64, vec![]);
    for _ in 0..n {
        let run = next_run(a, &mut next, main.len())?;
        let (r, m) = (first_row[run] as usize..first_row[run + 1] as usize, main[run] as usize);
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

