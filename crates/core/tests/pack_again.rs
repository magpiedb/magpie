//! The tight pack, gate 8: one pack FILE made again from its live rows, with no store (ANU-157;
//! docs/pack-design.md 3.14; docs/agent-pack-purge.md). In every build:
//!
//! `cargo test --release -p magpiedb --test pack_again`
//!
//! A pack is written from made-up runs whose inputs share their starts in chains and in trees. Then some rows are
//! "dead", and the file is made again (`Writer::again_run`). THE RULE: every row keeps its number; a live row has
//! its two texts, byte for byte; a dead row is empty; the new file passes the check before a publish; and the new
//! file has no more new text than the old one.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use magpiedb::internals::pack::check;
use magpiedb::internals::pack::read::Pack;
use magpiedb::internals::pack::write::{self, Shape, Writer, SHAPE};

struct Dir(PathBuf);
impl Dir {
    fn new(tag: &str) -> Dir {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let d = std::env::temp_dir().join(format!("magpie-pack-again-{tag}-{}-{}-{nanos:x}", std::process::id(), NEXT.fetch_add(1, Relaxed)));
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn words(rng: &mut Rng, tag: &str, n: usize) -> String {
    let mut t = String::new();
    for _ in 0..n {
        match rng.below(30) {
            0 => t.push_str("Stra\u{df}e \u{130}stanbul \u{212a}elvin "),
            1 => t.push_str("\u{4f60}\u{597d} caf\u{e9} "),
            2 => t.push_str("line\\nnext "),
            3 => t.push('\n'),
            _ => t.push_str(&format!("{tag}w{} ", rng.below(3000))),
        }
    }
    t
}

/// One row as it was written: its two texts, its start, its number in the pack.
#[derive(Clone)]
struct Row {
    input: String,
    output: String,
    at: i64,
    number: u32,
}

/// The rows of one run of a trace: an input is the input of one of the 8 rows before it (whole, or cut somewhere),
/// then more text; or it is new; or it is the same input again; or empty.
fn trace(rng: &mut Rng, tag: &str, steps: usize, at: i64) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for i in 0..steps {
        let n = 1 + rng.below(60);
        let more = words(rng, &format!("{tag}i{i}"), n);
        let back = rows.len().min(8);
        let input = match rng.below(10) {
            0 => String::new(),
            1 => more,
            2 if back > 0 => rows[rows.len() - 1 - rng.below(back)].input.clone(),
            3 if back > 0 => {
                // A part of an earlier input: the writer cuts after a plain sign.
                let old = &rows[rows.len() - 1 - rng.below(back)].input;
                let mut cut = rng.below(old.len() + 1);
                while !old.is_char_boundary(cut) {
                    cut -= 1;
                }
                format!("{}{more}", &old[..cut])
            }
            _ if back > 0 => {
                let near = back.min(1 + rng.below(8));
                format!("{}{more}", rows[rows.len() - 1 - rng.below(near)].input)
            }
            _ => more,
        };
        let n = 1 + rng.below(20);
        let output = if rng.below(6) == 0 { String::new() } else { words(rng, &format!("{tag}o{i}"), n) };
        rows.push(Row { input, output, at: at + i as i64 * 10 + rng.below(5) as i64, number: 0 });
    }
    rows
}

fn shape(rng: &mut Rng) -> Shape {
    match rng.below(3) {
        0 => Shape { frame: 2 << 10, cut: 6 << 10, page: 1 << 10, level: 3, ..SHAPE },
        1 => Shape { frame: 1 << 10, cut: 2 << 10, page: 512, level: 1, depth: 3, ..SHAPE },
        _ => Shape { level: 3, ..SHAPE },
    }
}

/// The texts of every row of an open pack.
fn texts(pack: &Pack) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for frame in 0..pack.frames().len() {
        let u = pack.frame(frame).unwrap();
        for row in u.rows() {
            let mut input = Vec::new();
            assert!(u.input(row, &mut input));
            out.push((String::from_utf8(input).unwrap(), String::from_utf8(u.output(row).unwrap().to_vec()).unwrap()));
        }
    }
    out
}

