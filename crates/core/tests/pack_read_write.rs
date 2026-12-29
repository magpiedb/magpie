//! The join of gate 1 and gate 2 of the tight pack (ANU-157): the reader (`pack/read.rs`) and the writer with its
//! check (`pack/write.rs`, `pack/check.rs`) were built side by side, each from the format page alone
//! (`docs/pack-design.md`, section 3). Here they meet. What they had in two ways: `docs/pack-join.md`.
//!
//! - (a) Every file that the writer makes of made-up texts (a seed for each) is read by the reader, and the reader
//!   gives the rows of the source and the lists that the texts give. The lists are counted here a third time, from
//!   the words of the tokenizer, with no line of the writer or of the check.
//! - (c) On every file of `python3 testdata/packs/writer.py cases` and on every normal pack the check and the reader say
//!   the same of the form: both take it, or both refuse it. So do they on files of the writer with a changed bit.
//!
//! (b), the right result of the reader on each of the 73 case files, is `every_crafted_file_of_the_second_writer` in
//! `pack_read.rs`: it names the rule that must refuse each file.
//!
//! One seed again: `PACK_JOIN_SEEDS=17..18 cargo test --release -p magpiedb --test pack_read_write`. Made-up text only.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use magpiedb::internals::pack::check::{self, Checked, Text};
use magpiedb::internals::pack::format::*;
use magpiedb::internals::pack::read::Pack;
use magpiedb::internals::pack::write::{self, Made, Shape, Writer, SHAPE};
use tantivy::tokenizer::TokenStream;

// ---- made-up texts ----

struct Rng(u64);
impl Rng {
    /// splitmix64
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
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
    fn pick<'a, T>(&mut self, l: &'a [T]) -> &'a T {
        &l[self.below(l.len())]
    }
}

/// The hard kinds of words (design 13, "For the tests of every gate"): the characters of the mask, letters with two
/// forms, scripts with no spaces, words that follow the letters of an escape, numbers.
const WORDS: [&str; 44] = [
    "the", "of", "a", "is", "to", "error", "file", "run", "test", "refund", "nrefund", "New", "null", "tab", "b", "n", "t", "x1", "0", "404", "straße", "STRASSE", "ẞa", "İstanbul", "istanbul", "\u{212A}elvin", "kelvin",
    "ΣΟΦΟΣ", "σοφος", "é", "e\u{301}t", "été", "naïve", "Ünal", "日本語", "東京都", "ภาษาไทย", "한국어", "🙂", "\u{200B}", "—", "u00e9t", "This", "kiss",
];
/// What stands between two words: also the letters of a JSON escape, after which a word stands there twice.
const BETWEEN: [&str; 20] = [" ", " ", " ", " ", " ", ", ", ". ", "\n", "\t", "", "-", "_", "\\n", "\\\\n", "\\", "\\t", "\\u00e9", "\",\"", ": ", "/"];

