//! The tests of the review of the pack join (`review/pack-join.md` on the branch `claude/review-pack-join`), moved into
//! the crate. They share no line with the tests of the builders. What each finding was, and its fix:
//! `docs/pack-join-fixes.md`. `c_files_by_hand` of the review is here one test for each finding (`c1_` to `c4_`).
//! Run: `cargo test --release -p magpiedb --test pack_file_findings -- --nocapture --test-threads=1`
//! `REVIEW_SEEDS=from..to` (random packs), `REVIEW_CHANGES=n` (changed files). Made-up text only.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;

use magpiedb::internals::pack::check::{self, Checked, Text};
use magpiedb::internals::pack::format::*;
use magpiedb::internals::pack::read::Pack;
use magpiedb::internals::pack::write::{Made, Over, Room, Shape, Writer, MAX_ROW, ROOM, SHAPE};
use tantivy::tokenizer::TokenStream;

// ---- an allocator that counts the bytes of this thread ----
struct Count;
thread_local! { static ON: Cell<bool> = const { Cell::new(false) }; static LIVE: Cell<i64> = const { Cell::new(0) }; static PEAK: Cell<i64> = const { Cell::new(0) }; }
fn add(n: i64) {
    let _ = ON.try_with(|on| if on.get() {
        let l = LIVE.with(|l| { l.set(l.get() + n); l.get() });
        PEAK.with(|p| p.set(p.get().max(l)))
    });
}
unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 { add(l.size() as i64); unsafe { System.alloc(l) } }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) { add(-(l.size() as i64)); unsafe { System.dealloc(p, l) } }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 { add(n as i64 - l.size() as i64); unsafe { System.realloc(p, l, n) } }
}
#[global_allocator]
static COUNT: Count = Count;
/// The most bytes that this thread held in `f`.
fn peak<T>(f: impl FnOnce() -> T) -> (T, usize) {
    LIVE.with(|l| l.set(0)); PEAK.with(|l| l.set(0)); ON.with(|o| o.set(true));
    let x = f();
    ON.with(|o| o.set(false));
    (x, PEAK.with(|p| p.get()).max(0) as usize)
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 { // xorshift64*
        self.0 ^= self.0 >> 12; self.0 ^= self.0 << 25; self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn new(s: u64) -> Rng { let mut r = Rng(s.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xA5A5_1234); if r.0 == 0 { r.0 = 1 } for _ in 0..4 { r.next(); } r }
    fn to(&mut self, n: usize) -> usize { ((self.next() >> 11) % n.max(1) as u64) as usize }
    fn yes(&mut self, n: usize) -> bool { self.to(n) == 0 }
}
struct Dir(PathBuf);
impl Dir {
    fn new() -> Dir {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!("review-pack-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    fn f(&self) -> PathBuf { self.0.join("p") }
}
impl Drop for Dir { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

#[derive(Clone, Debug)]
struct Row { i: String, o: String, at: i64 }

fn write(dir: &Dir, traces: &[Vec<Row>], shape: Shape) -> Res<(Vec<Row>, Made)> {
    let mut w = Writer::new(&dir.0, shape)?;
    let mut rows: BTreeMap<u32, Row> = BTreeMap::new();
    for t in traces {
        let over = t.iter().try_fold(None, |a: Option<Over>, r| -> Res<_> { if a.is_some() { Ok(a) } else { w.row(&r.i, &r.o, r.at) } })?;
        if over.is_some() { continue }
        for (n, r) in w.end_trace()?.iter().zip(t) { assert!(rows.insert(*n, r.clone()).is_none(), "a row number twice") }
    }
    let made = w.finish(&dir.f(), 9, 2)?;
    assert!(rows.keys().copied().eq(0..rows.len() as u32), "row numbers with a hole");
    Ok((rows.into_values().collect(), made))
}
fn full_check(dir: &Dir, src: &[Row]) -> Res<Checked> {
    check::check(&dir.f(), &dir.0, 9, 2, src.len() as u32, &mut |n: u32| Ok(src.get(n as usize).map(|r| Text { input: r.i.clone(), output: r.o.clone(), started_at: r.at })))
}

type Lists = (Vec<(Vec<u8>, Option<u32>, Vec<usize>)>, Vec<(usize, (u32, u32), Option<u32>, Vec<usize>)>);
/// Reads every byte that the reader can read. An error of any call is the error of the file.
fn read(b: &[u8], id: u64, gen: u32) -> Res<(Vec<(Vec<u8>, Vec<u8>)>, Lists, Pack)> {
    let p = Pack::open(Box::new(b.to_vec()), id, gen)?;
    p.whole()?;
    let mut texts = vec![];
    for f in 0..p.frames().len() {
        let u = p.frame(f)?;
        for r in u.rows() {
            let mut i = vec![];
            assert!(u.input(r, &mut i) && std::str::from_utf8(&i).is_ok() && u.input_len(r) == Some(i.len()));
            texts.push((i, u.output(r).unwrap().to_vec()));
        }
    }
    let l = RefCell::new((vec![], vec![]));
    let all = |b: &Bits| b.iter(0, p.rows()).collect::<Vec<_>>();
    p.all_lists(|w, r, c| l.borrow_mut().0.push((w.to_vec(), c, all(r))), |n, k, r, _, c| l.borrow_mut().1.push((n, k, c, all(r))))?;
    for i in 0..p.blocks() { p.block_rows(i, &mut Bits::new(p.rows()))? }
    Ok((texts, l.into_inner(), p))
}

/// Everything that a pack says against the source rows, counted by brute force from the analyzer.
fn compare(tag: &str, src: &[Row], b: &[u8], r: &mut Rng) -> usize {
    let (texts, (words, keys), p) = read(b, 9, 2).unwrap_or_else(|e| panic!("{tag}: {e}"));
    assert_eq!(texts.len(), src.len(), "{tag}");
    for (n, (s, g)) in src.iter().zip(&texts).enumerate() { assert!(s.i.as_bytes() == g.0 && s.o.as_bytes() == g.1, "{tag}: row {n} is another text") }
    for (f, x) in p.frames().iter().enumerate() {
        let mask = p.frame(f).unwrap().mask();
        for n in p.frame_rows(f) {
            assert!(x.earliest <= src[n].at && src[n].at <= x.latest, "{tag}: the time of row {n}");
            for c in src[n].i.chars().chain(src[n].o.chars()) { let need = match c { 'ß' | 'ẞ' => 1, 'İ' => 2, '\u{212A}' => 4, _ => 0 }; assert_eq!(need & !mask, 0, "{tag}: mask") }
            assert_eq!(p.frame_of(n), Some(f)); assert!(p.run_rows(p.run_of(n).unwrap()).contains(&n));
        }
    }
    let mut a = magpiedb::internals::analyzer();
    // tok[row][text][position] = the words there
    let tok: Vec<[BTreeMap<usize, Vec<String>>; 2]> = src.iter().map(|s| [&s.i, &s.o].map(|t| { let (mut m, mut ts) = (BTreeMap::<usize, Vec<String>>::new(), a.token_stream(t)); while ts.advance() { m.entry(ts.token().position).or_default().push(ts.token().text.clone()) } m })).collect();
    let mut l1: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
    for (n, t) in tok.iter().enumerate() { for w in t.iter().flat_map(|m| m.values().flatten()) { l1.entry(w).or_default().insert(n); } }
    assert_eq!(words.len(), l1.len(), "{tag}: number of words");
    let mut common: Vec<Vec<String>> = vec![];
    for ((w, rows), g) in l1.iter().zip(&words) {
        assert!(w.as_bytes() == g.0 && rows.iter().eq(&g.2), "{tag}: the word {w:?}: {:?} / {rows:?}", g.2);
        if let Some(c) = g.2.first().and(g.1) { assert_eq!(c as usize, common.len()); common.push(vec![w.to_string()]) }
    }
    // Some words alone, and some that are not there.
    for _ in 0..words.len().min(8) {
        let w = &words[r.to(words.len())];
        let mut s = Bits::new(p.rows());
        assert_eq!(p.word(&w.0, &mut s).unwrap(), Some(w.1), "{tag}");
        assert_eq!(s.iter(0, p.rows()).collect::<Vec<_>>(), w.2, "{tag}: one word");
        let no = [&w.0[..], b"\x01"].concat();
        assert_eq!(p.word(&no, &mut s).unwrap(), None, "{tag}");
    }
    // One page, some of its keys: the same rows as the whole walk.
    if p.pages(1) > 0 {
        let page = r.to(p.pages(1));
        let (mut ask, m) = (Rng(r.next() | 1), 1 + r.to(4));
        p.page(1, page, |_| Some(ask.yes(m)), |w| { let mut s = Bits::new(p.rows()); w.take(None, &mut s)?; let i = words.binary_search_by(|x| x.0.as_slice().cmp(w.word())).unwrap(); assert_eq!(s.iter(0, p.rows()).collect::<Vec<_>>(), words[i].2, "{tag}: some keys of a page"); Ok(()) }).unwrap();
    }
    // The longer keys, each as its words.
    let mut n_keys = 0;
    for n in 2..=p.lists() {
        let set: BTreeSet<&Vec<String>> = common.iter().collect();
        let mut want: BTreeMap<Vec<String>, BTreeSet<usize>> = BTreeMap::new();
        for (row, t) in tok.iter().enumerate() { for m in t { for q in m.keys() {
            // every choice of n words at q, q+1, .. whose first n-1 and last n-1 are common keys
            let mut c: Vec<Vec<String>> = vec![vec![]];
            for k in 0..n {
                let Some(ws) = m.get(&(q + k)) else { c.clear(); break };
                c = c.iter().flat_map(|x| ws.iter().map(move |w| [&x[..], &[w.clone()]].concat())).collect();
                if k + 2 == n { c.retain(|x| set.contains(x)) }
                if c.is_empty() { break }
            }
            for x in c { if set.contains(&x[1..].to_vec()) { want.entry(x).or_default().insert(row); } }
        } } }
        let mut next = vec![];
        let mut got = BTreeSet::new();
        for (_, (x, y), c, rows) in keys.iter().filter(|k| k.0 == n) {
            let key = [&common[*x as usize][..], &common[*y as usize][n - 2..]].concat();
            let w = want.get(&key).unwrap_or_else(|| panic!("{tag}: list {n} has {key:?}, no text has"));
            if c.is_some() { assert!(w.iter().eq(rows), "{tag}: list {n} {key:?}"); next.push(key.clone()) }
            else {
                assert!(w.iter().all(|r| rows.contains(r)), "{tag}: list {n} {key:?}");
                let runs = |i: &mut dyn Iterator<Item = &usize>| i.map(|r| p.run_of(*r).unwrap()).collect::<BTreeSet<_>>();
                assert_eq!(runs(&mut w.iter()), runs(&mut rows.iter()), "{tag}: runs, list {n} {key:?}");
            }
            assert!(got.insert(key));
        }
        assert_eq!(got.len(), want.len(), "{tag}: keys of list {n}");
        n_keys += got.len();
        common = next;
    }
    for i in 0..p.blocks() {
        let (mut s, t) = (Bits::new(p.rows()), p.block_text(i));
        p.block_rows(i, &mut s).unwrap();
        for n in s.iter(0, p.rows()) { assert!(src[n].i.match_indices(t).next().is_some() && (0..src[n].i.len()).any(|a| src[n].i.as_bytes()[a..].starts_with(t.as_bytes()) && (a == 0 || plain(src[n].i.as_bytes()[a - 1]))), "{tag}: block {i} row {n}") }
    }
    n_keys
}

// ---- random packs ----
const PIECES: &[&str] = &["a", "b", "the", "Error", "n", "nn", "t", "\\n", "\\n", "\\t", "\\", "\\\\", "\\u00e9", "\\u12", " ", " ", " ", " ", "  ", "\n", "\n", ",", ".", ":", "-", "_", "/", "\"", "{", "}", "\0", "\u{7f}", "ß", "ẞ", "İ", "\u{212A}", "k", "ς", "Σ", "é", "e\u{301}", "\u{301}", "漢", "字", "かな", "ไทย", "ก", "한", "국어", "\u{200B}", "🙂", "\u{FFFD}", "\u{10FFFF}", "Ⱥ", "0", "12", "x9", "ﬁ", "ǅ", "हिन्दी"];
fn piece(r: &mut Rng, few: usize) -> String {
    match r.to(60) {
        0 => { let n = [254, 255, 256, 257, 382, 1022, 1023, 1024, 1025][r.to(9)]; "q".repeat(n) }
        1 => "Ⱥ".repeat([85, 126, 127, 128, 341, 512][r.to(6)]),
        2 => format!("\\n{}", "z".repeat([253, 254, 255, 256][r.to(4)])),
        3..=9 => format!("w{} ", r.to(500)),
        _ => { let n = if r.yes(3) { PIECES.len() } else { few }; PIECES[r.to(n)].to_string() }
    }
}
fn text(r: &mut Rng, few: usize, max: usize) -> String { let n = r.to(max + 1); (0..n).map(|_| piece(r, few)).collect() }
fn store(seed: u64) -> (Vec<Vec<Row>>, Shape) {
    let r = &mut Rng::new(seed);
    let few = 2 + r.to(PIECES.len() - 2);
    let shape = Shape {
        room: ROOM,
        frame: [1, 50, 700, 5000, 64 << 10][r.to(5)], start_text: [0, 1, 7, 8, 200, 4 << 20][r.to(6)], page: [1, 40, 900, 32 << 10][r.to(4)], every: 1 + r.to(10), depth: 1 + r.to(16),
        blocks: [0, 100, 3000, MAX_TABLE][r.to(4)], cut: [1, 100, 3000, 1 << 20][r.to(4)], level: [1, 3, 19][if r.yes(20) { 2 } else { r.to(2) }], chunk: [1, 3000, 32 << 20][r.to(3)],
    };
    let prompt: String = (0..r.to(30)).map(|i| if r.yes(3) { format!("{}\n", text(r, few, 8)) } else { format!("rule {i} is here\n") }).collect();
    let times = [0, i64::MIN, i64::MAX, -5, 1_700_000_000_000];
    let mut old: Vec<String> = vec![String::new()];
    let traces = (0..r.to(12)).map(|_| {
        let same = r.yes(6).then(|| text(r, few, 20));
        let base = times[r.to(5)];
        let len = if r.yes(15) { 150 } else { 14 };
        let mut last = String::new();
        (0..1 + r.to(len)).map(|_| {
            let i = match (r.to(9), &same) {
                (_, Some(s)) => s.clone(),
                (0, _) => String::new(),
                (1, _) => text(r, few, 30),
                (2, _) => old[r.to(old.len())].clone(),
                (3, _) => { let mut k = r.to(last.len() + 1); while !last.is_char_boundary(k) { k -= 1 } last[..k].to_string() + &text(r, few, 10) }
                (4, _) => format!("{prompt}{}", text(r, few, 10)),
                (5, _) => format!("{}{prompt}{}", ["x", " ", "\n", "é"][r.to(4)], text(r, few, 5)),
                _ => format!("{last}{}", text(r, few, 12)),
            };
            if i.len() < 20_000 { last = i.clone() } else { last.clear() }
            old.push(i.clone());
            Row { i, o: if r.yes(3) { String::new() } else { text(r, few, 12) }, at: if r.yes(9) { times[r.to(5)] } else { base.saturating_add(r.to(99) as i64) } }
        }).collect()
    }).collect();
    (traces, shape)
}
fn range(name: &str, or: std::ops::Range<u64>) -> std::ops::Range<u64> {
    std::env::var(name).map_or(or, |s| { let (a, b) = s.split_once("..").unwrap(); a.parse().unwrap()..b.parse().unwrap() })
}

#[test]
fn a_random_packs_come_back() {
    let (mut packs, mut rows, mut keys, mut blocks, mut bad) = (0, 0, 0, 0, vec![]);
    for seed in range("REVIEW_SEEDS", 0..2500) {
        let one = catch_unwind(AssertUnwindSafe(|| {
            let (traces, shape) = store(seed);
            let (d, e) = (Dir::new(), Dir::new());
            let (src, made) = write(&d, &traces, shape).unwrap_or_else(|x| panic!("the writer: {x}"));
            write(&e, &traces, shape).unwrap();
            let b = std::fs::read(d.f()).unwrap();
            assert!(b == std::fs::read(e.f()).unwrap(), "two runs gave two files");
            assert_eq!(src.len(), traces.iter().map(Vec::len).sum::<usize>());
            let c = full_check(&d, &src).unwrap_or_else(|x| panic!("the check: {x}"));
            assert_eq!(c.rows as usize, src.len());
            assert_eq!(std::fs::read_dir(&d.0).unwrap().count(), 1, "temporary files are left");
            let k = compare("", &src, &b, &mut Rng::new(seed ^ 77));
            (src.len(), k, made.blocks)
        }));
        match one {
            Ok((n, k, m)) => { packs += 1; rows += n; keys += k; blocks += m }
            Err(e) => bad.push(format!("seed {seed}: {}", e.downcast_ref::<String>().cloned().unwrap_or_default().chars().take(300).collect::<String>())),
        }
    }
    println!("random packs {packs}, rows {rows}, longer keys {keys}, blocks {blocks}, bad {}", bad.len());
    assert!(bad.is_empty(), "{:#?}", &bad[..bad.len().min(20)]);
}

#[test]
fn b_the_edges() {
    let row = |i: String, o: String, at| Row { i, o, at };
    let small = Shape { level: 1, ..SHAPE };
    let fill = |n: usize, r: &mut Rng| { let mut s = String::new(); while s.len() < n { s += &format!("k{} ", r.to(3000)) } s.truncate(n); s };
    let r = &mut Rng::new(5);
    let big = fill(MAX_ROW, r);
    let half = big[..MAX_ROW / 2].to_string();
    let uni = "é".repeat(MAX_ROW / 2);
    let cases: Vec<(&str, Vec<Vec<Row>>, usize)> = vec![
        ("no trace", vec![], 0),
        ("one empty row", vec![vec![row("".into(), "".into(), 0)]], 1),
        ("largest input", vec![vec![row(big.clone(), "".into(), 0)]], 1),
        ("largest output", vec![vec![row("".into(), big.clone(), 0)]], 1),
        ("largest, both, three equal rows", vec![vec![row(half.clone(), half.clone(), 0); 3]], 3),
        ("largest, then one byte over", vec![vec![row(big.clone(), "".into(), 0)], vec![row(big.clone(), "x".into(), 0)], vec![row("after".into(), "".into(), 0)]], 2),
        ("one word of 4 MiB", vec![vec![row("x".repeat(MAX_ROW), "".into(), 0), row("x y".into(), "".into(), 0)]], 2),
        ("not ASCII, 4 MiB", vec![vec![row(uni, "".into(), 0), row("é".into(), "".into(), 0)]], 2),
        ("65,536 equal rows", vec![vec![row(half[..300].into(), "yes".into(), 7); 65_536]], 65_536),
        ("65,536 rows", vec![(0..65_536).map(|n| row(format!("r{} x{}", n % 700, n % 9), if n % 5 == 0 { "ok ß".into() } else { String::new() }, n as i64)).collect()], 65_536),
        ("65,537 rows stay out", vec![vec![row("a".into(), "".into(), 0); 65_537], vec![row("b".into(), "".into(), 0)]], 1),
    ];
    for (name, traces, n) in cases {
        let d = Dir::new();
        let (src, made) = write(&d, &traces, small).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(src.len(), n, "{name}");
        full_check(&d, &src).unwrap_or_else(|e| panic!("{name}: {e}"));
        let b = std::fs::read(d.f()).unwrap();
        if n > 60_000 || b.len() > 3_000_000 {
            let (t, (w, _), _) = read(&b, 9, 2).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(t.iter().zip(&src).all(|(a, s)| a.0 == s.i.as_bytes() && a.1 == s.o.as_bytes()), "{name}");
            for (x, _, rows) in &w { let x = std::str::from_utf8(x).unwrap(); if x.len() > 2 { assert!(rows.iter().take(50).all(|n| src[*n].i.contains(x) || src[*n].o.contains(x) || x == "ss"), "{name}: {x}") } }
        } else { compare(name, &src, &b, r); }
        println!("edge {name}: rows {n}, runs {}, frames {}, file {}", made.runs, made.frames, b.len());
    }
}

// ---- files taken apart and put together again, right checksums ----
#[derive(Clone)]
struct Pg { first: Vec<u8>, before: u64, names: Vec<u8>, s: [Vec<u8>; 3] }
#[derive(Clone)]
struct File { foot: Footer, start: Vec<u8>, frames: Vec<(Vec<u8>, [u64; 3])>, runs: Vec<[u64; 2]>, lists: Vec<Vec<Pg>>, blocks: Option<Vec<u8>>, dir_tail: Vec<u8> }
fn unz(z: &[u8], n: u64) -> Vec<u8> { zstd::bulk::decompress(z, n as usize).unwrap() }
fn z(b: &[u8]) -> Vec<u8> { zstd::bulk::compress(b, 1).unwrap() }
impl File {
    fn open(b: &[u8]) -> File {
        let foot = Footer::read(b.len() as u64, |a, n| Ok(b[a as usize..a as usize + n].to_vec())).unwrap();
        let of = |k: u16| foot.part(k).map(|p| (&b[p.at as usize..(p.at + p.len) as usize], p.plain));
        let start = unz(of(START).unwrap().0, of(START).unwrap().1);
        let d = unz(of(DIRECTORY).unwrap().0, of(DIRECTORY).unwrap().1);
        let (mut d, mut fr, mut frames) = (d.as_slice(), of(FRAMES).unwrap().0, vec![]);
        let v = |b: &mut &[u8]| vget(b).unwrap();
        for _ in 0..foot.frames {
            let (len, pl, runs, lo, hi) = (v(&mut d), v(&mut d), v(&mut d), v(&mut d), v(&mut d));
            get32(&mut d).unwrap();
            let one = cut(&mut fr, len as usize).unwrap();
            frames.push((zstd::bulk::Decompressor::with_dictionary(&start).unwrap().decompress(one, pl as usize).unwrap(), [runs, lo, hi]));
        }
        let runs = (0..foot.runs).map(|_| [v(&mut d), v(&mut d)]).collect();
        let mut lists = vec![];
        for (t, nk, rk) in [(WORD_PAGES, WORD_NAMES, WORD_ROWS), (KEY_PAGES, KEY_NAMES, KEY_ROWS)] {
            let Some((tb, n)) = of(t) else { continue };
            let tb = unz(tb, n);
            let (mut t, mut names, mut rows) = (tb.as_slice(), of(nk).unwrap().0, of(rk).unwrap().0);
            let n = if nk == WORD_NAMES { 1 } else { let n = v(&mut t); v(&mut t); n };
            for _ in 0..n {
                lists.push((0..v(&mut t)).map(|_| {
                    let f = t;
                    let (_, y) = (v(&mut t), v(&mut t));
                    if nk == WORD_NAMES { cut(&mut t, y as usize).unwrap(); }
                    let first = f[..f.len() - t.len()].to_vec();
                    let x: Vec<u64> = (0..7).map(|_| v(&mut t)).collect();
                    cut(&mut t, 8).unwrap();
                    let (a, c) = (unz(cut(&mut names, x[1] as usize).unwrap(), x[2]), unz(cut(&mut rows, x[3] as usize).unwrap(), x[4]));
                    let (p, q) = (x[5] as usize, (x[5] + x[6]) as usize);
                    Pg { first, before: x[0], names: a, s: [c[..p].to_vec(), c[p..q].to_vec(), c[q..].to_vec()] }
                }).collect());
            }
        }
        let blocks = of(BLOCKS).map(|(b, n)| unz(b, n));
        File { foot, start, frames, runs, lists, blocks, dir_tail: vec![] }
    }
    /// `odd`: what happens to the packed bytes of block number `.0` (counted as they are made).
    fn bytes(&self, odd: Option<(usize, fn(&[u8]) -> Vec<u8>)>) -> Vec<u8> {
        let n = Cell::new(0);
        let pack = |b: Vec<u8>| { let i = n.get(); n.set(i + 1); match odd { Some((k, f)) if k == i => f(&b), _ => b } };
        let mut parts: Vec<(u16, Vec<u8>, u64)> = vec![];
        let (mut fr, mut dir) = (vec![], vec![]);
        for (b, x) in &self.frames {
            let mut c = if self.start.is_empty() { zstd::bulk::Compressor::new(1) } else { zstd::bulk::Compressor::with_dictionary(1, &self.start) }.unwrap();
            let one = pack(c.compress(b).unwrap());
            for x in [one.len() as u64, b.len() as u64, x[0], x[1], x[2]] { vput(&mut dir, x) }
            dir.extend(crc32fast::hash(&one).to_le_bytes());
            fr.extend(one);
        }
        for x in self.runs.iter().flatten() { vput(&mut dir, *x) }
        dir.extend(&self.dir_tail);
        parts.push((FRAMES, fr, 0));
        let mut tables = vec![];
        for (i, k) in [(0..1, [WORD_NAMES, WORD_ROWS]), (1..self.lists.len(), [KEY_NAMES, KEY_ROWS])] {
            if k[0] == KEY_NAMES && self.foot.part(KEY_PAGES).is_none() { continue }
            let (mut names, mut rows, mut t) = (vec![], vec![], vec![]);
            if k[0] == KEY_NAMES { vput(&mut t, i.len() as u64); vput(&mut t, KEY_KIND) }
            for l in &self.lists[i] {
                vput(&mut t, l.len() as u64);
                for p in l {
                    t.extend(&p.first);
                    let r = p.s.concat();
                    let (a, c) = (pack(z(&p.names)), pack(z(&r)));
                    for x in [p.before, a.len() as u64, p.names.len() as u64, c.len() as u64, r.len() as u64, p.s[0].len() as u64, p.s[1].len() as u64] { vput(&mut t, x) }
                    t.extend(crc32fast::hash(&a).to_le_bytes()); t.extend(crc32fast::hash(&c).to_le_bytes());
                    names.extend(a); rows.extend(c);
                }
            }
            parts.push((k[0], names, 0)); parts.push((k[1], rows, 0));
            tables.push((if k[0] == KEY_NAMES { KEY_PAGES } else { WORD_PAGES }, t));
        }
        if let Some(b) = &self.blocks { tables.push((BLOCKS, b.clone())) }
        tables.push((START, self.start.clone())); tables.push((DIRECTORY, dir));
        for (k, b) in tables { let n = b.len() as u64; parts.push((k, pack(z(&b)), n)) }
        let (mut f, mut at) = (self.foot.clone(), 0);
        f.parts = parts.iter().map(|(k, b, n)| { at += b.len() as u64; Piece { kind: *k, flags: (*k > 6) as u16, crc: crc32fast::hash(b), at: at - b.len() as u64, len: b.len() as u64, plain: *n } }).collect();
        let mut o: Vec<u8> = parts.into_iter().flat_map(|p| p.1).collect();
        o.extend(f.bytes());
        o
    }
}
/// What the reader and the check (the form alone) say of one file. Err: a panic, or an error that is not `Wrong`.
fn verdicts(d: &Dir, b: &[u8]) -> [Result<(), String>; 2] {
    std::fs::write(d.f(), b).unwrap();
    let say = |x: std::thread::Result<Res<()>>| match x { Ok(Ok(())) => Ok(()), Ok(Err(Fault::Wrong(m))) => Err(m), Ok(Err(Fault::Limit(m))) => Err(format!("ROOM {m}")), Ok(Err(e)) => Err(format!("ODD {e}")), Err(_) => Err("PANIC".into()) };
    [say(catch_unwind(AssertUnwindSafe(|| read(b, 9, 2).map(|_| ())))), say(catch_unwind(AssertUnwindSafe(|| check::check_named(&d.f(), &d.0, 9, 2).map(|_| ()))))]
}
fn good() -> (Dir, Vec<Row>, File) {
    let d = Dir::new();
    let r = &mut Rng::new(3);
    let traces: Vec<Vec<Row>> = (0..12).map(|t| { let mut s = String::from("You are an agent of the shop. Do the work well and say so.\nAnswer in short words, always, for all of the people.\nNever give a price that the list of the shop does not have, and never say that a thing is there when it is not.\nAsk one question at a time, wait for the answer, and then go on with the work.\n"); (0..1 + r.to(6)).map(|k| { s += &format!("the red fox {} runs ", r.to(5)); Row { i: s.clone(), o: format!("ok fox {t}"), at: 100 * t + k as i64 } }).collect() }).collect();
    let (src, _) = write(&d, &traces, Shape { frame: 200, page: 60, start_text: 300, depth: 4, every: 4, ..SHAPE }).unwrap();
    let f = File::open(&std::fs::read(d.f()).unwrap());
    (d, src, f)
}
/// What the three say of one file made by hand: the reader, the check of the form, the check with the source. Gives the
/// name back when they differ: one side takes the form and the other refuses it, a panic, an error that is not `Wrong`,
/// or a check before a publish that passes a file that the reader refuses.
fn sides(d: &Dir, name: &str, b: Vec<u8>, src: Option<&[Row]>) -> Option<String> {
    sides_of(d, name, b, src, None)
}
/// `refused`: the file must be refused by both (Some(true)) or taken by both (Some(false)). The two have ONE function for
/// each rule of form since the fixes, so they agree also when that function is wrong: "they say the same" is not enough
/// for a file by hand. (A planted bug showed it: a sum of runs that wraps again was taken by both.)
fn sides_of(d: &Dir, name: &str, b: Vec<u8>, src: Option<&[Row]>, refused: Option<bool>) -> Option<String> {
    let v = verdicts(d, &b);
    if let Some(no) = refused {
        if v.iter().any(|x| x.is_err() != no) {
            println!("{name}\n    reader: {:?}\n    check_named: {:?}", v[0], v[1]);
            return Some(format!("{name}: must be {} by both", if no { "refused" } else { "taken" }));
        }
    }
    let full = src.map(|s| full_check(d, s).map(|_| ()).map_err(|e| e.to_string()));
    println!("{name}\n    reader: {:?}\n    check_named: {:?}\n    check with the source: {full:?}", v[0], v[1]);
    let differ = v[0].is_ok() != v[1].is_ok() || v.iter().any(|x| x.as_ref().is_err_and(|m| m == "PANIC" || m.starts_with("ODD"))) || full.is_some_and(|x| x.is_ok() && v[0].is_err());
    differ.then(|| name.to_string())
}
fn numbers(s: &[u8]) -> Vec<u64> { let (mut s, mut o) = (s, vec![]); while !s.is_empty() { o.push(vget(&mut s).unwrap()) } o }

/// Finding 1 of the review. RUNS of a key go back by a step near 2^64: a sum that wraps reads them as rising. The reader
/// refuses the file; the check passed it, also with the right source (a sum of hashes sees no order), and stopped a debug
/// build. One file for a word, one for a longer key, one for a popular block, and two for the numbers of a longer key
/// that wrap in the same way.
#[test]
fn c1_runs_that_go_back_by_a_step_near_2_64() {
    let (d, src, f) = good();
    assert!(sides_of(&d, "nothing changed", f.bytes(None), Some(&src), Some(false)).is_none());
    let wrong = |d: &Dir, name: &str, b: Vec<u8>, src: Option<&[Row]>| sides_of(d, name, b, src, Some(true));
    let mut bad = vec![];
    // A key of the list with two runs or more whose first two ENDS say "all rows": its first two runs change places.
    let back = |pages: &mut Vec<Pg>, words: bool, common_only: bool| -> bool {
        for p in pages {
            let (mut names, mut at, mut at_ends) = (p.names.as_slice(), 0, 0);
            while !names.is_empty() {
                if words { vget(&mut names).unwrap(); let n = vget(&mut names).unwrap(); cut(&mut names, n as usize).unwrap(); } else { vget(&mut names).unwrap(); vget(&mut names).unwrap(); }
                let c = vget(&mut names).unwrap();
                let (runs, has_ends) = ((c >> 1) as usize, words || c & 1 == 1);
                let (a, e) = (numbers(&p.s[0]), numbers(&p.s[1]));
                if runs >= 2 && (!common_only || has_ends) && (!has_ends || e[at_ends..at_ends + 2] == [0, 0]) {
                    let (x, y) = (a[at], a[at] + 1 + a[at + 1]); // run numbers x < y; now y first, then x
                    let mut a = a.clone();
                    a[at] = y; a[at + 1] = x.wrapping_sub(y + 1);
                    if runs > 2 { a[at + 2] += y - x } // the third run stays where it is
                    p.s[0].clear(); a.iter().for_each(|x| vput(&mut p.s[0], *x));
                    return true;
                }
                at += runs;
                if has_ends { at_ends += runs }
            }
        }
        false
    };
    let mut g = f.clone();
    assert!(back(&mut g.lists[0], true, false));
    bad.extend(wrong(&d, "a word names its two runs in the wrong order (a step near 2^64)", g.bytes(None), Some(&src)));
    let mut g = f.clone();
    assert!(back(&mut g.lists[1], false, true));
    bad.extend(wrong(&d, "a common key of list 2 names its two runs in the wrong order", g.bytes(None), Some(&src)));
    let mut g = f.clone();
    assert!((1..g.lists.len()).any(|l| back(&mut g.lists[l], false, false)));
    bad.extend(wrong(&d, "a longer key names its two runs in the wrong order", g.bytes(None), Some(&src)));
    // A popular block: the block of the good file with two runs, the second one a step near 2^64 before the first.
    let mut g = f.clone();
    let b = g.blocks.clone().unwrap();
    let mut r = b.as_slice();
    assert!(vget(&mut r).unwrap() >= 1);
    let len = vget(&mut r).unwrap() as usize;
    let text = cut(&mut r, len).unwrap().to_vec();
    let mut one = vec![1];
    vput(&mut one, len as u64); one.extend(&text);
    let mut s0 = vec![]; vput(&mut s0, 3); vput(&mut s0, 0u64.wrapping_sub(3)); // run 3, then run 1
    for x in [2, s0.len() as u64, 2, 0] { vput(&mut one, x) }
    one.extend(&s0); one.extend([0, 0]);
    g.blocks = Some(one);
    bad.extend(wrong(&d, "a popular block names its two runs in the wrong order", g.bytes(None), None));
    // The two numbers of a longer key, x and y: after a key with x and y over 0, a step of 2^64 - 1. A sum of 64 bits
    // reads it as one less. In a release the order of the keys refuses that; a debug build stopped at the sum.
    for (name, step) in [("x", [u64::MAX, 0]), ("y", [0, u64::MAX])] {
        let mut g = f.clone();
        let mut done = false;
        for p in &mut g.lists[1] {
            let (mut names, mut key) = (p.names.as_slice(), (0u64, 0u64));
            while !names.is_empty() && !done {
                let (dx, dy) = (vget(&mut names).unwrap(), vget(&mut names).unwrap());
                key = (key.0 + dx, if dx == 0 { key.1 + dy } else { dy });
                vget(&mut names).unwrap();
                done = key.0 > 0 && key.1 > 0;
            }
            if done {
                let keep = p.names.len() - names.len();
                p.names.truncate(keep);
                for x in [step[0], step[1], 2] { vput(&mut p.names, x) }
                break;
            }
        }
        assert!(done);
        bad.extend(wrong(&d, &format!("a longer key whose {name} takes a step of 2^64 - 1"), g.bytes(None), None));
    }
    println!("differ: {bad:#?}");
    assert!(bad.is_empty(), "{} files on which the sides differ: {bad:#?}", bad.len());
}

// A dictionary id field in the header of a zstd frame: of 1, 2 or 4 bytes that say 0, and of 1 byte that says 7.
fn id_field(z: &[u8], bits: u8, bytes: usize, first: u8) -> Vec<u8> { let mut z = z.to_vec(); let at = if z[4] & 0x20 != 0 { 5 } else { 6 }; z[4] |= bits; for _ in 1..bytes { z.insert(at, 0) } z.insert(at, first); z }
fn id0(z: &[u8]) -> Vec<u8> { id_field(z, 1, 1, 0) }
fn id0_of_two_bytes(z: &[u8]) -> Vec<u8> { id_field(z, 2, 2, 0) }
fn id0_of_four_bytes(z: &[u8]) -> Vec<u8> { id_field(z, 3, 4, 0) }
fn id7(z: &[u8]) -> Vec<u8> { id_field(z, 1, 1, 7) }
/// The last byte of the packed block is gone; and one byte more at its end.
fn cut_short(z: &[u8]) -> Vec<u8> { z[..z.len() - 1].to_vec() }
fn one_more(z: &[u8]) -> Vec<u8> { [z, &[0][..]].concat() }

/// Finding 2 of the review. The header of a zstd frame has a dictionary id field, and the field says 0. zstd's own
/// question "which dictionary" answers "none" for it. 3.1: "no dictionary id in its header". The reader refuses the
/// file; the check passed it.
#[test]
fn c2_a_dictionary_id_field_that_says_0() {
    let (d, src, f) = good();
    let mut bad = vec![];
    let n = f.frames.len();
    for (size, change) in [(1, id0 as fn(&[u8]) -> Vec<u8>), (2, id0_of_two_bytes), (4, id0_of_four_bytes)] {
        for (name, block) in [("a frame", 0), ("a page of words", n), ("a page of rows", n + 1)] {
            let b = f.bytes(Some((block, change)));
            // Both must refuse it: the two have one function for a packed block now, so they agree also when it is wrong.
            if verdicts(&d, &b).iter().any(|v| v.is_ok()) { bad.push(format!("{name}, {size} bytes: a side takes it")) }
            bad.extend(sides(&d, &format!("{name} whose zstd header has a dictionary id field of {size} bytes that says 0"), b, Some(&src)));
        }
    }
    println!("differ: {bad:#?}");
    assert!(bad.is_empty(), "{} files on which the sides differ: {bad:#?}", bad.len());
}

/// Finding 3 of the review. A key that is in no run: a word, a common word, a longer key, a common longer key. The check
/// refuses the file ("a key of a pack is in no run"); the reader opened it and gave the key with no row.
#[test]
fn c3_a_key_that_is_in_no_run() {
    let (d, src, f) = good();
    let mut bad = vec![];
    for (name, list, tail) in [("a word that is in no run", 0, &[0u8, 2, b'z', b'z', 0][..]), ("a common word that is in no run", 0, &[0, 2, b'z', b'z', 1]), ("a longer key that is in no run", 1, &[0, 1, 0]), ("a common longer key that is in no run", 1, &[0, 1, 1])] {
        let mut g = f.clone();
        g.lists[list].last_mut().unwrap().names.extend(tail);
        let b = g.bytes(None);
        let v = verdicts(&d, &b);
        bad.extend(sides(&d, name, b, Some(&src)));
        // Both must refuse it: a file that both take would also be "the same verdict".
        if v[0].is_ok() { bad.push(format!("{name}: the reader takes it")) }
    }
    println!("differ: {bad:#?}");
    assert!(bad.is_empty(), "{} files on which the sides differ: {bad:#?}", bad.len());
}

/// A key of list 3 whose two parts do not follow each other (3.7: x is the first two words, y the last two, so the
/// second word of x is the first of y). Both sides must refuse it. The key is not common and in one run, so no other
/// rule of form can refuse the file. A planted bug showed that no file by hand had this rule alone: before the fixes
/// only a DIFFERENCE of the two sides showed it, and now they have one function for it.
#[test]
fn c5_a_key_whose_two_parts_do_not_follow_each_other() {
    // One sentence in every trace and one word of its own: a list 3 with fewer keys than list 2, so it is kept.
    let d = Dir::new();
    let traces: Vec<Vec<Row>> = (0..6).map(|t| vec![Row { i: format!("the red fox runs to an old barn and sleeps in its hay for one night t{t}"), o: "ok".into(), at: t }]).collect();
    let (src, _) = write(&d, &traces, Shape { frame: 100, page: 80, every: 2, depth: 4, level: 1, ..SHAPE }).unwrap();
    let f = File::open(&std::fs::read(d.f()).unwrap());
    assert!(f.lists.len() == 4, "lists 1 to 4");
    // The keys of a longer list, with "common".
    let keys = |pages: &[Pg]| -> Vec<((u64, u64), bool)> {
        let mut out = vec![];
        for p in pages {
            let (mut names, mut key) = (p.names.as_slice(), (0u64, 0u64));
            while !names.is_empty() {
                let (dx, dy) = (vget(&mut names).unwrap(), vget(&mut names).unwrap());
                key = (key.0 + dx, if dx == 0 { key.1 + dy } else { dy });
                out.push((key, vget(&mut names).unwrap() & 1 == 1));
            }
        }
        out
    };
    // The two parts of each common key of list 2, and the last key of list 3.
    let parts: Vec<(u64, u64)> = keys(&f.lists[1]).into_iter().filter(|k| k.1).map(|k| k.0).collect();
    let last = keys(&f.lists[2]).last().expect("list 3 has a key").0;
    let n = parts.len() as u64;
    let mut made = 0;
    for follows in [true, false] {
        // The first key after the last one of the list whose parts follow each other, or do not; no text has either.
        let Some((x, y)) = (last.0..n).flat_map(|x| (if x == last.0 { last.1 + 1 } else { 0 }..n).map(move |y| (x, y))).find(|(x, y)| (parts[*x as usize].1 == parts[*y as usize].0) == follows) else { continue };
        let mut g = f.clone();
        let p = g.lists[2].last_mut().unwrap();
        for v in [x - last.0, if x == last.0 { y - last.1 } else { y }, 2] { vput(&mut p.names, v) }
        vput(&mut p.s[0], 0); // in run 0, and not common: RUNS alone
        let b = g.bytes(None);
        let v = verdicts(&d, &b);
        println!("a key of list 3 at the end, its parts follow each other: {follows}\n    reader: {:?}\n    check_named: {:?}", v[0], v[1]);
        // With parts that follow each other the form is right (the key is wrong in fact only: no text has it).
        assert!(v.iter().all(|s| s.is_ok() == follows), "{v:?}");
        if !follows { assert!(v.iter().all(|s| s.as_ref().is_err_and(|m| m.contains("do not follow each other"))), "{v:?}") }
        assert!(matches!(full_check(&d, &src), Err(Fault::Differs(_)) | Err(Fault::Wrong(_))));
        made += !follows as u32;
    }
    // The key whose parts follow each other is a control and is there only when the list has room after its last key.
    assert_eq!(made, 1, "the file has no place for the key");
    assert!(verdicts(&d, &f.bytes(None)).iter().all(|v| v.is_ok()), "the file with no change");
}

/// A popular block in no run: both sides take it (3.9 does not say; a block with no row costs nothing and says nothing).
#[test]
fn c4_a_popular_block_in_no_run_is_taken_by_both() {
    let (d, src, f) = good();
    let mut g = f.clone();
    let mut b = g.blocks.clone().unwrap(); b[0] += 1; b.extend([1, b'\n', 0, 0, 0, 0]); g.blocks = Some(b);
    let b = g.bytes(None);
    let v = verdicts(&d, &b);
    assert!(sides(&d, "a popular block in no run", b, Some(&src)).is_none());
    assert!(v[0].is_ok() && v[1].is_ok(), "{v:?}");
}

/// Random changes behind right checksums: "do the reader and the check say the same of this file?". The reader is
/// asked for everything it can read (every frame, all lists whole, every block); the check for the form alone
/// (`check_named`). The answer must be the same for every file, with no panic; and a frame or a page never holds more
/// than the reader says before the read.
///
/// What is changed: the plain bytes of a frame, the numbers of the directory, the names and each of the three streams of
/// a page, the first key and the number of common keys in a table, the popular blocks, the start text, and the header or
/// the end of the zstd frame of any packed block. 20,000 files in every test run; the run of the fixes had 100,000:
/// `REVIEW_CHANGES=100000 cargo test --release -p magpiedb --test pack_file_findings d_changed -- --nocapture`.
///
/// CLASSES THAT MUST DIFFER BY DESIGN, each by name. A file of one of them is counted for itself and is no difference:
///
/// - `ROOM`: the check refuses a file that is right in form because it is over the room of the check
///   (`Fault::Limit`: `COMMON_WORDS`, `COMMON_KEYS`, `RUN_KEYS` of `format.rs`). A reader has no such room. No file of
///   this test is near it: the count must be 0 here, and `e5_the_check_refuses_a_pack_over_its_room` makes the three.
///
/// There is no other class. A read of ONE page by the reader sees less than a read of the whole lists (3.11: a key
/// whose parts are not common, or do not follow each other); this test asks for the whole lists, as the check does.
#[test]
fn d_changed_files() {
    let n: u64 = std::env::var("REVIEW_CHANGES").map_or(20_000, |s| s.parse().unwrap());
    let d = Dir::new();
    let mut files = vec![good().2];
    for s in 0..60 { let (t, shape) = store(s); let e = Dir::new(); let Ok((src, _)) = write(&e, &t, Shape { level: 1, ..shape }) else { continue }; if !src.is_empty() && src.len() < 80 { files.push(File::open(&std::fs::read(e.f()).unwrap())) } }
    let (mut both, mut no, mut room, mut headers, mut differ, mut most) = (0, 0, 0, 0, BTreeMap::<String, (u32, u64)>::new(), 0usize);
    let special = [0, 1, 2, 3, 127, 128, 255, 1023, 1024, 4096, 8192, u32::MAX as u64, 1 << 32, (1 << 32) + 1, i64::MAX as u64, 1 << 63, u64::MAX, u64::MAX - 1, u64::MAX - 2, u64::MAX - 5];
    for seed in range("REVIEW_CHANGE_SEEDS", 0..n) {
        let r = &mut Rng::new(seed ^ 0xC0DE);
        let mut f = files[if r.yes(3) { 0 } else { r.to(files.len()) }].clone();
        for _ in 0..1 + r.to(2) {
            let l = r.to(f.lists.len());
            let which = r.to(13);
            let mut tmp = vec![];
            if which == 10 { vput(&mut tmp, 0) }
            let b: &mut Vec<u8> = match which {
                0 | 1 => { let i = r.to(f.frames.len()); &mut f.frames[i].0 }
                2 => { let i = r.to(f.frames.len()); f.frames[i].1[r.to(3)] = if r.yes(2) { special[r.to(special.len())] } else { r.to(5) as u64 }; continue }
                3 => { let i = r.to(f.runs.len()); f.runs[i][r.to(2)] = if r.yes(3) { special[r.to(special.len())] } else { r.to(9) as u64 }; continue }
                4..=9 if !f.lists[l].is_empty() => { let i = r.to(f.lists[l].len()); let p = &mut f.lists[l][i]; match which { 4 | 5 => &mut p.names, 6 | 7 => &mut p.s[0], 8 => &mut p.s[1], _ => &mut p.s[2] } }
                10 if !f.lists[l].is_empty() => { let i = r.to(f.lists[l].len()); if r.yes(2) { f.lists[l][i].before ^= 1; continue } &mut f.lists[l][i].first }
                11 if f.blocks.is_some() => f.blocks.as_mut().unwrap(),
                _ => { f.start = [&b""[..], b"x", b"some start text of a pack that is not the old one"][r.to(3)].to_vec(); continue }
            };
            let most = if r.yes(2) { 40 } else { usize::MAX };
            let at = r.to(b.len().min(most).max(1)).min(b.len());
            match r.to(6) {
                0 if at < b.len() => b[at] = b[at].wrapping_add([1, 2, 255, 254][r.to(4)]),
                1 if at < b.len() => b[at] ^= 1 << r.to(8),
                2 if at < b.len() => { b.remove(at); }
                3 => b.insert(at, r.to(6) as u8),
                4 | 5 => { let mut s = &b[at..]; let n = vget(&mut s).map_or(0, |_| b.len() - at - s.len()); let mut v = vec![]; let x = if r.yes(3) { 0u64.wrapping_sub(1 + r.to(12) as u64) } else { special[r.to(special.len())] }; vput(&mut v, x); b.splice(at..at + n, v); }
                _ => {}
            }
        }
        // The footer says what the file has: as many rows as its runs.
        let rows: u64 = f.runs.iter().fold(0, |a, x| a.wrapping_add(x[0]));
        if rows < 100_000 && !r.yes(20) { f.foot.rows = rows as u32 }
        // One file in eight: the zstd frame of one packed block (a frame, a page, a table) gets another header or end.
        let blocks = f.frames.len() + 2 * f.lists.iter().map(Vec::len).sum::<usize>() + 5;
        let odd: Option<(usize, fn(&[u8]) -> Vec<u8>)> = r.yes(8).then(|| (r.to(blocks), [id0, id0_of_two_bytes, id0_of_four_bytes, id7, cut_short, one_more][r.to(6)]));
        headers += odd.is_some() as u32;
        let b = f.bytes(odd);
        let v = verdicts(&d, &b);
        if let Ok(p) = Pack::open(Box::new(b.clone()), 9, 2) {
            for i in 0..p.frames().len() { let (_, k) = peak(|| drop(p.frame(i))); let m = p.frame_memory(i); assert!(k <= m + 400, "seed {seed}: frame {i} held {k}, says {m}"); most = most.max(k) }
            for i in 0..p.pages(1) { let mut s = Bits::new(p.rows()); let (_, k) = peak(|| drop(p.page(1, i, |_| Some(true), |w| w.take(None, &mut s)))); let m = p.page_memory(1, i).unwrap(); assert!(k <= m + 400, "seed {seed}: page {i} held {k}, says {m}") }
        }
        let odd = v.iter().any(|x| x.as_ref().is_err_and(|m| m == "PANIC" || m.starts_with("ODD")));
        match (&v[0], &v[1]) {
            (Ok(_), Ok(_)) => both += 1,
            (Ok(_), Err(m)) if m.starts_with("ROOM") => room += 1,
            (Err(_), Err(_)) if !odd => no += 1,
            (a, c) => { differ.entry(format!("reader {a:?} / check {c:?}")).or_insert((0, seed)).0 += 1 }
        }
    }
    println!("changed files: both take {both}, both refuse {no}, of the class ROOM {room}; {headers} with a changed zstd frame; most bytes of a frame read {most}; differ: {differ:#?}");
    assert!(differ.is_empty() && room == 0 && both > 0 && no > 0);
}

// ---- memory ----
/// Makes a pack of the traces and checks it. Gives the most bytes of Rust that the writer thread and the check thread
/// held, what was made, and what the check said. zstd holds its own memory in C: it is not in the two numbers. The line
/// that is printed also has the most resident memory of the whole test process so far (`VmHWM`, Linux), which has it.
fn memory_with(name: &str, traces: &mut dyn Iterator<Item = Vec<Row>>, shape: Shape) -> (usize, usize, Made, Res<Checked>) {
    let d = Dir::new();
    let (mut w, mut src) = (Writer::new(&d.0, shape).unwrap(), BTreeMap::new());
    let (mut hold, mut kept) = (0, 0);
    let t0 = std::time::Instant::now();
    // The rows come one trace at a time and are not counted; the source of the check is kept outside of the count.
    for t in traces {
        let mut over = None;
        for r in &t { let (x, k) = peak(|| w.row(&r.i, &r.o, r.at).unwrap()); hold = hold.max(k); if x.is_some() { over = x; break } }
        if over.is_some() { println!("{name}: a trace stays out: {over:?}"); continue }
        for (n, r) in w.end_trace().unwrap().iter().zip(t) { src.insert(*n, r); }
        kept += 1;
    }
    let (made, a) = peak(|| w.finish(&d.f(), 9, 2));
    let (made, wt) = (made.unwrap(), t0.elapsed());
    let t0 = std::time::Instant::now();
    let (c, b) = peak(|| check::check(&d.f(), &d.0, 9, 2, src.len() as u32, &mut |n: u32| { ON.with(|o| o.set(false)); let r = &src[&n]; let t = Text { input: r.i.clone(), output: r.o.clone(), started_at: r.at }; ON.with(|o| o.set(true)); Ok(Some(t)) }));
    let hwm = std::fs::read_to_string("/proc/self/status").ok().and_then(|s| s.lines().find(|l| l.starts_with("VmHWM")).map(|l| l.split_whitespace().nth(1).unwrap_or("?").to_string())).unwrap_or_else(|| "?".into());
    println!("{name}: traces {kept}, rows {}, runs {}, frames {}, new text {}, file {}, words {}, common {}, lists {:?}, left out {}, over room {}, common left out {:?}\n    writer: {} MiB (rows: {} MiB), {wt:?}; check: {} MiB, {:?}: {}; VmHWM of the process so far: {hwm} kB", made.rows, made.runs, made.frames, made.new_text, made.bytes, made.words, made.common_words, made.lists, made.lists_left_out, made.lists_over_room, made.common_left_out, a >> 20, hold >> 20, b >> 20, t0.elapsed(), match &c { Ok(_) => "passed".to_string(), Err(e) => format!("{e}") });
    (a.max(hold), b, made, c)
}
fn memory(name: &str, traces: &mut dyn Iterator<Item = Vec<Row>>) -> (usize, usize, Made) {
    let (w, c, made, said) = memory_with(name, traces, SHAPE);
    said.unwrap_or_else(|e| panic!("{name}: the check: {e}"));
    (w, c, made)
}
/// The stop rule of the design (section 13, gate 2): 512 MiB.
const STOP: usize = 512 << 20;
/// Five large outputs, each word once in the pack: numbers, ids. The stop rule of the page is 512 MiB.
#[test]
#[ignore]
fn e_memory_of_large_outputs() {
    let mut r = Rng::new(1);
    let traces: Vec<Vec<Row>> = (0..5).map(|t| vec![Row { i: format!("read file {t}"), o: ids(&mut r, MAX_ROW - 100), at: t }]).collect();
    let (w, c, _) = memory("5 outputs of 4 MiB of ids", &mut traces.into_iter());
    assert!(w.max(c) <= STOP, "writer {w}, check {c}");
}
/// Hex ids of 6 digits, each most likely once: `bytes` of them.
fn ids(r: &mut Rng, bytes: usize) -> String { let mut s = String::with_capacity(bytes); while s.len() + 8 < bytes { s += &format!("{:x} ", r.next() & 0xFF_FFFF) } s }
/// Words of `letters` letters, of `kinds` different letters.
fn short_words(r: &mut Rng, bytes: usize, letters: usize, kinds: usize) -> String { let mut s = String::with_capacity(bytes); while s.len() + letters + 1 < bytes { for _ in 0..letters { s.push((b'a' + r.to(kinds) as u8) as char) } s.push(' ') } s }

/// Finding 5 of the review, in every run of the tests, with a small room: the writer marks no more common keys than its
/// room has, says how many it left out, and the pack is right (the check, and every list against the texts). Before
/// the fix the writer had no room: every key of the rule was common, and it and the check held them all.
#[test]
fn e5_the_writer_marks_no_more_common_keys_than_its_room() {
    let r = &mut Rng::new(8);
    let traces: Vec<Vec<Row>> = (0..6).map(|t| (0..3).map(|k| Row { i: format!("shop rule {} of the red fox {}", k % 2, short_words(r, 60, 1, 3)), o: format!("ok fox {}", t % 2), at: t * 10 + k }).collect()).collect();
    let small = Shape { frame: 100, page: 80, every: 2, depth: 5, level: 1, ..SHAPE };
    let (d, e) = (Dir::new(), Dir::new());
    let (src, all) = write(&d, &traces, small).unwrap();
    assert!(all.common_words > 6 && all.lists.iter().map(|l| l[1]).sum::<u64>() > 8 && all.common_left_out == [0, 0], "{all:?}");
    // Room for the first 6 common words (each counts its bytes and 64), and for 8 common keys of the longer lists.
    let room = Room { common_words: 6 * (COMMON_WORD + 4), common_keys: 8, ..ROOM };
    let (src2, few) = write(&e, &traces, Shape { room, ..small }).unwrap();
    assert!(few.common_words <= 6 && few.common_words >= 4 && few.lists.iter().map(|l| l[1]).sum::<u64>() == 8, "{few:?}");
    assert!(few.common_left_out[0] == all.common_words - few.common_words && few.common_left_out[1] > 0, "{few:?} / {all:?}");
    for (dir, src) in [(&d, &src), (&e, &src2)] {
        let c = full_check(dir, src).unwrap();
        assert!(c.common_words <= all.common_words);
        compare("room", src, &std::fs::read(dir.f()).unwrap(), &mut Rng::new(1));
    }
    assert_eq!(full_check(&e, &src2).unwrap().common_words, few.common_words);
}
/// A run with more keys than the room of the writer ends the lists: by the entries of one list (`run_entries`), and by
/// the keys of all lists together (`run_keys`). The pack has fewer lists and is right.
#[test]
fn e5_a_run_over_the_room_ends_the_lists() {
    // One sentence in every trace, and one word of its own: each longer list has fewer keys than the one before.
    let traces: Vec<Vec<Row>> = (0..6).map(|t| vec![Row { i: format!("the red fox runs to an old barn and sleeps in its hay for one night t{t}"), o: "ok".into(), at: t }]).collect();
    let small = Shape { frame: 100, page: 80, every: 2, depth: 6, level: 1, ..SHAPE };
    let d = Dir::new();
    let (src, all) = write(&d, &traces, small).unwrap();
    assert!(all.lists.len() == 5 && !all.lists_left_out && !all.lists_over_room, "{all:?}");
    compare("all lists", &src, &std::fs::read(d.f()).unwrap(), &mut Rng::new(1));
    // The different keys of the longest run, list by list (the writer counts them so).
    let most = |n: usize| -> u64 { all.lists[..n].iter().map(|l| l[2]).sum::<u64>() / 6 };
    for (name, room, lists) in [
        ("entries of one list", Room { run_entries: 2 * most(1) as usize - 2, ..ROOM }, 0..=3),
        ("keys of all lists", Room { run_keys: most(2) as usize, ..ROOM }, 1..=3),
        ("room for all", Room { run_entries: 1 << 16, run_keys: 1 << 16, ..ROOM }, 5..=5),
    ] {
        let e = Dir::new();
        let (src, made) = write(&e, &traces, Shape { room, ..small }).unwrap();
        assert!(lists.contains(&made.lists.len()) && made.lists_over_room == (made.lists.len() < 5) && made.lists_left_out == made.lists_over_room, "{name}: {made:?}");
        full_check(&e, &src).unwrap_or_else(|x| panic!("{name}: {x}"));
        compare(name, &src, &std::fs::read(e.f()).unwrap(), &mut Rng::new(1));
        assert_eq!(std::fs::read_dir(&e.0).unwrap().count(), 1, "{name}: temporary files are left");
    }
}
/// The check has the same room as the writer, and no more. A pack that a writer with more room made, and that used it,
/// is refused with `Fault::Limit` (no publish), and the check holds little when it says so. A reader takes such a file:
/// it is right in form. Each of the three numbers of the room has its pack here.
#[test]
fn e5_the_check_refuses_a_pack_over_its_room() {
    let r = &mut Rng::new(12);
    let wide = Room { common_words: usize::MAX, common_keys: usize::MAX, run_entries: usize::MAX, run_keys: usize::MAX };
    // 1. One output of 4 MiB of ids, one frame: every word is common, about 600,000 of them.
    let t = vec![vec![Row { i: "ids".into(), o: ids(r, MAX_ROW - 100), at: 0 }]];
    let (_, c, made, said) = memory_with("the check: common words over the room", &mut t.into_iter(), Shape { depth: 1, level: 1, room: wide, ..SHAPE });
    assert!(made.common_words as usize * (COMMON_WORD + 6) > COMMON_WORDS && matches!(&said, Err(Fault::Limit(m)) if m.contains("common words")), "{made:?}: {said:?}");
    assert!(c <= 128 << 20, "the check held {c} bytes");
    // 2. 3 MiB of ids: the words fit, and lists 2 and 3 have more common keys together than the room.
    let t = vec![vec![Row { i: "ids".into(), o: ids(r, 3 << 20), at: 0 }]];
    let (_, c, made, said) = memory_with("the check: common keys over the room", &mut t.into_iter(), Shape { depth: 3, level: 1, room: wide, ..SHAPE });
    assert!(made.lists.iter().map(|l| l[1]).sum::<u64>() > COMMON_KEYS as u64 && matches!(&said, Err(Fault::Limit(m)) if m.contains("common keys")), "{made:?}: {said:?}");
    assert!(c <= 192 << 20, "the check held {c} bytes");
    // 3. One run with more different keys that are not common than the room: escaped lines that all differ, and each
    // of their words once more in two other frames of ten, so the words are common and the keys of two words are not.
    let (mut o, mut words) = (String::with_capacity(MAX_ROW), std::collections::BTreeSet::new());
    while o.len() + 16 < MAX_ROW { let w: String = (0..3).map(|_| (b'a' + r.to(26) as u8) as char).collect(); o += &format!("\\n{w}"); words.insert(w); }
    let all: String = words.iter().map(|w| format!("{w}. n{w}. ")).collect();
    let mut t = vec![vec![Row { i: "lines".into(), o, at: 0 }]];
    t.extend((1..10).map(|k| vec![Row { i: format!("words {k}"), o: if k < 3 { all.clone() } else { "u v w x y z. ".repeat(6000) }, at: k }]));
    let (_, c, made, said) = memory_with("the check: keys of one run over the room", &mut t.into_iter(), Shape { depth: 2, level: 1, room: wide, ..SHAPE });
    assert!(made.lists.len() == 1 && made.lists[0][0] > RUN_KEYS as u64 && matches!(&said, Err(Fault::Limit(m)) if m.contains("different keys that are not common")), "{made:?}: {said:?}");
    assert!(c <= 256 << 20, "the check held {c} bytes");
}

/// A list goes to the disk when its room is full (`Shape::chunk`), also in the middle of a run of a longer list. The
/// review planted "a list keeps 2 GiB in memory" and no test of the builders saw it: only an ignored test of 64 MiB
/// could. 40 outputs of 50 KiB of ids, and room for 64 KiB of entries.
#[test]
fn e5_a_list_goes_to_the_disk_when_its_room_is_full() {
    let mut r = Rng::new(13);
    let traces: Vec<Vec<Row>> = (0..40).map(|t| vec![Row { i: format!("read file {t}"), o: ids(&mut r, 50 << 10), at: t }]).collect();
    let (w, c, made, said) = memory_with("40 outputs of 50 KiB of ids, a small room for the entries", &mut traces.into_iter(), Shape { level: 1, chunk: 64 << 10, depth: 3, ..SHAPE });
    said.unwrap();
    assert!(made.words > 200_000 && w <= 12 << 20 && c <= 24 << 20, "writer {w}, check {c}: {made:?}");
    // In the middle of a run: one output of 3 MiB of words of two letters. Few words, so the pass of list 1 holds
    // little; and 400,000 different keys of two words in ONE run. The part of the sorter that is in memory goes to
    // its file at a megabyte; with no such step it holds every key of the run: the writer then had 55 MiB where it has 38.
    let traces = vec![vec![Row { i: "read a file".into(), o: short_words(&mut r, 3 << 20, 2, 26), at: 0 }]];
    let (w, _, made, said) = memory_with("one output of 3 MiB of words of two letters, a small room for the entries", &mut traces.into_iter(), Shape { level: 1, chunk: 64 << 10, depth: 2, ..SHAPE });
    said.unwrap();
    assert!(made.lists[0][0] > 400_000 && w <= 46 << 20, "writer {w}: {made:?}");
}

/// 3,000 small runs of escaped lines in three frames, with lists up to 10 words: each run has a thousand common keys,
/// so the entries of one frame are far more than the check reads at once (4 MiB), and it splits its files by run
/// first. The pack must pass, and the check holds little.
#[test]
fn e5_the_check_reads_the_entries_of_many_small_runs_in_parts() {
    let mut traces: Vec<Vec<Row>> = (0..3000).map(|t| vec![Row { i: String::new(), o: "\\na".repeat(13), at: t }]).collect();
    // Many keys of two words, so that list 2 has more keys than each later list and none is left out.
    traces.push((0..1200).map(|n| Row { i: String::new(), o: format!("u{} v{}", n % 30, n / 30), at: 5000 + n }).collect());
    let (_, c, made, said) = memory_with("3,000 runs of 13 escaped lines", &mut traces.into_iter(), Shape { level: 1, depth: 10, ..SHAPE });
    said.unwrap();
    let entries: u64 = made.lists.iter().map(|l| l[2]).sum();
    assert!(made.frames <= 4 && made.lists.len() == 9 && entries > 3_000_000 && c <= 64 << 20, "the check held {c}: {entries} entries, {made:?}");
}

// Worst cases of the memory of the writer and of the check, with the room and the choices of the product (`SHAPE`,
// zstd 19). Slow, so ignored: run each alone to read its own `VmHWM`:
// `cargo test --release -p magpiedb --test pack_file_findings -- --ignored --nocapture --test-threads=1 <name>`.
/// Five EQUAL outputs of 4 MiB of ids: every word and every key is in every frame, so the pack has as many common keys
/// as the room takes, and every run has them all. The most entries of one run that the check reads.
#[test]
#[ignore]
fn e_memory_of_five_equal_outputs_of_ids() {
    let o = ids(&mut Rng::new(2), MAX_ROW - 100);
    let traces: Vec<Vec<Row>> = (0..5).map(|t| vec![Row { i: format!("read file {t}"), o: o.clone(), at: t }]).collect();
    let (w, c, made) = memory("5 equal outputs of 4 MiB of ids", &mut traces.into_iter());
    assert!(made.common_left_out[0] > 0 && w.max(c) <= STOP, "writer {w}, check {c}");
}
/// A pack of 71 MiB of new text, all of it ids: 17 outputs of 4 MiB.
#[test]
#[ignore]
fn e_memory_of_a_full_pack_of_ids() {
    let mut r = Rng::new(3);
    let traces: Vec<Vec<Row>> = (0..17).map(|t| vec![Row { i: format!("read file {t}"), o: ids(&mut r, MAX_ROW - 100), at: t }]).collect();
    let (w, c, made) = memory("17 outputs of 4 MiB of ids", &mut traces.into_iter());
    assert!(made.new_text > 64 << 20 && w.max(c) <= STOP, "writer {w}, check {c}");
}
/// Six outputs of 4 MiB of words of two letters: few words, and nearly every pair of them is a key of list 2 in
/// several frames. The longer lists have more keys of the rule than the room: the most keys of one run that are not
/// common.
#[test]
#[ignore]
fn e_memory_of_outputs_of_words_of_two_letters() {
    let mut r = Rng::new(5);
    let traces: Vec<Vec<Row>> = (0..6).map(|t| vec![Row { i: format!("read file {t}"), o: short_words(&mut r, MAX_ROW - 100, 2, 26), at: t }]).collect();
    let (w, c, made) = memory("6 outputs of 4 MiB of words of two letters", &mut traces.into_iter());
    assert!(made.common_left_out[1] > 0 && w.max(c) <= STOP, "writer {w}, check {c}");
}
/// Five outputs of 4 MiB of words of four letters that differ: the most different words that one run can have.
#[test]
#[ignore]
fn e_memory_of_outputs_of_words_of_four_letters() {
    let mut r = Rng::new(6);
    let traces: Vec<Vec<Row>> = (0..5).map(|t| vec![Row { i: format!("read file {t}"), o: short_words(&mut r, MAX_ROW - 100, 4, 26), at: t }]).collect();
    let (w, c, _) = memory("5 outputs of 4 MiB of words of four letters", &mut traces.into_iter());
    assert!(w.max(c) <= STOP, "writer {w}, check {c}");
}
/// A pack of the most rows (524,288), each a trace and a run of its own.
#[test]
#[ignore]
fn e_memory_of_a_pack_of_the_most_rows() {
    let mut traces = (0..MAX_PACK_ROWS as i64).map(|n| vec![Row { i: format!("r{n} of the list"), o: if n % 3 == 0 { format!("ok {}", n % 1000) } else { String::new() }, at: n }]);
    let (w, c, made) = memory("524,288 traces of one row", &mut traces);
    assert!(made.rows as usize == MAX_PACK_ROWS && made.runs == made.rows && w.max(c) <= STOP, "writer {w}, check {c}");
}

/// One output of lines that hold one word each, in a JSON string (`\nab\ncd`): two words at each position.
#[test]
#[ignore]
fn e_memory_of_escaped_lines() {
    let kb: usize = std::env::var("REVIEW_KB").map_or(1024, |s| s.parse().unwrap());
    let (w, c, made) = memory(&format!("{kb} KiB of escaped lines"), &mut escaped_lines(kb << 10).into_iter());
    assert!(w.max(c) <= STOP && made.lists.len() == 7, "writer {w}, check {c}");
}
/// One output of `bytes` of the text `\nsrc\nsrc..` as it stands in a JSON string, and 600 outputs of two words, so that
/// list 2 has more keys than the later lists and no list is left out.
fn escaped_lines(bytes: usize) -> Vec<Vec<Row>> {
    let long: String = "\\nsrc".repeat(bytes / 5);
    let mut t = vec![Row { i: "list".into(), o: long, at: 0 }];
    t.extend((0..600).map(|n| Row { i: String::new(), o: format!("u{} v{}", n % 25, n / 25), at: 1 + n }));
    vec![t]
}
/// Finding 4 of the review, in every run of the tests: 256 KiB of escaped lines took 259 MiB in the writer and 322 MiB in
/// the check, and more with more text. A key stood in a list once for each position that has it. Now the memory does not
/// grow with the text: the lists hold each different key once.
#[test]
fn e4_escaped_lines_do_not_take_memory_by_their_length() {
    let (w, c, made) = memory("256 KiB of escaped lines", &mut escaped_lines(256 << 10).into_iter());
    assert!(made.lists.len() == 7 && !made.lists_left_out, "{made:?}");
    assert!(w <= 16 << 20 && c <= 16 << 20, "writer {w}, check {c}");
}
/// The same with the largest row that a pack takes (4 MiB less 36 bytes).
#[test]
#[ignore]
fn e_memory_of_the_longest_row_of_escaped_lines() {
    let (w, c, made) = memory("the longest row of escaped lines", &mut escaped_lines(MAX_ROW - 8).into_iter());
    assert!(made.lists.len() == 7 && !made.lists_left_out, "{made:?}");
    assert!(w <= 64 << 20 && c <= 64 << 20, "writer {w}, check {c}");
}
/// The worst case of that kind: the escaped lines all differ, so each position has four new keys of list 2 and more of
/// each later list. One run then has more different entries than the writer may hold (`RUN_ENTRIES`): the lists end
/// there, the pack is made with fewer lists, and the check passes it.
#[test]
#[ignore]
fn e_memory_of_escaped_lines_that_all_differ() {
    let mut r = Rng::new(4);
    let mut o = String::with_capacity(MAX_ROW);
    while o.len() + 16 < MAX_ROW { o += &format!("\\n{}", (0..3).map(|_| (b'a' + r.to(26) as u8) as char).collect::<String>()) }
    // In five frames, so that a word of one frame of five is common, as in the trial.
    let traces: Vec<Vec<Row>> = (0..5).map(|t| vec![Row { i: format!("list {t}"), o: o.clone(), at: t }]).collect();
    let (w, c, made) = memory("escaped lines that all differ", &mut traces.into_iter());
    assert!(made.lists_over_room && made.lists_left_out, "{made:?}");
    assert!(w.max(c) <= STOP, "writer {w}, check {c}");
}

/// Every value of the header byte of zstd, with 0 to 4 bytes put in after it or not, two frames in one block, a skippable
/// frame, no content size: the two sides must say the same.
#[test]
fn f_zstd_headers() {
    let (d, _, f) = good();
    let base = f.bytes(None);
    let foot = Footer::read(base.len() as u64, |a, n| Ok(base[a as usize..a as usize + n].to_vec())).unwrap();
    let (mut n, mut differ) = ([0; 2], vec![]);
    let mut say = |name: String, b: Vec<u8>| { let v = verdicts(&d, &b); if v[0].is_ok() != v[1].is_ok() { differ.push(format!("{name}: reader {:?}, check {:?}", v[0], v[1])) } else { n[v[0].is_ok() as usize] += 1 } };
    for kind in [START, WORD_PAGES, DIRECTORY, BLOCKS] {
        let i = foot.parts.iter().position(|p| p.kind == kind).unwrap();
        let with = |z: Vec<u8>| { // the file with other bytes for this part
            let mut g = foot.clone(); let mut o = vec![]; let mut at = 0;
            for (k, p) in g.parts.iter_mut().enumerate() { let b = if k == i { z.clone() } else { base[p.at as usize..(p.at + p.len) as usize].to_vec() }; (p.at, p.len, p.crc) = (at, b.len() as u64, crc32fast::hash(&b)); at += p.len; o.extend(b) }
            o.extend(g.bytes()); o
        };
        let p = &foot.parts[i];
        let z = base[p.at as usize..(p.at + p.len) as usize].to_vec();
        for byte in 0..=255u8 { for put in 0..5 { for at in [5, 6] {
            let mut z = z.clone(); z[4] = byte; for _ in 0..put { z.insert(at, 0) }
            say(format!("part {kind}, header {byte:#x}, {put} zero bytes at {at}"), with(z));
        } } }
        say(format!("part {kind}: two frames"), with([z.clone(), z.clone()].concat()));
        say(format!("part {kind}: an empty frame after it"), with([z.clone(), self::z(b"")].concat()));
        say(format!("part {kind}: a skippable frame before it"), with([vec![0x50, 0x2A, 0x4D, 0x18, 1, 0, 0, 0, 9], z.clone()].concat()));
        let mut c = zstd::bulk::Compressor::new(1).unwrap(); c.include_contentsize(false).unwrap(); c.include_checksum(true).unwrap();
        say(format!("part {kind}: no size, a checksum"), with(c.compress(&unz(&z, p.plain)).unwrap()));
    }
    println!("zstd headers: both refuse {}, both take {}, differ {}: {:#?}", n[0], n[1], differ.len(), &differ[..differ.len().min(6)]);
    assert!(differ.is_empty());
}

/// Parts of 8 MiB that ask for as much as they can: what an open holds at its peak before it refuses.
#[test]
fn g_an_open_with_large_numbers() {
    let (_, _, f) = good();
    let mut big = vec![]; vput(&mut big, u64::MAX); big.resize(MAX_TABLE, 0);
    let base = f.bytes(None);
    let foot = Footer::read(base.len() as u64, |a, n| Ok(base[a as usize..a as usize + n].to_vec())).unwrap();
    for (kind, plain) in [(WORD_PAGES, big.clone()), (KEY_PAGES, [&[15, 1][..], &big[..MAX_TABLE - 2]].concat()), (BLOCKS, [&[128, 2][..], &vec![0; MAX_TABLE - 2]].concat()), (DIRECTORY, vec![1; MAX_TABLE])] {
        let (mut g, mut o, mut at) = (foot.clone(), vec![], 0);
        for p in g.parts.iter_mut() { let b = if p.kind == kind { p.plain = plain.len() as u64; z(&plain) } else { base[p.at as usize..(p.at + p.len) as usize].to_vec() }; (p.at, p.len, p.crc) = (at, b.len() as u64, crc32fast::hash(&b)); at += p.len; o.extend(b) }
        if kind == DIRECTORY { (g.rows, g.runs, g.frames) = (1 << 19, 1 << 19, 1 << 19) }
        o.extend(g.bytes());
        let (x, k) = peak(|| Pack::open(Box::new(o.clone()), 9, 2).err().map(|e| e.to_string()));
        println!("open, part {kind} of 8 MiB: {} bytes at the peak: {x:?}", k - o.len());
        assert!(x.is_some() && k < 64 << 20);
    }
}

/// Two of the "later" list of the review. `finish` on a path that has a file: an error, and the file that was there
/// stays as it is (before: it was cut to no bytes, and gone after an error). And a check whose source has a row that
/// the pack does not have: `Differs` (before: `Ok`, for the check asked the source for the rows of the file only).
#[test]
fn h_a_file_that_is_there_and_rows_that_are_missing() {
    let d = Dir::new();
    let row = |s: &str| Row { i: s.into(), o: String::new(), at: 0 };
    let (src, _) = write(&d, &[vec![row("the old pack")]], SHAPE).unwrap();
    let old = std::fs::read(d.f()).unwrap();
    let again = write(&d, &[vec![row("another pack")]], SHAPE);
    assert!(matches!(&again, Err(Fault::Io(e)) if e.kind() == std::io::ErrorKind::AlreadyExists), "{:?}", again.map(|x| x.1));
    assert!(std::fs::read(d.f()).unwrap() == old, "the file that was there is not as it was");
    full_check(&d, &src).unwrap();
    assert_eq!(std::fs::read_dir(&d.0).unwrap().count(), 1, "temporary files are left");
    for (name, source) in [("a row more", vec![row("the old pack"), row("a row that the pack does not have")]), ("no row", vec![])] {
        assert!(matches!(full_check(&d, &source), Err(Fault::Differs(m)) if m.contains("the pack has 1 rows, and its source has")), "{name}");
    }
}

/// A common key of list 3 or more with a row too many, and nothing else wrong: the check must say `Differs`. No test of the
/// builders has such a file (planted bug "a list 2 or more with a wrong common key passes").
#[test]
fn i_only_a_longer_list_is_wrong() {
    let mut files = 0;
    for seed in 0..700 {
        let (t, shape) = store(seed);
        let d = Dir::new();
        let Ok((src, _)) = write(&d, &t, Shape { level: 1, every: 9, ..shape }) else { continue };
        if src.is_empty() { continue }
        let f = File::open(&std::fs::read(d.f()).unwrap());
        // The last list from 3 on with an ENDS that is an even number (no OTHERS): 0 says "every row that can have it".
        for l in (2..f.lists.len()).rev() {
            let mut g = f.clone();
            let Some(p) = g.lists[l].iter_mut().find(|p| p.s[1].iter().any(|x| *x < 128 && *x > 0 && x % 2 == 0) && p.s[1].iter().all(|x| *x < 128)) else { continue };
            let k = p.s[1].iter().position(|x| *x > 0 && x % 2 == 0).unwrap();
            p.s[1][k] = 0;
            let b = g.bytes(None);
            std::fs::write(d.f(), &b).unwrap();
            assert!(read(&b, 9, 2).is_ok());
            match full_check(&d, &src) { Err(Fault::Differs(_)) => files += 1, x => panic!("seed {seed}, list {}: {x:?}", l + 1) }
            break;
        }
    }
    println!("files with only a longer list wrong, each refused by the check: {files}");
    assert!(files > 20);
}
