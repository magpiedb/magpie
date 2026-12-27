//! Reads a pack file. Every number of the file is tested before it is used: a wrong file is an error, never a panic and
//! never more memory than the limits of `format.rs`.
use crate::format::*;
use crate::util::*;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub struct Frame { pub at: u64, pub len: u32, pub plain: u32, pub crc: u32, pub first_run: u32, pub runs: u32, pub first_row: u32, pub earliest: i64, pub latest: i64 }
/// A packed block: its place in the file, its bytes there, its plain bytes, its checksum.
#[derive(Clone, Copy)]
struct Block { at: u64, len: u32, plain: u32, crc: u32 }
/// A page of a list: the names of its keys, their rows (three streams, the lengths of the first two), and how many
/// common keys the pages before it have, and those before the next page (None: it is the last).
struct Page { names: Block, rows: Block, cuts: [u32; 2], commons: u32, end: Option<u32> }

#[derive(Default)]
pub struct Counts { pub bytes: AtomicU64, pub reads: AtomicU64, pub frames: AtomicU64, pub rows: AtomicU64, pub scanned: AtomicU64 }
impl Counts {
    pub fn take(&self) -> [u64; 5] { [&self.bytes, &self.reads, &self.frames, &self.rows, &self.scanned].map(|c| c.swap(0, Relaxed)) }
}

pub struct Pack {
    f: File,
    pub foot: Footer,
    pub frames: Vec<Frame>,
    /// First row of each run, and one more: the rows of the pack.
    pub first_row: Vec<u32>,
    /// For each run where its main tree starts in it.
    main: Vec<u32>,
    words: Vec<Page>,
    word_firsts: Vec<Vec<u8>>,
    /// List 2, 3, ..: the pages, and the first key of each.
    levels: Vec<(Vec<Page>, Vec<(u32, u32)>)>,
    /// The lists of longer keys say which rows have a common key, and of every other key only which runs. Else always
    /// only the runs, and one number for the whole pack.
    pub with_rows: bool,
    start: zstd::dict::DecoderDictionary<'static>,
    start_bytes: usize,
    pub counts: Counts,
    /// How many sets of rows a thread holds in one lookup (`MAX_SETS`).
    pub sets: usize,
    /// A text (its special characters first) and the rows whose input has it.
    pub popular: Vec<(u8, String, Bits)>,
}
/// The rows of a common key: its number, its rows.
pub struct Known { pub num: u32, pub rows: Bits }
/// The keys of a list that were asked for: the rows that can have one of them, the rows that have one for sure, the rows
/// of those that are not common, and each common one alone, by number.
pub struct Like { pub all: Bits, pub sure: Bits, pub rare: Bits, pub commons: Vec<Known> }
/// The same from a list with no rows: every row of the runs that have one, how many keys, the sum of their rows in the
/// pack, and the number of the last one that is common.
pub struct Runs { pub rows: Bits, pub keys: usize, pub number: u64, pub common: Option<u32> }

/// Goes over the keys of a page.
struct Walk<'a> { /// the keys are words
    words: bool, /// a key was read
    any: bool, names: &'a [u8], rows: Option<[&'a [u8]; 3]>, /// of the runs of the key: how many were not read yet
    left: u64, next_common: u32, /// the number of the key when it is common
    common: Option<u32>, word: Vec<u8>, key: (u32, u32), number: u64 }

thread_local!(static ROOM: std::cell::RefCell<(Vec<u8>, Vec<u8>)> = Default::default());