fn vocabulary(r: &mut Rng) -> Vec<String> {
    let mut v: Vec<String> = WORDS.iter().map(|s| s.to_string()).collect();
    // Around the longest word that the tokenizer keeps (255 bytes), and letters whose small form has more bytes.
    for n in [255, 256, 300] {
        v.push("qz".chars().cycle().take(n).collect());
    }
    v.push("\u{23A}".repeat(127));
    v.push("\u{23A}".repeat(128));
    for i in 0..r.below(40) {
        v.push(format!("w{}", i * 7));
    }
    v
}
fn text(r: &mut Rng, v: &[String], words: usize, common: usize) -> String {
    let mut s = String::new();
    for _ in 0..words {
        s += if r.below(3) < 2 { &v[r.below(common)] } else { r.pick(v) };
        s += if r.below(4) < 3 { " " } else { r.pick(&BETWEEN) };
    }
    s
}
#[derive(Clone, Debug)]
struct Row {
    input: String,
    output: String,
    at: i64,
}
/// One trace: a chat that grows, a chat that keeps a part of an earlier input (cut at any character), rows with
/// nothing in common, rows with the shared prompt, copies of a row, rows with no text.
fn trace(r: &mut Rng, v: &[String], start: i64, step: i64, common: usize, prompt: &str) -> Vec<Row> {
    let (n, kind, long) = (1 + if r.one_in(8) { r.below(60) } else { r.below(12) }, r.below(4), 1 + r.below(25));
    let (mut out, mut inputs): (Vec<Row>, Vec<String>) = (vec![], vec![]);
    for _ in 0..n {
        let new = {
            let k = r.below(long);
            text(r, v, k, common)
        };
        let input = match (kind, inputs.is_empty()) {
            _ if r.one_in(10) => new,
            _ if r.one_in(25) => String::new(),
            (0, false) => r.pick(&inputs[inputs.len().saturating_sub(10)..]).clone() + &new,
            (1, false) => {
                let from = r.pick(&inputs[inputs.len().saturating_sub(3)..]);
                let mut k = r.below(from.len() + 1);
                while !from.is_char_boundary(k) {
                    k -= 1
                }
                from[..k].to_string() + &new
            }
            (2, _) if r.one_in(2) => format!("z{prompt}{new}"),
            _ => prompt.to_string() + &new,
        };
        inputs.push(input.clone());
        let row = Row { input, output: if r.one_in(3) { String::new() } else { text(r, v, 10, common).chars().take(r.below(50)).collect() }, at: start + step * r.below(4) as i64 };
        if r.one_in(6) {
            out.push(row.clone())
        }
        out.push(row);
    }
    out
}
/// A made-up store for one seed: its traces and the choices of its pack. Small numbers, so that a pack has many
/// frames, many pages, runs that are cut, and lists up to 9 words.
fn store(seed: u64) -> (Vec<Vec<Row>>, Shape) {
    let r = &mut Rng(seed ^ 0x6A6F_696E);
    let v = vocabulary(r);
    let common = 1 + r.below(10);
    let prompt: String = if r.one_in(4) {
        String::new()
    } else if r.one_in(5) {
        (0..20 + r.below(60)).map(|_| r.pick(&v).clone() + "\\n").collect()
    } else {
        let n = 10 + r.below(120);
        text(r, &v, n, common.max(6)) + "\n"
    };
    let (base, step) = *r.pick(&[(0i64, 1i64), (-3002, 1), (1_767_000_000_000, 1), (-1_767_000_000_000, 1000), (i64::MIN / 2, i64::MAX / 6_000)]);
    let mut traces = vec![];
    for _ in 0..1 + r.below(24) {
        let start = base + step * (1_000 * (r.below(6) as i64) + r.below(3) as i64);
        traces.push(trace(r, &v, start, step, common, &prompt));
    }
    let shape = Shape {
        room: write::ROOM,
        frame: 1 + r.below(5000),
        start_text: r.below(3000),
        page: 1 + r.below(2500),
        every: 1 + r.below(8),
        depth: 1 + r.below(9),
        blocks: if r.one_in(3) { 2 + r.below(2000) } else { SHAPE.blocks },
        cut: if r.one_in(2) { 1 + r.below(6000) } else { SHAPE.cut },
        level: *r.pick(&[1, 3]),
        chunk: *r.pick(&[1, 4 << 10, 32 << 20]),
    };
    (traces, shape)
}

// ---- the writer ----

