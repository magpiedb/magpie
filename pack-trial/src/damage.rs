//! What a reader does with a wrong file: one changed bit, a cut, and right checksums with wrong numbers.
use crate::ask::{hash, mix};
use crate::format::*;
use crate::read::Pack;
use crate::util::*;
use serde_json::json;

/// Everything that a reader can read of a pack, as one number.
pub fn digest(path: &str) -> Res<u64> {
    let id = std::path::Path::new(path).file_name().and_then(|n| n.to_str()).and_then(|n| n.split('.').next()).and_then(|n| n.parse().ok()).ok_or("the name of a pack is its number")?;
    let p = Pack::open(path, id, crate::purge::generation(std::path::Path::new(path).parent().ok_or("no folder")?))?;
    let mut h = 0u64;
    for i in 0..p.frames.len() {
        h = p.frame(i, |x| Ok(x.runs.iter().fold(h, |h, r| mix(h, r.layout.rows.iter().fold(hash(r.tails) ^ hash(r.outs), |h, x| mix(h, (x.node as u64) << 32 ^ x.out.1 as u64))))))?;
    }
    let cell = std::cell::Cell::new(h);
    p.all_lists(|w, rows, c| cell.set(mix(cell.get(), hash(w.as_bytes()) ^ hash(&rows.0.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>()) ^ c.map_or(0, |c| c as u64 + 1))),
        |n, k, rows, _, t, c| cell.set(mix(cell.get(), n as u64 ^ (k.0 as u64) << 20 ^ (k.1 as u64) << 40 ^ rows.count() ^ t << 8 ^ c.map_or(0, |c| c as u64 + 1))))?;
    let mut h = cell.get();
    for (s, t, rows) in &p.popular { h = mix(h, hash(t.as_bytes()) ^ rows.count() ^ *s as u64) }
    Ok(h)
}
/// One changed bit at `n` random places, each bit of the footer, and `n / 10` cuts.
pub fn damage(path: &str, n: u64) -> Res<()> {
    let good = std::fs::read(path)?;
    let want = digest(path)?;
    let tmp = std::path::Path::new(path).with_extension("bad").to_string_lossy().into_owned();
    let r = &mut crate::synth::Rng(7);
    std::panic::set_hook(Box::new(|_| {}));
    let try_ = |b: &[u8], out: &mut [u64; 4]| -> Res<()> {
        std::fs::write(&tmp, b)?;
        out[match std::panic::catch_unwind(|| digest(&tmp)) { Err(_) => 1, Ok(Err(_)) => 0, Ok(Ok(d)) => if d == want { 2 } else { 3 } }] += 1;
        Ok(())
    };
    let foot = 44 + 32 * Footer::read(good.len() as u64, |at, n| Ok(good[at as usize..at as usize + n].to_vec()))?.parts.len() + TAIL;
    let (mut flips, mut last, mut cuts) = ([0u64; 4], [0u64; 4], [0u64; 4]);
    for _ in 0..n { let mut b = good.clone(); let at = r.below(b.len()); b[at] ^= 1 << r.below(8); try_(&b, &mut flips)? }
    for at in good.len() - foot..good.len() { for bit in 0..8 { let mut b = good.clone(); b[at] ^= 1 << bit; try_(&b, &mut last)? } }
    for _ in 0..n / 10 { let k = r.below(good.len()); try_(&good[..k], &mut cuts)? }
    let _ = std::fs::remove_file(&tmp);
    println!("{}", json!({"file_bytes": good.len(), "order": "error, panic, same answer, another answer with no error", "one_bit_anywhere": flips, "each_bit_of_the_footer": last, "cut_short": cuts}));
    if [flips, last, cuts].iter().any(|x| x[1] + x[2] + x[3] > 0) { return bad("damage that gives no error") }
    Ok(())
}

// ---- right checksums, wrong numbers ----

/// A pack file taken apart. `file` puts it together again, with right places, lengths and checksums.
#[derive(Clone)]
struct Raw { foot: Footer, bytes: Vec<Vec<u8>> }
/// A frame in the directory: length, plain bytes, runs, two times; its checksum. A run: rows, start of the main tree.
#[derive(Clone)]
struct Dir { frames: Vec<([u64; 5], u32)>, runs: Vec<[u64; 2]> }
/// A page in a table: its first key as it stands there, seven numbers, two checksums.
#[derive(Clone)]
struct PageOf { first: Vec<u8>, n: [u64; 7], crc: [u32; 2] }
fn zip(b: &[u8]) -> Vec<u8> { zstd::bulk::compress(b, 3).expect("zstd") }
fn numbers<const N: usize>(b: &mut &[u8]) -> Res<[u64; N]> { let mut n = [0; N]; for x in &mut n { *x = vget(b)? } Ok(n) }