impl Pack {
    /// `id`, `generation`: the file that the commit names.
    pub fn open(path: &str, id: u64, generation: u32) -> Res<Pack> {
        let f = File::open(path)?;
        let foot = Footer::read(f.metadata()?.len(), |at, n| { let mut b = vec![0; n]; f.read_exact_at(&mut b, at)?; Ok(b) })?;
        if !SCHEMAS.contains(&foot.schema) { return bad(format!("a pack of a store with schema {}, and this program reads {SCHEMAS:?}", foot.schema)) }
        if (foot.id, foot.generation) != (id, generation) { return bad(format!("this file is pack {} generation {}, not pack {id} generation {generation}", foot.id, foot.generation)) }
        let part = |kind| known(&foot, kind);
        let start = load(&f, &foot, START, MAX_START)?;
        if start.starts_with(&TRAINED) { return bad("the start text of a pack begins as a dictionary of zstd") }
        let prepared = zstd::dict::DecoderDictionary::try_copy(&start)?;
        let dir = load(&f, &foot, DIRECTORY, MAX_TABLE)?;
        let mut b = dir.as_slice();
        let (text, mut at, mut run, mut time, mut frames) = (part(FRAMES)?, 0u64, 0u32, 0i64, vec![]);
        for _ in 0..foot.frames {
            let (len, plain, runs) = (vget(&mut b)?, upto(&mut b, MAX_FRAME, "bytes in a frame")?, upto(&mut b, MAX_FRAME_RUNS, "runs in a frame")? as u32);
            let earliest = time.wrapping_add(zag(vget(&mut b)?));
            let latest = earliest.wrapping_add(vget(&mut b)? as i64);
            let crc = get32(&mut b)?;
            if runs == 0 || latest < earliest || len > packed_bound(plain) as u64 { return bad("a frame of a pack has wrong numbers") }
            time = earliest;
            frames.push(Frame { at: text.at + at, len: len as u32, plain: plain as u32, crc, first_run: run, runs, first_row: 0, earliest, latest });
            (at, run) = (at + len, run + runs);
        }
        if at != text.len || run != foot.runs { return bad("the frames of a pack do not fit its footer") }
        let (mut first_row, mut main) = (vec![0u32], vec![]);
        for _ in 0..run {
            let n = upto(&mut b, MAX_RUN_ROWS, "rows in a run")? as u32;
            let m = vget(&mut b)?;
            if m >= n as u64 { return bad("a run of a pack has wrong numbers") }
            main.push(m as u32);
            first_row.push(first_row[first_row.len() - 1].checked_add(n).ok_or(Short)?);
        }
        if first_row[run as usize] != foot.rows || !b.is_empty() { return bad("the directory of a pack does not fit its footer") }
        for f in &mut frames { f.first_row = first_row[f.first_run as usize] }

        let t = load(&f, &foot, WORD_PAGES, MAX_TABLE)?;
        let (mut b, mut at) = (t.as_slice(), [0, 0]);
        let (words, word_firsts) = pages(&mut b, [part(WORD_NAMES)?, part(WORD_ROWS)?], &mut at, |b| { let same = vget(b)?; let n = upto(b, MAX_WORD, "bytes in a word")?; if same != 0 { return bad("the first word of a page has no start") } Ok(cut(b, n)?.to_vec()) })?;
        if !b.is_empty() || at != [part(WORD_NAMES)?.len, part(WORD_ROWS)?.len] { return bad("the pages of a pack do not fill their part") }
        let (mut levels, mut with_rows) = (vec![], false);
        if foot.part(KEY_PAGES).is_some() {
            let t = load(&f, &foot, KEY_PAGES, MAX_TABLE)?;
            let (mut b, mut at) = (t.as_slice(), [0, 0]);
            let n = upto(&mut b, MAX_LISTS, "lists")?;
            // Lists of another kind are left out, as a part that is not known: the answers are right without them.
            let kind = vget(&mut b)?;
            with_rows = kind == 1;
            for _ in 0..if kind > 1 { 0 } else { n } { levels.push(pages(&mut b, [part(KEY_NAMES)?, part(KEY_ROWS)?], &mut at, |b| Ok((u32::try_from(vget(b)?)?, u32::try_from(vget(b)?)?)))?) }
            if kind <= 1 && (!b.is_empty() || at != [part(KEY_NAMES)?.len, part(KEY_ROWS)?.len]) { return bad("the pages of a pack do not fill their part") }
        }
        let mut pack = Pack { sets: MAX_SETS / THREADS / (foot.rows as usize).div_ceil(8).max(1), frames, first_row, main, words, word_firsts, levels, with_rows, start: prepared, counts: Counts::default(), start_bytes: start.len(), popular: vec![], f, foot };
        if pack.foot.part(BLOCKS).is_some() {
            let t = load(&pack.f, &pack.foot, BLOCKS, MAX_TABLE)?;
            let mut b = t.as_slice();
            for _ in 0..upto(&mut b, MAX_BLOCKS, "popular blocks")? {
                let n = upto(&mut b, MAX_TABLE, "bytes in a block")?;
                let text = String::from_utf8(cut(&mut b, n)?.to_vec())?;
                if !text.bytes().last().is_some_and(crate::rules::plain) { return bad("a popular block of a pack ends inside a word") }
                let runs = vget(&mut b)?;
                let l = [upto(&mut b, MAX_TABLE, "bytes of rows")?, upto(&mut b, MAX_TABLE, "bytes of rows")?, upto(&mut b, MAX_TABLE, "bytes of rows")?];
                let mut s = [cut(&mut b, l[0])?, cut(&mut b, l[1])?, cut(&mut b, l[2])?];
                let mut rows = Bits::new(pack.rows());
                pack.list(runs, &mut s, None, Some(&mut rows))?;
                if s.iter().any(|s| !s.is_empty()) { return bad("a list of a pack has bytes too many") }
                pack.popular.push((crate::runs::special(&text), text, rows));
            }
            if !b.is_empty() { return bad("the popular blocks of a pack have bytes too many") }
        }
        Ok(pack)
    }
    /// Bytes that an open pack holds: the start text, and about what its tables take.
    pub fn memory(&self) -> u64 {
        let pages = |p: &[Page]| p.len() * size_of::<Page>();
        (self.start_bytes + self.frames.len() * size_of::<Frame>() + (self.first_row.len() + self.main.len()) * 4 + pages(&self.words) + self.word_firsts.iter().map(|w| w.len() + 24).sum::<usize>()
            + self.levels.iter().map(|l| pages(&l.0) + l.1.len() * 8).sum::<usize>() + self.popular.iter().map(|p| p.1.len() + p.2.0.len() * 8).sum::<usize>()) as u64
    }
    /// Every byte of the file against the checksum of its part.
    pub fn whole(&self) -> Res<()> {
        for p in &self.foot.parts {
            let (mut crc, mut b) = (crc32fast::Hasher::new(), vec![0; 1 << 20]);
            for at in (0..p.len).step_by(b.len()) { let n = b.len().min((p.len - at) as usize); self.f.read_exact_at(&mut b[..n], p.at + at)?; crc.update(&b[..n]) }
            if crc.finalize() != p.crc { return bad(format!("part {} of a pack is damaged", p.kind)) }
        }
        Ok(())
    }
    pub fn rows(&self) -> usize { self.foot.rows as usize }
    pub fn runs(&self) -> usize { self.main.len() }
    pub fn run_rows(&self, run: usize) -> std::ops::Range<usize> { self.first_row[run] as usize..self.first_row[run + 1] as usize }
    pub fn run_of(&self, row: usize) -> usize { self.first_row.partition_point(|f| *f as usize <= row) - 1 }
    pub fn frame_rows(&self, i: usize) -> std::ops::Range<usize> { let f = &self.frames[i]; f.first_row as usize..self.first_row[(f.first_run + f.runs) as usize] as usize }
    pub fn frame_of(&self, row: usize) -> usize { self.frames.partition_point(|f| f.first_row as usize <= row) - 1 }