/// A folder that goes away with the test.
struct Folder(PathBuf);
impl Folder {
    fn new(tag: &str) -> Folder {
        static N: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!("magpie-pack-join-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Relaxed)));
        std::fs::create_dir_all(&d).unwrap();
        Folder(d)
    }
    fn pack(&self) -> PathBuf {
        self.0.join("0.pack")
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const ID: u64 = 41;
const GENERATION: u32 = 3;

/// Packs the traces. The source row of each row of the pack, and what the writer says it made.
fn pack(dir: &Folder, traces: &[Vec<Row>], shape: Shape) -> (Vec<Row>, Made) {
    let mut w = Writer::new(&dir.0, shape).expect("a writer");
    let mut rows: Vec<Option<Row>> = vec![];
    'traces: for t in traces {
        let mut t: Vec<&Row> = t.iter().collect();
        t.sort_by_key(|r| r.at);
        for r in &t {
            if w.row(&r.input, &r.output, r.at).expect("a row").is_some() {
                continue 'traces; // over a limit of 5.1: the writer dropped the trace
            }
        }
        let numbers = w.end_trace().expect("the end of a trace");
        assert_eq!(numbers.len(), t.len());
        for (n, r) in numbers.iter().zip(&t) {
            if rows.len() <= *n as usize {
                rows.resize(*n as usize + 1, None);
            }
            assert!(rows[*n as usize].replace((*r).clone()).is_none(), "two rows of the source got the row {n}");
        }
    }
    // A test makes one pack after the other in its folder, and the writer never writes over a file.
    let _ = std::fs::remove_file(dir.pack());
    let made = w.finish(&dir.pack(), ID, GENERATION).expect("a pack");
    (rows.into_iter().map(|r| r.expect("every row of the pack has a row of the source")).collect(), made)
}

// ---- the reader ----

/// All that the reader gives of one file.
#[derive(Default)]
struct Read {
    /// input, output
    texts: Vec<(Vec<u8>, Vec<u8>)>,
    /// first row, rows
    runs: Vec<(usize, usize)>,
    /// rows, earliest, latest, mask
    frames: Vec<(std::ops::Range<usize>, i64, i64, u8)>,
    /// word, its number when it is common, its rows
    words: Vec<(Vec<u8>, Option<u32>, Vec<usize>)>,
    /// list, (x, y), its number when it is common, exact rows or rows that may have it
    keys: Vec<(usize, (u32, u32), Option<u32>, Vec<usize>)>,
    /// text, rows
    blocks: Vec<(String, Vec<usize>)>,
    lists: usize,
    left_out: bool,
}
fn read(b: &[u8], id: u64, generation: u32) -> Res<Read> {
    let p = Pack::open(Box::new(b.to_vec()), id, generation)?;
    p.whole()?;
    let mut r = Read { lists: p.lists(), left_out: p.lists_left_out(), ..Read::default() };
    r.runs = (0..p.runs()).map(|i| (p.run_rows(i).start, p.run_rows(i).len())).collect();
    let mut input = vec![];
    for (i, f) in p.frames().iter().enumerate() {
        let u = p.frame(i)?;
        r.frames.push((u.rows(), f.earliest, f.latest, u.mask()));
        for row in u.rows() {
            input.clear();
            assert!(u.input(row, &mut input), "row {row} is a row of its frame");
            r.texts.push((input.clone(), u.output(row).expect("a row of the frame").to_vec()));
        }
    }
    let all = |b: &Bits| b.iter(0, p.rows()).collect::<Vec<usize>>();
    let (words, keys) = (std::cell::RefCell::new(vec![]), std::cell::RefCell::new(vec![]));
    p.all_lists(
        |w, rows, c| words.borrow_mut().push((w.to_vec(), c, all(rows))),
        |n, k, rows, exact, c| {
            assert_eq!(exact, c.is_some(), "only a common key has its exact rows (3.8)");
            keys.borrow_mut().push((n, k, c, all(rows)))
        },
    )?;
    (r.words, r.keys) = (words.into_inner(), keys.into_inner());
    for i in 0..p.blocks() {
        let mut rows = Bits::new(p.rows());
        p.block_rows(i, &mut rows)?;
        r.blocks.push((p.block_text(i).to_string(), all(&rows)));
    }
    Ok(r)
}

// ---- the lists, from the texts ----

/// The words of a text with their positions, as the tokenizer of the store gives them.
fn words_of(a: &mut tantivy::tokenizer::TextAnalyzer, t: &str) -> Vec<(u32, String)> {
    let (mut out, mut ts) = (vec![], a.token_stream(t));
    while ts.advance() {
        out.push((ts.token().position as u32, ts.token().text.clone()))
    }
    out
}
fn special(s: &str) -> u8 {
    s.chars().fold(0, |m, c| m | match c { 'ß' | 'ẞ' => 1, 'İ' => 2, '\u{212A}' => 4, _ => 0 })
}
/// 3.9: the input has the text at its start or right after a plain sign.
fn has_block(input: &[u8], block: &[u8]) -> bool {
    (0..input.len().saturating_sub(block.len() - 1)).any(|at| input[at..].starts_with(block) && (at == 0 || plain(input[at - 1])))
}

/// The reader's answers for one file of the writer against the source rows. What was compared, for the sums.
#[derive(Default, Debug)]
struct Sums {
    rows: usize,
    word_rows: usize,
    keys: usize,
    key_rows: usize,
    key_runs: usize,
    block_rows: usize,
    lists: usize,
}
/// `checked`: what the check counted, when it passed the file.
fn compare(seed: u64, source: &[Row], made: &Made, got: &Read, checked: Option<&Checked>, shape: &Shape) -> Sums {
    let mut sums = Sums::default();
    // The rows (5.3, step 2), the times and the masks (step 5).
    assert_eq!(got.texts.len(), source.len(), "seed {seed}: rows");
    assert_eq!((made.rows as usize, made.runs as usize, made.frames as usize), (got.texts.len(), got.runs.len(), got.frames.len()), "seed {seed}: what the writer says it made");
    for (i, (s, g)) in source.iter().zip(&got.texts).enumerate() {
        assert!(s.input.as_bytes() == g.0 && s.output.as_bytes() == g.1, "seed {seed}: row {i} is not the row of the source");
    }
    for (f, (rows, earliest, latest, mask)) in got.frames.iter().enumerate() {
        for row in rows.clone() {
            let s = &source[row];
            assert!(*earliest <= s.at && s.at <= *latest, "seed {seed}: the times of frame {f} do not enclose row {row}");
            assert_eq!((special(&s.input) | special(&s.output)) & !mask, 0, "seed {seed}: the mask of frame {f} has a bit too few for row {row}");
            assert_eq!(mask & !SPECIAL, 0);
        }
    }
    assert_eq!(got.runs.iter().map(|r| r.1).sum::<usize>(), source.len());
    sums.rows = source.len();
    let run_of = |row: usize| got.runs.partition_point(|r| r.0 + r.1 <= row);
    let runs_of = |rows: &BTreeSet<usize>| rows.iter().map(|r| run_of(*r)).collect::<BTreeSet<usize>>();

    // List 1 (3.7: it is exact): every word of every row, with every row that has it.
    let mut analyzer = magpiedb::internals::analyzer();
    let tokens: Vec<[Vec<(u32, String)>; 2]> = source.iter().map(|s| [words_of(&mut analyzer, &s.input), words_of(&mut analyzer, &s.output)]).collect();
    let mut list1: BTreeMap<&[u8], BTreeSet<usize>> = BTreeMap::new();
    for (row, t) in tokens.iter().enumerate() {
        for (_, w) in t.iter().flatten() {
            list1.entry(w.as_bytes()).or_default().insert(row);
        }
    }
    assert_eq!(got.words.len(), list1.len(), "seed {seed}: the words of list 1");
    let mut common: HashMap<&[u8], u32> = HashMap::new();
    for ((word, rows), (w, c, r)) in list1.iter().zip(&got.words) {
        assert_eq!(*word, w.as_slice(), "seed {seed}: the words of list 1, in the order of their bytes");
        assert!(rows.iter().eq(r.iter()), "seed {seed}: the rows of the word {:?}: {r:?}, and the texts give {rows:?}", String::from_utf8_lossy(w));
        assert!(w.len() <= MAX_WORD);
        if let Some(c) = c {
            assert_eq!(*c as usize, common.len(), "seed {seed}: the common words have the numbers 0, 1, 2, ..");
            common.insert(word, *c);
        }
        sums.word_rows += r.len();
    }
    if let Some(checked) = checked {
        assert_eq!((checked.words, checked.common_words, checked.word_rows), (list1.len() as u64, common.len() as u64, sums.word_rows as u64), "seed {seed}: list 1 as the check counts it");
    }
    if let Some(checked) = checked {
        assert_eq!((made.words, made.common_words), (checked.words, checked.common_words), "seed {seed}: list 1 as the writer counts it");
    }

    // Lists 2, 3, .. (3.7, 3.8). A key is a list of common words, here by their numbers of list 1. `at[row][text]`:
    // the common keys of the list before, with their positions.
    assert!(got.lists >= 1 && got.lists <= shape.depth && !got.left_out, "seed {seed}: {} lists, and the choice was {}", got.lists, shape.depth);
    if let Some(checked) = checked {
        assert_eq!(checked.lists.len(), got.lists - 1, "seed {seed}: the lists that the check read");
    }
    let mut at: Vec<[Vec<(u32, Vec<u32>)>; 2]> = tokens.iter().map(|t| [0, 1].map(|i| t[i].iter().filter_map(|(p, w)| common.get(w.as_bytes()).map(|c| (*p, vec![*c]))).collect())).collect();
    let mut before: Vec<Vec<u32>> = (0..common.len() as u32).map(|c| vec![c]).collect();
    for n in 2..=got.lists {
        // From the texts: n common words that follow each other. The first n-1 and the last n-1 are common keys
        // of the list before; where two words have one position, each choice is a key.
        let mut want: BTreeMap<Vec<u32>, BTreeSet<usize>> = BTreeMap::new();
        let mut found: Vec<[Vec<(u32, Vec<u32>)>; 2]> = vec![];
        for (row, texts) in at.iter().enumerate() {
            found.push([0, 1].map(|i| {
                let mut here = vec![];
                for (p, a) in &texts[i] {
                    for (q, b) in &texts[i] {
                        if *q == p + 1 && a[1..] == b[..b.len() - 1] {
                            let key = [&a[..], &b[b.len() - 1..]].concat();
                            want.entry(key.clone()).or_default().insert(row);
                            here.push((*p, key));
                        }
                    }
                }
                here
            }));
        }
        // From the file: (x, y) are numbers of common keys of the list before.
        let (mut numbers, mut seen): (Vec<Vec<u32>>, BTreeSet<Vec<u32>>) = (vec![], BTreeSet::new());
        let mut counts = [0u64; 4];
        for (_, (x, y), c, rows) in got.keys.iter().filter(|k| k.0 == n) {
            let (a, b) = (&before[*x as usize], &before[*y as usize]);
            assert_eq!(a[1..], b[..b.len() - 1], "seed {seed}: list {n}: the two parts of ({x}, {y}) do not follow each other");
            let key = [&a[..], &b[b.len() - 1..]].concat();
            let Some(texts) = want.get(&key) else { panic!("seed {seed}: list {n} has the key {key:?}, and no text has it") };
            assert!(seen.insert(key.clone()), "seed {seed}: list {n} has the key {key:?} twice");
            counts[0] += 1;
            match c {
                Some(c) => {
                    assert_eq!(*c as usize, numbers.len(), "seed {seed}: the common keys of list {n} have the numbers 0, 1, 2, ..");
                    assert!(texts.iter().eq(rows.iter()), "seed {seed}: list {n}: the rows of the common key {key:?}: {rows:?}, and the texts give {texts:?}");
                    numbers.push(key);
                    counts[1] += 1;
                    counts[2] += rows.len() as u64;
                }
                None => {
                    // Not common: the list says its runs, and a row of them that has both parts MAY have the key.
                    let may: BTreeSet<usize> = rows.iter().copied().collect();
                    assert!(texts.is_subset(&may), "seed {seed}: list {n}: a row with the key {key:?} is not among the rows that may have it");
                    assert_eq!(runs_of(texts), runs_of(&may), "seed {seed}: list {n}: the runs of the key {key:?}");
                    counts[3] += runs_of(texts).len() as u64;
                }
            }
        }
        // 3.7: a list that is in the file has EVERY key of its kind.
        assert_eq!(seen.len(), want.len(), "seed {seed}: list {n} has {} keys, and the texts give {}", seen.len(), want.len());
        if let Some(checked) = checked {
            assert_eq!(checked.lists[n - 2], counts, "seed {seed}: list {n} as the check counts it");
        }
        assert_eq!(made.lists[n - 2][..2], counts[..2], "seed {seed}: list {n} as the writer counts it");
        sums.keys += counts[0] as usize;
        sums.key_rows += counts[2] as usize;
        sums.key_runs += counts[3] as usize;
        // The common keys of this list, with their positions, for the next one.
        let number: HashMap<&Vec<u32>, ()> = numbers.iter().map(|k| (k, ())).collect();
        at = found.into_iter().map(|t| t.map(|l| l.into_iter().filter(|(_, k)| number.contains_key(k)).collect())).collect();
        before = numbers;
    }
    sums.lists = got.lists;

    // The popular blocks (3.9): each named row has the text, at its start or after a plain sign.
    assert!(got.blocks.len() <= MAX_BLOCKS);
    for (text, rows) in &got.blocks {
        assert!(text.as_bytes().last().is_some_and(|c| plain(*c)), "seed {seed}: a block that does not end with a plain sign");
        for row in rows {
            assert!(has_block(source[*row].input.as_bytes(), text.as_bytes()), "seed {seed}: row {row} is a row of a popular block and has not its text");
        }
        sums.block_rows += rows.len();
    }
    if let Some(checked) = checked {
        assert_eq!((checked.blocks as usize, checked.block_rows as usize), (got.blocks.len(), sums.block_rows), "seed {seed}: the blocks as the check counts them");
    }
    if let Some(checked) = checked {
        assert_eq!((checked.rows as usize, checked.runs as usize, checked.frames as usize, checked.empty_rows), (source.len(), got.runs.len(), got.frames.len(), 0));
    }
    sums
}

fn seeds() -> std::ops::Range<u64> {
    match std::env::var("PACK_JOIN_SEEDS") {
        Ok(s) => {
            let (a, b) = s.split_once("..").expect("PACK_JOIN_SEEDS=from..to");
            a.parse().unwrap()..b.parse().unwrap()
        }
        Err(_) => 0..160,
    }
}
fn checked(dir: &Folder, source: &[Row]) -> Res<Checked> {
    check::check(&dir.pack(), &dir.0, ID, GENERATION, source.len() as u32, &mut |row: u32| {
        let r = &source[row as usize];
        Ok(Some(Text { input: r.input.clone(), output: r.output.clone(), started_at: r.at }))
    })
}

/// (a) The writer makes it, the check passes it, the reader reads it: the rows of the source and the lists of the
/// texts.
#[test]
fn every_file_of_the_writer_is_read_by_the_reader() {
    let (mut total, mut packs, mut deepest) = (Sums::default(), 0, 0);
    for seed in seeds() {
        let (traces, shape) = store(seed);
        let dir = Folder::new("a");
        let (source, made) = pack(&dir, &traces, shape);
        let c = checked(&dir, &source).unwrap_or_else(|e| panic!("seed {seed}: the check refuses a file of the writer: {e}"));
        let b = std::fs::read(dir.pack()).unwrap();
        let got = read(&b, ID, GENERATION).unwrap_or_else(|e| panic!("seed {seed}: the reader refuses a file of the writer: {e}"));
        let s = compare(seed, &source, &made, &got, Some(&c), &shape);
        // The reader asks for the pack and the generation that the commit names (3.11), and so does the check.
        for (id, generation) in [(ID + 1, GENERATION), (ID, GENERATION + 1)] {
            assert!(matches!(read(&b, id, generation), Err(Fault::Wrong(_))), "seed {seed}: the reader takes the file as pack {id} of generation {generation}");
            assert!(matches!(check::check_named(&dir.pack(), &dir.0, id, generation), Err(Fault::Wrong(_))), "seed {seed}: the check takes the file as pack {id} of generation {generation}");
        }
        assert!(check::check_named(&dir.pack(), &dir.0, ID, GENERATION).is_ok(), "seed {seed}: the form");
        packs += 1;
        deepest = deepest.max(s.lists);
        total = Sums { rows: total.rows + s.rows, word_rows: total.word_rows + s.word_rows, keys: total.keys + s.keys, key_rows: total.key_rows + s.key_rows, key_runs: total.key_runs + s.key_runs, block_rows: total.block_rows + s.block_rows, lists: 0 };
    }
    eprintln!("files of the writer read by the reader: {packs} packs, lists up to {deepest}; compared: {total:?}");
    if std::env::var_os("PACK_JOIN_SEEDS").is_none() {
        // The made-up stores must reach every part of the format, or the test says little.
        assert!(total.rows > 5_000 && total.word_rows > 50_000 && total.keys > 20_000 && total.key_rows > 50_000 && total.key_runs > 2_000 && total.block_rows > 500 && deepest >= 8, "the made-up stores are too small: {total:?}, lists up to {deepest}");
    }
}

// ---- (c) the check and the reader on one file ----

/// What each says of the form of a file: Ok(true) = takes it, Ok(false) = refuses it as a wrong file.
fn reader_takes(b: &[u8], id: u64, generation: u32) -> Result<bool, String> {
    match catch_unwind(AssertUnwindSafe(|| read(b, id, generation))) {
        Ok(Ok(_)) => Ok(true),
        Ok(Err(Fault::Wrong(_))) => Ok(false),
        Ok(Err(e)) => Err(format!("the reader: {e}")),
        Err(_) => Err("the reader: a panic".into()),
    }
}
fn check_takes(dir: &Folder, b: &[u8], id: u64, generation: u32) -> Result<bool, String> {
    std::fs::write(dir.pack(), b).unwrap();
    match catch_unwind(AssertUnwindSafe(|| check::check_named(&dir.pack(), &dir.0, id, generation))) {
        Ok(Ok(_)) => Ok(true),
        Ok(Err(Fault::Wrong(m))) => {
            if std::env::var_os("PACK_JOIN_SAYS").is_some() {
                eprintln!("    the check refuses: {m}")
            }
            Ok(false)
        }
        Ok(Err(e)) => Err(format!("the check: {e}")),
        Err(_) => Err("the check: a panic".into()),
    }
}

const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/packs");
fn json(name: &str) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(format!("{DATA}/{name}")).unwrap()).unwrap()
}

