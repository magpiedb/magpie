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

use magpiedb::internals::pack::check::{self, Checked, Text};
use magpiedb::internals::pack::format::*;
use magpiedb::internals::pack::write::{self, Made, Over, Shape, Writer, SHAPE};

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
        room: write::ROOM,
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
    pack_as(dir, traces, shape, ID)
}
fn pack_as(dir: &Folder, traces: &[Vec<Row>], shape: Shape, id: u64) -> Res<Packed> {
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
    // A test makes one pack after the other in its folder, and the writer never writes over a file.
    let _ = std::fs::remove_file(dir.pack());
    let made = w.finish(&dir.pack(), id, GENERATION)?;
    assert_eq!(made.bytes, std::fs::metadata(dir.pack())?.len());
    Ok(Packed { rows: rows.into_iter().map(|r| r.expect("every row of the pack has a row of the source")).collect(), over, made })
}
/// The check before a publish, against the rows that the pack was made of.
fn checked(dir: &Folder, p: &Packed) -> Res<Checked> {
    let mut asked = 0;
    let c = check::check(&dir.pack(), &dir.0, ID, GENERATION, p.rows.len() as u32, &mut |row: u32| {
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

// ---- the bytes of the trial ----

/// A larger made-up store for the comparison with the trial's writer: many traces that share a start of some lines
/// (in two variants, so there are popular blocks), enough text for many frames and pages, and the traces at a limit.
/// `escapes`: every word of the shared start follows the letters `\n`, so a list of longer keys is left out.
fn corpus(seed: u64, n: usize, escapes: bool, large: bool) -> Vec<Vec<Row>> {
    let r = &mut Rng(seed);
    let v = vocabulary(r);
    let common = 12;
    let line = |r: &mut Rng| {
        let n = 10 + r.below(90);
        text(r, &v, n, common) + ["\n", "\nVARIABLE\n", " VARIABLE\n"][r.below(3)]
    };
    let lines: Vec<String> = (0..6).map(|_| line(r)).collect();
    let prompts: Vec<String> = if escapes {
        vec![(0..150).map(|_| r.pick(&v).clone() + "\\n").collect()]
    } else {
        // The second variant has another fourth line.
        vec![lines.concat(), [&lines[..3], &[line(r)], &lines[4..]].concat().concat()]
    };
    let mut traces = vec![];
    for t in 0..n {
        let prompt = if r.one_in(6) { "" } else { &prompts[r.below(prompts.len())] };
        traces.push(trace(r, &v, 1_767_000_000_000 + 1000 * t as i64, 1, common, prompt));
    }
    if large {
        for (n, words) in [(1usize, 900_000usize), (4, 400_000), (9_000, 3)] {
            let at = 1_767_000_000_000 + 1000 * traces.len() as i64;
            traces.push((0..n).map(|i| Row { input: (0..words).map(|k| format!("w{} ", (k * (i + 7)) % 997)).collect(), output: format!("the end of {i}"), at: at + (i % 500) as i64 }).collect());
        }
    }
    traces
}
/// The stores that the trial's writer packed too.
const CORPORA: [(&str, u64, usize, bool, bool); 3] = [("lines", 11, 2500, false, false), ("escapes", 12, 600, true, false), ("limits", 13, 300, false, true)];

/// Writes each store of `CORPORA` as the trial reads it, and its pack with the files that `testdata/packs/spec.py` wants:
/// `PACK_TRIAL_DIR=<folder> cargo test --release -p magpiedb --test pack_write -- --ignored sources`. The commands
/// that follow: `docs/agent-pack-write.md`.
#[test]
#[ignore]
fn sources_for_the_trial_and_for_the_second_reader() {
    use std::io::Write;
    let to = PathBuf::from(std::env::var("PACK_TRIAL_DIR").expect("PACK_TRIAL_DIR"));
    for (name, seed, n, escapes, large) in CORPORA {
        let traces = corpus(seed, n, escapes, large);
        let dir = to.join(name);
        std::fs::create_dir_all(dir.join("c")).unwrap();
        // One span a line. The trial sorts the rows of a trace by their start and then by their span id, and the
        // traces by their first start: the ids here keep the order of the source for a tie.
        let (mut f, mut at, mut places) = (std::io::BufWriter::new(std::fs::File::create(dir.join("spans.ndjson")).unwrap()), 0u64, std::collections::HashMap::new());
        for (t, rows) in traces.iter().enumerate() {
            for (i, r) in rows.iter().enumerate() {
                let mut s = magpiedb::Span::new(format!("t{t:05}"), format!("s{i:05}"), "agent", r.at);
                (s.input, s.output) = (r.input.clone(), r.output.clone());
                let line = serde_json::to_string(&s).unwrap() + "\n";
                f.write_all(line.as_bytes()).unwrap();
                places.entry((&r.input, &r.output, r.at)).or_insert_with(Vec::new).push((at, line.len()));
                at += line.len() as u64;
            }
        }
        f.flush().unwrap();
        let folder = Folder(dir.join("c"));
        let p = pack_as(&folder, &traces, SHAPE, 0).unwrap();
        // For the second reader: the line of the source of each row of the pack. Two equal rows may take each other's line.
        let lines: Vec<(u64, usize)> = p.rows.iter().map(|r| places.get_mut(&(&r.input, &r.output, r.at)).unwrap().pop().unwrap()).collect();
        std::fs::write(dir.join("runs.json"), serde_json::json!({"source": dir.join("spans.ndjson"), "runs": [{"lines": lines}]}).to_string()).unwrap();
        println!("{name}: {:?}", p.made);
        std::mem::forget(folder);
    }
}

fn sha256(path: &std::path::Path) -> String {
    ring::digest::digest(&ring::digest::SHA256, &std::fs::read(path).unwrap()).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// What the trial's writer made of each store of `CORPORA` (its file: bytes and SHA-256), and what the second reader
/// `testdata/packs/spec.py` counted in the file of this writer: (word, row) pairs, rows of common longer keys, runs of
/// other longer keys, popular blocks. How they were made: `docs/agent-pack-write.md`, "The bytes of the trial".
const THE_TRIAL: [(u64, &str, [u64; 4]); 3] = [
    (2_583_549, "a53191bef1ba874a2132b11d22e99b80042fab6d25eaf5147355a3e67e305e3b", [1_528_837, 30_859_557, 243_451, 11]),
    (485_716, "037f49dde939457d88cf6fa347b57ba95744a46a5e3b7be0b03c7161d84ffce4", [382_267, 16_489_348, 48_592, 0]),
    (390_320, "9226c57d670e76361b3facf79f9aac0fd91f6d245af38c114736ea27f9d66c5c", [270_759, 2_807_034, 32_155, 21]),
];

/// For the same input and the same choices, the file is the file of the trial's writer, byte for byte: the frames
/// and their order of rows, the start text, every list and its pages, the popular blocks, the tables, the footer.
/// The packed bytes are those of zstd 1.6.0 at level 19 (`zstd-sys` 2.2.0 in `Cargo.lock`): with another zstd only
/// the plain bytes of each block are fixed, and this test must get new numbers.
#[test]
fn the_bytes_of_the_trial() {
    for ((name, seed, n, escapes, large), (bytes, hash, counts)) in CORPORA.into_iter().zip(THE_TRIAL) {
        let traces = corpus(seed, n, escapes, large);
        let dir = Folder::new("trial");
        let p = pack_as(&dir, &traces, SHAPE, 0).unwrap();
        // A pack file holds the schema number of the build that wrote it (3.2), and the trial wrote 14, before the
        // format step that made 15 the first schema with packs. So the file of this writer is the file of the trial
        // but for that number: with 14 in its footer again (and the checksum of the footer that follows from it),
        // every byte is the trial's.
        let bytes_now = std::fs::read(dir.pack()).unwrap();
        let mut foot = Footer::read(bytes_now.len() as u64, |at, n| Ok(bytes_now[at as usize..at as usize + n].to_vec())).unwrap();
        let own = foot.bytes();
        assert!(bytes_now.ends_with(&own) && foot.schema == *SCHEMAS.last().unwrap(), "{name}: the footer of the file");
        foot.schema = 14;
        let as_the_trial = [&bytes_now[..bytes_now.len() - own.len()], &foot.bytes()[..]].concat();
        let now: String = ring::digest::digest(&ring::digest::SHA256, &as_the_trial).as_ref().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!((p.made.bytes, now.as_str()), (bytes, hash), "{name}: not the bytes of the trial");
        assert_eq!(p.over.len(), large as usize, "{name}");
        let c = check::check(&dir.pack(), &dir.0, 0, GENERATION, p.rows.len() as u32, &mut |row: u32| {
            let r = &p.rows[row as usize];
            Ok(Some(Text { input: r.input.clone(), output: r.output.clone(), started_at: r.at }))
        })
        .unwrap();
        // The check counts what the second reader counted.
        assert_eq!([c.word_rows, c.lists.iter().map(|l| l[2]).sum(), c.lists.iter().map(|l| l[3]).sum(), c.blocks as u64], counts, "{name}");
        nothing_left(&dir);
    }
}

// ---- a wrong writer ----

/// A store for the planted bugs: the shared start in two variants, escapes, long words, the characters of the mask
/// in outputs only, traces of several trees.
fn planted_store() -> Vec<Vec<Row>> {
    let mut traces = corpus(21, 160, false, false);
    traces.extend(corpus(22, 40, true, false));
    // A text of ASCII with the characters of the mask in its output only, long enough to fill a frame alone.
    traces.push(vec![Row { input: "plain words only ".repeat(40), output: "Straße in İstanbul at 300 \u{212A}".into(), at: 5 }]);
    traces
}

/// Each bug of a wrong writer, the choices that make it show, and what the check must say. The check must find
/// every one (the stop rule of gate 2): a bug that it does not see would be published.
#[test]
fn the_check_finds_every_planted_bug() {
    let traces = planted_store();
    let small = Shape { frame: 3000, start_text: 3000, page: 700, every: 4, depth: 5, level: 1, ..SHAPE };
    let one_run_a_frame = Shape { frame: 1, ..small };
    let many_runs_a_frame = Shape { frame: 200_000, every: 1, ..small };
    // With no bug every one of these packs passes.
    for shape in [small, one_run_a_frame, many_runs_a_frame] {
        let dir = Folder::new("planted");
        let p = pack(&dir, &traces, shape).unwrap();
        let c = checked(&dir, &p).unwrap();
        assert!(c.blocks > 0 && c.lists.len() == 4 && c.lists.iter().all(|l| l[2] > 0) && c.lists[..2].iter().all(|l| l[3] > 0), "the store has not every case: {c:?}");
    }
    let bugs: [(u32, &str, Shape, &[&str]); 21] = [
        (1, "list 1 has not the words of some outputs", small, &["list 1 is not what the texts"]),
        (2, "list 1 gives the words of a shared piece of input to one row only", small, &["list 1 is not what the texts"]),
        (3, "the rows of list 1 are told with the main tree at row 0", small, &["list 1 is not what the texts", "names rows that its run does not have"]),
        (4, "a key of two words on both sides of a cut is not found", small, &["is not what the texts"]),
        (5, "a key goes over a word that is too long to index", small, &["is not what the texts"]),
        (6, "a key of three words whose two parts are not of one text", small, &["is not what the texts", "two parts that do not follow each other"]),
        (7, "the rows of a common longer key are told from all rows of the run", small, &["is not what the texts", "names rows that its run does not have", "bytes too many"]),
        (8, "a longer key that is not common is left out", small, &["a key that is not common too many or too few"]),
        (9, "two common words have other numbers in list 2 than in list 1", small, &["is not what the texts", "has not both of its parts"]),
        (10, "a run of a longer key that is not common is left out", small, &["a key that is not common too many or too few"]),
        (11, "the mask of a frame is made from the inputs only", one_run_a_frame, &["and its texts need"]),
        (12, "the times of a frame are those of its first run", many_runs_a_frame, &["is not between the two times"]),
        (13, "an output loses a space at its end", small, &["its output is not the one of its source"]),
        (14, "of two words at one position only the first is in list 1", small, &["list 1 is not what the texts"]),
        (15, "a popular block names a row that has not its text", small, &["and has not its text"]),
        (16, "the checksum of a part is of other bytes", small, &["its checksum is another"]),
        (17, "the directory names another first row of the main tree", small, &["main tree of a run is not where", "names rows that its run does not have", "list 1 is not what the texts"]),
        (18, "list 1 gives the words of an output to the next row", small, &["list 1 is not what the texts"]),
        (19, "a table of pages counts the common keys before a page wrong", small, &["another number of common"]),
        (20, "a common longer key has every row that can have it", small, &["a common key with a row too many or too few"]),
        (21, "some words of list 1 have every row of their run", small, &["list 1 is not what the texts"]),
    ];
    let mut seen = vec![];
    for (bug, what, shape, words) in bugs {
        let dir = Folder::new("planted");
        write::testing::plant(bug);
        let p = pack(&dir, &traces, shape);
        write::testing::plant(0);
        let p = p.unwrap_or_else(|e| panic!("bug {bug} ({what}): the writer itself failed: {e}"));
        match checked(&dir, &p) {
            Ok(_) => panic!("bug {bug} ({what}): THE CHECK DID NOT SEE IT"),
            Err(e) => {
                let e = e.to_string();
                assert!(words.iter().any(|w| e.contains(w)), "bug {bug} ({what}): the check failed for another reason: {e}");
                seen.push(format!("{bug}: {what} -> {e}"));
            }
        }
        nothing_left(&dir);
    }
    println!("{}", seen.join("\n"));
}

// ---- the limits (section 3.10, section 5.1) ----

fn row(input: impl Into<String>, output: &str, at: i64) -> Row {
    Row { input: input.into(), output: output.into(), at }
}
/// Fast choices for stores that are large in rows and small in text.
const FAST: Shape = Shape { level: 1, ..SHAPE };

/// A row of 4 MiB less 36 bytes fits in a frame. One byte more: its trace stays out, and the pack is made of the
/// other traces. The largest row fills its frame up to the limit of a frame.
#[test]
fn the_largest_row_fits_and_one_byte_more_keeps_its_trace_out() {
    let big = "word ".repeat(write::MAX_ROW / 5 + 1);
    let traces = vec![vec![row("a first trace", "yes", 1)], vec![row(&big[..write::MAX_ROW - 2], "ok", 2)], vec![row("before the large row", "", 3), row(&big[..write::MAX_ROW - 1], "ok", 4)], vec![row("a last trace", "no", 5)]];
    let dir = Folder::new("row");
    let p = pack(&dir, &traces, FAST).unwrap();
    assert_eq!(p.over, vec![(2, Over::Row)]);
    assert_eq!((p.made.rows, p.made.runs), (3, 3));
    assert!(p.made.largest_frame <= MAX_FRAME && p.made.largest_frame > MAX_FRAME - 36, "{}", p.made.largest_frame);
    checked(&dir, &p).unwrap();
}

/// The limits of one trace: 65,536 rows, 16 MiB of new text, 1 GiB of whole text. A trace over one stays out, with
/// every row of it, and the traces around it are packed.
#[test]
fn a_trace_over_a_limit_stays_out() {
    let dir = Folder::new("trace");
    let mut w = Writer::new(&dir.0, FAST).unwrap();
    let mut source: Vec<Row> = vec![];
    let whole = |w: &mut Writer, rows: Vec<Row>, source: &mut Vec<Row>| {
        for r in &rows {
            assert_eq!(w.row(&r.input, &r.output, r.at).unwrap(), None);
        }
        let n = w.end_trace().unwrap().to_vec();
        source.resize(source.len() + rows.len(), row("", "", 0));
        n.iter().zip(rows).for_each(|(n, r)| source[*n as usize] = r);
    };
    whole(&mut w, vec![row("the first trace", "one", 1), row("the first trace goes on", "two", 2)], &mut source);
    // Rows: the 65,537th row is over.
    for i in 0..write::MAX_ROWS {
        assert_eq!(w.row("r", "", i as i64).unwrap(), None, "row {i}");
    }
    assert_eq!(w.row("r", "", 0).unwrap(), Some(Over::Rows));
    assert!(w.end_trace().unwrap().is_empty());
    // New text: five rows of 3.9 MiB that share nothing are over 16 MiB.
    let texts: Vec<String> = (0..5).map(|i| format!("{i} ").repeat(3_900_000 / 2)).collect();
    let got: Vec<_> = texts.iter().map(|t| w.row(t, "", 7).unwrap()).collect();
    assert_eq!(got, [None, None, None, None, Some(Over::NewText)]);
    // Whole text: a chat of 3.9 MiB that grows by a word a row is over 1 GiB at its 276th row, with little new text.
    let mut chat = "history ".repeat(3_900_000 / 8);
    let mut over = None;
    for i in 0..300 {
        chat += "more ";
        if let Some(o) = w.row(&chat, "", i).unwrap() {
            over = Some((i, o));
            break;
        }
    }
    assert_eq!(over, Some((275, Over::WholeText)));
    whole(&mut w, vec![row("the last trace", "three", 9)], &mut source);
    assert_eq!((w.rows(), w.new_text()), (3, 63));
    let made = w.finish(&dir.pack(), ID, GENERATION).unwrap();
    assert_eq!((made.rows, made.runs), (3, 2));
    checked(&dir, &Packed { rows: source, over: vec![], made }).unwrap();
    nothing_left(&dir);
}

/// A pack has at most 524,288 rows: the trace that would go over them stays out (`Over::Pack`), and the full pack
/// is a file that the check takes. A run has at most 8,192 rows and a frame at most 4,096 runs: the writer cuts.
#[test]
fn a_full_pack_and_the_limits_of_runs_and_frames() {
    let dir = Folder::new("full");
    let mut w = Writer::new(&dir.0, FAST).unwrap();
    let mut source = vec![row("", "", 0); MAX_PACK_ROWS];
    // 60,000 traces of one row (frames of 4,096 runs), then traces of 9,000 rows (runs of 8,192 rows).
    let (mut given, mut t) = (0, 0i64);
    while given < MAX_PACK_ROWS {
        let n = if given < 60_000 { 1 } else { 9_000.min(MAX_PACK_ROWS - given) };
        let rows: Vec<Row> = (0..n).map(|i| row(format!("t{} ", t % 97), ["", "x"][i % 2], t + (i / 100) as i64)).collect();
        for r in &rows {
            assert_eq!(w.row(&r.input, &r.output, r.at).unwrap(), None);
        }
        let numbers = w.end_trace().unwrap();
        numbers.iter().zip(rows).for_each(|(n, r)| source[*n as usize] = r);
        (given, t) = (given + n, t + 1000);
    }
    assert_eq!(w.rows() as usize, MAX_PACK_ROWS);
    assert_eq!(w.row("one row more", "", 0).unwrap(), Some(Over::Pack));
    let made = w.finish(&dir.pack(), ID, GENERATION).unwrap();
    assert_eq!(made.rows as usize, MAX_PACK_ROWS);
    // 60,000 runs of one row, and each trace of 9,000 rows is two runs: 8,192 rows and 808.
    let traces = (MAX_PACK_ROWS - 60_000).div_ceil(9_000);
    assert_eq!(made.runs as usize, 60_000 + 2 * traces - 1 + ((MAX_PACK_ROWS - 60_000) % 9_000 > 8_192) as usize);
    assert!(made.frames >= 60_000 / MAX_FRAME_RUNS as u32);
    let c = checked(&dir, &Packed { rows: source, over: vec![], made }).unwrap();
    assert_eq!(c.rows as usize, MAX_PACK_ROWS);
}

/// The directory has at most 8 MiB. A pack of 524,288 frames of one row, each far in time from the one before, would
/// have more: the pack fails with the reason, and no file is left.
#[test]
fn a_directory_over_its_limit_fails_the_pack_and_leaves_no_file() {
    let dir = Folder::new("directory");
    let mut w = Writer::new(&dir.0, Shape { frame: 1, ..FAST }).unwrap();
    for i in 0..MAX_PACK_ROWS as i64 {
        assert_eq!(w.row("x", "", if i % 2 == 0 { i64::MIN / 2 + i } else { i64::MAX / 2 - i }).unwrap(), None);
        w.end_trace().unwrap();
    }
    match w.finish(&dir.pack(), ID, GENERATION) {
        Err(Fault::Limit(m)) => assert!(m.contains("bytes in the directory, over the limit of 8388608"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert!(std::fs::read_dir(&dir.0).unwrap().next().is_none(), "a file is left");
}

/// A table of pages has at most 8 MiB. With one key on each page, 400,000 words would have more: the pack fails.
#[test]
fn a_table_of_pages_over_its_limit_fails_the_pack() {
    let dir = Folder::new("table");
    let mut w = Writer::new(&dir.0, Shape { page: 1, ..FAST }).unwrap();
    let text: String = (0..400_000).map(|i| format!("w{i} ")).collect();
    assert_eq!(w.row(&text, "", 0).unwrap(), None);
    w.end_trace().unwrap();
    match w.finish(&dir.pack(), ID, GENERATION) {
        Err(Fault::Limit(m)) => assert!(m.contains("bytes in a table of pages, over the limit of 8388608"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert!(std::fs::read_dir(&dir.0).unwrap().next().is_none(), "a file is left");
}

/// Lists 2 to 16 at most; and choices that make no file are refused before a row is taken.
#[test]
fn choices_over_a_limit_are_refused() {
    let dir = Folder::new("choices");
    for shape in [Shape { depth: 17, ..SHAPE }, Shape { depth: 0, ..SHAPE }, Shape { every: 0, ..SHAPE }, Shape { page: 0, ..SHAPE }] {
        assert!(matches!(Writer::new(&dir.0, shape), Err(Fault::Limit(_))), "{shape:?}");
    }
    // 16 lists are right. The text has one word 40 times, so each list has one key.
    let traces = vec![vec![row("again ".repeat(40), "", 1)]];
    let p = pack(&dir, &traces, Shape { depth: 16, every: 1, ..FAST }).unwrap();
    assert_eq!(p.made.lists.len(), MAX_LISTS);
    assert_eq!(checked(&dir, &p).unwrap().lists.len(), MAX_LISTS);
}

/// At most 256 popular blocks, and at most `Shape::blocks` bytes of them: a block with no room is left out, and
/// the pack does not fail for it. Here each of 300 lines is a block of its own, for no two lines are in the same runs.
#[test]
fn popular_blocks_over_their_limits_are_left_out() {
    let head = format!("{}\n", "the same first line of every run ".repeat(10));
    let line = |i: usize| format!("line {i} of the start that many runs share, with words of its own: n{i}x n{i}y n{i}z\n");
    let traces: Vec<Vec<Row>> = (0..40)
        .map(|k| {
            let first = head.clone() + &(0..300).filter(|i| (i + k) % 3 != 0).map(line).collect::<String>();
            vec![row(first.clone(), "", k as i64), row(first + "and a question", "an answer", k as i64 + 1)]
        })
        .collect();
    let dir = Folder::new("blocks");
    let p = pack(&dir, &traces, FAST).unwrap();
    assert_eq!(p.made.blocks as usize, MAX_BLOCKS);
    let c = checked(&dir, &p).unwrap();
    assert_eq!(c.blocks as usize, MAX_BLOCKS);
    // Every row of a block has its text: the blocks name rows.
    assert!(c.block_rows > 256);
    // Little room: fewer blocks, and no more bytes than the room.
    let room = 3000;
    let p = pack(&dir, &traces, Shape { blocks: room, ..FAST }).unwrap();
    assert!(p.made.blocks > 0 && (p.made.blocks as usize) < MAX_BLOCKS, "{}", p.made.blocks);
    let c = checked(&dir, &p).unwrap();
    assert_eq!(c.blocks, p.made.blocks);
    // No room at all: no part of blocks.
    let p = pack(&dir, &traces, Shape { blocks: 2, ..FAST }).unwrap();
    assert_eq!((p.made.blocks, p.made.parts[BLOCKS as usize]), (0, 0));
    checked(&dir, &p).unwrap();
}

/// A pack of no row and a pack of one empty row are files that the check takes.
#[test]
fn an_empty_pack_and_an_empty_row() {
    let dir = Folder::new("empty");
    let p = pack(&dir, &[], SHAPE).unwrap();
    assert_eq!((p.made.rows, p.made.frames, p.made.start_text), (0, 0, 0));
    let c = checked(&dir, &p).unwrap();
    assert_eq!((c.rows, c.words), (0, 0));
    let p = pack(&dir, &[vec![row("", "", -5)]], SHAPE).unwrap();
    assert_eq!((p.made.rows, p.made.runs, p.made.frames, p.made.words), (1, 1, 1, 0));
    checked(&dir, &p).unwrap();
    assert_eq!(check::check_alone(&dir.pack(), &dir.0).unwrap().rows, 1);
    // A row with no document (section 3.14) is right when it is empty.
    let c = check::check(&dir.pack(), &dir.0, ID, GENERATION, 1, &mut |_: u32| Ok(None)).unwrap();
    assert_eq!((c.rows, c.empty_rows), (1, 1));
}

/// The check is of this pack and of this generation, and of these texts: another id, another generation, a row of
/// another start, and a row with no document that has a text are refused.
#[test]
fn the_check_is_of_this_pack_and_of_this_source() {
    let (traces, _) = store(3);
    let dir = Folder::new("source");
    let p = pack(&dir, &traces, FAST).unwrap();
    checked(&dir, &p).unwrap();
    let source = |change: &dyn Fn(u32, &mut Text) -> bool| {
        check::check(&dir.pack(), &dir.0, ID, GENERATION, p.rows.len() as u32, &mut |n: u32| {
            let r = &p.rows[n as usize];
            let mut t = Text { input: r.input.clone(), output: r.output.clone(), started_at: r.at };
            Ok(change(n, &mut t).then_some(t))
        })
    };
    let says = |r: Res<Checked>, words: &str| {
        let e = r.unwrap_err().to_string();
        assert!(e.contains(words), "{e}");
    };
    says(check::check(&dir.pack(), &dir.0, ID + 1, GENERATION, 0, &mut |_: u32| panic!("no row is asked")), "not pack 8 generation 1");
    says(check::check(&dir.pack(), &dir.0, ID, GENERATION + 1, 0, &mut |_: u32| panic!("no row is asked")), "not pack 7 generation 2");
    let last = p.rows.len() as u32 - 1;
    says(source(&|n, t| { if n == last { t.input.push('!') } true }), &format!("row {last}: its input is not the one of its source"));
    says(source(&|n, t| { if n == 0 { t.output.push('!') } true }), "row 0: its output is not the one of its source");
    let (lo, hi) = (p.rows.iter().map(|r| r.at).min().unwrap(), p.rows.iter().map(|r| r.at).max().unwrap());
    let first = p.rows.iter().position(|r| r.at == lo).unwrap() as u32;
    says(source(&|n, t| { if n == first { t.started_at = lo.wrapping_sub(1) } true }), "its start is not between the two times");
    let latest = p.rows.iter().position(|r| r.at == hi).unwrap() as u32;
    says(source(&|n, t| { if n == latest { t.started_at = hi.wrapping_add(1) } true }), "its start is not between the two times");
    let with_text = p.rows.iter().position(|r| !r.input.is_empty()).unwrap() as u32;
    says(source(&|n, _| n != with_text), &format!("row {with_text} has no document and has a text"));
    // A file that is cut, and a file with one byte changed in each of its parts, are refused by form.
    let good = std::fs::read(dir.pack()).unwrap();
    let foot = Footer::read(good.len() as u64, |at, n| Ok(good[at as usize..at as usize + n].to_vec())).unwrap();
    for part in &foot.parts {
        if part.len == 0 {
            continue;
        }
        let mut b = good.clone();
        b[(part.at + part.len / 2) as usize] ^= 0x10;
        std::fs::write(dir.pack(), &b).unwrap();
        says(checked(&dir, &p), "its checksum is another");
    }
    std::fs::write(dir.pack(), &good[..good.len() - 1]).unwrap();
    assert!(matches!(checked(&dir, &p), Err(Fault::Wrong(_))));
    std::fs::write(dir.pack(), &good).unwrap();
    checked(&dir, &p).unwrap();
}

// ---- memory ----

/// One trace of a store like the runs of an agent: a system prompt of lines that all traces share, then a chat that
/// grows by a message and by the output of a tool each row. The words are of a list of 40,000 (few are common), and
/// some rows carry text that is in no other row (ids, numbers). The same `t` gives the same trace.
fn agent_trace(t: u64) -> Vec<Row> {
    use std::fmt::Write;
    let r = &mut Rng(0xA6E27 + t);
    let word = |r: &mut Rng, s: &mut String| {
        let u = r.below(1 << 20) as f64 / (1 << 20) as f64;
        let _ = write!(s, "w{}", (u * u * u * 40_000.0) as u32);
    };
    let mut input = String::new();
    for l in 0..40 {
        let p = &mut Rng(7000 + l);
        for _ in 0..12 {
            word(p, &mut input);
            input.push(' ');
        }
        input.push('\n');
    }
    let _ = writeln!(input, "The task of run {t}:");
    let mut rows = vec![];
    for i in 0..5 + r.below(36) {
        for _ in 0..40 + r.below(500) {
            word(r, &mut input);
            input += if r.one_in(12) { ".\\n" } else if r.one_in(9) { "\n" } else { " " };
        }
        if r.one_in(4) {
            // the output of a tool: lines of ids that no other row has
            for _ in 0..10 + r.below(60) {
                let _ = writeln!(input, "{{\"id\":\"{:016x}\",\"path\":\"src/m{}/f{}.rs\",\"line\":{}}}", r.next(), r.below(50), r.below(4000), r.below(900));
            }
        }
        let mut output = String::new();
        for _ in 0..20 + r.below(250) {
            word(r, &mut output);
            output.push(' ');
        }
        rows.push(Row { input: input.clone(), output: output.clone(), at: 1_767_000_000_000 + 60_000 * t as i64 + 900 * i as i64 });
        input += &output;
        input.push('\n');
    }
    rows
}

/// Packs traces of `agent_trace` until the pack has `new_text` bytes of new text, as the job closes a pack, and
/// checks it against the same traces. Gives what the writer made and the most bytes that this thread held while it
/// wrote and while it checked, by the allocator.
fn memory_of(new_text: u64, shape: Shape) -> (Made, Checked, [usize; 2], [f64; 2]) {
    let dir = Folder::new("memory");
    let now = std::time::Instant::now;
    // The row of the pack -> (trace, row of the trace): 8 bytes a row, held outside the count.
    let mut places: Vec<(u32, u32)> = vec![];
    let start = now();
    let (made, write_peak) = counted(|| {
        let mut w = Writer::new(&dir.0, shape).unwrap();
        let mut t = 0u64;
        while w.new_text() < new_text {
            let rows = agent_trace(t);
            for r in &rows {
                assert_eq!(w.row(&r.input, &r.output, r.at).unwrap(), None);
            }
            let numbers = w.end_trace().unwrap();
            ON.set(false);
            for (i, n) in numbers.iter().enumerate() {
                if places.len() <= *n as usize {
                    places.resize(*n as usize + 1, (0, 0));
                }
                places[*n as usize] = (t as u32, i as u32);
            }
            ON.set(true);
            t += 1;
        }
        w.finish(&dir.pack(), ID, GENERATION).unwrap()
    });
    let write_seconds = start.elapsed().as_secs_f64();
    let start = now();
    let (c, check_peak) = counted(|| {
        // The source gives the texts of one trace at a time, as the job reads them from its snapshot.
        let mut held: (u32, Vec<Row>) = (u32::MAX, vec![]);
        check::check(&dir.pack(), &dir.0, ID, GENERATION, places.len() as u32, &mut |row: u32| {
            let (t, i) = places[row as usize];
            if held.0 != t {
                held = (t, agent_trace(t as u64));
            }
            let r = &held.1[i as usize];
            Ok(Some(Text { input: r.input.clone(), output: r.output.clone(), started_at: r.at }))
        })
        .unwrap()
    });
    nothing_left(&dir);
    (made, c, [write_peak, check_peak], [write_seconds, start.elapsed().as_secs_f64()])
}

/// The memory of the writer and of the check does not grow with the pack: a pack of 6 MiB of new text, with lists
/// that go to the disk every 2 MiB, stays under 96 MiB. (What zstd allocates in C is not in the count: see the test
/// of the full pack.)
#[test]
fn the_memory_of_a_small_pack_is_bounded() {
    let (made, c, peaks, _) = memory_of(6 << 20, Shape { level: 3, chunk: 2 << 20, ..SHAPE });
    println!("a pack of {} bytes of new text, {} rows, {} bytes: the writer held {} bytes, the check {}", made.new_text, made.rows, made.bytes, peaks[0], peaks[1]);
    assert!(made.new_text >= 6 << 20 && c.lists.len() == 7);
    assert!(peaks[0] < 96 << 20 && peaks[1] < 96 << 20, "{peaks:?}");
}

/// The stop rule of gate 2: a pack of 64 MiB of new text, with the choices of the product (zstd 19, a start text of
/// up to 4 MiB, lists 2 to 8), is written and checked with less than 512 MiB. The allocator counts the bytes of
/// Rust of the thread; `resident` is the most memory of the whole process as the system counts it, with what zstd
/// holds in C. It takes minutes, so it runs by name:
/// `cargo test --release -p magpiedb --test pack_write -- --ignored --nocapture --test-threads=1 a_full_pack`.
#[test]
#[ignore]
fn the_memory_of_a_full_pack_is_under_512_mib() {
    let before = most_resident();
    let (made, c, peaks, seconds) = memory_of(64 << 20, SHAPE);
    let resident = most_resident();
    println!(
        "MEASURED {}",
        serde_json::json!({"new_text": made.new_text, "rows": made.rows, "runs": made.runs, "frames": made.frames, "file_bytes": made.bytes, "packed_frames": made.packed_frames, "start_text": made.start_text,
            "whole_text": c.whole_text, "words": made.words, "word_rows": c.word_rows, "lists": c.lists, "blocks": made.blocks,
            "writer_peak_bytes": peaks[0], "check_peak_bytes": peaks[1], "process_resident_before": before, "process_most_resident": resident,
            "writer_seconds": seconds[0], "check_seconds": seconds[1]})
    );
    assert!(made.new_text >= 64 << 20 && made.start_text <= MAX_START);
    assert!(peaks[0] < 512 << 20 && peaks[1] < 512 << 20, "{peaks:?}");
    assert!(resident == 0 || resident < 512 << 20, "the process had {resident} bytes");
}