    fn read(&self, at: u64, b: &mut Vec<u8>, n: usize) -> Res<()> {
        b.resize(n, 0);
        self.f.read_exact_at(b, at)?;
        self.counts.bytes.fetch_add(n as u64, Relaxed);
        self.counts.reads.fetch_add(1, Relaxed);
        Ok(())
    }
    /// The texts of a frame, in a buffer that the thread uses again.
    pub fn frame<T>(&self, i: usize, f: impl FnOnce(&crate::scan::Parsed) -> Res<T>) -> Res<T> {
        ROOM.with_borrow_mut(|(z, u)| {
            let x = &self.frames[i];
            self.read(x.at, z, x.len as usize)?;
            if crc32fast::hash(z) != x.crc { return bad("a frame of a pack is damaged") }
            one_frame(z)?;
            u.clear();
            u.reserve(x.plain as usize);
            zstd::bulk::Decompressor::with_prepared_dictionary(&self.start)?.decompress_to_buffer(z, u)?;
            if u.len() != x.plain as usize { return bad("a frame of a pack has another length") }
            self.counts.frames.fetch_add(1, Relaxed);
            f(&crate::scan::Parsed::new(u, (x.first_run..x.first_run + x.runs).map(|r| (self.run_rows(r as usize).len() as u32, self.main[r as usize])))?)
        })
    }
    fn block(&self, b: &Block) -> Res<Vec<u8>> {
        let mut z = vec![];
        self.read(b.at, &mut z, b.len as usize)?;
        unpack(&z, b.crc, b.plain as usize)
    }
    /// Reads the list of the next key of a page, `n` runs, and adds its rows to `rows` (None: goes past it). `within`:
    /// the rows that can have the key (None: all).
    fn list(&self, n: u64, [a, b, c]: &mut [&[u8]; 3], within: Option<&[&Bits; 2]>, mut rows: Option<&mut Bits>) -> Res<()> {
        let (mut run, mut can) = (0usize, vec![]);
        for _ in 0..n {
            run = run.saturating_add(vget(a)? as usize);
            if run >= self.runs() { return bad("a list of a pack names a run that is not there") }
            let (r, m) = (self.run_rows(run), self.main[run] as usize);
            run += 1;
            let e = vget(b)?;
            let Some(rows) = &mut rows else { decode(e, c, None, |_, _| ())?; continue };
            let Some([x, y]) = within else { decode(e, c, Some((r.len(), m)), |a, b| rows.fill(r.start + a, r.start + b))?; continue };
            if e == 0 { rows.or_both(x, y, r.start, r.end); continue }
            can.clear();
            can.extend(x.iter(r.start, r.end).filter(|i| y.has(*i)));
            let m = can.partition_point(|i| *i < r.start + m);
            decode(e, c, Some((can.len(), m)), |a, b| can[a..b].iter().for_each(|i| rows.set(*i)))?;
        }
        Ok(())
    }
    /// Goes to the next key of a page and says if there is one.
    fn next(&self, w: &mut Walk) -> Res<bool> {
        if w.left > 0 && w.rows.is_some() { self.take(w, None, None)? }
        if w.names.is_empty() {
            if w.rows.is_some_and(|s| s.iter().any(|s| !s.is_empty())) { return bad("a page of a pack has bytes too many") }
            return Ok(false);
        }
        if w.words {
            let (same, n) = (vget(&mut w.names)?, upto(&mut w.names, MAX_WORD, "bytes in a word")?);
            if same > w.word.len() as u64 || same as usize + n > MAX_WORD { return bad("a word of a pack has a wrong length") }
            let (old, new) = (&w.word[same as usize..], cut(&mut w.names, n)?);
            // With an empty word before the first one this also says that no word is empty.
            if new <= old { return bad("the words of a pack are not in order") }
            let look = !new.is_ascii() || old.first().is_some_and(|c| c & 0xC0 == 0x80); // else the word is UTF-8 as the one before
            w.word.truncate(same as usize);
            w.word.extend(new);
            if look { std::str::from_utf8(&w.word)?; }
        } else {
            let (d, e) = (u32::try_from(vget(&mut w.names)?)?, u32::try_from(vget(&mut w.names)?)?);
            if w.any && (d, e) == (0, 0) { return bad("the keys of a pack are not in order") }
            w.key = (w.key.0.checked_add(d).ok_or(Short)?, if d == 0 { w.key.1.checked_add(e).ok_or(Short)? } else { e });
        }
        w.any = true;
        let x = vget(&mut w.names)?;
        w.common = (x & 1 == 1).then_some(w.next_common);
        w.next_common = w.next_common.checked_add((x & 1) as u32).ok_or(Short)?;
        w.left = x >> 1;
        if w.left > self.runs() as u64 { return bad("a list of a pack has more runs than the pack") }
        if !w.words && !self.with_rows { w.number = w.left.checked_add(vget(&mut w.names)?).ok_or(Short)? }
        Ok(true)
    }
    /// Adds the rows of the key where the walk is.
    fn take(&self, w: &mut Walk, within: Option<&[&Bits; 2]>, mut rows: Option<&mut Bits>) -> Res<()> {
        let n = std::mem::take(&mut w.left);
        let s = w.rows.as_mut().expect("the rows of the page are read");
        if !w.words && !(self.with_rows && w.common.is_some()) { // no rows: every row of its runs that can have it
            let mut run = 0usize;
            for _ in 0..n {
                run = run.saturating_add(vget(&mut s[0])? as usize);
                if run >= self.runs() { return bad("a list of a pack names a run that is not there") }
                if let Some(rows) = &mut rows { let r = self.run_rows(run); match within { Some([x, y]) => rows.or_both(x, y, r.start, r.end), None => rows.fill(r.start, r.end) } }
                run += 1;
            }
            return Ok(());
        }
        self.list(n, s, within, rows)
    }
    /// Two goes over the keys of page `i` of list `n`. `want` looks at the names; `f` gets each key that it wants, and can
    /// take its rows. With no such key the rows of the page are not read. `want` None: no later key is wanted.
    fn walk(&self, n: usize, i: usize, mut want: impl FnMut(&Walk) -> Option<bool>, mut f: impl FnMut(&mut Walk) -> Res<()>) -> Res<()> {
        let words = n == 1;
        let p = if words { &self.words[i] } else { &self.levels[n - 2].0[i] };
        // How the key of the walk stands to the first key of page `i` as the table has it (None: there is no such page).
        let to_first = |w: &Walk, i: usize| if words { self.word_firsts.get(i).map(|f| w.word.cmp(f)) } else { self.levels[n - 2].1.get(i).map(|f| w.key.cmp(f)) };
        let names = self.block(&p.names)?;
        let start = || Walk { words, any: false, names: &names, rows: None, left: 0, next_common: p.commons, common: None, word: vec![], key: (0, 0), number: 0 };
        let (mut w, mut wanted, mut last) = (start(), vec![], 0);
        loop {
            if !self.next(&mut w)? {
                if p.end.is_some_and(|e| e != w.next_common) { return bad("a page of a pack has another number of common keys") }
                if !w.any || to_first(&w, i + 1).is_some_and(|o| o.is_ge()) { return bad("a page of a pack has a key of the next page, or none") }
                break;
            }
            if wanted.is_empty() && to_first(&w, i) != Some(std::cmp::Ordering::Equal) { return bad("a page of a pack does not start with the key that its table names") }
            let Some(yes) = want(&w) else { break };
            wanted.push(yes);
            if yes { last = wanted.len() }
        }
        if last == 0 { return Ok(()) }
        let rows = self.block(&p.rows)?;
        let (a, b) = rows.split_at(p.cuts[0] as usize);
        let (b, c) = b.split_at(p.cuts[1] as usize);
        w = Walk { rows: Some([a, b, c]), ..start() };
        for yes in &wanted[..last] { self.next(&mut w)?; if *yes { f(&mut w)? } }
        // A page that was asked for every key must end here.
        if last == wanted.len() && w.names.is_empty() { self.next(&mut w)?; }
        Ok(())
    }

