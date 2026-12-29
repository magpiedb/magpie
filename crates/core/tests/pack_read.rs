//! Gate 1 of the tight pack (ANU-157): the reader of ONE pack file, `magpiedb::internals::pack`. No store uses it.
//!
//! The format: `crates/core/docs/pack-design.md`, section 3. The files: `testdata/packs/`, made by `make.py` there
//! with the second writer of the trial (`testdata/packs/writer.py`); `normal/*.json` is what the second reader
//! (`testdata/packs/spec.py`) reads in each normal pack.
//!
//! - `every_crafted_file_of_the_second_writer`: each file of `writer.py cases` opens or is refused as it says.
//! - `every_row_and_every_list_of_the_normal_packs`: rows, lists, blocks, frames and runs equal to the second reader.
//! - `each_rule_of_the_format_has_a_file_that_breaks_it`: files with right checksums and wrong numbers, made here from
//!   a normal pack. Each is refused with the words of its own rule, and holds little memory.
//! - `one_changed_bit_is_an_error` (3,000 files and each bit of a footer), `a_cut_file_is_an_error`.
//! - `an_open_pack_holds_what_it_says`, `a_number_inside_its_limit_reserves_no_more_than_the_limit`: the allocator.
//!
//! A wrong file must be an error: never a panic, never an answer, never more memory than the limits say. The
//! allocator counts the bytes of the thread that reads (lessons.md: never the whole process).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe};

use magpiedb::internals::pack::format::*;
use magpiedb::internals::pack::read::*;

// ---- the allocator that counts ----

struct Counting;
thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static LIVE: Cell<i64> = const { Cell::new(0) };
    static PEAK: Cell<i64> = const { Cell::new(0) };
}
fn count(n: i64) {
    let _ = ON.try_with(|on| {
        if on.get() {
            let live = LIVE.with(|l| {
                l.set(l.get() + n);
                l.get()
            });
            PEAK.with(|p| p.set(p.get().max(live)));
        }
    });
}
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        count(l.size() as i64);
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        count(l.size() as i64);
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        count(-(l.size() as i64));
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        count(new as i64 - l.size() as i64);
        unsafe { System.realloc(p, l, new) }
    }
}
#[global_allocator]
static COUNTING: Counting = Counting;

/// Runs `f` and gives the most bytes that this thread held at once in it, and the bytes it still holds at its end.
fn measure<T>(f: impl FnOnce() -> T) -> (T, usize, usize) {
    LIVE.with(|l| l.set(0));
    PEAK.with(|p| p.set(0));
    ON.with(|on| on.set(true));
    let out = catch_unwind(AssertUnwindSafe(f));
    ON.with(|on| on.set(false));
    let (peak, live) = (PEAK.with(|p| p.get()), LIVE.with(|l| l.get()));
    match out {
        Ok(out) => (out, peak.max(0) as usize, live.max(0) as usize),
        Err(e) => std::panic::resume_unwind(e),
    }
}

// ---- reading a whole pack ----

const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/packs");
fn file(name: &str) -> Vec<u8> {
    std::fs::read(format!("{DATA}/{name}")).unwrap_or_else(|e| panic!("{name}: {e}"))
}
fn json(name: &str) -> serde_json::Value {
    serde_json::from_slice(&file(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}
fn open(b: &[u8]) -> Res<Pack> {
    Pack::open(Box::new(b.to_vec()), 0, 1)
}
fn sha(b: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, b).as_ref()[..8].iter().map(|x| format!("{x:02x}")).collect()
}
/// A rising list of numbers as a short text, as `make.py` writes it: "0-5 9 12-14".
fn ranges(l: impl Iterator<Item = usize>) -> String {
    let (mut out, mut span): (Vec<String>, Option<(usize, usize)>) = (vec![], None);
    let put = |out: &mut Vec<String>, (a, b): (usize, usize)| out.push(if a == b { a.to_string() } else { format!("{a}-{b}") });
    for i in l {
        match &mut span {
            Some((_, b)) if *b + 1 == i => *b = i,
            _ => {
                if let Some(s) = span.take() {
                    put(&mut out, s)
                }
                span = Some((i, i))
            }
        }
    }
    if let Some(s) = span {
        put(&mut out, s)
    }
    out.join(" ")
}
fn rows_of(p: &Pack, b: &Bits) -> String {
    ranges(b.iter(0, p.rows()))
}

/// Everything that a reader reads in a pack.
#[derive(Debug, Default, PartialEq, Clone)]
struct Read {
    start: Vec<u8>,
    /// first row, rows, main tree
    runs: Vec<(usize, usize, usize)>,
    /// runs, earliest, latest, mask, plain bytes
    frames: Vec<(u32, i64, i64, u8, u32)>,
    /// bytes and hash of the input, then of the output
    texts: Vec<(usize, String, usize, String)>,
    words: Vec<(String, Option<u32>, String)>,
    /// list, x, y, its number when it is common, its rows (common) or its runs
    keys: Vec<(usize, u32, u32, Option<u32>, String)>,
    blocks: Vec<(String, String)>,
    left_out: bool,
}
impl Read {
    /// What the texts, the lists and the blocks say: the same for two files that are written in another way.
    fn content(&self) -> (&[(usize, String, usize, String)], &[(String, Option<u32>, String)], &[(usize, u32, u32, Option<u32>, String)], &[(String, String)]) {
        (&self.texts, &self.words, &self.keys, &self.blocks)
    }
}
fn read_all(b: &[u8]) -> Res<Read> {
    let p = open(b)?;
    p.whole()?;
    let mut r = Read { start: p.start().to_vec(), left_out: p.lists_left_out(), ..Read::default() };
    r.runs = (0..p.runs()).map(|i| (p.run_rows(i).start, p.run_rows(i).len(), p.main_row(i) - p.run_rows(i).start)).collect();
    let mut input = vec![];
    for (i, f) in p.frames().iter().enumerate() {
        let u = p.frame(i)?;
        assert_eq!(u.rows(), p.frame_rows(i));
        r.frames.push((f.runs, f.earliest, f.latest, u.mask(), f.plain));
        for row in u.rows() {
            input.clear();
            assert!(u.input(row, &mut input) && u.input_len(row) == Some(input.len()));
            let out = u.output(row).expect("a row of the frame");
            // What the reader promises of a text that it gives.
            assert!(std::str::from_utf8(&input).is_ok() && std::str::from_utf8(out).is_ok(), "a text that is not UTF-8 came out");
            assert!((p.frame_of(row), p.run_of(row).map(|run| p.run_rows(run).contains(&row))) == (Some(i), Some(true)));
            r.texts.push((input.len(), sha(&input), out.len(), sha(out)));
        }
        assert!(u.row(p.frame_rows(i).end).is_none() && (p.frame_rows(i).start == 0 || u.row(p.frame_rows(i).start - 1).is_none()));
    }
    let (words, keys) = (std::cell::RefCell::new(vec![]), std::cell::RefCell::new(vec![]));
    p.all_lists(
        |w, rows, c| words.borrow_mut().push((String::from_utf8(w.to_vec()).expect("a word that is not UTF-8 came out"), c, rows_of(&p, rows))),
        |n, k, rows, exact, c| {
            assert_eq!(exact, c.is_some());
            // Of a key that is not common the list says the runs: here the runs of its rows that can have it.
            let told = if exact { rows_of(&p, rows) } else { ranges((0..p.runs()).filter(|run| rows.any(p.run_rows(*run).start, p.run_rows(*run).end))) };
            keys.borrow_mut().push((n, k.0, k.1, c, told))
        },
    )?;
    (r.words, r.keys) = (words.into_inner(), keys.into_inner());
    for i in 0..p.blocks() {
        let mut rows = Bits::new(p.rows());
        p.block_rows(i, &mut rows)?;
        r.blocks.push((p.block_text(i).to_string(), rows_of(&p, &rows)));
    }
    Ok(r)
}
/// The same reads with little memory of its own, for the allocator: the open, every frame, every page of every
/// list with the rows of each key, every block. `most`: what the reader said it would hold at most, for each read.
fn read_light(b: Vec<u8>, most: &mut Vec<(usize, usize)>) -> Res<()> {
    let b: Box<dyn Source> = Box::new(b);
    let (p, peak, _) = measure(|| Pack::open(b, 0, 1));
    most.push((peak, usize::MAX));
    let p = p?;
    for i in 0..p.frames().len() {
        let (u, peak, _) = measure(|| p.frame(i));
        most.push((peak, p.frame_memory(i)));
        u?;
    }
    let mut rows = Bits::new(p.rows());
    for list in 1..=p.lists() {
        for page in 0..p.pages(list) {
            let (out, peak, _) = measure(|| p.page(list, page, |_| Some(true), |w| w.take(None, &mut rows)));
            most.push((peak, p.page_memory(list, page).expect("a page")));
            out?;
        }
    }
    for i in 0..p.blocks() {
        let (out, peak, _) = measure(|| p.block_rows(i, &mut rows));
        most.push((peak, 0));
        out?;
    }
    Ok(())
}
/// What a reader does with a file that must be refused: an error (its text), never a panic, never an answer. And the
/// most bytes that a read of it held.
fn refused(b: &[u8]) -> Result<(String, usize), String> {
    let mut most = vec![];
    let light = catch_unwind(AssertUnwindSafe(|| read_light(b.to_vec(), &mut most))).map_err(|_| "a panic".to_string())?;
    let peak = most.iter().map(|m| m.0).max().unwrap_or(0);
    if let Some((held, said)) = most.iter().skip(1).find(|(held, said)| *held > said + ERROR_TEXT) {
        return Err(format!("a read held {held} bytes and the reader said at most {said}"));
    }
    if let Err(e) = light {
        return Ok((e.to_string(), peak));
    }
    // The light read does not look at the rows of a longer key with the rows of its parts: the whole read does.
    match catch_unwind(AssertUnwindSafe(|| read_all(b))) {
        Err(_) => Err("a panic".into()),
        Ok(Ok(_)) => Err("the file opens, and every read of it gives an answer".into()),
        Ok(Err(e)) => Ok((e.to_string(), peak)),
    }
}
/// A read that fails also holds the text of its error.
const ERROR_TEXT: usize = 1024;
fn good_peak(b: &[u8]) -> usize {
    let mut most = vec![];
    read_light(b.to_vec(), &mut most).expect("a good pack");
    most.iter().map(|m| m.0).max().unwrap()
}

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
        (self.next() % n as u64) as usize
    }
}
fn normal_packs() -> Vec<(String, String)> {
    json("normal.json").as_array().unwrap().iter().map(|x| (x["file"].as_str().unwrap().to_string(), x["reads"].as_str().unwrap().to_string())).collect()
}

// ---- the files of the second writer ----

