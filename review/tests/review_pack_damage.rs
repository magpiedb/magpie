//! Review, items 3 and 5: damaged packs that still open, a caller that panics, no thread left, deep filters.
//! The part "Raw" (a pack taken apart and put together with right checksums) is a copy of tests/pack_read.rs.
//! Run: cp review/tests/review_pack_damage.rs crates/core/tests/ &&
//!      cargo test --release -p magpiedb --test review_pack_damage -- --nocapture --test-threads=1
#![allow(dead_code)]
use magpiedb::internals::pack::format::*;
use magpiedb::internals::pack::read::Pack;
use magpiedb::internals::pack::search::{Error as SErr, Limits, Question, Rows};
use magpiedb::internals::pack::write::{Shape, Writer, SHAPE};
use magpiedb::{Filter, Text};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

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
fn zip(b: &[u8]) -> Vec<u8> {
    zstd::bulk::compress(b, 3).expect("zstd")
}
/// A packed block whose header leaves out the content size (3.1: it may).
fn zip_no_size(b: &[u8], start: &[u8]) -> Vec<u8> {
    let mut c = if start.is_empty() { zstd::bulk::Compressor::new(3) } else { zstd::bulk::Compressor::with_dictionary(3, start) }.expect("zstd");
    c.include_contentsize(false).expect("zstd");
    let z = c.compress(b).expect("zstd");
    assert_eq!(zstd::zstd_safe::get_frame_content_size(&z).ok(), Some(None));
    z
}
/// The same zstd frame with a dictionary id of one byte in its header.
fn with_dictionary_id(z: &[u8]) -> Vec<u8> {
    let mut z = z.to_vec();
    assert_eq!(z[4] & 3, 0);
    let at = if z[4] & 0x20 != 0 { 5 } else { 6 }; // after the window byte, which a single segment does not have
    z[4] |= 1;
    z.insert(at, 7);
    z
}
/// A pack file taken apart. `file` puts it together again, with right places, lengths and checksums.
#[derive(Clone)]
struct Raw {
    foot: Footer,
    bytes: Vec<Vec<u8>>,
}
/// A frame in the directory: packed bytes, plain bytes, runs, two times; its checksum. A run: rows, main tree.
#[derive(Clone)]
struct Dir {
    frames: Vec<([u64; 5], u32)>,
    runs: Vec<[u64; 2]>,
}
/// A page in a table: its first key as it stands there, seven numbers (common keys before it, packed and plain bytes
/// of the names, the same of the rows, the lengths of two streams), two checksums.
#[derive(Clone)]
struct PageOf {
    first: Vec<u8>,
    n: [u64; 7],
    crc: [u32; 2],
}
fn numbers<const N: usize>(b: &mut &[u8]) -> [u64; N] {
    let mut n = [0; N];
    for x in &mut n {
        *x = vget(b).unwrap()
    }
    n
}
impl Raw {
    fn read(b: &[u8]) -> Raw {
        let foot = Footer::read(b.len() as u64, |at, n| Ok(b[at as usize..at as usize + n].to_vec())).unwrap();
        Raw { bytes: foot.parts.iter().map(|p| b[p.at as usize..(p.at + p.len) as usize].to_vec()).collect(), foot }
    }
    fn file_with(mut self, then: impl FnOnce(&mut Footer)) -> Vec<u8> {
        let mut at = 0;
        for (p, b) in self.foot.parts.iter_mut().zip(&self.bytes) {
            (p.at, p.len, p.crc) = (at, b.len() as u64, crc32fast::hash(b));
            at += p.len
        }
        then(&mut self.foot);
        [self.bytes.concat(), self.foot.bytes()].concat()
    }
    fn file(self) -> Vec<u8> {
        self.file_with(|_| ())
    }
    fn at(&self, kind: u16) -> usize {
        self.foot.parts.iter().position(|p| p.kind == kind).expect("a pack with every part")
    }
    fn plain(&self, kind: u16) -> Vec<u8> {
        let i = self.at(kind);
        zstd::bulk::decompress(&self.bytes[i], self.foot.parts[i].plain as usize).expect("a good part")
    }
    fn put(&mut self, kind: u16, plain: &[u8]) {
        let i = self.at(kind);
        self.bytes[i] = zip(plain);
        self.foot.parts[i].plain = plain.len() as u64
    }
    fn dir(&self) -> Dir {
        let d = self.plain(DIRECTORY);
        let mut b = d.as_slice();
        let frames = (0..self.foot.frames).map(|_| (numbers(&mut b), get32(&mut b).unwrap())).collect();
        Dir { frames, runs: (0..self.foot.runs).map(|_| numbers(&mut b)).collect() }
    }
    fn put_dir(&mut self, d: &Dir) {
        let mut b = vec![];
        for (n, crc) in &d.frames {
            n.iter().for_each(|x| vput(&mut b, *x));
            b.extend(crc.to_le_bytes())
        }
        d.runs.iter().flatten().for_each(|x| vput(&mut b, *x));
        self.put(DIRECTORY, &b);
    }
    /// The tables of list 1 (`words`) or of the lists of longer keys.
    fn tables(&self, words: bool) -> Vec<Vec<PageOf>> {
        let t = self.plain(if words { WORD_PAGES } else { KEY_PAGES });
        let mut b = t.as_slice();
        let lists = if words { 1 } else { numbers::<2>(&mut b)[0] };
        (0..lists).map(|_| {
            (0..vget(&mut b).unwrap()).map(|_| {
                let from = b;
                let x = vget(&mut b).unwrap();
                let y = vget(&mut b).unwrap();
                if words {
                    assert_eq!(x, 0);
                    cut(&mut b, y as usize).unwrap();
                }
                PageOf { first: from[..from.len() - b.len()].to_vec(), n: numbers(&mut b), crc: [get32(&mut b).unwrap(), get32(&mut b).unwrap()] }
            }).collect()
        }).collect()
    }
    fn put_tables(&mut self, words: bool, lists: &[Vec<PageOf>]) {
        let mut b = vec![];
        if !words {
            vput(&mut b, lists.len() as u64);
            vput(&mut b, KEY_KIND);
        }
        for l in lists {
            vput(&mut b, l.len() as u64);
            for p in l {
                b.extend(&p.first);
                p.n.iter().for_each(|x| vput(&mut b, *x));
                p.crc.iter().for_each(|x| b.extend(x.to_le_bytes()))
            }
        }
        self.put(if words { WORD_PAGES } else { KEY_PAGES }, &b);
    }
    /// Other plain bytes for the names (`which` 0) or the rows (1) of page `k` of a list: list 1, or longer list `list`
    /// (0 = list 2).
    fn page_of(&mut self, words: bool, list: usize, k: usize, which: usize, f: impl FnOnce(&mut Vec<u8>, &mut PageOf)) {
        let (mut l, i) = (self.tables(words), self.at(if words { [WORD_NAMES, WORD_ROWS] } else { [KEY_NAMES, KEY_ROWS] }[which]));
        let before = l[..list].iter().flatten().chain(&l[list][..k]).map(|p| p.n[1 + 2 * which] as usize).sum::<usize>();
        let p = &mut l[list][k];
        let to = before + p.n[1 + 2 * which] as usize;
        let mut b = zstd::bulk::decompress(&self.bytes[i][before..to], p.n[2 + 2 * which] as usize).unwrap();
        f(&mut b, p);
        let z = zip(&b);
        (p.n[1 + 2 * which], p.n[2 + 2 * which], p.crc[which]) = (z.len() as u64, b.len() as u64, crc32fast::hash(&z));
        self.bytes[i].splice(before..to, z);
        self.put_tables(words, &l);
    }
    fn page(&mut self, k: usize, which: usize, f: impl FnOnce(&mut Vec<u8>, &mut PageOf)) {
        self.page_of(true, 0, k, which, f)
    }
    /// One more word at the end of page `k` of list 1: `same` bytes of the word before it, then `more`. Every row of
    /// the first run has it.
    fn word(&mut self, k: usize, same: u64, more: &[u8]) {
        self.page(k, 0, |b, _| {
            vput(b, same);
            vput(b, more.len() as u64);
            b.extend(more);
            b.push(2)
        });
        self.page(k, 1, |b, p| {
            b.insert((p.n[5] + p.n[6]) as usize, 0);
            b.insert(p.n[5] as usize, 0);
            p.n[5] += 1;
            p.n[6] += 1
        });
    }
    fn last_page(&self) -> usize {
        self.tables(true)[0].len() - 1
    }
    /// Other packed bytes for the first frame. `says`: its plain bytes in the directory.
    fn packed_frame(&mut self, z: Vec<u8>, says: u64) {
        let (mut d, i) = (self.dir(), self.at(FRAMES));
        self.bytes[i].splice(..d.frames[0].0[0] as usize, z.iter().copied());
        (d.frames[0].0[0], d.frames[0].0[1], d.frames[0].1) = (z.len() as u64, says, crc32fast::hash(&z));
        self.put_dir(&d);
    }
    /// Other plain bytes for the first frame.
    fn frame(&mut self, b: &[u8]) {
        let start = self.plain(START);
        let z = zstd::bulk::Compressor::with_dictionary(3, &start).unwrap().compress(b).unwrap();
        self.packed_frame(z, b.len() as u64);
    }
}
/// One small change of some plain bytes: a bit, a number one higher, a byte less, a byte more.
fn changed(b: &mut Vec<u8>, r: &mut Rng) {
    if b.is_empty() {
        return b.push(r.below(256) as u8);
    }
    let i = r.below(b.len());
    match r.below(4) {
        0 => b[i] ^= 1 << r.below(8),
        1 => b[i] = b[i].wrapping_add(1),
        2 => {
            b.remove(i);
        }
        _ => b.insert(i, r.below(256) as u8),
    }
}