    /// One whole word: its rows, and its number when it is common.
    pub fn word(&self, x: &str) -> Res<(Bits, Option<u32>)> {
        let (mut rows, mut common) = (Bits::new(self.rows()), None);
        let k = self.word_firsts.partition_point(|f| f.as_slice() <= x.as_bytes());
        if k > 0 {
            self.walk(1, k - 1, |w| (w.word.as_slice() <= x.as_bytes()).then(|| w.word == x.as_bytes()), |w| { common = w.common; self.take(w, None, Some(&mut rows)) })?;
        }
        Ok((rows, common))
    }
    /// Every word that `is` says yes to. `start`: the words that start with it are all that can match (""): each page of
    /// names is read.
    pub fn words_like(&self, start: &str, threads: usize, is: impl Fn(&str) -> bool + Sync) -> Res<Like> {
        let from = self.word_firsts.partition_point(|f| f.as_slice() <= start.as_bytes()).saturating_sub(1);
        let mut to = self.word_firsts.len();
        if !start.is_empty() { to = from + self.word_firsts[from..].partition_point(|f| f.as_slice() <= start.as_bytes() || f.starts_with(start.as_bytes())) }
        self.like(to - from, threads, |i, out| self.walk(1, from + i, |w| Some(std::str::from_utf8(&w.word).is_ok_and(&is)), |w| self.add(w, None, out)))
    }
    fn like(&self, pages: usize, threads: usize, f: impl Fn(usize, &mut Like) -> Res<()> + Sync) -> Res<Like> {
        let none = || Like { all: Bits::new(self.rows()), sure: Bits::new(self.rows()), rare: Bits::new(self.rows()), commons: vec![] };
        let mut all = none();
        for p in fold(pages, threads, none, f)? { all.rare.or(&p.rare); all.sure.or(&p.sure); all.commons.extend(p.commons) }
        all.commons.sort_unstable_by_key(|k| k.num);
        all.all.or(&all.rare);
        for c in &all.commons { all.sure.or(&c.rows) }
        all.all.or(&all.sure);
        Ok(all)
    }
    fn add(&self, w: &mut Walk, within: Option<&[&Bits; 2]>, out: &mut Like) -> Res<()> {
        let full = out.commons.len() >= self.sets;
        let Some(num) = w.common.filter(|_| !full) else {
            if !w.words && w.common.is_none() { return self.take(w, within, Some(&mut out.rare)) }
            // `all` is the room for one key here.
            out.all.0.fill(0);
            self.take(w, within, Some(&mut out.all))?;
            out.sure.or(&out.all);
            out.rare.or(&out.all);
            return Ok(());
        };
        let mut rows = Bits::new(self.rows());
        self.take(w, within, Some(&mut rows))?;
        out.commons.push(Known { num, rows });
        Ok(())
    }
    pub fn depth(&self) -> usize { self.levels.len() + 1 }
    /// The pages of list `n` that can have a key of a number of `a` and a number of `b` (both sorted).
    fn key_pages(&self, n: usize, a: &[u32], b: &[u32]) -> Vec<usize> {
        let firsts = &self.levels[n - 2].1;
        // Is there a key (x, y) from `lo` on and before `hi`?
        let some = |lo: (u32, u32), hi: Option<(u32, u32)>| {
            let least = |x: u32, y: u32| b.get(b.partition_point(|b| *b < y)).map(|y| (x, *y));
            let k = a.partition_point(|x| *x < lo.0);
            [a.get(k).and_then(|x| least(*x, if *x == lo.0 { lo.1 } else { 0 })), a.get(k + 1).and_then(|x| least(*x, 0))].into_iter().flatten().any(|k| hi.is_none_or(|h| k < h))
        };
        (0..firsts.len()).filter(|i| some(firsts[*i], firsts.get(i + 1).copied())).collect()
    }
    /// The keys of list `n`, a list with rows, whose first part is one of `a` and whose second part is one of `b`.
    pub fn keys_with_rows(&self, n: usize, a: &[Known], b: &[Known], threads: usize) -> Res<Like> {
        let nums = |l: &[Known]| l.iter().map(|k| k.num).collect::<Vec<_>>();
        let pages = self.key_pages(n, &nums(a), &nums(b));
        let find = |l: &[Known], x: u32| l.binary_search_by_key(&x, |k| k.num).ok();
        self.like(pages.len(), threads, |i, out| self.walk(n, pages[i], |w| Some(find(a, w.key.0).is_some() && find(b, w.key.1).is_some()), |w| {
            let [Some(x), Some(y)] = [find(a, w.key.0), find(b, w.key.1)] else { unreachable!() };
            self.add(w, Some(&[&a[x].rows, &b[y].rows]), out)
        }))
    }
    /// The same for a list with no rows.
    pub fn keys_with_runs(&self, n: usize, a: &[u32], b: &[u32], threads: usize) -> Res<Runs> {
        let pages = self.key_pages(n, a, b);
        let none = || Runs { rows: Bits::new(self.rows()), keys: 0, number: 0, common: None };
        let mut all = none();
        for p in fold(pages.len(), threads, none, |i, out| {
            self.walk(n, pages[i], |w| Some(a.binary_search(&w.key.0).is_ok() && b.binary_search(&w.key.1).is_ok()), |w| {
                (out.keys, out.number, out.common) = (out.keys + 1, out.number.saturating_add(w.number), out.common.or(w.common));
                self.take(w, None, Some(&mut out.rows))
            })
        })? { all.rows.or(&p.rows); all.keys += p.keys; all.number = all.number.saturating_add(p.number); all.common = all.common.or(p.common) }
        Ok(all)
    }
    /// All lists whole, for the checks: word -> rows, number; (list, key) -> its rows (of a key with no rows: every row
    /// of its runs that can have it), does the list have them, how many (the number of the pack; or how many runs when
    /// nothing says it), number.
    pub fn all_lists(&self, mut word: impl FnMut(&str, &Bits, Option<u32>), mut key: impl FnMut(usize, (u32, u32), &Bits, bool, u64, Option<u32>)) -> Res<()> {
        let mut commons: Vec<Known> = vec![];
        let keep = |to: &mut Vec<Known>, num: Option<u32>, rows: &Bits| if let (Some(num), true) = (num, self.with_rows) { to.push(Known { num, rows: rows.clone() }) };
        for i in 0..self.words.len() {
            self.walk(1, i, |_| Some(true), |w| {
                let mut rows = Bits::new(self.rows());
                self.take(w, None, Some(&mut rows))?;
                word(std::str::from_utf8(&w.word)?, &rows, w.common);
                keep(&mut commons, w.common, &rows);
                Ok(())
            })?;
        }
        for n in 2..=self.depth() {
            let mut next = vec![];
            for i in 0..self.levels[n - 2].0.len() {
                self.walk(n, i, |_| Some(true), |w| {
                    let (mut rows, exact, runs) = (Bits::new(self.rows()), self.with_rows && w.common.is_some(), w.left);
                    if self.with_rows {
                        let of = |x: u32| commons.get(x as usize).map(|k| &k.rows).ok_or("a key of a pack has a part that is not common");
                        self.take(w, Some(&[of(w.key.0)?, of(w.key.1)?]), Some(&mut rows))?;
                        w.number = if exact { rows.count() } else { runs };
                    } else { self.take(w, None, Some(&mut rows))? }
                    key(n, w.key, &rows, exact, w.number, w.common);
                    keep(&mut next, w.common, &rows);
                    Ok(())
                })?;
            }
            commons = next;
        }
        Ok(())
    }
}