/// Each crafted file of `writer.py cases`, and the words of the rule that refuses it (3.x: the section of the rule).
const WHY: &[(&str, &str)] = &[
    ("footer-by-kind", "do not follow each other"),                      // 3.2: the footer names the parts in the order of the file
    ("long-varint", "a number that is too long"),                        // 3.1: a varint has one form
    ("long-varint-frame", "a number that is too long"),                  // 3.1, in a frame
    ("varint-10-high", "a number that is too long"),                     // 3.1: a 10th byte is 1
    ("flag-bit-1", "a flag that is not known"),                          // 3.2
    ("mask-bit-7", "special characters that are not known"),             // 3.5
    ("cut-in-word", "shares a part that ends inside a word"),            // 3.5
    ("cut-whole-not-equal", "shares a part that ends inside a word"),    // 3.5: the whole earlier input, and a rest
    ("words-not-in-order", "words of a pack are not in order"),          // 3.7
    ("first-key-wrong", "does not start with the key that its table names"), // 3.6
    ("start-magic", "begins as a dictionary of zstd"),                   // 3.3
    ("start-not-packed", "is not one zstd frame"),                       // 3.2: START is one packed block
    ("unknown-part", "must know"),                                       // 3.2
    ("frame-tail", "a frame of a pack has bytes too many"),              // 3.5: the outputs go to the end
    ("two-zstd-frames-in-frame", "is not one zstd frame"),               // 3.1
    ("two-zstd-frames-in-start", "is not one zstd frame"),               // 3.1
    ("empty-run", "a run of a pack has wrong numbers"),                  // 3.4: rows (1 or more)
    ("directory-tail", "directory of a pack does not fit its footer"),   // 3.4: nothing follows
    ("names-tail", "ends too early"),                                    // 3.7
    ("table-tail", "pages of a pack do not fill their part"),            // 3.6
    ("start-trained", "begins as a dictionary of zstd"),                 // 3.3
    ("c: a block that ends in a word", "a popular block of a pack ends inside a word"), // 3.9
    ("c: another generation", "this file is pack 0 generation 2"),       // 3.11
    ("c: list 1 has a key twice", "words of a pack are not in order"),   // 3.7: the keys rise strictly
    ("c: list 1 goes back", "words of a pack are not in order"),
    ("c: a page of list 1 goes on after the first key of the next one", "a key of the next page"), // 3.7: from page to page
    ("c: a page of list 1 has no key", "a key of the next page, or none"), // 3.6: a page has 1 key or more
    ("c: the table names another first key of list 1", "does not start with the key that its table names"),
    ("c: list 2 has a key twice", "keys of a pack are not in order"),
    ("c: a page of list 2 goes on after the first key of the next one", "a key of the next page"),
    ("c: a page of list 2 has no key", "a key of the next page, or none"),
    ("c: the table names another first key of list 2", "does not start with the key that its table names"),
    ("c: a word that is not UTF-8", "a word of a pack is not UTF-8"),    // 3.7
    // 3.10: one honest file over each limit (design 13, "A limit needs an honest file"). The file at the limit opens.
    ("over the limit: the plain bytes of a frame", "4194305 bytes in a frame, over the limit of 4194304"),
    ("over the limit: the runs of a frame", "4097 runs in a frame, over the limit of 4096"),
    ("over the limit: the rows of a run", "8193 rows in a run, over the limit of 8192"),
    ("over the limit: the rows of a pack", "the footer of a pack has wrong numbers of rows"),
    ("over the limit: the start text", "part 2 of a pack has 4194305 bytes, over the limit of 4194304"),
    ("over the limit: the plain bytes of a page", "bytes in a page, over the limit of 2162688"),
    ("over the limit: the plain bytes of a table", "part 4 of a pack has 8516874 bytes, over the limit of 8388608"),
    ("over the limit: the plain bytes of the popular blocks", "part 10 of a pack has 8388609 bytes, over the limit of 8388608"),
    ("over the limit: the lists", "16 lists, over the limit of 15"),
    ("over the limit: the popular blocks", "257 popular blocks, over the limit of 256"),
    ("over the limit: the bytes of a word", "1024 bytes in a word, over the limit of 1023"),
    ("over the limit: the footer", "the footer of a pack has a wrong length"),
    // 3.5: every piece starts and ends between two characters.
    ("c: a character over two inputs", "a text of a pack is cut inside a character"),
    ("c: a character over two outputs", "a text of a pack is cut inside a character"),
    ("c: a character over two runs", "a text of a pack is cut inside a character"),
];

#[test]
fn every_crafted_file_of_the_second_writer() {
    let cases = json("cases.json");
    let cases = cases.as_array().unwrap();
    assert_eq!(cases.len(), 73, "the files of `writer.py cases`");
    let base = read_all(&file("cases/00-base.pack")).expect("base opens");
    let (mut opened, mut refusals, mut wrong) = (0, 0, vec![]);
    for c in cases {
        let (name, b) = (c["name"].as_str().unwrap(), file(&format!("cases/{}", c["file"].as_str().unwrap())));
        // The second writer takes schema 15 as a number of the list. This build has it in a build of the test format only.
        let opens = c["opens"].as_bool().unwrap() && (name != "schema-16" || SCHEMAS.contains(&16));
        if opens {
            match catch_unwind(AssertUnwindSafe(|| read_all(&b))) {
                Ok(Ok(r)) => {
                    opened += 1;
                    if c["as_base"].as_bool().unwrap() && r.content() != base.content() {
                        wrong.push(format!("{name}: it does not read as `base` reads"))
                    }
                    if ["key-pages-variant-2", "c: lists of kind 2 are left out"].contains(&name) != r.left_out {
                        wrong.push(format!("{name}: lists left out: {}", r.left_out))
                    }
                }
                Ok(Err(e)) => wrong.push(format!("{name}: must open: {e}")),
                Err(_) => wrong.push(format!("{name}: a panic")),
            }
            continue;
        }
        refusals += 1;
        let why = if name == "schema-16" { "a pack of a store with schema 16" } else { WHY.iter().find(|w| w.0 == name).unwrap_or_else(|| panic!("{name}: no rule is named for it")).1 };
        match refused(&b) {
            Ok((e, peak)) => {
                if !e.contains(why) {
                    wrong.push(format!("{name}: refused by another rule: {e}"))
                }
                if peak > 1 << 20 {
                    wrong.push(format!("{name}: {peak} bytes held"))
                }
            }
            Err(e) => wrong.push(format!("{name}: must be refused: {e}")),
        }
    }
    eprintln!("files of the second writer: {opened} open, {refusals} are refused");
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert_eq!(opened + refusals, 73);
}

#[test]
fn every_row_and_every_list_of_the_normal_packs() {
    let (mut rows, mut words, mut keys) = (0, 0, 0);
    for (name, reads) in normal_packs() {
        let (b, want) = (file(&format!("normal/{name}")), json(&format!("normal/{reads}")));
        let got = read_all(&b).unwrap_or_else(|e| panic!("{name}: {e}"));
        let n = |v: &serde_json::Value| v.as_u64().unwrap_or_else(|| panic!("{name}: {v} is no number")) as usize;
        let s = |v: &serde_json::Value| v.as_str().unwrap_or_else(|| panic!("{name}: {v} is no text")).to_string();
        let common = |v: &serde_json::Value| v.as_u64().map(|c| c as u32);
        let list = |k: &str| want[k].as_array().unwrap_or_else(|| panic!("{name}: no {k}")).clone();
        let w = Read {
            start: s(&want["start"]).chars().map(|c| c as u8).collect(),
            runs: list("runs").iter().map(|r| (n(&r[0]), n(&r[1]), n(&r[2]))).collect(),
            frames: list("frames").iter().map(|f| (n(&f["runs"]) as u32, f["earliest"].as_i64().unwrap(), f["latest"].as_i64().unwrap(), n(&f["mask"]) as u8, n(&f["plain"]) as u32)).collect(),
            texts: list("texts").iter().map(|t| (n(&t[0]), s(&t[1]), n(&t[2]), s(&t[3]))).collect(),
            words: list("words").iter().map(|x| (s(&x[0]), common(&x[1]), s(&x[2]))).collect(),
            keys: list("keys").iter().map(|x| (n(&x[0]), n(&x[1]) as u32, n(&x[2]) as u32, common(&x[3]), s(&x[4]))).collect(),
            blocks: list("blocks").iter().map(|x| (s(&x[0]), s(&x[1]))).collect(),
            left_out: want["key_kind"].as_u64().is_some_and(|k| k != 1),
        };
        // Field by field, so that a difference names its part.
        assert_eq!(got.start, w.start, "{name}: the start text");
        assert_eq!(got.runs, w.runs, "{name}: the runs");
        assert_eq!(got.frames, w.frames, "{name}: the frames");
        assert_eq!(got.texts, w.texts, "{name}: the rows");
        assert_eq!(got.words, w.words, "{name}: list 1");
        assert_eq!(got.keys, w.keys, "{name}: the longer keys");
        assert_eq!(got.blocks, w.blocks, "{name}: the popular blocks");
        assert_eq!(got.left_out, w.left_out, "{name}: lists left out");
        // The sums that the unchanged spec.py prints for the same file.
        let count = |t: &str| t.split(' ').filter(|x| !x.is_empty()).map(|x| x.split_once('-').map_or(1, |(a, b)| b.parse::<usize>().unwrap() - a.parse::<usize>().unwrap() + 1)).sum::<usize>();
        let sums = [
            got.texts.len(),
            got.words.iter().map(|w| count(&w.2)).sum(),
            got.keys.iter().filter(|k| k.3.is_some()).map(|k| count(&k.4)).sum(),
            got.keys.iter().filter(|k| k.3.is_none()).map(|k| count(&k.4)).sum(),
            got.blocks.len(),
        ];
        let names = ["rows", "word_rows", "rows_of_longer_keys", "runs_of_keys_with_no_rows", "popular_blocks"];
        for (k, x) in names.iter().zip(sums) {
            assert_eq!(x, n(&want["sums"][*k]), "{name}: {k}");
        }
        if let Some(spec) = want.get("spec") {
            assert_eq!(sums[0], n(&spec["rows_equal_to_the_source"]), "{name}: rows that spec.py found equal to the source");
            for (k, x) in names.iter().zip(sums).skip(1) {
                assert_eq!(x, n(&spec[*k]), "{name}: {k} of spec.py");
            }
        }
        // One word at a time: each word of the list, and words that no row has.
        let p = open(&b).unwrap();
        for (word, c, told) in &got.words {
            let mut rows = Bits::new(p.rows());
            assert_eq!(p.word(word.as_bytes(), &mut rows).unwrap(), Some(*c), "{name}: {word}");
            assert_eq!(&rows_of(&p, &rows), told, "{name}: {word}");
        }
        let mut none = Bits::new(p.rows());
        for word in ["", "!", "0", "re", "redd", "zzzzzz", "\u{10FFFF}"] {
            if !got.words.iter().any(|w| w.0 == word) {
                assert_eq!(p.word(word.as_bytes(), &mut none).unwrap(), None, "{name}: {word:?}");
            }
        }
        assert!(none.empty());
        rows += got.texts.len();
        words += got.words.len();
        keys += got.keys.len();
    }
    eprintln!("normal packs: {rows} rows, {words} words, {keys} longer keys equal to the second reader");
    assert!(rows > 1000 && words > 300 && keys > 5000, "the normal packs are too small to say much");
}