/// The files that are right in form and whose list 1 is not the list of their texts by the tokenizer of the store.
/// The second writer takes a word to be a run of ASCII letters and digits (`writer.py`, `words`): the words of a
/// text are not a part of the format page (3, the first lines; 3.12). So a file of it with a letter that is not
/// ASCII, or with a word after the letters of an escape, is wrong in fact. No reader can see that (3.11, the last
/// line); the check before a publish does (5.3). `check_alone` must call each of them `Differs`, and no other file.
const WRONG_IN_FACT: [&str; 10] = [
    "base",
    "flag-skip-on-frames",
    "all-common",
    "start-empty",
    "unknown-skip-part",
    "key-pages-variant-2",
    "limit: the plain bytes of a page",
    "limit: the plain bytes of a table",
    "limit: the bytes of a word",
    "utf8.pack",
];

/// (c) Every file of `writer.py cases`, and every normal pack: both take the form, or both refuse it, and that is
/// what the second writer says of the file.
#[test]
fn the_check_and_the_reader_agree_on_every_case_file() {
    let dir = Folder::new("c");
    let (mut wrong, mut n, mut in_fact) = (vec![], [0; 2], vec![]);
    let cases = json("cases.json");
    let normal = json("normal.json");
    let files = cases.as_array().unwrap().iter().map(|c| (format!("cases/{}", c["file"].as_str().unwrap()), c["name"].as_str().unwrap().to_string(), c["opens"].as_bool().unwrap()));
    let files: Vec<_> = files.chain(normal.as_array().unwrap().iter().map(|c| (format!("normal/{}", c["file"].as_str().unwrap()), c["file"].as_str().unwrap().to_string(), true))).collect();
    assert_eq!(files.len(), 73 + 9, "the files of `writer.py cases` and the normal packs");
    for (file, name, opens) in &files {
        let b = std::fs::read(format!("{DATA}/{file}")).unwrap();
        // The second writer takes schema 15 as a number of the list. This build has it in a test format only.
        let opens = *opens && (name != "schema-16" || SCHEMAS.contains(&16));
        match (reader_takes(&b, 0, 1), check_takes(&dir, &b, 0, 1)) {
            (Ok(r), Ok(c)) if r == c && r == opens => n[r as usize] += 1,
            (Ok(r), Ok(c)) => wrong.push(format!("{name}: the reader takes it: {r}, the check takes it: {c}, the second writer says: {opens}")),
            (r, c) => wrong.push(format!("{name}: {}", r.err().or(c.err()).unwrap())),
        }
        // The whole check, with the lists against the texts of the file itself.
        if opens {
            match check::check_alone(&dir.pack(), &dir.0) {
                Ok(c) => {
                    let got = read(&b, 0, 1).expect("the reader took it");
                    let rows = |l: &mut dyn Iterator<Item = usize>| l.sum::<usize>() as u64;
                    let same = (c.rows as usize, c.runs as usize, c.frames as usize, c.words as usize, c.lists_not_read) == (got.texts.len(), got.runs.len(), got.frames.len(), got.words.len(), got.left_out)
                        && c.word_rows == rows(&mut got.words.iter().map(|w| w.2.len()))
                        && (c.blocks as usize, c.block_rows) == (got.blocks.len(), rows(&mut got.blocks.iter().map(|b| b.1.len())))
                        && c.lists.len() == got.lists.saturating_sub(1)
                        && c.lists.iter().enumerate().all(|(i, l)| (l[0], l[1], l[2]) == (rows(&mut got.keys.iter().filter(|k| k.0 == i + 2).map(|_| 1)), rows(&mut got.keys.iter().filter(|k| k.0 == i + 2 && k.2.is_some()).map(|_| 1)), rows(&mut got.keys.iter().filter(|k| k.0 == i + 2 && k.2.is_some()).map(|k| k.3.len()))));
                    if !same {
                        wrong.push(format!("{name}: the check and the reader count another file: {c:?}"))
                    }
                }
                Err(Fault::Differs(m)) => {
                    eprintln!("    {name}: {m}");
                    in_fact.push(name.as_str())
                }
                Err(e) => wrong.push(format!("{name}: the whole check: {e}")),
            }
        }
    }
    eprintln!("case files and normal packs: both take {}, both refuse {}; right in form and wrong in fact: {in_fact:?}", n[1], n[0]);
    assert!(wrong.is_empty(), "{wrong:#?}");
    // The file `schema-16` is refused by a build of schema 15. A build of the test format (the test feature
    // `test-next-format`, format 16) reads it (3.12), and then its list is wrong in fact, as the lists of the others.
    let mut want = WRONG_IN_FACT.to_vec();
    if cfg!(feature = "test-next-format") {
        want.insert(6, "schema-16");
    }
    assert_eq!(in_fact, want, "the files that only the check before a publish can refuse (3.11)");
}

