//! The writer of a pack file and the check before a publish (ANU-157, gate 2; `docs/pack-design.md` sections 3, 5.2
//! and 5.3; `docs/agent-pack-write.md`).
//!
//! - Made-up texts with the hard cases of the trial (`pack-trial/src/synth.rs`: the cases, not the code) are packed
//!   and checked against their source.
//! - Every limit of section 3.10 that an input can reach is reached.
//! - A wrong writer (`write::testing::plant`) must not pass the check: each planted bug names the step that sees it.
//! - An allocator counts the bytes of the thread that writes and checks.
//! - For the same input and the same choices the file has the bytes of the trial's writer (`THE_TRIAL`).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use magpiedb::pack::check::{self, Checked, Text};
use magpiedb::pack::format::*;
use magpiedb::pack::write::{self, Made, Over, Shape, Writer, SHAPE};

// ---- an allocator that counts the bytes of one thread ----

struct Counting;
thread_local! {
    /// This thread is counted; its bytes now; its most bytes at one time.
    static ON: Cell<bool> = const { Cell::new(false) };
    static LIVE: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}
fn count(n: isize) {
    if ON.try_with(Cell::get).unwrap_or(false) {
        let _ = LIVE.try_with(|l| {
            l.set(l.get() + n);
            let _ = PEAK.try_with(|p| p.set(p.get().max(l.get())));
        });
    }
}
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            count(layout.size() as isize);
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        count(-(layout.size() as isize));
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            // The old block and the new one can both be there while the bytes move.
            count(new_size as isize);
            count(-(layout.size() as isize));
        }
        p
    }
}
#[global_allocator]
static A: Counting = Counting;

/// The most bytes that this thread held at one time while `f` ran, over what it held before.
fn counted<T>(f: impl FnOnce() -> T) -> (T, usize) {
    (LIVE.set(0), PEAK.set(0), ON.set(true));
    let out = f();
    ON.set(false);
    (out, PEAK.get().max(0) as usize)
}
/// The most memory that the process had so far, as the system counts it (Linux; 0 elsewhere). It has what zstd
/// allocates in C, which the allocator of Rust does not see.
fn most_resident() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    status.lines().find_map(|l| l.strip_prefix("VmHWM:")).and_then(|l| l.trim().trim_end_matches("kB").trim().parse::<u64>().ok()).map_or(0, |kb| kb << 10)
}

// ---- made-up texts: the cases of the trial ----

#[derive(Clone)]
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        // splitmix64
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

/// Words of the hard kinds: two forms of one letter, the characters of the mask, scripts with no spaces, marks, words
/// around the longest that the tokenizer keeps (255 bytes), letters whose small form has more bytes.
fn vocabulary(r: &mut Rng) -> Vec<String> {
    let mut v: Vec<String> = [
        "the", "of", "a", "is", "to", "error", "file", "run", "test", "refund", "nrefund", "New", "null", "true", "tab", "b", "n", "t", "u00e9t", "x1", "0", "404", "e", "mail", "kiss", "sky", "This", "straße",
        "STRASSE", "ẞa", "İstanbul", "istanbul", "\u{212A}elvin", "kelvin", "ΣΟΦΟΣ", "σοφος", "σοφοσ", "é", "e\u{301}t", "été", "naïve", "हिन्दी", "Ünal", "日本語", "日", "本日は", "東京都", "カタカナ", "ภาษาไทย", "ภาษา",
        "ไทย", "ก", "한국어", "한국", "국어를", "어", "ភាសា\u{200B}ខ្មែរ", "ភាសាខ្មែរ", "ខ្មែរ", "🙂", "👨\u{200D}👩", "1️⃣", "\u{200B}", "\u{A0}", "—",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    for n in [254, 255, 256, 257, 300] {
        v.push(["ab", "q", "Zz9"][n % 3].chars().cycle().take(n).collect());
    }
    v.push("é".repeat(127));
    v.push("é".repeat(128));
    v.push(format!("s{}", "ß".repeat(127)));
    for s in ["\u{23A}".repeat(127), "\u{23E}".repeat(127) + "a", "\u{23A}".repeat(127) + "A", "\u{23A}".repeat(128)] {
        v.push(s);
    }
    for i in 0..r.below(60) {
        v.push(format!("w{}", i * i));
    }
    v
}
/// What stands between two words: also the letters of a JSON escape, after which a word stands there twice.
const BETWEEN: [&str; 25] = [" ", " ", " ", " ", " ", " ", " ", ", ", ". ", "\n", "\t", "", "-", "_", ".", "\\n", "\\\\n", "\\", "\\t", "\\u00e9", "\\\"", "\",\"", ": ", "/", "\\\\\\n"];
fn text(r: &mut Rng, v: &[String], words: usize, common: usize) -> String {
    let mut s = String::new();
    for _ in 0..words {
        s += if r.below(3) < 2 { &v[r.below(common)] } else { r.pick(v) };
        s += if r.below(4) < 3 { " " } else { r.pick(&BETWEEN) };
    }
    s
}
fn at_char(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i -= 1
    }
    i
}