/// 3.15: the example of the page, byte for byte where zstd has no say.
#[test]
fn the_example_of_the_page() {
    let b = file("normal/example.pack");
    assert_eq!(b.len(), 539);
    let p = open(&b).unwrap();
    assert_eq!((p.rows(), p.runs(), p.frames().len(), p.lists(), p.blocks()), (3, 1, 1, 1, 0));
    assert_eq!(p.start(), b"red fox. ");
    let f = &p.frames()[0];
    assert_eq!((f.plain, f.runs, f.earliest, f.latest), (34, 1, 1000, 1020));
    let u = p.frame(0).unwrap();
    let texts: Vec<(String, String)> = (0..3).map(|r| { let mut i = vec![]; u.input(r, &mut i); (String::from_utf8(i).unwrap(), String::from_utf8(u.output(r).unwrap().to_vec()).unwrap()) }).collect();
    assert_eq!(texts, [("red fox. big".into(), "yes".into()), ("red fox. old".into(), "".into()), ("red fox. big".into(), "no".into())]);
    // Row 1: d 1, cut 3, rest "old". Row 2 = the whole input of row 0.
    assert_eq!((u.row(1).unwrap().keep, u.rest(1).unwrap(), u.row(2).unwrap().keep, u.rest(2).unwrap()), (9, &b"old"[..], 12, &b""[..]));
    let r = read_all(&b).unwrap();
    let w = |a: &str, c: u32, rows: &str| (a.to_string(), Some(c), rows.to_string());
    assert_eq!(r.words, [w("big", 0, "0 2"), w("fox", 1, "0-2"), w("no", 2, "2"), w("old", 3, "1"), w("red", 4, "0-2"), w("yes", 5, "0")]);
}

// ---- files made here: right checksums, wrong numbers ----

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
    /// The run of the first frame that the made rows go to: the first one with two rows or more.
    fn made_run(&self) -> usize {
        let d = self.dir();
        (0..d.frames[0].0[2] as usize).find(|r| d.runs[*r][0] >= 2).expect("a first frame with a run of two rows")
    }
    /// A first frame whose rows are all empty, but for the first rows of one run: `heads` has the three or four
    /// numbers of the head of each of them. `main`: where the directory says that the main tree of that run starts.
    fn rows(mut self, mask: u8, heads: &[&[u64]], rests: &[u8], outs: &[u8], main: u64) -> Vec<u8> {
        let (mut d, made, mut head) = (self.dir(), self.made_run(), vec![]);
        for r in 0..d.frames[0].0[2] as usize {
            d.runs[r][1] = if r == made { main } else { 0 };
            for i in 0..d.runs[r][0] as usize {
                let l: &[u64] = if r == made && i < heads.len() { heads[i] } else if i == 0 { &[0, 0, 0] } else { &[1, 0, 0, 0] };
                l.iter().for_each(|x| vput(&mut head, *x));
            }
        }
        self.put_dir(&d);
        let mut b = vec![mask];
        vput(&mut b, head.len() as u64);
        vput(&mut b, rests.len() as u64);
        self.frame(&[b, head, rests.to_vec(), outs.to_vec()].concat());
        self.file()
    }
}
/// The texts of the first rows of the made run.
fn made_texts(b: &[u8], n: usize) -> Vec<(String, String)> {
    let (p, made) = (open(b).unwrap(), Raw::read(b).made_run());
    let u = p.frame(0).unwrap();
    p.run_rows(made).take(n).map(|r| { let mut i = vec![]; u.input(r, &mut i); (String::from_utf8(i).unwrap(), String::from_utf8(u.output(r).unwrap().to_vec()).unwrap()) }).collect()
}

fn dir(mut r: Raw, f: impl FnOnce(&mut Dir)) -> Vec<u8> {
    let mut d = r.dir();
    f(&mut d);
    r.put_dir(&d);
    r.file()
}
fn pages(mut r: Raw, f: impl FnOnce(&mut Vec<PageOf>)) -> Vec<u8> {
    let mut l = r.tables(true);
    f(&mut l[0]);
    r.put_tables(true, &l);
    r.file()
}
fn part(mut r: Raw, kind: u16, f: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut b = r.plain(kind);
    f(&mut b);
    r.put(kind, &b);
    r.file()
}
/// The part with other packed bytes, which say `plain` bytes.
fn packed(mut r: Raw, kind: u16, z: Vec<u8>, plain: u64) -> Vec<u8> {
    let i = r.at(kind);
    r.bytes[i] = z;
    r.file_with(|f| f.parts[i].plain = plain)
}
fn says(r: Raw, kind: u16, plain: u64) -> Vec<u8> {
    let i = r.at(kind);
    r.file_with(|f| f.parts[i].plain = plain)
}
fn without(mut r: Raw, kinds: &[u16]) -> Vec<u8> {
    for k in kinds {
        let i = r.at(*k);
        r.foot.parts.remove(i);
        r.bytes.remove(i);
    }
    r.file()
}
fn more(mut r: Raw, kind: u16, flags: u16) -> Vec<u8> {
    r.foot.parts.push(Piece { kind, flags, crc: 0, at: 0, len: 0, plain: 0 });
    r.bytes.push(b"of a later format".to_vec());
    r.file()
}
/// A page of rows of list 1 with another first number of stream `which` (0 RUNS, 1 ENDS).
fn first_number(mut r: Raw, which: usize, n: u64) -> Vec<u8> {
    r.page(0, 1, |b, p| {
        let at = if which == 0 { 0 } else { p.n[5] as usize };
        let mut new = b[..at].to_vec();
        vput(&mut new, n);
        let mut s = &b[at..];
        let before = s.len();
        vget(&mut s).unwrap();
        p.n[5 + which] = p.n[5 + which] + (new.len() - at) as u64 - (before - s.len()) as u64;
        new.extend(s);
        *b = new
    });
    r.file()
}
/// The popular blocks with other bytes: `f(the plain part, where the text of the first block starts, its length)`.
fn block(r: Raw, f: impl FnOnce(&mut Vec<u8>, usize, usize)) -> Vec<u8> {
    part(r, BLOCKS, |b| {
        let mut s = b.as_slice();
        vget(&mut s).unwrap();
        let n = vget(&mut s).unwrap() as usize;
        let at = b.len() - s.len();
        f(b, at, n)
    })
}
/// The first popular block with another first number of its stream `which` (0 RUNS, 1 ENDS).
fn block_rows(r: Raw, which: usize, n: u64) -> Vec<u8> {
    block(r, |b, at, len| {
        let mut s = &b[at + len..];
        let [_, runs, ends, others]: [u64; 4] = numbers(&mut s);
        let (lengths, streams) = (at + len..b.len() - s.len(), s.to_vec());
        let mut old = &streams[if which == 0 { 0 } else { runs as usize }..];
        let before = old.len();
        vget(&mut old).unwrap();
        let (gone, new) = (before - old.len(), v(n));
        let place = if which == 0 { 0 } else { runs as usize };
        let mut made = streams.clone();
        made.splice(place..place + gone, new.iter().copied());
        let l = [runs, ends].map(|x| x as usize);
        let now = if which == 0 { [l[0] + new.len() - gone, l[1]] } else { [l[0], l[1] + new.len() - gone] };
        // The number of runs stays; the lengths of the two first streams are written again.
        let mut head = &b[lengths.clone()];
        let runs_of = vget(&mut head).unwrap();
        let text_end = lengths.start;
        let rest = b[lengths.end + streams.len()..].to_vec();
        b.truncate(text_end);
        b.extend([v(runs_of), v(now[0] as u64), v(now[1] as u64), v(others), made, rest].concat());
    })
}
fn v(n: u64) -> Vec<u8> {
    let mut b = vec![];
    vput(&mut b, n);
    b
}