/// (c) Files of the writer with one changed bit, and cut files: the check and the reader say the same.
#[test]
fn the_check_and_the_reader_agree_on_changed_files_of_the_writer() {
    let (dir, scratch) = (Folder::new("bits"), Folder::new("bits-c"));
    let (mut n, mut r) = ([0; 2], Rng(99));
    for seed in [3, 11, 28] {
        let (traces, shape) = store(seed);
        pack(&dir, &traces, shape);
        let good = std::fs::read(dir.pack()).unwrap();
        for i in 0..150 {
            let mut b = good.clone();
            match i % 5 {
                // Near the end are the footer and the parts of an open; then anywhere; then a cut.
                0 | 1 => {
                    let at = b.len() - 1 - r.below(b.len().min(600));
                    b[at] ^= 1 << r.below(8)
                }
                2 | 3 => {
                    let at = r.below(b.len());
                    b[at] ^= 1 << r.below(8)
                }
                _ => b.truncate(r.below(b.len())),
            }
            match (reader_takes(&b, ID, GENERATION), check_takes(&scratch, &b, ID, GENERATION)) {
                (Ok(x), Ok(y)) if x == y => n[x as usize] += 1,
                (x, y) => panic!("seed {seed}, change {i}: the reader: {x:?}, the check: {y:?}"),
            }
        }
    }
    eprintln!("changed files of the writer: both refuse {}, both take {}", n[0], n[1]);
    assert!(n[0] >= 440, "a changed bit that both take: {}", n[1]);
}