#[derive(Clone, Debug)]
struct Row {
    input: String,
    output: String,
    at: i64,
}
/// One trace: a chat that grows, a chat that keeps a part of an earlier input, a chat as a JSON list that loses its
/// first message, rows with nothing in common, rows with the shared start. Some rows are copies of the row before.
fn trace(r: &mut Rng, v: &[String], start: i64, step: i64, common: usize, prompt: &str) -> Vec<Row> {
    let n = 1 + if r.one_in(8) { r.below(90) } else { r.below(14) };
    let kind = r.below(4);
    let (mut out, mut inputs, mut messages): (Vec<Row>, Vec<String>, Vec<String>) = (vec![], vec![], vec![]);
    let long = 1 + r.below(30);
    for _ in 0..n {
        let new = {
            let n = r.below(long);
            text(r, v, n, common)
        };
        let input = match (kind, inputs.is_empty()) {
            _ if r.one_in(9) => new,
            // The shared start right after a letter: its first word is another word here.
            _ if r.one_in(12) => format!("z{prompt}{new}"),
            (0, false) => r.pick(&inputs[inputs.len().saturating_sub(12)..]).clone() + &new,
            (1, false) => {
                let from = r.pick(&inputs[inputs.len().saturating_sub(3)..]);
                let k = at_char(from, r.below(from.len() + 1));
                from[..k].to_string() + &new
            }
            (2, _) => {
                messages.push(serde_json::to_string(&new).unwrap());
                if r.one_in(10) {
                    messages.remove(0);
                }
                format!("[{}]", messages.join(","))
            }
            (3, _) if r.one_in(2) => new,
            _ => {
                let n = r.below(9);
                prompt.replace("VARIABLE", &text(r, v, n, common)) + &new
            }
        };
        inputs.push(input.clone());
        // Few times, so there are many ties.
        let row = Row { input, output: if r.one_in(3) { String::new() } else { text(r, v, 12, common).chars().take(r.below(60)).collect() }, at: start + step * r.below(4) as i64 };
        if r.one_in(5) {
            // a copy of the span: the same, or with another output
            let mut c = row.clone();
            if r.one_in(2) {
                c.output += " late";
            }
            out.push(c);
        }
        out.push(row);
    }
    out
}
/// A made-up store: its traces, each with its rows in the order of the source, and the choices of its pack.
fn store(seed: u64) -> (Vec<Vec<Row>>, Shape) {
    let r = &mut Rng(seed);
    let v = vocabulary(r);
    let common = 1 + r.below(12);
    // Now and then every word of the shared start follows the letters `\n`, so it stands there twice.
    let prompt: String = if r.one_in(4) {
        String::new()
    } else if r.one_in(5) {
        (0..30 + r.below(120)).map(|_| r.pick(&v).clone() + "\\n").collect()
    } else {
        (0..1 + r.below(4))
            .map(|_| {
                let n = 10 + r.below(90);
                text(r, &v, n, common.max(8)) + ["\n", "\nVARIABLE\n", " VARIABLE "][r.below(3)]
            })
            .collect()
    };
    // The clock: small numbers, over 0, ms and ns since 1970, before 1970, and the ends of what a time can be.
    let (base, step) = *r.pick(&[(0i64, 1i64), (-3002, 1), (1_767_000_000_000, 1), (1_767_000_000_000_000_000, 1_000_000), (-1_767_000_000_000, 1000), (i64::MIN / 2, i64::MAX / 6_000)]);
    let mut traces = vec![];
    for _ in 0..2 + r.below(28) {
        let start = base + step * (1_000 * (r.below(6) as i64) + r.below(3) as i64);
        traces.push(trace(r, &v, start, step, common, &prompt));
    }
    // Traces at a limit of the format: a row larger than a frame (it stays live), rows of which two are larger than a
    // frame, more rows than a run can have (both are cut into runs).
    if r.one_in(20) {
        let (n, words) = [(1, 900_000), (4, 400_000), (9_000, 3)][r.below(3)];
        traces.push((0..n).map(|i| Row { input: (0..words).map(|k| format!("w{} ", (k * (i + 7)) % 997)).collect(), output: format!("the end of {i}"), at: base + step * (i % 5000) as i64 }).collect());
    }
    // The source has the rows of a trace in any order.
    for t in traces.iter_mut() {
        for i in (1..t.len()).rev() {
            let j = r.below(i + 1);
            t.swap(i, j);
        }
    }
    let shape = Shape {
        frame: 1 + r.below(6000),
        start_text: r.below(4000),
        page: 1 + r.below(3000),
        every: 1 + r.below(8),
        depth: 1 + r.below(9),
        blocks: if r.one_in(3) { 2 + r.below(2000) } else { SHAPE.blocks },
        cut: if r.one_in(2) { 1 + r.below(8000) } else { SHAPE.cut },
        level: *r.pick(&[1, 3, 19]),
        chunk: *r.pick(&[1, 4 << 10, 32 << 20]),
    };
    (traces, shape)
}