/// Makes `old` again with these live rows: the new file, checked, and what the writer says of it.
fn again(dir: &Dir, old: &Pack, live: &[Option<i64>], generation: u32, shape: Shape) -> (Vec<u8>, write::Made) {
    let mut w = Writer::new(&dir.0, shape).unwrap();
    for frame in 0..old.frames().len() {
        let u = old.frame(frame).unwrap();
        let mut row = u.rows().start;
        while row < u.rows().end {
            let of = old.run_rows(old.run_of(row).unwrap());
            w.again_run(&u, of.clone(), &mut |r| live[r]).unwrap();
            row = of.end;
        }
    }
    let path = dir.0.join(format!("g{generation}-{}.pack", NEXT.fetch_add(1, Relaxed)));
    let made = w.finish(&path, 7, generation).unwrap();
    let before = texts(old);
    let mut source = |row: u32| -> magpiedb::internals::pack::util::Res<Option<check::Text>> {
        let (input, output) = before[row as usize].clone();
        Ok(live[row as usize].map(|started_at| check::Text { input, output, started_at }))
    };
    let checked = check::check(&path, &dir.0, 7, generation, live.len() as u32, &mut source).unwrap_or_else(|e| panic!("the check of a pack that was made again: {e}"));
    assert_eq!(checked.empty_rows as usize, live.iter().filter(|l| l.is_none()).count());
    (std::fs::read(&path).unwrap(), made)
}
static NEXT: AtomicU64 = AtomicU64::new(0);

fn seeds() -> std::ops::Range<u64> {
    match std::env::var("MAGPIE_PACK_AGAIN_SEEDS").ok().and_then(|n| n.parse().ok()) {
        Some(n) => 0..n,
        None => 0..60,
    }
}

#[test]
fn a_pack_that_is_made_again_has_its_live_rows_and_empty_dead_rows() {
    let (mut dead_total, mut moved, mut rounds) = (0u64, 0u64, 0u64);
    for seed in seeds() {
        let dir = Dir::new(&format!("s{seed}"));
        let mut rng = Rng(seed * 2_654_435_761 + 99);
        let shape = shape(&mut rng);
        let mut w = Writer::new(&dir.0, shape).unwrap();
        let mut rows: Vec<Row> = Vec::new();
        for t in 0..1 + rng.below(12) {
            let most = if rng.below(4) == 0 { 60 } else { 14 };
            let steps = 1 + rng.below(most);
            let mut of = trace(&mut rng, &format!("t{t}"), steps, t as i64 * 100_000);
            for r in &of {
                assert!(w.row(&r.input, &r.output, r.at).unwrap().is_none());
            }
            for (r, n) in of.iter_mut().zip(w.end_trace().unwrap()) {
                r.number = *n;
            }
            rows.extend(of);
        }
        let path = dir.0.join("g0.pack");
        let made = w.finish(&path, 7, 0).unwrap();
        rows.sort_by_key(|r| r.number);
        let mut pack = Pack::open(Box::new(std::fs::read(&path).unwrap()), 7, 0).unwrap();
        assert_eq!(texts(&pack), rows.iter().map(|r| (r.input.clone(), r.output.clone())).collect::<Vec<_>>());
        let mut live: Vec<Option<i64>> = rows.iter().map(|r| Some(r.at)).collect();
        let mut new_text = made.new_text;
        // Three generations: more rows die each time. Whole traces, single rows, every row, none.
        for generation in 1..=3 {
            let kind = rng.below(8);
            for (i, l) in live.iter_mut().enumerate() {
                let dies = match kind {
                    0 => false,
                    1 => true,
                    2 => rows[i].at / 100_000 % 2 == 0,
                    3 => i % 2 == 0,
                    4 => i % 2 == 1,
                    _ => rng.below(1 + kind) == 0,
                };
                if dies {
                    *l = None;
                }
            }
            let (bytes, made) = again(&dir, &pack, &live, generation, shape);
            let new = Pack::open(Box::new(bytes), 7, generation).unwrap();
            assert_eq!((new.rows(), new.runs()), (pack.rows(), pack.runs()), "seed {seed}: every row keeps its number and its run");
            for (i, got) in texts(&new).into_iter().enumerate() {
                match live[i] {
                    Some(_) => assert!(got.0 == rows[i].input && got.1 == rows[i].output, "seed {seed}, generation {generation}: the live row {i} has another text"),
                    None => assert!(got.0.is_empty() && got.1.is_empty(), "seed {seed}, generation {generation}: the dead row {i} is not empty"),
                }
            }
            // A text that a dead row and a live row shared is written once: the file has no more new text than before.
            assert!(made.new_text <= new_text, "seed {seed}, generation {generation}: the new text grew from {new_text} to {}", made.new_text);
            moved += u64::from(made.new_text < new_text && live.iter().any(Option::is_some));
            new_text = made.new_text;
            if live.iter().all(Option::is_none) {
                assert_eq!(made.new_text, 0, "seed {seed}: a pack with no live row has no text");
            }
            dead_total += live.iter().filter(|l| l.is_none()).count() as u64;
            rounds += 1;
            pack = new;
        }
    }
    println!("pack_again: {rounds} packs made again, {dead_total} dead rows in them, {moved} with less new text and a live row");
    if seeds() == (0..60) {
        assert!(dead_total > 2_000 && moved > 60, "the test lost its cases: {dead_total} dead rows, {moved} packs with less text");
    }
}