impl Raw {
    fn read(path: &str) -> Res<Raw> {
        let b = std::fs::read(path)?;
        let foot = Footer::read(b.len() as u64, |at, n| Ok(b[at as usize..at as usize + n].to_vec()))?;
        Ok(Raw { bytes: foot.parts.iter().map(|p| b[p.at as usize..(p.at + p.len) as usize].to_vec()).collect(), foot })
    }
    fn file(mut self, then: impl FnOnce(&mut Footer)) -> Vec<u8> {
        let mut at = 0;
        for (p, b) in self.foot.parts.iter_mut().zip(&self.bytes) { (p.at, p.len, p.crc) = (at, b.len() as u64, crc32fast::hash(b)); at += p.len }
        then(&mut self.foot);
        [self.bytes.concat(), self.foot.bytes()].concat()
    }
    fn at(&self, kind: u16) -> usize { self.foot.parts.iter().position(|p| p.kind == kind).expect("a pack with every part") }
    fn plain(&self, kind: u16) -> Vec<u8> { let i = self.at(kind); zstd::bulk::decompress(&self.bytes[i], self.foot.parts[i].plain as usize).expect("a good part") }
    fn put(&mut self, kind: u16, plain: &[u8]) { let i = self.at(kind); self.bytes[i] = zip(plain); self.foot.parts[i].plain = plain.len() as u64 }
    fn dir(&self) -> Dir {
        let d = self.plain(DIRECTORY);
        let mut b = d.as_slice();
        let frames = (0..self.foot.frames).map(|_| (numbers(&mut b).unwrap(), get32(&mut b).unwrap())).collect();
        Dir { frames, runs: (0..self.foot.runs).map(|_| numbers(&mut b).unwrap()).collect() }
    }
    fn put_dir(&mut self, d: &Dir) {
        let mut b = vec![];
        for (n, crc) in &d.frames { n.iter().for_each(|x| vput(&mut b, *x)); b.extend(crc.to_le_bytes()) }
        d.runs.iter().flatten().for_each(|x| vput(&mut b, *x));
        self.put(DIRECTORY, &b);
    }
    fn word_pages(&self) -> Vec<PageOf> {
        let t = self.plain(WORD_PAGES);
        let mut b = t.as_slice();
        (0..vget(&mut b).unwrap()).map(|_| {
            let from = b;
            let _ = vget(&mut b);
            let n = vget(&mut b).unwrap() as usize;
            cut(&mut b, n).unwrap();
            PageOf { first: from[..from.len() - b.len()].to_vec(), n: numbers(&mut b).unwrap(), crc: [get32(&mut b).unwrap(), get32(&mut b).unwrap()] }
        }).collect()
    }
    fn put_word_pages(&mut self, l: &[PageOf]) {
        let mut b = vec![];
        vput(&mut b, l.len() as u64);
        for p in l { b.extend(&p.first); p.n.iter().for_each(|x| vput(&mut b, *x)); p.crc.iter().for_each(|x| b.extend(x.to_le_bytes())) }
        self.put(WORD_PAGES, &b);
    }
    /// Other plain bytes for the names (0) or the rows (1) of page `k` of list 1.
    fn page_at(&mut self, k: usize, which: usize, f: impl FnOnce(&mut Vec<u8>, &mut PageOf)) {
        let (mut l, i) = (self.word_pages(), self.at([WORD_NAMES, WORD_ROWS][which]));
        let from = l[..k].iter().map(|p| p.n[1 + 2 * which] as usize).sum::<usize>();
        let to = from + l[k].n[1 + 2 * which] as usize;
        let mut b = zstd::bulk::decompress(&self.bytes[i][from..to], l[k].n[2 + 2 * which] as usize).unwrap();
        f(&mut b, &mut l[k]);
        let z = zip(&b);
        (l[k].n[1 + 2 * which], l[k].n[2 + 2 * which], l[k].crc[which]) = (z.len() as u64, b.len() as u64, crc32fast::hash(&z));
        self.bytes[i].splice(from..to, z);
        self.put_word_pages(&l);
    }
    fn page(&mut self, which: usize, f: impl FnOnce(&mut Vec<u8>, &mut PageOf)) { self.page_at(0, which, f) }
    /// One more word at the end of page `k`, after every word that a text can have: every row of the first run has it.
    fn word(&mut self, k: usize, word: &str) {
        self.page_at(k, 0, |b, _| { b.push(0); vput(b, word.len() as u64); b.extend(word.as_bytes()); b.push(2) });
        self.page_at(k, 1, |b, p| { b.insert((p.n[5] + p.n[6]) as usize, 0); b.insert(p.n[5] as usize, 0); p.n[5] += 1; p.n[6] += 1 });
    }
    /// Other plain bytes for the first frame.
    fn frame(&mut self, b: &[u8], says: Option<u64>) {
        let start = self.plain(START);
        let z = zstd::bulk::Compressor::with_dictionary(3, &start).unwrap().compress(b).unwrap();
        let (mut d, i) = (self.dir(), self.at(FRAMES));
        self.bytes[i].splice(..d.frames[0].0[0] as usize, z.iter().copied());
        (d.frames[0].0[0], d.frames[0].0[1], d.frames[0].1) = (z.len() as u64, says.unwrap_or(b.len() as u64), crc32fast::hash(&z));
        self.put_dir(&d);
    }
}
/// The plain bytes of a frame whose rows are all empty, but for the first two of the first run: `rows` as (the four or
/// three numbers of the head), and the texts.
fn made_frame(d: &Dir, head_of_two: &[&[u64]], tails: &[u8]) -> Vec<u8> {
    let mut head = vec![];
    for r in 0..d.frames[0].0[2] as usize {
        for i in 0..d.runs[r][0] as usize {
            let l: &[u64] = if r == 0 && i < head_of_two.len() { head_of_two[i] } else if i == 0 { &[0, 0, 0] } else { &[1, 0, 0, 0] };
            l.iter().for_each(|x| vput(&mut head, *x));
        }
    }
    let mut b = vec![0];
    vput(&mut b, head.len() as u64);
    vput(&mut b, tails.len() as u64);
    [b, head, tails.to_vec()].concat()
}
/// The directory with every main tree of the first frame at row 0.
fn flat(d: &mut Dir) { let n = d.frames[0].0[2] as usize; d.runs[..n].iter_mut().for_each(|r| r[1] = 0) }