// ---- a pack of made-up texts ----

fn folder(tag: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("magpie-pack-write-{tag}-{}-{nanos}-{}", std::process::id(), N.fetch_add(1, Relaxed)));
    std::fs::create_dir_all(&d).unwrap();
    d
}
/// A folder that goes away with the test.
struct Folder(PathBuf);
impl Folder {
    fn new(tag: &str) -> Folder {
        Folder(folder(tag))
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

const ID: u64 = 7;
const GENERATION: u32 = 1;

/// What a pack was made of: for each row of the pack its source row, and the traces that stayed out.
struct Packed {
    rows: Vec<Row>,
    over: Vec<(usize, Over)>,
    made: Made,
}
/// Packs the traces, each with its rows in the order of their start (a tie keeps the order of the source), as the
/// job will give them.
fn pack(dir: &Folder, traces: &[Vec<Row>], shape: Shape) -> Res<Packed> {
    let mut w = Writer::new(&dir.0, shape)?;
    let (mut rows, mut over): (Vec<Option<Row>>, Vec<(usize, Over)>) = (vec![], vec![]);
    'traces: for (i, t) in traces.iter().enumerate() {
        let mut t: Vec<&Row> = t.iter().collect();
        t.sort_by_key(|r| r.at);
        for r in &t {
            if let Some(o) = w.row(&r.input, &r.output, r.at)? {
                over.push((i, o));
                continue 'traces;
            }
        }
        let numbers = w.end_trace()?;
        assert_eq!(numbers.len(), t.len());
        for (n, r) in numbers.iter().zip(&t) {
            if rows.len() <= *n as usize {
                rows.resize(*n as usize + 1, None);
            }
            assert!(rows[*n as usize].replace((*r).clone()).is_none(), "two rows of the source got the row {n}");
        }
    }
    assert_eq!(w.rows() as usize, rows.len());
    let made = w.finish(&dir.pack(), ID, GENERATION)?;
    assert_eq!(made.bytes, std::fs::metadata(dir.pack())?.len());
    Ok(Packed { rows: rows.into_iter().map(|r| r.expect("every row of the pack has a row of the source")).collect(), over, made })
}
/// The check before a publish, against the rows that the pack was made of.
fn checked(dir: &Folder, p: &Packed) -> Res<Checked> {
    let mut asked = 0;
    let c = check::check(&dir.pack(), &dir.0, ID, GENERATION, &mut |row: u32| {
        assert_eq!(row, asked, "the rows are asked in order, each once");
        asked += 1;
        let r = &p.rows[row as usize];
        Ok(Some(Text { input: r.input.clone(), output: r.output.clone(), started_at: r.at }))
    })?;
    assert_eq!(asked as usize, p.rows.len());
    assert_eq!((c.rows, c.runs, c.frames), (p.made.rows, p.made.runs, p.made.frames));
    Ok(c)
}
/// Only the folder of the pack is left of a writer and of a check: no temporary file.
fn nothing_left(dir: &Folder) {
    let left: Vec<_> = std::fs::read_dir(&dir.0).unwrap().map(|e| e.unwrap().file_name()).filter(|n| n != "0.pack").collect();
    assert!(left.is_empty(), "left in the folder: {left:?}");
}

#[test]
fn made_up_stores_pass_the_check() {
    let seeds: u64 = std::env::var("PACK_WRITE_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(60);
    let mut sum = std::collections::BTreeMap::<&str, u64>::new();
    for seed in 0..seeds {
        let (traces, shape) = store(seed);
        let dir = Folder::new("synth");
        let p = pack(&dir, &traces, shape).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        let c = checked(&dir, &p).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        // The check with no source reads the same lists from the texts of the file itself.
        let alone = check::check_alone(&dir.pack(), &dir.0).unwrap_or_else(|e| panic!("seed {seed}, alone: {e}"));
        assert_eq!(alone, c, "seed {seed}");
        nothing_left(&dir);
        assert_eq!((c.words, c.common_words), (p.made.words, p.made.common_words), "seed {seed}");
        assert_eq!(c.lists.iter().map(|l| [l[0], l[1]]).collect::<Vec<_>>(), p.made.lists.iter().map(|l| [l[0], l[1]]).collect::<Vec<_>>(), "seed {seed}");
        assert!(c.lists.len() < shape.depth && (c.lists.len() + 1 == shape.depth || p.made.lists_left_out), "seed {seed}");
        assert_eq!(c.blocks, p.made.blocks, "seed {seed}");
        assert!(p.made.parts[BLOCKS as usize] == 0 || p.made.blocks > 0);
        let whole: u64 = p.rows.iter().map(|r| (r.input.len() + r.output.len()) as u64).sum();
        assert_eq!(c.whole_text, whole, "seed {seed}");
        for (k, n) in [
            ("stores", 1),
            ("rows", c.rows as u64),
            ("runs", c.runs as u64),
            ("frames", c.frames as u64),
            ("traces_over_a_limit", p.over.len() as u64),
            ("word_rows", c.word_rows),
            ("lists_of_longer_keys", c.lists.len() as u64),
            ("rows_of_common_longer_keys", c.lists.iter().map(|l| l[2]).sum()),
            ("runs_of_other_longer_keys", c.lists.iter().map(|l| l[3]).sum()),
            ("stores_with_lists_left_out", p.made.lists_left_out as u64),
            ("popular_blocks", c.blocks as u64),
            ("rows_of_popular_blocks", c.block_rows),
            ("traces_cut_into_runs", (c.runs as usize > traces.len() - p.over.len()) as u64),
            ("whole_text", whole),
            ("new_text", p.made.new_text),
        ] {
            *sum.entry(k).or_default() += n;
        }
    }
    println!("made-up stores: {sum:?}");
    // The cases must be there, or the test proves nothing about them.
    if seeds >= 60 {
        for k in ["traces_over_a_limit", "rows_of_common_longer_keys", "runs_of_other_longer_keys", "stores_with_lists_left_out", "rows_of_popular_blocks", "traces_cut_into_runs"] {
            assert!(sum[k] > 0, "no store has the case {k}");
        }
    }
}