fn known(foot: &Footer, kind: u16) -> Res<&Piece> { Ok(foot.part(kind).ok_or_else(|| format!("a pack has no part of kind {kind}"))?) }
/// A part that is one packed block.
fn load(f: &File, foot: &Footer, kind: u16, most: usize) -> Res<Vec<u8>> {
    let p = known(foot, kind)?;
    if p.plain > most as u64 || p.len > packed_bound(p.plain as usize) as u64 { return bad(format!("part {kind} of a pack has {} bytes, over the limit of {most}", p.plain)) }
    let mut z = vec![0; p.len as usize];
    f.read_exact_at(&mut z, p.at)?;
    unpack(&z, p.crc, p.plain as usize)
}
/// A packed block is exactly one zstd frame: zstd itself would read several, one after the other.
fn one_frame(z: &[u8]) -> Res<()> { if zstd::zstd_safe::find_frame_compressed_size(z) == Ok(z.len()) { Ok(()) } else { bad("a block of a pack is not one zstd frame") } }
fn unpack(z: &[u8], crc: u32, plain: usize) -> Res<Vec<u8>> {
    if crc32fast::hash(z) != crc { return bad("a block of a pack is damaged") }
    one_frame(z)?;
    let b = zstd::bulk::decompress(z, plain)?;
    if b.len() != plain { return bad("a block of a pack has another length") }
    Ok(b)
}
/// The table of the pages of one list. `at`: where the next page is in the part of the names and in the one of the rows.
fn pages<F: PartialOrd>(b: &mut &[u8], parts: [&Piece; 2], at: &mut [u64; 2], first: impl Fn(&mut &[u8]) -> Res<F>) -> Res<(Vec<Page>, Vec<F>)> {
    let (mut pages, mut firsts): (Vec<Page>, Vec<F>) = (vec![], vec![]);
    for _ in 0..vget(b)? {
        let f = first(b)?;
        if firsts.last().is_some_and(|l| *l >= f) { return bad("the pages of a list are not in order") }
        let commons = u32::try_from(vget(b)?)?;
        let mut size = |i: usize| -> Res<Block> {
            let (len, plain) = (vget(b)?, upto(b, MAX_PAGE, "bytes in a page")?);
            if len > packed_bound(plain) as u64 || len > parts[i].len - at[i] { return bad("a page of a pack has a wrong length") }
            at[i] += len;
            Ok(Block { at: parts[i].at + at[i] - len, len: len as u32, plain: plain as u32, crc: 0 })
        };
        let (mut names, mut rows) = (size(0)?, size(1)?);
        let cuts = [vget(b)?, vget(b)?];
        if cuts[0].saturating_add(cuts[1]) > rows.plain as u64 { return bad("a page of a pack has wrong streams") }
        (names.crc, rows.crc) = (get32(b)?, get32(b)?);
        firsts.push(f);
        if let Some(l) = pages.last_mut() { l.end = Some(commons) }
        pages.push(Page { names, rows, cuts: cuts.map(|c| c as u32), commons, end: None });
    }
    Ok((pages, firsts))
}