fn folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/packs")
}
fn open(b: Vec<u8>) -> Res<Pack> {
    let f = Footer::read(b.len() as u64, |at, n| Ok(b.get(at as usize..at as usize + n).ok_or(Short)?.to_vec()))?;
    Pack::open(Box::new(b), f.id, f.generation)
}
struct Any;
impl Rows for Any {
    fn dead(&self, _: usize) -> Option<&Bits> {
        None
    }
    fn start(&self, _: usize, row: usize) -> Res<i64> {
        Ok(row as i64)
    }
    fn fact(&self, _: usize, _: &Filter) -> Res<Bits> {
        Ok(Bits::full(MAX_PACK_ROWS))
    }
}
/// A pack with many shared texts, several frames, small pages and long lists, in the form of `Raw`.
fn mine() -> Vec<u8> {
    let d = std::env::temp_dir().join(format!("review-dmg-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let mut w = Writer::new(&d, Shape { frame: 900, start_text: 400, page: 200, every: 4, depth: 5, blocks: 2000, cut: 4000, level: 1, chunk: 1 << 20 }).unwrap();
    let mut r = Rng(5);
    for t in 0..12 {
        let mut s = String::from("You are the agent of the order desk.\\nRefund the order, e-mail the user. İstanbul 日本語 \n");
        for i in 0..8 {
            s += &format!("the order {} of the {} e-mail\\nfile a.b.c: ", r.below(9), ["user", "refund", "error"][r.below(3)]);
            w.row(&s, &format!("ok the order {i}"), t * 10 + i).unwrap();
        }
        w.end_trace().unwrap();
    }
    w.finish(&d.join("p"), 1, 1).unwrap();
    let b = std::fs::read(d.join("p")).unwrap();
    let _ = std::fs::remove_dir_all(&d);
    b
}
fn questions(p: &Pack) -> Vec<Filter> {
    // Words of the pack itself, then words of the made texts.
    let mut l: Vec<String> = vec![];
    let _ = p.all_lists(|w, _, _| l.push(String::from_utf8_lossy(w).into()), |_, _, _, _, _| ());
    l.truncate(400);
    let mut t: Vec<Text> = vec![];
    for i in 0..6.min(l.len()) {
        let at = |k: usize| l[(i * 37 + k * 11) % l.len()].clone();
        t.push(Text::Phrase(format!("{} {}", at(0), at(1))));
        t.push(Text::Phrase(format!("{} {} {}", at(0), at(2), at(3))));
        t.push(Text::Words(at(4)));
    }
    t.extend(["the order", "of the order desk", "refund the order", "e-mail the user", "the refund e-mail", "order 3 of the user e-mail", "nfile a.b.c", "the the", "日本語"].map(|s| Text::Phrase(s.into())));
    t.extend(["e", "rder 3 of th", "日", "l\\nfile a", "the order 1 of the error e-mail\\nfile a.b.c: the order"].map(|s| Text::Contains(s.into())));
    t.extend(["o", "the o", "e-mail\\nfi"].map(|s| Text::Prefix(s.into())));
    let mut f: Vec<Filter> = t.into_iter().filter_map(|t| {
        let f = Filter { text: Some(t), ..Default::default() };
        Question::new(&f).is_ok().then_some(f)
    }).collect();
    f.extend(f.clone().into_iter().map(|x| Filter { not: Some(Box::new(x)), ..Default::default() }));
    f.push(Filter { from: Some(17), to: Some(60), ..f[0].clone() });
    f
}
/// Asks a pack every question. A panic or a call over 20 seconds is written down.
fn torture(name: &str, p: &Pack, qs: &[Filter], n: &mut [u64; 3], wrong: &mut Vec<String>) {
    for f in qs {
        let q = Question::new(f).unwrap();
        let t = std::time::Instant::now();
        for sets in [0, MAX_SETS] {
            match catch_unwind(AssertUnwindSafe(|| q.count(&[p], &Any, &Limits { threads: 1, sets }))) {
                Ok(Ok(_)) => n[0] += 1,
                Ok(Err(SErr::Pack(_))) => n[1] += 1,
                Ok(Err(e)) => wrong.push(format!("{name}: {e}: {f:?}")),
                Err(_) => wrong.push(format!("{name}: A PANIC: {f:?}")),
            }
        }
        if t.elapsed().as_secs() > 20 {
            wrong.push(format!("{name}: over 20 seconds: {f:?}"))
        }
    }
}

/// Item 5: every crafted file, and packs with one or more changes behind right checksums.
#[test]
fn damaged_packs_that_open_give_no_panic_and_an_end() {
    let (mut n, mut wrong, mut opened, mut files) = ([0u64; 3], vec![], 0, 0);
    let mut l: Vec<PathBuf> = std::fs::read_dir(folder().join("cases")).unwrap().map(|e| e.unwrap().path()).collect();
    l.sort();
    for f in l {
        files += 1;
        if let Ok(p) = open(std::fs::read(&f).unwrap()) {
            opened += 1;
            let mut qs = questions(&p);
            if p.rows() > 100_000 {
                qs.truncate(12)
            }
            torture(&f.file_name().unwrap().to_string_lossy(), &p, &qs, &mut n, &mut wrong);
        }
    }
    println!("crafted files {files}, opened {opened}, answers {}, errors {}", n[0], n[1]);
    let changes: usize = std::env::var("REVIEW_CHANGES").map_or(6000, |s| s.parse().unwrap());
    let mut r = Rng(std::env::var("REVIEW_SEED").map_or(77, |s| s.parse().unwrap()));
    for (name, bytes) in [("c.pack", std::fs::read(folder().join("normal/c.pack")).unwrap()), ("larger.pack", std::fs::read(folder().join("normal/larger.pack")).unwrap()), ("mine", mine())] {
        let raw = Raw::read(&bytes);
        let good = open(bytes).unwrap();
        let qs = questions(&good);
        let (mut n, mut opened) = ([0u64; 3], 0);
        for i in 0..changes {
            let mut x = raw.clone();
            for _ in 0..1 + r.below(3) {
                match r.below(8) {
                    0 | 1 => {
                        let kind = [DIRECTORY, WORD_PAGES, KEY_PAGES, BLOCKS][r.below(4)];
                        if x.foot.part(kind).is_none() {
                            continue;
                        }
                        let mut p = x.plain(kind);
                        changed(&mut p, &mut r);
                        x.put(kind, &p);
                        break; // a changed table cannot be taken apart again
                    }
                    2..=5 => {
                        let words = r.below(3) == 0;
                        let t = x.tables(words);
                        let list = r.below(t.len());
                        if t[list].is_empty() {
                            continue;
                        }
                        let (k, which) = (r.below(t[list].len()), r.below(2));
                        x.page_of(words, list, k, which, |b, _| changed(b, &mut r));
                    }
                    _ => {
                        let (d, start) = (x.dir(), x.plain(START));
                        let z = &x.bytes[x.at(FRAMES)][..d.frames[0].0[0] as usize];
                        let mut p = zstd::bulk::Decompressor::with_dictionary(&start).unwrap().decompress(z, d.frames[0].0[1] as usize).unwrap();
                        changed(&mut p, &mut r);
                        x.frame(&p);
                    }
                }
            }
            if let Ok(p) = open(x.file()) {
                opened += 1;
                let some: Vec<Filter> = (0..12).map(|_| qs[r.below(qs.len())].clone()).collect();
                torture(&format!("{name}, change {i}"), &p, &some, &mut n, &mut wrong);
            }
        }
        println!("{name}: {changes} changed files, opened {opened}, answers {}, errors {}", n[0], n[1]);
        assert!(opened > changes as u64 / 4 && n[1] > 100);
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong[..wrong.len().min(20)].join("\n"));
}

/// Item 3: a panic in the caller's `Rows` goes to the caller after every thread ended, and an error of one pack does
/// not stop the others.
#[test]
fn a_panic_and_an_error_leave_no_thread() {
    static IN: AtomicU64 = AtomicU64::new(0);
    static ASKED: AtomicU64 = AtomicU64::new(0);
    struct In;
    impl Drop for In {
        fn drop(&mut self) {
            IN.fetch_sub(1, Relaxed);
        }
    }
    struct Bad(bool);
    impl Rows for Bad {
        fn dead(&self, p: usize) -> Option<&Bits> {
            IN.fetch_add(1, Relaxed);
            ASKED.fetch_add(1, Relaxed);
            let _in = In;
            if p == 3 && self.0 {
                panic!("the caller")
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
            None
        }
        fn start(&self, _: usize, _: usize) -> Res<i64> {
            Ok(0)
        }
        fn fact(&self, p: usize, _: &Filter) -> Res<Bits> {
            if p >= 3 { bad(format!("pack {p}")) } else { Ok(Bits::full(1000)) }
        }
    }
    let p = open(mine()).unwrap();
    let packs = vec![&p; 200];
    let text = Some(Text::Phrase("the order 3 of the user".into()));
    let q = Question::new(&Filter { text: text.clone(), ..Default::default() }).unwrap();
    std::panic::set_hook(Box::new(|_| ()));
    for _ in 0..20 {
        assert!(catch_unwind(AssertUnwindSafe(|| q.count(&packs, &Bad(true), &Limits { threads: 8, ..Default::default() }))).is_err());
        assert_eq!(IN.load(Relaxed), 0, "a thread is still in the caller");
    }
    let _ = std::panic::take_hook();
    // The error of the FIRST pack, every time; and how many packs are asked after it.
    let q = Question::new(&Filter { text, kind: Some("x".into()), ..Default::default() }).unwrap();
    for threads in [1, 2, 8, 64] {
        ASKED.store(0, Relaxed);
        let e = q.count(&packs, &Bad(false), &Limits { threads, ..Default::default() }).unwrap_err().to_string();
        assert_eq!(e, "pack: pack 3");
        println!("{threads} threads: an error of pack 3 of 200; packs asked: {}", ASKED.load(Relaxed));
    }
}

/// Item 3: no thread can be made. The child process has a limit of processes; it runs as user 65534 (a limit does not
/// hold for root).
#[test]
fn no_thread_left() {
    if std::env::var("REVIEW_CHILD").is_ok() {
        let p = open(mine()).unwrap();
        let packs = vec![&p; 64];
        let q = Question::new(&Filter { text: Some(Text::Phrase("the order".into())), ..Default::default() }).unwrap();
        match catch_unwind(AssertUnwindSafe(|| q.count(&packs, &Any, &Limits { threads: 4, ..Default::default() }))) {
            Ok(Ok((n, _))) => println!("CHILD an answer {n}"),
            Ok(Err(e)) => println!("CHILD an error {e}"),
            Err(_) => println!("CHILD A PANIC"),
        }
        return;
    }
    let exe = std::env::temp_dir().join(format!("review-child-{}", std::process::id()));
    std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
    // `--test-threads=1` runs the test on one thread more than main: 2 threads. The limit leaves room for one more.
    for limit in [20, 3] {
        let o = std::process::Command::new("setpriv").args(["--reuid=65534", "--regid=65534", "--clear-groups", "prlimit", &format!("--nproc={limit}")]).arg(&exe).args(["no_thread_left", "--exact", "--nocapture", "--test-threads=1"]).env("REVIEW_CHILD", "1").output().unwrap();
        let s = String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
        println!("limit of {limit} threads: {}", s.lines().filter(|l| l.contains("CHILD") || l.contains("panicked") || l.contains("failed to spawn")).collect::<Vec<_>>().join(" | "));
    }
    let _ = std::fs::remove_file(exe);
}

/// The engine refuses a filter of 33 levels (`query::check_levels`). Does `Question::new`?
#[test]
fn a_deep_filter() {
    let deep = |n: usize| (0..n).fold(Filter { text: Some(Text::Words("the".into())), ..Default::default() }, |f, _| Filter { not: Some(Box::new(f)), ..Default::default() });
    let d = std::env::temp_dir().join(format!("review-deep-{}", std::process::id()));
    let st = magpiedb::Store::open(&d, magpiedb::Options { durability: magpiedb::Durability::None, ..Default::default() }).unwrap();
    for n in [10, 31, 32, 33, 40, 200] {
        let f = deep(n);
        println!("{} levels: engine {:?}, search {:?}", n + 1, st.count(&f).map_err(|e| e.to_string().chars().take(60).collect::<String>()), Question::new(&f).map(|_| ()).map_err(|e| e.to_string()));
    }
    drop(st);
    let _ = std::fs::remove_dir_all(d);
}
/// Two texts that are refused, in one filter: the words of which one?
#[test]
fn the_words_of_two_refusals() {
    let d = std::env::temp_dir().join(format!("review-two-{}", std::process::id()));
    let st = magpiedb::Store::open(&d, magpiedb::Options { durability: magpiedb::Durability::None, ..Default::default() }).unwrap();
    let t = |s: &str| Filter { text: Some(Text::Words(s.into())), ..Default::default() };
    let f = Filter { and: vec![t("--")], ..t("++") };
    println!("engine: {:?}\nsearch: {:?}", st.count(&f).map_err(|e| e.to_string()), Question::new(&f).map(|_| ()).map_err(|e| e.to_string()));
    drop(st);
    let _ = std::fs::remove_dir_all(d);
}