/// The form of a dead row is the one of the design (3.14): `d = 1`, a cut of the whole input before it, no rest
/// and no output; a dead first row of a run is `0, 0, 0`. Read from the plain bytes of the frames, with no line of
/// the reader.
#[test]
fn a_dead_row_has_the_bytes_of_the_design() {
    let dir = Dir::new("form");
    let shape = Shape { level: 3, ..SHAPE };
    let mut w = Writer::new(&dir.0, shape).unwrap();
    // One run of four rows: a chain. (`red fox. ` is shared; the writer shares 32 bytes or more.)
    let base = "the quick red fox jumps over the lazy dog. ";
    let inputs = [base.to_string(), format!("{base}two. "), format!("{base}two. three. "), format!("{base}two. four. ")];
    for (i, input) in inputs.iter().enumerate() {
        assert!(w.row(input, &format!("out{i}"), 1000 + i as i64).unwrap().is_none());
    }
    let numbers = w.end_trace().unwrap().to_vec();
    let path = dir.0.join("g0.pack");
    w.finish(&path, 7, 0).unwrap();
    let pack = Pack::open(Box::new(std::fs::read(&path).unwrap()), 7, 0).unwrap();
    // Dead: the first row of the run (the root of the chain) and the row after it in the file.
    let mut live: Vec<Option<i64>> = (0..4).map(|i| Some(1000 + i)).collect();
    let (first, second) = (numbers.iter().position(|n| *n == 0).unwrap(), numbers.iter().position(|n| *n == 1).unwrap());
    live[0] = None;
    live[1] = None;
    let (bytes, made) = again(&dir, &pack, &live, 1, shape);
    let new = Pack::open(Box::new(bytes.clone()), 7, 1).unwrap();
    let got = texts(&new);
    for (i, n) in numbers.iter().enumerate() {
        let want = if i == first || i == second { String::new() } else { inputs[i].clone() };
        assert_eq!(got[*n as usize].0, want);
    }
    // The plain bytes of the one frame: the mask, the lengths of heads and rests, then the heads.
    let plain = plain_frame(&new, &bytes);
    let heads = &plain[3..3 + plain[1] as usize];
    assert_eq!(&heads[..3], &[0, 0, 0], "a dead first row of a run is 0, 0, 0");
    assert_eq!(&heads[3..7], &[1, 0, 0, 0], "a dead row after an empty row: d 1, cut 0, rest 0, output 0");
    // The third row had shared with the dead rows: it has the whole text itself now, as the root of a tree.
    assert_eq!(heads[7], 0, "a live row whose shared text was in dead rows starts a tree");
    // The fourth row shares with the third, as before.
    let fourth = &heads[7 + 1 + 2..];
    assert!(fourth[0] == 1 && made.new_text < 2 * inputs[2].len() as u64 + 20, "the last row still shares its start: {heads:?}");
    // A dead row AFTER a live row: d 1 and a cut of the whole input before it.
    let mut live2: Vec<Option<i64>> = (0..4).map(|i| Some(1000 + i)).collect();
    live2[1] = None;
    let (bytes, _) = again(&dir, &pack, &live2, 1, shape);
    let new = Pack::open(Box::new(bytes.clone()), 7, 1).unwrap();
    let plain = plain_frame(&new, &bytes);
    let heads = &plain[3..3 + plain[1] as usize];
    let root_len = got_len(&pack, 0);
    assert_eq!(heads[0], 0);
    // Row 0: d 0, its rest (one byte of length: under 128), its output. Then the dead row.
    assert_eq!(&heads[3..7], &[1, root_len as u8, 0, 0], "a dead row after a live one cuts all {root_len} bytes of the input before it");
}