/// Each crafted file is read by a process of its own: it must end with an error, no panic, and little memory.
pub fn craft(path: &str, folder: &str) -> Res<()> {
    let good = Raw::read(path)?;
    let name = std::path::Path::new(path).file_name().ok_or("no name")?.to_string_lossy().into_owned();
    std::fs::create_dir_all(folder)?;
    if good.dir().runs[0][0] < 2 { return bad("a pack whose first run has two rows is needed") }
    type Do = fn(Raw) -> Vec<u8>;
    fn dir(mut r: Raw, f: impl FnOnce(&mut Dir)) -> Vec<u8> { let mut d = r.dir(); f(&mut d); r.put_dir(&d); r.file(|_| ()) }
    fn pages(mut r: Raw, f: impl FnOnce(&mut Vec<PageOf>)) -> Vec<u8> { let mut l = r.word_pages(); f(&mut l); r.put_word_pages(&l); r.file(|_| ()) }
    fn part(mut r: Raw, kind: u16, f: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> { let mut b = r.plain(kind); f(&mut b); r.put(kind, &b); r.file(|_| ()) }
    fn says(r: Raw, kind: u16, plain: u64) -> Vec<u8> { let i = r.at(kind); r.file(|f| f.parts[i].plain = plain) }
    fn without(mut r: Raw, kinds: &[u16]) -> Vec<u8> { for k in kinds { let i = r.at(*k); r.foot.parts.remove(i); r.bytes.remove(i); } r.file(|_| ()) }
    fn more(mut r: Raw, kind: u16, flags: u16) -> Vec<u8> { r.foot.parts.push(Piece { kind, flags, crc: 0, at: 0, len: 0, plain: 0 }); r.bytes.push(b"of a later format".to_vec()); r.file(|_| ()) }
    // (name, must it open, the change)
    let cases: Vec<(&str, bool, Do)> = vec![
        ("nothing changed", true, |r| r.file(|_| ())),
        ("a part that a reader may skip", true, |r| more(r, 77, SKIP)),
        ("no lists of longer keys", true, |r| without(r, &[KEY_PAGES, KEY_NAMES, KEY_ROWS])),
        ("a part that a reader must know", false, |r| more(r, 77, 0)),
        ("format 2", false, |r| r.file(|f| f.format = 2)),
        ("the other schema number of the list", true, |r| r.file(|f| f.schema = SCHEMAS[SCHEMAS.len() - 1])),
        ("a schema number after the list", false, |r| r.file(|f| f.schema = SCHEMAS[SCHEMAS.len() - 1] + 1)),
        ("a schema number before the list", false, |r| r.file(|f| f.schema = SCHEMAS[0] - 1)),
        ("an unknown flag on a part that is known", false, |r| r.file(|f| f.parts[1].flags |= 2)),
        ("another tokenizer", false, |r| r.file(|f| f.tokenizer += 1)),
        ("the start text is in an unknown place", false, |r| r.file(|f| f.start_in = 1)),
        ("the file of another pack", false, |r| r.file(|f| f.id += 1)),
        ("the file of another generation", false, |r| r.file(|f| f.generation += 1)),
        ("rows over the limit", false, |r| r.file(|f| f.rows = MAX_PACK_ROWS as u32 + 1)),
        ("one row more than the runs have", false, |r| r.file(|f| f.rows += 1)),
        ("more runs than rows", false, |r| r.file(|f| f.runs = f.rows + 1)),
        ("one run more", false, |r| r.file(|f| f.runs += 1)),
        ("4 billion frames", false, |r| r.file(|f| f.frames = u32::MAX)),
        ("one frame less", false, |r| r.file(|f| f.frames -= 1)),
        ("no directory", false, |r| without(r, &[DIRECTORY])),
        ("no start text", false, |r| without(r, &[START])),
        ("no rows of list 1", false, |r| without(r, &[WORD_ROWS])),
        ("a gap between two parts", false, |r| r.file(|f| f.parts[1].at += 1)),
        ("a part longer than the file", false, |r| r.file(|f| f.parts[1].len = 1 << 60)),
        ("two parts of one kind", false, |mut r| { let (p, b) = (r.foot.parts[1].clone(), r.bytes[1].clone()); r.foot.parts.push(p); r.bytes.push(b); r.file(|_| ()) }),
        ("the start text says 1 GiB", false, |r| says(r, START, 1 << 30)),
        ("the start text says one byte", false, |r| says(r, START, 1)),
        ("a start text that zstd takes for a broken dictionary of its own", false, |r| part(r, START, |b| b.splice(..0, [0x37, 0xA4, 0x30, 0xEC, 1, 2, 3, 4]).for_each(drop))),
        ("the directory says 1 TiB", false, |r| says(r, DIRECTORY, 1 << 40)),
        ("the table of list 1 says 1 GiB", false, |r| says(r, WORD_PAGES, 1 << 30)),
        ("a directory that ends 9 bytes early", false, |r| part(r, DIRECTORY, |b| b.truncate(b.len() - 9))),
        ("a directory with 9 bytes more", false, |r| part(r, DIRECTORY, |b| b.extend([0; 9]))),
        ("a frame of 1 GiB", false, |r| dir(r, |d| d.frames[0].0[1] = 1 << 30)),
        ("a frame of 1 EiB", false, |r| dir(r, |d| d.frames[0].0[1] = 1 << 60)),
        ("a frame one byte over the limit", false, |r| dir(r, |d| d.frames[0].0[1] = MAX_FRAME as u64 + 1)),
        ("a frame with one plain byte more", false, |r| dir(r, |d| d.frames[0].0[1] += 1)),
        ("a frame with one plain byte less", false, |r| dir(r, |d| d.frames[0].0[1] -= 1)),
        ("a packed frame of 1 EiB", false, |r| dir(r, |d| d.frames[0].0[0] = 1 << 60)),
        ("a frame with no run", false, |r| dir(r, |d| d.frames[0].0[2] = 0)),
        ("a frame with 2^40 runs", false, |r| dir(r, |d| d.frames[0].0[2] = 1 << 40)),
        ("a frame that ends before it starts", false, |r| dir(r, |d| d.frames[0].0[4] = 1 << 63)),
        ("a run with too many rows", false, |r| dir(r, |d| d.runs[0][0] = MAX_RUN_ROWS as u64 + 1)),
        ("a run with one row more, the next with one less", false, |r| dir(r, |d| { let i = d.runs.iter().rposition(|r| r[0] > 1).unwrap(); let j = if i == 0 { 1 } else { 0 }; d.runs[i][0] -= 1; d.runs[i][1] = 0; d.runs[j][0] += 1 })),
        ("a main tree after the last row", false, |r| dir(r, |d| d.runs[0][1] = d.runs[0][0])),
        ("a main tree at another row", false, |r| dir(r, |d| { let x = &mut d.runs[0]; x[1] = (x[1] + 1) % x[0] })),
        ("2^40 pages", false, |r| part(r, WORD_PAGES, |b| { let mut n = vec![]; vput(&mut n, 1 << 40); let mut s = b.as_slice(); let _ = vget(&mut s); n.extend(s); *b = n })),
        ("a page of names of 1 GiB", false, |r| pages(r, |l| l[0].n[2] = 1 << 30)),
        ("a page longer than its part", false, |r| pages(r, |l| l[0].n[1] = 1 << 20)),
        ("streams longer than the page", false, |r| pages(r, |l| l[0].n[5] = u64::MAX)),
        ("another number of common words before a page", false, |r| pages(r, |l| { let i = l.len() - 1; l[i].n[0] += 1 })),
        ("pages in a wrong order", false, |r| pages(r, |l| { let n = l.len(); assert!(n > 1); l.swap(0, n - 1) })),
        ("a word of 1,023 bytes", true, |mut r| { let k = r.word_pages().len() - 1; r.word(k, &("\u{10FFFF}".repeat(255) + "abc")); r.file(|_| ()) }),
        ("a word of 1,024 bytes", false, |mut r| { let k = r.word_pages().len() - 1; r.word(k, &"\u{10FFFF}".repeat(256)); r.file(|_| ()) }),
        ("a word after the first word of the next page", false, |mut r| { r.word(0, "\u{10FFFF}"); r.file(|_| ()) }),
        ("a word that takes more than the one before it has", false, |mut r| { r.page(0, |b, _| { b.extend([200, 1, 1, b'z', 2]) }); r.file(|_| ()) }),
        ("a word in more runs than there are", false, |mut r| { r.page(0, |b, _| { b.extend([0, 4, 0xF4, 0x8F, 0xBF, 0xBF]); vput(b, 1 << 40) }); r.file(|_| ()) }),
        ("names that end in the middle", false, |mut r| { r.page(0, |b, _| { b.pop(); }); r.file(|_| ()) }),
        ("rows that end in the middle", false, |mut r| { r.page(1, |b, p| { b.pop(); if p.n[5] + p.n[6] > b.len() as u64 { p.n[6] -= 1 } }); r.file(|_| ()) }),
        ("a list with a run after the last one", false, |mut r| { r.page(1, |b, p| { let mut n = vec![]; vput(&mut n, 1 << 50); let mut s = &b[..]; let _ = vget(&mut s); let gone = b.len() - s.len(); p.n[5] = p.n[5] + n.len() as u64 - gone as u64; n.extend(s); *b = n }); r.file(|_| ()) }),
        ("a list with rows after the end of its run", false, |mut r| { r.page(1, |b, p| { let at = p.n[5] as usize; let mut n = b[..at].to_vec(); vput(&mut n, 1 << 45); let mut s = &b[at..]; let before = s.len(); let _ = vget(&mut s); p.n[6] = p.n[6] + (n.len() - at) as u64 - (before - s.len()) as u64; n.extend(s); *b = n }); r.file(|_| ()) }),
        ("17 lists", false, |r| part(r, KEY_PAGES, |b| b[0] = 17)),
        ("lists of longer keys of an unknown kind", true, |r| part(r, KEY_PAGES, |b| b[1] = 2)),
        ("2^40 popular blocks", false, |r| part(r, BLOCKS, |b| { let mut n = vec![]; vput(&mut n, 1 << 40); n.extend(&b[1..]); *b = n })),
        ("a popular block of 1 GiB", false, |r| part(r, BLOCKS, |b| { let mut n = vec![1]; vput(&mut n, 1 << 30); n.extend(&b[1..]); *b = n })),
        ("a popular block that ends in a letter", false, |r| part(r, BLOCKS, |b| { let mut s = b.as_slice(); let _ = vget(&mut s); let n = vget(&mut s).unwrap() as usize; let at = b.len() - s.len() + n - 1; b[at] = b'a' })),
        ("a frame of 64 MiB that says 1,000 bytes", false, |mut r| { r.frame(&vec![0; 64 << 20], Some(1000)); r.file(|_| ()) }),
        ("a frame with other bytes", false, |mut r| { r.frame(&[9; 1000], None); r.file(|_| ()) }),
        ("a frame with heads longer than itself", false, |mut r| { let mut b = vec![0]; vput(&mut b, u64::MAX); r.frame(&b, None); r.file(|_| ()) }),
        ("a frame of good texts", true, |mut r| { let mut d = r.dir(); flat(&mut d); r.put_dir(&d); let b = made_frame(&d, &[&[0, 2, 0], &[1, 0, 0, 0]], "é".as_bytes()); r.frame(&b, None); r.file(|_| ()) }),
        ("a frame that names special characters of a later format", false, |mut r| { let mut d = r.dir(); flat(&mut d); r.put_dir(&d); let mut b = made_frame(&d, &[&[0, 2, 0], &[1, 0, 0, 0]], "é".as_bytes()); b[0] = 8; r.frame(&b, None); r.file(|_| ()) }),
        ("a row that shares a part up to a space", true, |mut r| { let mut d = r.dir(); flat(&mut d); r.put_dir(&d); let b = made_frame(&d, &[&[0, 5, 0], &[1, 2, 0, 0]], b"ab cd"); r.frame(&b, None); r.file(|_| ()) }),
        ("a row that shares a part of a word", false, |mut r| { let mut d = r.dir(); flat(&mut d); r.put_dir(&d); let b = made_frame(&d, &[&[0, 5, 0], &[1, 1, 0, 0]], b"ab cd"); r.frame(&b, None); r.file(|_| ()) }),
        ("a row that shares a whole text and goes on", false, |mut r| { let mut d = r.dir(); flat(&mut d); r.put_dir(&d); let b = made_frame(&d, &[&[0, 5, 0], &[1, 0, 1, 0]], b"ab cde"); r.frame(&b, None); r.file(|_| ()) }),
        ("a row cut inside a character", false, |mut r| { let mut d = r.dir(); flat(&mut d); r.put_dir(&d); let b = made_frame(&d, &[&[0, 2, 0], &[1, 1, 0, 0]], "é".as_bytes()); r.frame(&b, None); r.file(|_| ()) }),
        ("a text that is not UTF-8", false, |mut r| { let mut d = r.dir(); flat(&mut d); r.put_dir(&d); let b = made_frame(&d, &[&[0, 2, 0], &[1, 0, 0, 0]], &[0xC3, 0xC3]); r.frame(&b, None); r.file(|_| ()) }),
        ("a row that shares more than there is", false, |mut r| { let mut d = r.dir(); flat(&mut d); r.put_dir(&d); let b = made_frame(&d, &[&[0, 2, 0], &[1, 3, 0, 0]], "é".as_bytes()); r.frame(&b, None); r.file(|_| ()) }),
        ("a row that shares with a row after it", false, |mut r| { let mut d = r.dir(); flat(&mut d); r.put_dir(&d); let b = made_frame(&d, &[&[1, 0, 2, 0], &[1, 0, 0, 0]], "é".as_bytes()); r.frame(&b, None); r.file(|_| ()) }),
        ("a row longer than its frame", false, |mut r| { let mut d = r.dir(); flat(&mut d); r.put_dir(&d); let b = made_frame(&d, &[&[0, 1 << 62, 0], &[1, 0, 0, 0]], "é".as_bytes()); r.frame(&b, None); r.file(|_| ()) }),
    ];
    let (mut wrong, mut most, mut n) = (vec![], (0u64, ""), [0; 2]);
    let me = std::env::current_exe()?;
    for (what, opens, f) in &cases {
        let to = format!("{folder}/{name}");
        std::fs::write(&to, f(good.clone()))?;
        let o = std::process::Command::new("/usr/bin/time").arg("-l").arg(&me).args(["digest", &to]).output()?;
        let e = String::from_utf8_lossy(&o.stderr);
        let memory = e.lines().find(|l| l.contains("maximum resident set size")).and_then(|l| l.split_whitespace().next()?.parse::<u64>().ok()).ok_or("no line of the memory")?;
        if memory > most.0 { most = (memory, what) }
        let clean = o.status.code() == Some(1) && e.contains("FAILED: ") && !e.contains("panicked");
        n[*opens as usize] += 1;
        if if *opens { !o.status.success() } else { !clean } { wrong.push(*what); println!("{what}: {}", e.lines().next().unwrap_or("read with no error")) }
    }
    let _ = std::fs::remove_file(format!("{folder}/{name}"));
    println!("{}", json!({"file_bytes": std::fs::metadata(path)?.len(), "files_that_must_give_an_error": n[0], "files_that_must_open": n[1], "wrong": wrong, "most_memory_of_a_process": most.0, "its_file": most.1}));
    if !wrong.is_empty() { return bad(format!("{} crafted files", wrong.len())) }
    Ok(())
}