/// The 21 wrong writers of gate 2 (`write::testing::plant`), now with the reader next to the check. On each file
/// the two say the same of the form. And each wrong writer is seen here with no check at all: the reader refuses
/// a file of it, or the reader's rows and lists are not those of the texts (`compare`).
#[test]
fn the_wrong_writers_of_gate_2_with_the_reader() {
    let scratch = Folder::new("planted-c");
    let mut seen = vec![];
    for bug in 1..=21u32 {
        let (mut how, mut files) = (None, 0);
        for seed in 0..60 {
            let (traces, shape) = store(seed);
            let dir = Folder::new("planted");
            write::testing::plant(bug);
            let made = catch_unwind(AssertUnwindSafe(|| pack(&dir, &traces, shape)));
            write::testing::plant(0);
            let Ok((source, made)) = made else { continue };
            files += 1;
            let b = std::fs::read(dir.pack()).unwrap();
            let (r, c) = (reader_takes(&b, ID, GENERATION), check_takes(&scratch, &b, ID, GENERATION));
            assert!(r.is_ok() && r == c, "wrong writer {bug}, seed {seed}: the reader: {r:?}, the check: {c:?}");
            if r == Ok(false) {
                how.get_or_insert(format!("the form (seed {seed}): {}", read(&b, ID, GENERATION).err().unwrap()));
                continue;
            }
            // The times are not in the lists: bug 12 is seen by the frame times against the source.
            let got = read(&b, ID, GENERATION).unwrap();
            if catch_unwind(AssertUnwindSafe(|| compare(seed, &source, &made, &got, None, &shape))).is_err() {
                how.get_or_insert(format!("the rows and lists against the texts (seed {seed})"));
            }
        }
        match how {
            Some(h) => seen.push(format!("{bug}: {h} ({files} files)")),
            None => panic!("wrong writer {bug}: no test of the join sees it in {files} files"),
        }
    }
    eprintln!("{}", seen.join("\n"));
}