/// What a made file must do: open (and read to its end), or be refused with these words. Who finds the fault is a part
/// of the format (3.11): `No` is refused by the open, `Later` opens and a read of a frame, of a page or of the whole
/// file refuses it.
enum Want {
    Opens,
    No(&'static str),
    Later(&'static str),
}
use Want::*;

type Make = fn(Raw) -> Vec<u8>;

/// (the rule and its place on the format page, what the file must do, the change). The good file is `normal/c.pack`.
fn made_files() -> Vec<(&'static str, Want, Make)> {
    vec![
        // 3.2 The file, 3.12 the numbers
        ("3.2 nothing changed", Opens, |r| r.file()),
        ("3.2 a part of an unknown kind with the SKIP flag", Opens, |r| more(r, 77, SKIP)),
        ("3.2 a part of an unknown kind with no SKIP flag", No("must know"), |r| more(r, 77, 0)),
        ("3.2 the SKIP flag on a known part", Opens, |r| r.file_with(|f| f.parts.iter_mut().for_each(|p| p.flags = SKIP))),
        ("3.2 an unknown flag on a known part", No("a flag that is not known"), |r| r.file_with(|f| f.parts[1].flags |= 2)),
        ("3.2 an unknown flag on a part with SKIP", No("a flag that is not known"), |r| { let i = r.at(BLOCKS); r.file_with(|f| f.parts[i].flags = SKIP | 0x4000) }),
        ("3.2 parts 7 to 9 are not there", Opens, |r| without(r, &[KEY_PAGES, KEY_NAMES, KEY_ROWS])),
        ("3.2 part 10 is not there", Opens, |r| without(r, &[BLOCKS])),
        ("3.2 part 8 alone is not there", No("longer keys of a pack are not all there"), |r| without(r, &[KEY_NAMES])),
        ("3.2 part 7 alone is not there", No("longer keys of a pack are not all there"), |r| without(r, &[KEY_PAGES])),
        ("3.2 parts 7 and 8 are not there", No("longer keys of a pack are not all there"), |r| without(r, &[KEY_PAGES, KEY_NAMES])),
        ("3.2 no part FRAMES", No("no part of kind 1"), |r| without(r, &[FRAMES])),
        ("3.2 no part START", No("no part of kind 2"), |r| without(r, &[START])),
        ("3.2 no part DIRECTORY", No("no part of kind 3"), |r| without(r, &[DIRECTORY])),
        ("3.2 no part WORD_PAGES", No("no part of kind 4"), |r| without(r, &[WORD_PAGES])),
        ("3.2 no part WORD_NAMES", No("no part of kind 5"), |r| without(r, &[WORD_NAMES])),
        ("3.2 no part WORD_ROWS", No("no part of kind 6"), |r| without(r, &[WORD_ROWS])),
        ("3.2 a gap between two parts", No("do not follow each other"), |r| r.file_with(|f| f.parts[1].at += 1)),
        ("3.2 a part longer than the file", No("do not follow each other"), |r| r.file_with(|f| f.parts[1].len = 1 << 60)),
        ("3.2 two parts of one kind", No("two parts of one kind"), |mut r| { let (p, b) = (r.foot.parts[1].clone(), r.bytes[1].clone()); r.foot.parts.push(p); r.bytes.push(b); r.file() }),
        ("3.2 a part that is not one packed block says plain bytes", No("is not one packed block, and says plain bytes"), |r| says(r, FRAMES, 5)),
        ("3.2 another checksum of a part that is one packed block", No("a block of a pack is damaged"), |r| { let i = r.at(DIRECTORY); r.file_with(|f| f.parts[i].crc ^= 1) }),
        ("3.2 another checksum of the part FRAMES", Later("part 1 of a pack is damaged"), |r| { let i = r.at(FRAMES); r.file_with(|f| f.parts[i].crc ^= 1) }),
        ("3.2 another checksum of a part that is passed over", Later("part 77 of a pack is damaged"), |mut r| { r.foot.parts.push(Piece { kind: 77, flags: SKIP, crc: 0, at: 0, len: 0, plain: 0 }); r.bytes.push(b"later".to_vec()); let i = r.foot.parts.len() - 1; r.file_with(|f| f.parts[i].crc ^= 1) }),
        ("3.12 format 2", No("a pack of format 2"), |r| r.file_with(|f| f.format = 2)),
        ("3.12 a schema number after the list", No("a pack of a store with schema"), |r| r.file_with(|f| f.schema = SCHEMAS[SCHEMAS.len() - 1] + 1)),
        ("3.12 a schema number before the list", No("a pack of a store with schema"), |r| r.file_with(|f| f.schema = SCHEMAS[0] - 1)),
        // No release wrote a pack before schema 15 (D-pack-fs-6): the number of releases 0.1.0 to 0.4.0 is refused.
        ("3.12 schema 14, of a store before the packs", No("a pack of a store with schema 14"), |r| r.file_with(|f| f.schema = 14)),
        ("3.12 the last schema number of the list", Opens, |r| r.file_with(|f| f.schema = SCHEMAS[SCHEMAS.len() - 1])),
        ("3.12 another tokenizer", No("tokenizer 2"), |r| r.file_with(|f| f.tokenizer += 1)),
        ("3.2 the start text is in an unknown place", No("in a place that is not known"), |r| r.file_with(|f| f.start_in = 1)),
        ("3.11 the file of another pack", No("this file is pack 1 generation 1"), |r| r.file_with(|f| f.id += 1)),
        ("3.11 the file of another generation", No("this file is pack 0 generation 2"), |r| r.file_with(|f| f.generation += 1)),
        ("3.10 rows over the limit", No("wrong numbers of rows"), |r| r.file_with(|f| f.rows = MAX_PACK_ROWS as u32 + 1)),
        ("3.4 one row more than the runs have", No("directory of a pack does not fit its footer"), |r| r.file_with(|f| f.rows += 1)),
        ("3.4 one row less than the runs have", No("ends too early"), |r| r.file_with(|f| f.rows -= 1)),
        ("3.2 more runs than rows", No("wrong numbers of rows"), |r| r.file_with(|f| f.runs = f.rows + 1)),
        ("3.4 one run more than the frames have", No("frames of a pack do not fit its footer"), |r| r.file_with(|f| f.runs += 1)),
        ("3.2 4 billion frames", No("wrong numbers of rows"), |r| r.file_with(|f| f.frames = u32::MAX)),
        ("3.4 one frame less", No("frames of a pack do not fit its footer"), |r| r.file_with(|f| f.frames -= 1)),
        // 3.1 A packed block, 3.3 the start text
        ("3.1 a packed block with no content size in its header", Opens, |r| { let b = r.plain(DIRECTORY); let n = b.len() as u64; packed(r, DIRECTORY, zip_no_size(&b, &[]), n) }),
        ("3.1 a packed block with a dictionary id", No("names a dictionary"), |r| { let (i, n) = (r.at(START), r.plain(START).len() as u64); let z = with_dictionary_id(&r.bytes[i]); packed(r, START, z, n) }),
        ("3.1 a skippable frame for a packed block", No("is not one zstd frame"), |r| packed(r, START, vec![0x50, 0x2A, 0x4D, 0x18, 0, 0, 0, 0], 0)),
        ("3.1 a packed block and then a skippable frame", No("is not one zstd frame"), |r| { let (i, n) = (r.at(START), r.plain(START).len() as u64); let z = [r.bytes[i].clone(), vec![0x50, 0x2A, 0x4D, 0x18, 0, 0, 0, 0]].concat(); packed(r, START, z, n) }),
        ("3.1 a packed block that is cut", No("is not one zstd frame"), |r| { let (i, n) = (r.at(START), r.plain(START).len() as u64); let z = r.bytes[i][..r.bytes[i].len() - 1].to_vec(); packed(r, START, z, n) }),
        ("3.1 an empty part for a packed block", No("is not one zstd frame"), |r| packed(r, START, vec![], 0)),
        ("3.10 the start text says 1 GiB", No("part 2 of a pack has 1073741824 bytes, over the limit"), |r| says(r, START, 1 << 30)),
        ("3.10 the start text says one byte over the limit", No("part 2 of a pack has 4194305 bytes, over the limit"), |r| says(r, START, MAX_START as u64 + 1)),
        ("3.2 the start text says one byte less", No("has another length"), |r| { let n = r.plain(START).len() as u64; says(r, START, n - 1) }),
        ("3.10 more packed bytes than the plain bytes can have", No("more packed bytes than 0 plain bytes can have"), |r| says(r, START, 0)),
        ("3.3 a start text that begins as a dictionary of zstd", No("begins as a dictionary of zstd"), |r| part(r, START, |b| b.splice(..0, [0x37, 0xA4, 0x30, 0xEC, 1, 2, 3, 4]).for_each(drop))),
        // 3.4 The directory
        ("3.10 the directory says 1 TiB", No("part 3 of a pack has 1099511627776 bytes, over the limit"), |r| says(r, DIRECTORY, 1 << 40)),
        ("3.10 the directory says one byte over the limit", No("part 3 of a pack has 8388609 bytes, over the limit"), |r| says(r, DIRECTORY, MAX_TABLE as u64 + 1)),
        ("3.4 a directory that ends 9 bytes early", No("ends too early"), |r| part(r, DIRECTORY, |b| b.truncate(b.len() - 9))),
        ("3.4 a directory with 9 bytes more", No("directory of a pack does not fit its footer"), |r| part(r, DIRECTORY, |b| b.extend([0; 9]))),
        ("3.10 a frame of 1 GiB", No("bytes in a frame, over the limit"), |r| dir(r, |d| d.frames[0].0[1] = 1 << 30)),
        ("3.10 a frame of 1 EiB", No("bytes in a frame, over the limit"), |r| dir(r, |d| d.frames[0].0[1] = 1 << 60)),
        ("3.10 a frame one byte over the limit", No("4194305 bytes in a frame, over the limit"), |r| dir(r, |d| d.frames[0].0[1] = MAX_FRAME as u64 + 1)),
        ("3.4 a frame with one plain byte more", Later("has another length"), |r| dir(r, |d| d.frames[0].0[1] += 1)),
        ("3.4 a frame with one plain byte less", Later("has another length"), |r| dir(r, |d| d.frames[0].0[1] -= 1)),
        ("3.10 a packed frame of 1 EiB", No("a frame of a pack has wrong numbers"), |r| dir(r, |d| d.frames[0].0[0] = 1 << 60)),
        ("3.10 a packed frame over the bound of its plain bytes", No("a frame of a pack has wrong numbers"), |r| dir(r, |d| d.frames[0].0[1] = 1)),
        ("3.4 a packed frame one byte longer, the next one shorter", Later("a block of a pack is damaged"), |r| dir(r, |d| { d.frames[0].0[0] += 1; d.frames[1].0[0] -= 1 })),
        ("3.4 frames that do not fill the part FRAMES", No("frames of a pack do not fit its footer"), |r| dir(r, |d| { let n = d.frames.len() - 1; d.frames[n].0[0] -= 1 })),
        ("3.4 frames longer than the part FRAMES", No("a frame of a pack has wrong numbers"), |r| dir(r, |d| { let n = d.frames.len() - 1; d.frames[n].0[0] += 1 })),
        ("3.4 another checksum of a frame", Later("a block of a pack is damaged"), |r| dir(r, |d| d.frames[1].1 ^= 1)),
        ("3.4 a frame with no run", No("a frame of a pack has wrong numbers"), |r| dir(r, |d| d.frames[0].0[2] = 0)),
        ("3.10 a frame with 2^40 runs", No("runs in a frame, over the limit"), |r| dir(r, |d| d.frames[0].0[2] = 1 << 40)),
        ("3.10 a frame with one run over the limit", No("4097 runs in a frame, over the limit"), |r| dir(r, |d| d.frames[0].0[2] = MAX_FRAME_RUNS as u64 + 1)),
        ("3.4 a frame with one run more, the next with one less", Later("ends too early"), |r| dir(r, |d| { d.frames[0].0[2] += 1; d.frames[1].0[2] -= 1; assert!(d.frames[1].0[2] > 0) })),
        ("3.4 a frame that ends before it starts", No("a frame of a pack has wrong numbers"), |r| dir(r, |d| d.frames[0].0[4] = 1 << 63)),
        ("3.4 times that enclose no row: right in form, wrong in fact (3.11: the check of 5.3 finds it)", Opens, |r| dir(r, |d| { d.frames[0].0[3] = zig(-77); d.frames[0].0[4] = 0; d.frames[1].0[3] = zig(1 << 40) })),
        ("3.10 a run with one row over the limit", No("8193 rows in a run, over the limit"), |r| dir(r, |d| d.runs[0][0] = MAX_RUN_ROWS as u64 + 1)),
        ("3.4 a run with no row", No("a run of a pack has wrong numbers"), |r| dir(r, |d| { d.runs[0] = [0, 0]; d.runs[1][0] += 1 })),
        ("3.4 a run with one row more, another with one less", Later("the main tree of a run is not where the directory says"), |r| dir(r, |d| { let i = d.runs.iter().rposition(|r| r[0] > 1).unwrap(); let j = if i == 0 { 1 } else { 0 }; d.runs[i][0] -= 1; d.runs[i][1] = 0; d.runs[j][0] += 1 })),
        ("3.4 a main tree after the last row", No("a run of a pack has wrong numbers"), |r| dir(r, |d| d.runs[0][1] = d.runs[0][0])),
        ("3.5 a main tree at another row than the heads say", Later("the main tree of a run is not where the directory says"), |r| { let i = r.made_run(); dir(r, |d| { let x = &mut d.runs[i]; x[1] = (x[1] + 1) % x[0] }) }),
        // 3.6 Tables of pages
        ("3.10 the table of list 1 says 1 GiB", No("part 4 of a pack has 1073741824 bytes, over the limit"), |r| says(r, WORD_PAGES, 1 << 30)),
        ("3.10 the tables of the longer lists say one byte over the limit", No("part 7 of a pack has 8388609 bytes, over the limit"), |r| says(r, KEY_PAGES, MAX_TABLE as u64 + 1)),
        ("3.6 2^40 pages", No("ends too early"), |r| part(r, WORD_PAGES, |b| { let mut n = v(1 << 40); let mut s = b.as_slice(); vget(&mut s).unwrap(); n.extend(s); *b = n })),
        ("3.6 one page less than the table has", No("pages of a pack do not fill their part"), |r| part(r, WORD_PAGES, |b| { let mut s = b.as_slice(); let n = vget(&mut s).unwrap(); let mut new = v(n - 1); new.extend(s); *b = new })),
        ("3.10 a page of names of 1 GiB", No("bytes in a page, over the limit"), |r| pages(r, |l| l[0].n[2] = 1 << 30)),
        ("3.10 a page of rows one byte over the limit", No("2162689 bytes in a page, over the limit"), |r| pages(r, |l| l[0].n[4] = MAX_PAGE as u64 + 1)),
        ("3.10 a page with more packed bytes than its plain bytes can have", No("a page of a pack has a wrong length"), |r| pages(r, |l| { let p = l.iter_mut().find(|p| p.n[3] > 64).expect("a page of rows over 64 packed bytes"); p.n[4] = 0 })),
        ("3.6 a page longer than its part", No("a page of a pack has a wrong length"), |r| pages(r, |l| l[0].n[1] = 1 << 20)),
        ("3.6 pages that do not fill their part", No("pages of a pack do not fill their part"), |mut r| { let i = r.at(WORD_NAMES); r.bytes[i].push(0); r.file() }),
        ("3.6 streams longer than the page", No("a page of a pack has wrong streams"), |r| pages(r, |l| l[0].n[5] = u64::MAX)),
        ("3.6 two streams one byte longer than the page", No("a page of a pack has wrong streams"), |r| pages(r, |l| l[0].n[6] = l[0].n[4] - l[0].n[5] + 1)),
        ("3.6 a page of names with one plain byte more", Later("has another length"), |r| pages(r, |l| l[0].n[2] += 1)),
        ("3.6 another checksum of a page of names", Later("a block of a pack is damaged"), |r| pages(r, |l| l[1].crc[0] ^= 1)),
        ("3.6 another checksum of a page of rows", Later("a block of a pack is damaged"), |r| pages(r, |l| l[1].crc[1] ^= 1)),
        ("3.6 another number of common words before the last page", Later("another number of common keys"), |r| pages(r, |l| { let i = l.len() - 1; l[i].n[0] += 1 })),
        ("3.6 a common word before the first page", No("another number of common keys"), |r| pages(r, |l| l.iter_mut().for_each(|p| p.n[0] += 1))),
        ("3.6 fewer common words before a page than before the one before it", No("another number of common keys"), |r| pages(r, |l| { assert!(l[1].n[0] > 0); l[2].n[0] = l[1].n[0] - 1 })),
        ("3.6 pages in a wrong order", No("pages of a list are not in order"), |r| pages(r, |l| { let n = l.len(); assert!(n > 1); let last = l[n - 1].first.clone(); l[n - 1].first = std::mem::replace(&mut l[0].first, last) })),
        ("3.6 two pages with one first word", No("pages of a list are not in order"), |r| pages(r, |l| l[1].first = l[0].first.clone())),
        ("3.6 a first word with same bytes", No("the first word of a page has no start"), |r| pages(r, |l| l[0].first[0] = 1)),
        ("3.7 an empty first word", No("pages of a list are not in order"), |r| pages(r, |l| l[0].first = vec![0, 0])),
        ("3.10 a first word of 1,024 bytes", No("1024 bytes in a word, over the limit"), |r| pages(r, |l| { let i = l.len() - 1; l[i].first = [v(0), v(1024), vec![b'z'; 1024]].concat() })),
        ("3.10 16 lists of longer keys", No("16 lists, over the limit"), |r| part(r, KEY_PAGES, |b| b[0] = 16)),
        ("3.6 one list more than the tables have", No("ends too early"), |r| part(r, KEY_PAGES, |b| b[0] += 1)),
        ("3.6 one list less than the tables have", No("pages of a pack do not fill their part"), |r| part(r, KEY_PAGES, |b| b[0] -= 1)),
        ("3.6 lists of longer keys of kind 2 are left out", Opens, |r| part(r, KEY_PAGES, |b| b[1] = 2)),
        ("3.6 lists of longer keys of kind 0 are left out", Opens, |r| part(r, KEY_PAGES, |b| b[1] = 0)),
        ("3.6 99 lists of an unknown kind are left out: the limit of 15 is of the kind that is known", Opens, |r| part(r, KEY_PAGES, |b| { b[0] = 99; b[1] = 2 })),
        ("3.6 lists of an unknown kind, and nothing else of them is read", Opens, |r| part(r, KEY_PAGES, |b| { b[1] = 9; b.truncate(2); b.extend([255; 40]) })),
        // 3.7 The keys
        ("3.10 a word of 1,023 bytes", Opens, |mut r| { let k = r.last_page(); r.word(k, 0, ("\u{10FFFF}".repeat(255) + "abc").as_bytes()); r.file() }),
        ("3.10 a word of 1,024 bytes", Later("1024 bytes in a word, over the limit"), |mut r| { let k = r.last_page(); r.word(k, 0, "\u{10FFFF}".repeat(256).as_bytes()); r.file() }),
        ("3.10 a word of 1,024 bytes, one of them from the word before", Later("a word of a pack has a wrong length"), |mut r| { let k = r.last_page(); r.word(k, 0, "\u{10FFFF}".as_bytes()); r.word(k, 4, &[b'z'; 1020]); r.file() }),
        ("3.7 a word after the first word of the next page", Later("a key of the next page"), |mut r| { r.word(0, 0, "\u{10FFFF}".as_bytes()); r.file() }),
        ("3.7 a word that takes more than the one before it has", Later("a word of a pack has a wrong length"), |mut r| { r.page(0, 0, |b, _| b.extend([200, 1, 1, b'z', 2])); r.file() }),
        ("3.7 an empty word", Later("words of a pack are not in order"), |mut r| { let k = r.last_page(); r.page(k, 0, |b, _| b.splice(..0, [0, 0, 0]).for_each(drop)); r.file() }),
        ("3.7 a word that is the start of the one before it", Later("words of a pack are not in order"), |mut r| { let k = r.last_page(); r.word(k, 0, b"zzzz"); r.word(k, 2, b""); r.file() }),
        ("3.7 a word cut inside a character", Later("a word of a pack is not UTF-8"), |mut r| { let k = r.last_page(); r.word(k, 0, "zz\u{e9}".as_bytes()); r.word(k, 3, &[0xC3]); r.file() }),
        ("3.7 a word in more runs than there are", Later("more runs than the pack"), |mut r| { r.page(0, 0, |b, _| { b.extend([0, 4, 0xF4, 0x8F, 0xBF, 0xBF]); b.extend(v(1 << 40)) }); r.file() }),
        ("3.7 names that end in the middle", Later("ends too early"), |mut r| { r.page(0, 0, |b, _| { b.pop(); }); r.file() }),
        ("3.7 a longer key with a number over 32 bits", Later("a number that is too large"), |mut r| { r.page_of(false, 0, 0, 0, |b, _| { b.extend(v(1 << 40)); b.extend([0, 0]) }); r.file() }),
        ("3.7 a longer key whose part is no common key", Later("a part that is not common"), |mut r| { let k = r.tables(false)[0].len() - 1; r.page_of(false, 0, k, 0, |b, _| { b.extend(v(1 << 20)); b.extend([0, 2]) }); r.page_of(false, 0, k, 1, |b, p| { b.insert(p.n[5] as usize, 0); p.n[5] += 1 }); r.file() }), // in the first run: a key in no run is refused before
        ("3.7 a word that is in no run", Later("a key of a pack is in no run"), |mut r| { let k = r.last_page(); r.page(k, 0, |b, _| b.extend([0, 2, b'z', b'z', 0])); r.file() }),
        ("3.7 a longer key that is in no run", Later("a key of a pack is in no run"), |mut r| { let k = r.tables(false)[0].len() - 1; r.page_of(false, 0, k, 0, |b, _| b.extend([0, 1, 1])); r.file() }),
        ("3.7 a longer key that goes back", Later("keys of a pack are not in order"), |mut r| { r.page_of(false, 0, 0, 0, |b, _| b.extend([0, 0, 0])); r.file() }),
        // 3.8 The rows of a key
        ("3.8 rows that end in the middle", Later("ends too early"), |mut r| { r.page(0, 1, |b, p| { b.pop(); if p.n[5] + p.n[6] > b.len() as u64 { p.n[6] -= 1 } }); r.file() }),
        ("3.8 a stream OTHERS with a byte too many", Later("a page of a pack has bytes too many"), |mut r| { r.page(0, 1, |b, _| b.push(0)); r.file() }),
        ("3.8 a stream ENDS with a byte too many", Later("a page of a pack has bytes too many"), |mut r| { r.page(0, 1, |b, p| { b.insert((p.n[5] + p.n[6]) as usize, 0); p.n[6] += 1 }); r.file() }),
        ("3.8 a stream RUNS with a byte too many", Later("a page of a pack has bytes too many"), |mut r| { r.page(0, 1, |b, p| { b.insert(p.n[5] as usize, 0); p.n[5] += 1 }); r.file() }),
        ("3.8 a list with a run after the last one", Later("names a run that is not there"), |r| first_number(r, 0, 1 << 50)),
        ("3.8 a list with the run after the last one", Later("names a run that is not there"), |r| { let runs = r.foot.runs as u64; first_number(r, 0, runs) }),
        ("3.8 a list with rows after the end of its run", Later("names rows that its run does not have"), |r| first_number(r, 1, 1 << 45)),
        ("3.8 a list with an interval after the end of its run", Later("names rows that its run does not have"), |mut r| { r.page(0, 1, |b, p| { let at = (p.n[5] + p.n[6]) as usize; let ends = p.n[5] as usize; let mut s = &b[ends..]; let before = s.len(); vget(&mut s).unwrap(); let gone = before - s.len(); b.splice(ends..ends + gone, [1]); p.n[6] = p.n[6] + 1 - gone as u64; let at = at + 1 - gone; b.splice(at..at, [0, 255, 255, 3]); }); r.file() }),
        // 3.9 Popular blocks
        ("3.10 the popular blocks say one byte over the limit", No("part 10 of a pack has 8388609 bytes, over the limit"), |r| says(r, BLOCKS, MAX_TABLE as u64 + 1)),
        ("3.10 2^40 popular blocks", No("popular blocks, over the limit"), |r| part(r, BLOCKS, |b| { let mut n = v(1 << 40); n.extend(&b[1..]); *b = n })),
        ("3.10 257 popular blocks", No("257 popular blocks, over the limit"), |r| part(r, BLOCKS, |b| { let mut n = v(257); n.extend(&b[1..]); *b = n })),
        ("3.9 one popular block more than the part has", No("ends too early"), |r| part(r, BLOCKS, |b| b[0] += 1)),
        ("3.9 a popular block of 1 GiB", No("bytes in a block, over the limit"), |r| part(r, BLOCKS, |b| { let mut n = vec![1]; n.extend(v(1 << 30)); n.extend(&b[1..]); *b = n })),
        ("3.9 a popular block that ends in a letter", No("a popular block of a pack ends inside a word"), |r| block(r, |b, at, n| b[at + n - 1] = b'a')),
        ("3.9 a popular block that ends in a backslash", No("a popular block of a pack ends inside a word"), |r| block(r, |b, at, n| b[at + n - 1] = b'\\')),
        ("3.9 a popular block that is not UTF-8", No("a popular block of a pack is not UTF-8"), |r| block(r, |b, at, _| b[at] = 0xFF)),
        ("3.9 a popular block with no text", No("a popular block of a pack ends inside a word"), |r| block(r, |b, at, n| { b.splice(at - v(n as u64).len()..at + n, [0]); })),
        ("3.9 a popular block in more runs than there are", No("runs of a block, over the limit"), |r| block(r, |b, at, n| { let mut s = &b[at + n..]; let before = s.len(); vget(&mut s).unwrap(); let gone = before - s.len(); b.splice(at + n..at + n + gone, v(1 << 30)); })),
        ("3.9 a popular block with a run after the last one", No("names a run that is not there"), |r| { let runs = r.foot.runs as u64; block_rows(r, 0, runs) }),
        ("3.9 a popular block with rows after the end of its run", No("names rows that its run does not have"), |r| block_rows(r, 1, 1 << 45)),
        ("3.9 a popular block with a byte too many", No("popular blocks of a pack have bytes too many"), |r| part(r, BLOCKS, |b| b.push(0))),
        ("3.9 a popular block with a stream that ends early", No("ends too early"), |r| part(r, BLOCKS, |b| { b.pop(); })),
        // 3.5 A frame
        ("3.10 a frame of 64 MiB that says 1,000 bytes", No("a frame of a pack has wrong numbers"), |mut r| { let start = r.plain(START); let z = zstd::bulk::Compressor::with_dictionary(3, &start).unwrap().compress(&vec![0; 64 << 20]).unwrap(); r.packed_frame(z, 1000); r.file() }),
        ("3.1 a frame of 64 MiB that says 100,000 bytes", Later("has another length"), |mut r| { let start = r.plain(START); let z = zstd::bulk::Compressor::with_dictionary(3, &start).unwrap().compress(&vec![0; 64 << 20]).unwrap(); r.packed_frame(z, 100_000); r.file() }),
        ("3.1 a frame of 64 MiB with no content size that says 100,000 bytes", Later("does not unpack"), |mut r| { let z = zip_no_size(&vec![0; 64 << 20], &r.plain(START)); r.packed_frame(z, 100_000); r.file() }),
        ("3.1 a frame with no content size in its header", Opens, |mut r| { let (p, start) = (open(&r.clone().file()).unwrap(), r.plain(START)); let b = std::fs::read(format!("{DATA}/normal/c.pack")).unwrap(); let f = &p.frames()[0]; let plain = zstd::bulk::Decompressor::with_dictionary(&start).unwrap().decompress(&b[f.at as usize..(f.at + f.len as u64) as usize], f.plain as usize).unwrap(); r.packed_frame(zip_no_size(&plain, &start), plain.len() as u64); r.file() }),
        ("3.1 a frame with a dictionary id", Later("names a dictionary"), |mut r| { let (d, i) = (r.dir(), r.at(FRAMES)); let z = with_dictionary_id(&r.bytes[i][..d.frames[0].0[0] as usize]); r.packed_frame(z, d.frames[0].0[1]); r.file() }),
        ("3.5 a frame of one byte", Later("ends too early"), |mut r| { r.frame(&[0]); r.file() }),
        ("3.5 a frame with heads longer than itself", Later("bytes of heads in a frame, over the limit"), |mut r| { let mut b = vec![0]; b.extend(v(u64::MAX)); r.frame(&b); r.file() }),
        ("3.5 a frame with rests longer than itself", Later("ends too early"), |mut r| { r.frame(&[0, 0, 4, b'a']); r.file() }),
        ("3.5 a frame of good texts", Opens, |r| r.rows(0, &[&[0, 2, 0], &[1, 0, 0, 0]], "é".as_bytes(), b"", 0)),
        ("3.5 every known bit of the mask", Opens, |r| r.rows(SPECIAL, &[&[0, 2, 0], &[1, 0, 0, 0]], "é".as_bytes(), b"", 0)),
        ("3.5 bit 8 of the mask", Later("special characters that are not known"), |r| r.rows(8, &[&[0, 2, 0], &[1, 0, 0, 0]], "é".as_bytes(), b"", 0)),
        ("3.5 bit 128 of the mask", Later("special characters that are not known"), |r| r.rows(128, &[&[0, 2, 0], &[1, 0, 0, 0]], "é".as_bytes(), b"", 0)),
        ("3.5 a row that shares a part up to a space", Opens, |r| r.rows(0, &[&[0, 5, 0], &[1, 2, 0, 0]], b"ab cd", b"", 0)),
        ("3.5 a row that shares a part of a word", Later("shares a part that ends inside a word"), |r| r.rows(0, &[&[0, 5, 0], &[1, 1, 0, 0]], b"ab cd", b"", 0)),
        ("3.5 a row that shares a part up to a backslash", Later("shares a part that ends inside a word"), |r| r.rows(0, &[&[0, 5, 0], &[1, 2, 0, 0]], b"ab\\cd", b"", 0)),
        ("3.5 a row that shares a part up to a character that is not ASCII", Later("shares a part that ends inside a word"), |r| r.rows(0, &[&[0, 5, 0], &[1, 3, 0, 0]], "é cd".as_bytes(), b"", 0)),
        ("3.5 a row that shares a whole text and goes on", Later("shares a part that ends inside a word"), |r| r.rows(0, &[&[0, 5, 0], &[1, 0, 1, 0]], b"ab cde", b"", 0)),
        ("3.5 two equal inputs that end inside a word", Opens, |r| r.rows(0, &[&[0, 5, 0], &[1, 0, 0, 0]], b"ab cd", b"", 0)),
        ("3.5 a part that is shared through two rows, and ends inside a word of the first", Later("shares a part that ends inside a word"), |r| r.rows(0, &[&[0, 5, 0], &[1, 2, 1, 0], &[1, 3, 0, 0]], b"ab cdx", b"", 0)),
        ("3.5 a row cut inside a character", Later("shares a part that ends inside a word"), |r| r.rows(0, &[&[0, 2, 0], &[1, 1, 0, 0]], "é".as_bytes(), b"", 0)),
        ("3.5 a rest that ends inside a character", Later("a text of a pack is cut inside a character"), |r| r.rows(0, &[&[0, 1, 0], &[0, 1, 0]], "é".as_bytes(), b"", 1)),
        ("3.5 an output that ends inside a character", Later("a text of a pack is cut inside a character"), |r| r.rows(0, &[&[0, 0, 1], &[0, 0, 1]], b"", "é".as_bytes(), 1)),
        ("3.5 a text that is not UTF-8", Later("a text of a pack is not UTF-8"), |r| r.rows(0, &[&[0, 2, 0], &[1, 0, 0, 0]], &[0xC3, 0xC3], b"", 0)),
        ("3.5 an output that is not UTF-8", Later("a text of a pack is not UTF-8"), |r| r.rows(0, &[&[0, 0, 2], &[1, 0, 0, 0]], b"", &[0xC3, 0xC3], 0)),
        ("3.5 a row that shares more than there is", Later("shares more than the earlier row has"), |r| r.rows(0, &[&[0, 2, 0], &[1, 3, 0, 0]], "é".as_bytes(), b"", 0)),
        ("3.5 a first row that shares with a row before its run", Later("rows between a row and its earlier row"), |r| r.rows(0, &[&[1, 0, 2, 0], &[1, 0, 0, 0]], "é".as_bytes(), b"", 0)),
        ("3.5 a row that shares with a row two before the first", Later("rows between a row and its earlier row"), |r| r.rows(0, &[&[0, 2, 0], &[3, 0, 0, 0]], "é".as_bytes(), b"", 0)),
        ("3.5 a row longer than its frame", Later("bytes in a row, over the limit"), |r| r.rows(0, &[&[0, 1 << 62, 0], &[1, 0, 0, 0]], "é".as_bytes(), b"", 0)),
        ("3.5 an output longer than its frame", Later("bytes in a row, over the limit"), |r| r.rows(0, &[&[0, 2, 1], &[1, 0, 0, 0]], "é".as_bytes(), b"", 0)),
        ("3.5 rests that no row has", Later("a frame of a pack has bytes too many"), |r| r.rows(0, &[&[0, 2, 0], &[1, 0, 0, 0]], "é!".as_bytes(), b"", 0)),
        ("3.5 two trees, and the directory names the first", Later("the main tree of a run is not where the directory says"), |r| r.rows(0, &[&[0, 2, 0], &[0, 2, 0]], b"a b ", b"", 0)),
        ("3.5 two trees, and the directory names the last", Opens, |r| r.rows(0, &[&[0, 2, 0], &[0, 2, 0]], b"a b ", b"", 1)),
        ("3.14 a dead row, and a live row after it that has its text itself", Opens, |r| r.rows(0, &[&[0, 5, 2], &[1, 5, 0, 0], &[2, 2, 1, 0]], b"ab cdx", b"ok", 0)),
        ("3.14 a dead first row", Opens, |r| r.rows(0, &[&[0, 0, 0], &[1, 0, 3, 1]], b"ab ", b"!", 0)),
    ]
}

#[test]
fn each_rule_of_the_format_has_a_file_that_breaks_it() {
    let good = file("normal/c.pack");
    let raw = Raw::read(&good);
    assert!(raw.tables(true)[0].len() >= 3 && raw.dir().frames.len() >= 2 && !raw.tables(false).is_empty(), "the good file has several pages, frames and lists");
    assert_eq!(raw.clone().file(), good, "a file taken apart and put together is the same file");
    let cases = made_files();
    let (mut wrong, mut n, mut most) = (vec![], [0; 2], (0, ""));
    for (name, want, make) in &cases {
        let b = make(raw.clone());
        match want {
            Opens => {
                n[0] += 1;
                match catch_unwind(AssertUnwindSafe(|| read_all(&b))) {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => wrong.push(format!("{name}: must open: {e}")),
                    Err(_) => wrong.push(format!("{name}: a panic")),
                }
            }
            No(why) | Later(why) => {
                n[1] += 1;
                let at_open = catch_unwind(AssertUnwindSafe(|| open(&b).is_err())).unwrap_or(true);
                if at_open != matches!(want, No(_)) {
                    wrong.push(format!("{name}: refused by the open: {at_open}"))
                }
                match refused(&b) {
                    Ok((e, peak)) => {
                        if std::env::var_os("PACK_READ_SAYS").is_some() {
                            eprintln!("{name}: {e} ({peak} bytes, at the open: {at_open})")
                        }
                        if !e.contains(why) {
                            wrong.push(format!("{name}: refused by another rule: {e}"))
                        }
                        if peak > most.0 {
                            most = (peak, name)
                        }
                        // The good file is small: a refused one holds no more than a megabyte anywhere.
                        if peak > 1 << 20 {
                            wrong.push(format!("{name}: {peak} bytes held"))
                        }
                    }
                    Err(e) => wrong.push(format!("{name}: must be refused: {e}")),
                }
            }
        }
    }
    eprintln!("made files: {} open, {} are refused; the most memory of a refused one: {} bytes ({})", n[0], n[1], most.0, most.1);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The join of gate 1 and gate 2: the check before a publish has a reading of its own (`check.rs`). On every made
/// file it must say what the reader says: both take the form, or both refuse it. A file that the check calls
/// `Differs` is right in form (3.11: a reader never finds that fault).
fn check_takes(b: &[u8]) -> Result<bool, String> {
    use magpiedb::internals::pack::check;
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!("magpie-pack-read-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("0.pack"), b).unwrap();
    let out = catch_unwind(AssertUnwindSafe(|| check::check_named(&dir.join("0.pack"), &dir, 0, 1)));
    let _ = std::fs::remove_dir_all(&dir);
    if std::env::var_os("PACK_READ_SAYS").is_some() {
        eprintln!("    the check: {:?}", out.as_ref().map(|r| r.as_ref().map(|_| "passes")));
    }
    match out {
        Ok(Ok(_)) => Ok(true),
        Ok(Err(Fault::Wrong(_))) => Ok(false),
        Ok(Err(e)) => Err(format!("the check: {e}")),
        Err(_) => Err("the check: a panic".into()),
    }
}
#[test]
fn the_check_and_the_reader_agree_on_every_made_file() {
    let raw = Raw::read(&file("normal/c.pack"));
    let (mut wrong, mut n) = (vec![], [0; 2]);
    for (name, want, make) in &made_files() {
        let b = make(raw.clone());
        let reader = matches!(want, Opens);
        if std::env::var_os("PACK_READ_SAYS").is_some() {
            eprintln!("{name}: the reader takes it: {reader}");
        }
        match check_takes(&b) {
            Ok(check) if check == reader => n[check as usize] += 1,
            Ok(check) => wrong.push(format!("{name}: the reader takes it: {reader}, the check takes it: {check}")),
            Err(e) => wrong.push(format!("{name}: {e}")),
        }
    }
    eprintln!("made files: both take {}, both refuse {}", n[1], n[0]);
    assert!(wrong.is_empty(), "{wrong:#?}");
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
/// The join: a good pack with one small change INSIDE a packed block, a page, a frame, the directory or the footer,
/// put together again with right lengths and checksums. A changed bit of the file itself is found by a checksum; these
/// files reach every rule behind the checksums. The check and the reader must say the same of each.
#[test]
fn the_check_and_the_reader_agree_on_changed_plain_bytes() {
    let per_file: usize = std::env::var("PACK_READ_CHANGES").ok().and_then(|n| n.parse().ok()).unwrap_or(1500);
    let (mut wrong, mut n, mut r) = (vec![], [0; 2], Rng(2026));
    for name in ["normal/c.pack", "normal/larger.pack"] {
        let raw = Raw::read(&file(name));
        for i in 0..per_file {
            let mut x = raw.clone();
            let what = r.below(10);
            let b = match what {
                0..=2 => {
                    let kind = [START, DIRECTORY, WORD_PAGES, KEY_PAGES, BLOCKS][r.below(5)];
                    let mut p = x.plain(kind);
                    changed(&mut p, &mut r);
                    x.put(kind, &p);
                    x.file()
                }
                3..=5 => {
                    let words = r.below(3) == 0;
                    let t = x.tables(words);
                    let list = r.below(t.len());
                    if t[list].is_empty() {
                        continue;
                    }
                    let (k, which) = (r.below(t[list].len()), r.below(2));
                    x.page_of(words, list, k, which, |b, _| changed(b, &mut r));
                    x.file()
                }
                6 | 7 => {
                    let (d, start) = (x.dir(), x.plain(START));
                    let z = &x.bytes[x.at(FRAMES)][..d.frames[0].0[0] as usize];
                    let mut p = zstd::bulk::Decompressor::with_dictionary(&start).unwrap().decompress(z, d.frames[0].0[1] as usize).unwrap();
                    changed(&mut p, &mut r);
                    x.frame(&p);
                    x.file()
                }
                8 => {
                    let mut d = x.dir();
                    let up = r.below(2) == 0;
                    let n = if r.below(2) == 0 {
                        let f = r.below(d.frames.len());
                        &mut d.frames[f].0[r.below(5)]
                    } else {
                        let run = r.below(d.runs.len());
                        &mut d.runs[run][r.below(2)]
                    };
                    *n = if up { n.wrapping_add(1) } else { n.wrapping_sub(1) };
                    x.put_dir(&d);
                    x.file()
                }
                _ => {
                    let (field, up, part) = (r.below(6), r.below(2) == 0, r.below(x.foot.parts.len()));
                    x.file_with(|f| {
                        let step = |n: &mut u32| *n = if up { n.wrapping_add(1) } else { n.wrapping_sub(1) };
                        match field {
                            0 => step(&mut f.rows),
                            1 => step(&mut f.runs),
                            2 => step(&mut f.frames),
                            3 => f.parts[part].plain = if up { f.parts[part].plain + 1 } else { f.parts[part].plain.wrapping_sub(1) },
                            4 => f.parts[part].flags ^= 1 << (part % 3),
                            _ => f.parts[part].kind ^= 1 << (part % 5),
                        }
                    })
                }
            };
            let reader = match catch_unwind(AssertUnwindSafe(|| read_all(&b))) {
                Ok(Ok(_)) => Ok(true),
                Ok(Err(Fault::Wrong(_))) => Ok(false),
                Ok(Err(e)) => Err(format!("the reader: {e}")),
                Err(_) => Err("the reader: a panic".to_string()),
            };
            match (reader, check_takes(&b)) {
                (Ok(x), Ok(y)) if x == y => n[x as usize] += 1,
                (x, y) => {
                    let says = read_all(&b).err().map(|e| e.to_string());
                    wrong.push(format!("{name}, change {i} (kind {what}): the reader takes it: {x:?} ({says:?}), the check takes it: {y:?}"))
                }
            }
        }
    }
    eprintln!("changed plain bytes: both take {}, both refuse {}", n[1], n[0]);
    assert!(wrong.is_empty(), "{} files:\n{}", wrong.len(), wrong[..wrong.len().min(40)].join("\n"));
    assert!(n[0] > 100 && n[1] > 100, "the changes are of one kind only: {n:?}");
}

/// What the made frames give, not only that they open.
#[test]
fn the_texts_of_made_frames() {
    let raw = Raw::read(&file("normal/c.pack"));
    let t = |a: &str, b: &str| (a.to_string(), b.to_string());
    // 3.5: a part shared up to a plain sign; two equal inputs.
    assert_eq!(made_texts(&raw.clone().rows(0, &[&[0, 5, 0], &[1, 2, 0, 0]], b"ab cd", b"", 0), 2), [t("ab cd", ""), t("ab ", "")]);
    assert_eq!(made_texts(&raw.clone().rows(0, &[&[0, 5, 0], &[1, 0, 0, 0]], b"ab cd", b"", 0), 2), [t("ab cd", ""), t("ab cd", "")]);
    // A chain: row 2 takes "ab " through row 1 from row 0, and row 1's "x " of its own.
    assert_eq!(made_texts(&raw.clone().rows(0, &[&[0, 5, 1], &[1, 2, 4, 0], &[1, 2, 1, 2]], b"ab cdx yzQ", b"123", 0), 3), [t("ab cd", "1"), t("ab x yz", ""), t("ab x Q", "23")]);
    // 3.14: a dead row is empty, starts no tree, and the row after it has its text itself.
    assert_eq!(made_texts(&raw.clone().rows(0, &[&[0, 5, 2], &[1, 5, 0, 0], &[2, 2, 1, 0]], b"ab cdx", b"ok", 0), 3), [t("ab cd", "ok"), t("", ""), t("ab x", "")]);
    assert_eq!(made_texts(&raw.clone().rows(0, &[&[0, 0, 0], &[1, 0, 3, 1]], b"ab ", b"!", 0), 2), [t("", ""), t("ab ", "!")]);
    // 3.11: a fault in the streams of a page is found when all its keys are asked for, else only up to the last key
    // that is asked for. Here the stream OTHERS of the first page has a byte too many.
    let mut r = raw.clone();
    r.page(0, 1, |b, _| b.push(0));
    let (b, good) = (r.file(), open(&raw.clone().file()).unwrap());
    let (p, first, mut rows, mut want) = (open(&b).unwrap(), good.first_word(0).to_vec(), Bits::new(good.rows()), Bits::new(good.rows()));
    assert!(good.word(&first, &mut want).unwrap().is_some());
    assert!(p.word(&first, &mut rows).unwrap().is_some() && rows == want, "the first word of the page answers");
    assert!(matches!(p.page(1, 0, |_| Some(true), |w| w.take(None, &mut rows)), Err(Fault::Wrong(m)) if m.contains("bytes too many")));
    // 3.6: lists of another kind are left out, and the words still answer.
    let b = part(raw.clone(), KEY_PAGES, |b| b[1] = 2);
    let (p, r) = (open(&b).unwrap(), read_all(&b).unwrap());
    assert!(p.lists_left_out() && p.lists() == 1 && r.keys.is_empty() && r.words == read_all(&raw.clone().file()).unwrap().words);
}

// ---- damage ----

#[test]
fn one_changed_bit_is_an_error() {
    let packs = normal_packs();
    let (mut r, mut wrong, n) = (Rng(7), vec![], Cell::new(0));
    let flip = |name: &str, good: &[u8], peak: usize, at: usize, bit: usize, wrong: &mut Vec<String>| {
        let mut b = good.to_vec();
        b[at] ^= 1 << bit;
        n.set(n.get() + 1);
        match refused(&b) {
            // Every byte is under a checksum, so a changed bit is found before a wrong number is used.
            Ok((_, held)) if held > peak + (16 << 10) => wrong.push(format!("{name}: bit {bit} of byte {at}: {held} bytes held, the good file {peak}")),
            Ok(_) => {}
            Err(e) => wrong.push(format!("{name}: bit {bit} of byte {at}: {e}")),
        }
    };
    for (name, _) in &packs {
        let good = file(&format!("normal/{name}"));
        let peak = good_peak(&good);
        for _ in 0..3000usize.div_ceil(packs.len()) {
            flip(name, &good, peak, r.below(good.len()), r.below(8), &mut wrong)
        }
    }
    let random = n.get();
    // Each bit of the footer and the tail of one file.
    let good = file("normal/example.pack");
    let (peak, foot) = (good_peak(&good), HEAD + PIECE * Raw::read(&good).foot.parts.len() + TAIL);
    for at in good.len() - foot..good.len() {
        for bit in 0..8 {
            flip("example.pack", &good, peak, at, bit, &mut wrong)
        }
    }
    eprintln!("one changed bit: {random} files at random places of {} packs, {} files for each bit of a footer: {} wrong", packs.len(), n.get() - random, wrong.len());
    assert!(random >= 3000);
    assert!(wrong.is_empty(), "{} of {}: {:#?}", wrong.len(), n.get(), &wrong[..wrong.len().min(20)]);
}

#[test]
fn a_cut_file_is_an_error() {
    let (mut r, mut wrong, mut n) = (Rng(11), vec![], [0usize; 3]);
    for (name, _) in normal_packs() {
        let good = file(&format!("normal/{name}"));
        let (peak, raw) = (good_peak(&good), Raw::read(&good));
        // Every border: where each part starts and ends, the footer, the tail, the magic; and a byte before and after.
        let foot = good.len() - TAIL - HEAD - PIECE * raw.foot.parts.len();
        let mut borders: Vec<usize> = raw.foot.parts.iter().flat_map(|p| [p.at as usize, (p.at + p.len) as usize]).chain([0, foot, foot + HEAD, good.len() - TAIL, good.len() - 8]).collect();
        borders = borders.iter().flat_map(|b| [b.saturating_sub(1), *b, b + 1]).filter(|b| *b < good.len()).collect();
        borders.sort_unstable();
        borders.dedup();
        n[0] += borders.len();
        let random: Vec<usize> = (0..300).map(|_| r.below(good.len())).collect();
        n[1] += random.len();
        let mut files: Vec<(String, Vec<u8>)> = borders.iter().chain(&random).map(|k| (format!("cut to {k} bytes"), good[..*k].to_vec())).collect();
        // A file with bytes that are not its own: after its end, before its start, in its middle; and the end alone.
        files.push(("a byte after the end".into(), [&good[..], &[0]].concat()));
        files.push(("the file twice".into(), [&good[..], &good[..]].concat()));
        files.push(("a byte before the start".into(), [&[0], &good[..]].concat()));
        files.push(("a byte less in the middle".into(), [&good[..foot / 2], &good[foot / 2 + 1..]].concat()));
        files.push(("the footer and the tail alone".into(), good[foot..].to_vec()));
        n[2] += 5;
        for (what, b) in files {
            match refused(&b) {
                Ok((_, held)) if held > peak + (16 << 10) => wrong.push(format!("{name}: {what}: {held} bytes held, the good file {peak}")),
                Ok(_) => {}
                Err(e) => wrong.push(format!("{name}: {what}: {e}")),
            }
        }
    }
    eprintln!("cut files: {} at the borders of the parts, {} at random places, {} with other bytes: {} wrong", n[0], n[1], n[2], wrong.len());
    assert!(wrong.is_empty(), "{:#?}", &wrong[..wrong.len().min(20)]);
}

// ---- memory ----

#[test]
fn an_open_pack_holds_what_it_says() {
    eprintln!("a zstd context: {} bytes in the C heap, not counted here", zstd::zstd_safe::DCtx::create().sizeof());
    for (name, _) in normal_packs() {
        let b = file(&format!("normal/{name}"));
        let raw = Raw::read(&b);
        let source: Box<dyn Source> = Box::new(b.clone());
        let (p, peak, live) = measure(|| Pack::open(source, 0, 1));
        let p = p.unwrap();
        // What is left after the open is what `memory` says (it also counts the pack itself, which is not on the heap).
        assert!(live <= p.memory() && p.memory() <= live + size_of::<Pack>() + 64, "{name}: {live} bytes are held after the open, and `memory` says {}", p.memory());
        // The most at once: what stays, and one part that is a packed block, packed and plain. The blocks are held twice
        // for a moment: the part, and its texts and streams.
        let largest = raw.foot.parts.iter().filter(|p| p.plain > 0).map(|p| (p.len + 2 * p.plain) as usize).max().unwrap();
        assert!(peak <= p.memory() + largest + MAX_FOOTER + TAIL + 4096, "{name}: the open held {peak} bytes, `memory` is {} and the largest part {largest}", p.memory());
        // Each later read says before what it holds at most.
        let mut most = vec![];
        read_light(b.clone(), &mut most).unwrap();
        for (i, (held, said)) in most.iter().enumerate().skip(1) {
            assert!(held <= said, "{name}: read {i} held {held} bytes, and the reader said at most {said}");
        }
        // A frame that is kept holds its plain bytes and 24 bytes for each row.
        for i in 0..p.frames().len() {
            let (u, _, live) = measure(|| p.frame(i));
            let u = u.unwrap();
            assert!(live <= u.memory() && u.memory() <= p.frames()[i].plain as usize + 24 * p.frame_rows(i).len(), "{name}: frame {i}");
        }
    }
}

/// 3.10: "A reader tests each limit before it reserves memory". A number over its limit reserves nothing (the made
/// files above hold under a megabyte). A number AT its limit may reserve that much, and no more.
#[test]
fn a_number_inside_its_limit_reserves_no_more_than_the_limit() {
    let raw = Raw::read(&file("normal/c.pack"));
    let small = good_peak(&raw.clone().file());
    // A directory of 8 MiB, the limit: it is unpacked, and then it is wrong.
    let b = part(raw.clone(), DIRECTORY, |b| *b = vec![0; MAX_TABLE]);
    let (e, held) = refused(&b).unwrap();
    assert!(e.contains("a frame of a pack has wrong numbers"), "{e}");
    assert!(held > MAX_TABLE && held <= MAX_TABLE + packed_bound(MAX_TABLE) / 64 + small, "{held} bytes for a directory of {MAX_TABLE}");
    // One byte more is refused with nothing reserved.
    let b = part(raw.clone(), DIRECTORY, |b| *b = vec![0; MAX_TABLE + 1]);
    let (e, held) = refused(&b).unwrap();
    assert!(e.contains("over the limit") && held <= small + ERROR_TEXT, "{e}: {held} bytes");
    // A frame that says 4 MiB, the limit, and leaves out its content size: the reader must reserve 4 MiB to find that
    // it has fewer bytes. With a content size in the header the lie is found before.
    let mut r = raw.clone();
    let z = zip_no_size(&[0; 100], &r.plain(START));
    r.packed_frame(z, MAX_FRAME as u64);
    let (e, held) = refused(&r.file()).unwrap();
    assert!(e.contains("has another length"), "{e}");
    assert!(held >= MAX_FRAME && held <= MAX_FRAME + small, "{held} bytes for a frame that says {MAX_FRAME}");
    let mut r = raw.clone();
    let z = zstd::bulk::Compressor::with_dictionary(3, &r.plain(START)).unwrap().compress(&[0; 100]).unwrap();
    r.packed_frame(z, MAX_FRAME as u64);
    let (e, held) = refused(&r.file()).unwrap();
    assert!(e.contains("has another length") && held <= small + ERROR_TEXT, "{e}: {held} bytes");
    // A page of names that says the limit of a page.
    let b = pages(raw.clone(), |l| l[0].n[2] = MAX_PAGE as u64);
    let (e, held) = refused(&b).unwrap();
    assert!(e.contains("has another length") && held <= small + ERROR_TEXT, "{e}: {held} bytes");
}

/// A source that fails gives its own error, not "a wrong file".
#[test]
fn an_error_of_the_folder_is_not_a_wrong_file() {
    struct Fails(Vec<u8>, u64);
    impl Source for Fails {
        fn len(&self) -> std::io::Result<u64> {
            Ok(self.0.len() as u64)
        }
        fn read(&self, at: u64, to: &mut [u8]) -> std::io::Result<()> {
            if at < self.1 {
                return Err(std::io::Error::other("the bucket is away"));
            }
            Source::read(&self.0, at, to)
        }
    }
    let b = file("normal/c.pack");
    let foot = (b.len() - MAX_FOOTER.min(b.len())) as u64;
    assert!(matches!(Pack::open(Box::new(Fails(b.clone(), u64::MAX)), 0, 1), Err(Fault::Io(_))));
    assert!(matches!(Pack::open(Box::new(Fails(b.clone(), foot)), 0, 1), Err(Fault::Io(_))), "the parts cannot be read");
    // And a real file reads as its bytes do.
    let f = std::fs::File::open(format!("{DATA}/normal/c.pack")).unwrap();
    let p = Pack::open(Box::new(f), 0, 1).unwrap();
    p.whole().unwrap();
    assert_eq!(p.rows(), open(&b).unwrap().rows());
    let mut i = vec![];
    assert!(p.frame(0).unwrap().input(0, &mut i) && !p.frame(0).unwrap().input(p.rows(), &mut i));
    assert!(matches!(p.frame(p.frames().len()), Err(Fault::Wrong(_))) && matches!(p.page(1, p.pages(1), |_| None, |_| Ok(())), Err(Fault::Wrong(_))));
}