fn got_len(pack: &Pack, row: usize) -> usize {
    pack.frame(0).unwrap().input_len(row).unwrap()
}

/// The plain bytes of the first frame of a pack, unpacked here with its start text.
fn plain_frame(pack: &Pack, bytes: &[u8]) -> Vec<u8> {
    let f = &pack.frames()[0];
    let packed = &bytes[f.at as usize..f.at as usize + f.len as usize];
    assert_eq!(crc32fast::hash(packed), f.crc, "the place of the frame in the file");
    let mut unpack = match pack.start().is_empty() {
        true => zstd::bulk::Decompressor::new().unwrap(),
        false => zstd::bulk::Decompressor::with_dictionary(pack.start()).unwrap(),
    };
    unpack.decompress(packed, f.plain as usize).unwrap()
}

/// The stand-in (docs/agent-pack-purge.md): two live rows shared a text with a dead row, and not with each other in
/// the old file. The first of them in the file takes the text, and the second shares it with the first: the text is
/// in the new file once. Read from the plain bytes of the frame.
#[test]
fn a_text_that_two_live_rows_shared_with_a_dead_row_is_written_once() {
    let dir = Dir::new("stand-in");
    let shape = Shape { level: 3, ..SHAPE };
    let mut w = Writer::new(&dir.0, shape).unwrap();
    let a = "the first part of the rules, long enough to share. ";
    let b = "the second part of the rules, as long as the first. ";
    // The parent has both parts. One row shares the first part with it, the other row both parts: so neither is
    // the nearest row of the other, and both hang on the parent.
    let inputs = [format!("{a}{b}and its own end. "), format!("{a}x1. "), format!("{a}{b}y2. ")];
    for (i, input) in inputs.iter().enumerate() {
        assert!(w.row(input, &format!("o{i}"), 1000 + i as i64).unwrap().is_none());
    }
    let numbers = w.end_trace().unwrap().to_vec();
    assert_eq!(numbers, [0, 2, 1], "the row that shares more comes first in the file");
    let path = dir.0.join("g0.pack");
    let old_made = w.finish(&path, 7, 0).unwrap();
    let pack = Pack::open(Box::new(std::fs::read(&path).unwrap()), 7, 0).unwrap();
    let frame = pack.frame(0).unwrap();
    assert!(frame.row(1).unwrap().up == 0 && frame.row(2).unwrap().up == 0, "both rows hang on the parent in the old file");
    let live = [None, Some(1002), Some(1001)];
    let (bytes, made) = again(&dir, &pack, &live, 1, shape);
    let new = Pack::open(Box::new(bytes.clone()), 7, 1).unwrap();
    let plain = plain_frame(&new, &bytes);
    let heads = &plain[3..3 + plain[1] as usize];
    let (long, short) = (inputs[2].len() as u8, a.len() as u8);
    assert!(long < 128 && plain[2] < 128, "one byte for each length of this test");
    assert_eq!(heads, &[0, 0, 0, 0, long, 2, 1, long - short, 4, 2], "the dead parent; the row with both parts as a root; the other row shares the first part with it");
    assert_eq!(made.new_text, inputs[2].len() as u64 + 4 + 4, "the first part is in the file once");
    assert!(made.new_text < old_made.new_text);
    let got = texts(&new);
    assert_eq!((got[0].0.as_str(), got[1].0.as_str(), got[2].0.as_str()), ("", inputs[2].as_str(), inputs[1].as_str()));
}
