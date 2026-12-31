//! The anchors of the search inside a pack (`src/pack/search.rs`), as a property: the rows that the search inside a pack gives are the rows that a CONTROL gives. The control
//! makes every word of every text with the plain analyzer of the engine and has the match rule written again.
//! It has no line of `search.rs` and none of `tests/pack_search.rs`.
//!
//! The texts are built to hit the edges of the anchors:
//! - long runs of filler between the words that are asked, so that the search leaves words out;
//! - the asked word in capitals, inside a longer word, at the start and the end of one;
//! - a letter outside ASCII, a mark, a Han character or a Thai pair right before or after the ASCII part;
//! - words of 255 and of 256 bytes that hold the asked bytes (the second has no word);
//! - JSON escapes before a word, one and two backslashes;
//! - chats that grow, so a row shares the start of an earlier row and a phrase is cut by the end of a piece;
//! - needles of 1 and 2 bytes, digits;
//! - in one world of four, the special characters (ß, İ, the Kelvin sign).
//! Every question is asked with the normal bounds, with no room for sets (the text says everything) and with no
//! room for kept states (a row reads its shared start again).
//!
//! Run: `cargo test --release -p magpiedb --test pack_anchor_property -- --nocapture`. More worlds:
//! `PACK_SEEDS=0..1200` in front of it.
//! Made-up text only.

use std::path::PathBuf;

use magpiedb::internals::pack::format::*;
use magpiedb::internals::pack::read::Pack;
use magpiedb::internals::pack::search::{Limits, Question, Rows, Work};
use magpiedb::internals::pack::write::{Shape, Writer, SHAPE};
use magpiedb::{Filter, Text};
use tantivy::tokenizer::TokenStream;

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
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
    fn pick<'a, T>(&mut self, l: &'a [T]) -> &'a T {
        &l[self.below(l.len())]
    }
}

/// The words that are asked for, and their near misses.
const HOT: [&str; 44] = [
    "refund", "Refund", "REFUND", "refunds", "prefund", "xrefundx", "fund", "re", "refun", "efund", "ab", "abc", "abcd", "a", "b", "z", "7", "42", "404", "4042", "x1", "1x", "order", "Order9", "9order", "policy", "pol",
    "érefund", "refundé", "日refund", "refund日", "ภาrefund", "refundภา", "refund\u{301}", "e\u{301}refund", "naïve", "ünorder", "orderü", "日本", "ภาษา", "한국", "zz", "q7q", "AbC",
];
/// The words of a world with special characters.
const SPECIAL_WORDS: [&str; 10] = ["straße", "STRASSE", "ẞa", "İs", "is", "İstanbul", "\u{212A}elvin", "kelvin", "refundß", "\u{212A}refund"];
const FILL: [&str; 14] = ["mov", "tak", "pel", "dun", "gim", "hov", "wyx", "lum", "cet", "vog", "mmm", "tttt", "ghj", "wvy"];
const BETWEEN: [&str; 22] = [" ", " ", " ", " ", " ", " ", "\n", ", ", ".", "-", "_", "/", "\"", "", "\\n", "\\t", "\\r", "\\u00e9", "\\\\n", "\\", "\\\\", "  "];

fn vocabulary(r: &mut Rng, special: bool) -> Vec<String> {
    let mut v: Vec<String> = HOT.iter().map(|s| s.to_string()).collect();
    if special {
        v.extend(SPECIAL_WORDS.iter().map(|s| s.to_string()));
    }
    // Long words around the limit of the tokenizer, with the asked bytes at the start, in the middle, at the end.
    for n in [249usize, 250, 251] {
        v.push(format!("{}refund", "q".repeat(n)));
        v.push(format!("refund{}", "q".repeat(n)));
        v.push(format!("{}refund{}", "q".repeat(n / 2), "q".repeat(n - n / 2)));
    }
    v.push("q".repeat(255));
    v.push("q".repeat(256));
    for _ in 0..r.below(6) {
        v.push(format!("w{}", r.below(50)));
    }
    v
}

/// Some words: the hot ones, with runs of filler between them (`far`: long runs).
fn text(r: &mut Rng, v: &[String], words: usize, far: bool) -> String {
    let mut s = String::new();
    for _ in 0..words {
        if r.below(3) == 0 {
            let n = if far { r.below(120) } else { r.below(4) };
            for _ in 0..n {
                s += r.pick(&FILL);
                s += if r.one_in(12) { r.pick(&BETWEEN) } else { " " };
            }
        }
        s += if r.below(4) < 3 { &v[r.below(16.min(v.len()))] } else { r.pick(v) };
        if r.one_in(9) {
            // two words with nothing between them
            s += r.pick(v);
        }
        s += if r.below(3) < 2 { " " } else { r.pick(&BETWEEN) };
    }
    s
}

#[derive(Clone)]
struct Row {
    input: String,
    output: String,
}

fn trace(r: &mut Rng, v: &[String], prompt: &str) -> Vec<Row> {
    let (n, kind, far) = (1 + r.below(9), r.below(4), r.one_in(2));
    let (mut out, mut inputs): (Vec<Row>, Vec<String>) = (vec![], vec![]);
    for _ in 0..n {
        let k = r.below(14);
        let new = text(r, v, k, far);
        let input = match (kind, inputs.last()) {
            _ if r.one_in(12) => new,
            // the chat grows: the cut is where the last input ended, in a word or after a sign
            (0 | 1, Some(last)) => last.clone() + &new,
            // an earlier input, cut at any character
            (2, Some(_)) => {
                let from = r.pick(&inputs).clone();
                let mut k = r.below(from.len() + 1);
                while !from.is_char_boundary(k) {
                    k -= 1
                }
                from[..k].to_string() + &new
            }
            _ => prompt.to_string() + &new,
        };
        inputs.push(input.clone());
        let output = match r.below(4) {
            0 => String::new(),
            1 => {
                let n = 1 + r.below(30);
                text(r, v, n, true)
            }
            _ => {
                let n = 1 + r.below(6);
                text(r, v, n, false)
            }
        };
        let row = Row { input, output };
        if r.one_in(8) {
            out.push(row.clone())
        }
        out.push(row);
    }
    out
}

struct Folder(PathBuf);
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The words of one text by position.
type Doc = Vec<Vec<String>>;
fn doc(a: &mut tantivy::tokenizer::TextAnalyzer, t: &str) -> Doc {
    let (mut out, mut ts): (Doc, _) = (vec![], a.token_stream(t));
    while ts.advance() {
        let t = ts.token();
        if out.len() <= t.position {
            out.resize(t.position + 1, vec![]);
        }
        out[t.position].push(t.text.clone());
    }
    out
}

struct World {
    pack: Pack,
    rows: Vec<Row>,
    docs: Vec<[Doc; 2]>,
}
impl Rows for World {
    fn dead(&self, _: usize) -> Option<&Bits> {
        None
    }
    fn start(&self, _: usize, _: usize) -> Res<i64> {
        Ok(0)
    }
    fn fact(&self, _: usize, _: &Filter, _: &Bits) -> Res<Bits> {
        unreachable!("no question of this test has a fact")
    }
}

fn world(seed: u64) -> World {
    let r = &mut Rng(seed ^ 0x616e_6368_6f72);
    let v = vocabulary(r, seed % 4 == 3);
    let (none, n, far) = (r.one_in(3), 5 + r.below(60), r.one_in(2));
    let prompt = if none { String::new() } else { text(r, &v, n, far) + "\n" };
    let dir = Folder(std::env::temp_dir().join(format!("magpie-pack-anchor-{}-{seed}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let shape = Shape {
        frame: 1 + r.below(5000),
        start_text: r.below(3000),
        page: 1 + r.below(2500),
        every: 1 + r.below(8),
        depth: 1 + r.below(9),
        blocks: if r.one_in(3) { 2 + r.below(2000) } else { SHAPE.blocks },
        cut: if r.one_in(2) { 1 + r.below(6000) } else { SHAPE.cut },
        level: 1,
        chunk: *r.pick(&[4 << 10, 32 << 20]),
        room: SHAPE.room,
    };
    let mut wr = Writer::new(&dir.0, shape).expect("a writer");
    let mut rows: Vec<Option<Row>> = vec![];
    for _ in 0..2 + r.below(14) {
        let t = trace(r, &v, &prompt);
        for x in &t {
            assert!(wr.row(&x.input, &x.output, 0).expect("a row").is_none());
        }
        for (k, x) in wr.end_trace().expect("the end of a trace").iter().zip(&t) {
            if rows.len() <= *k as usize {
                rows.resize(*k as usize + 1, None);
            }
            rows[*k as usize] = Some(x.clone());
        }
    }
    let path = dir.0.join("0.pack");
    wr.finish(&path, 0, 1).expect("a pack");
    let pack = Pack::open(Box::new(std::fs::read(&path).unwrap()), 0, 1).expect("the pack opens");
    let rows: Vec<Row> = rows.into_iter().map(|x| x.expect("every row has a source")).collect();
    assert_eq!(rows.len(), pack.rows());
    let mut a = magpiedb::internals::analyzer();
    let docs = rows.iter().map(|x| [doc(&mut a, &x.input), doc(&mut a, &x.output)]).collect();
    World { pack, rows, docs }
}

// ---- the control ----

fn closed(w: &str) -> bool {
    let cjk = |c: char| matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F);
    // Only the pair scripts that this test writes: Thai and Hangul.
    let pair = |c: char| matches!(c as u32, 0x0E00..=0x0E4F | 0xAC00..=0xD7A3);
    let mut cs = w.chars();
    cs.next().is_some_and(|c| cjk(c) || pair(c) && cs.next().is_some())
}
struct Want {
    off: usize,
    word: String,
    before: bool,
    after: bool,
}
/// None: the question is refused (not looked at here).
fn parts(a: &mut tantivy::tokenizer::TextAnalyzer, t: &Text) -> Option<Vec<Vec<Want>>> {
    let (between, head, tail): (Vec<&str>, bool, bool) = match t {
        Text::Words(t) => (t.split_whitespace().collect(), false, false),
        Text::Phrase(t) => (vec![t], false, false),
        Text::Contains(t) => (vec![t], true, true),
        Text::Prefix(t) => (vec![t], false, true),
    };
    let mut out = vec![];
    for part in between {
        let (mut words, mut ts): (Vec<(usize, String)>, _) = (vec![], a.token_stream(part));
        while ts.advance() {
            words.push((ts.token().position, ts.token().text.clone()));
        }
        let Some(first) = words.first().map(|w| w.0) else { continue };
        let last = words.last().unwrap().0;
        out.push(words.into_iter().map(|(p, w)| Want { off: p - first, before: head && p == first && !closed(&w), after: tail && p == last && !closed(&w), word: w }).collect());
    }
    (!out.is_empty()).then_some(out)
}
fn has(d: &Doc, part: &[Want]) -> bool {
    let fits = |have: &str, w: &Want| match (w.before, w.after) {
        (true, true) => have.contains(&w.word),
        (true, false) => have.ends_with(&w.word),
        (false, true) => have.starts_with(&w.word),
        (false, false) => have == w.word,
    };
    (0..d.len()).any(|p| part.iter().all(|w| d.get(p + w.off).is_some_and(|l| l.iter().any(|have| fits(have, w)))))
}
/// Does a row meet the filter? Only `text`, `and`, `or`, `not` are used.
fn holds(a: &mut tantivy::tokenizer::TextAnalyzer, f: &Filter, d: &[Doc; 2]) -> Option<bool> {
    let mut ok = true;
    if let Some(t) = &f.text {
        ok &= parts(a, t)?.iter().all(|p| has(&d[0], p) || has(&d[1], p));
    }
    for c in &f.and {
        ok &= holds(a, c, d)?;
    }
    if let Some(l) = &f.or {
        let mut any = false;
        for c in l {
            any |= holds(a, c, d)?;
        }
        ok &= any;
    }
    if let Some(c) = &f.not {
        ok &= !holds(a, c, d)?;
    }
    Some(ok)
}

// ---- the questions ----

/// A piece of a text of the world, from any character to any other; sometimes with its capitals changed.
fn piece(r: &mut Rng, w: &World) -> String {
    let row = r.pick(&w.rows);
    let t = if r.one_in(3) && !row.output.is_empty() { &row.output } else { &row.input };
    if t.is_empty() {
        return "refund".into();
    }
    let ends: Vec<usize> = t.char_indices().map(|c| c.0).chain([t.len()]).collect();
    // Near the end of the text and near its start as often as in the middle: there the pieces of a chat meet.
    let a = match r.below(4) {
        0 => ends.len().saturating_sub(1 + r.below(40)),
        1 => r.below(40.min(ends.len())),
        _ => r.below(ends.len()),
    };
    let n = match r.below(5) {
        0 => 1,
        1 => 2,
        2 => 1 + r.below(8),
        _ => 1 + r.below(60),
    };
    let s = &t[ends[a]..ends[(a + n).min(ends.len() - 1)]];
    match r.below(6) {
        0 => s.to_ascii_uppercase(),
        1 => s.to_ascii_lowercase(),
        _ => s.to_string(),
    }
}
fn a_text(r: &mut Rng, w: &World, v: &[String]) -> Text {
    let s = match r.below(10) {
        0 => r.pick(v).clone(),
        1 => format!("{} {}", r.pick(v), r.pick(v)),
        2 => r.pick(&["a", "b", "z", "7", "re", "ab", "42", "x1", "e", "u", "n", "t", "0"]).to_string(),
        _ => piece(r, w),
    };
    match r.below(8) {
        0 => Text::Words(s),
        1 | 2 => Text::Phrase(s),
        3..=5 => Text::Contains(s),
        _ => Text::Prefix(s),
    }
}
fn a_filter(r: &mut Rng, w: &World, v: &[String]) -> Filter {
    let leaf = |r: &mut Rng| Filter { text: Some(a_text(r, w, v)), ..Default::default() };
    match r.below(10) {
        0 => Filter { not: Some(Box::new(leaf(r))), ..Default::default() },
        1 => Filter { not: Some(Box::new(leaf(r))), ..leaf(r) },
        2 => Filter { or: Some(vec![leaf(r), leaf(r)]), ..Default::default() },
        3 => Filter { and: vec![leaf(r), leaf(r)], ..leaf(r) },
        4 => Filter { or: Some((0..10).map(|_| leaf(r)).collect()), not: Some(Box::new(Filter { or: Some(vec![leaf(r), leaf(r)]), ..Default::default() })), ..Default::default() },
        // more parts than the search has anchors for
        5 => Filter { and: (0..9).map(|_| leaf(r)).collect(), ..Default::default() },
        _ => leaf(r),
    }
}

/// The worlds of a normal run (about 30 s in a release build). A change of the anchors is tested with more.
const SEEDS: std::ops::Range<u64> = 0..40;

fn seeds() -> std::ops::Range<u64> {
    match std::env::var("PACK_SEEDS") {
        Ok(s) => {
            let (a, b) = s.split_once("..").expect("PACK_SEEDS=a..b");
            a.parse().unwrap()..b.parse().unwrap()
        }
        Err(_) => SEEDS,
    }
}

#[test]
fn the_rows_of_a_search_in_a_pack_are_the_rows_of_the_control() {
    let per_world: usize = std::env::var("PACK_PER_WORLD").ok().and_then(|s| s.parse().ok()).unwrap_or(300);
    let mut a = magpiedb::internals::analyzer();
    let (mut asked, mut refused, mut with_rows, mut rows_met, mut work, mut worlds, mut bytes) = (0u64, 0u64, 0u64, 0u64, Work::default(), 0, 0usize);
    let mut wrong: Vec<String> = vec![];
    for seed in seeds() {
        let w = world(seed);
        worlds += 1;
        bytes += w.rows.iter().map(|x| x.input.len() + x.output.len()).sum::<usize>();
        let r = &mut Rng(seed.wrapping_mul(7919) + 11);
        let v = vocabulary(&mut Rng(seed), seed % 4 == 3);
        for _ in 0..per_world {
            let f = a_filter(r, &w, &v);
            asked += 1;
            let Ok(q) = Question::new(&f) else {
                refused += 1;
                continue;
            };
            let want: Vec<bool> = match w.docs.iter().map(|d| holds(&mut a, &f, d)).collect::<Option<Vec<bool>>>() {
                Some(l) => l,
                None => {
                    refused += 1;
                    continue;
                }
            };
            let n = want.iter().filter(|x| **x).count() as u64;
            with_rows += (n > 0) as u64;
            rows_met += n;
            for (name, limits) in [
                ("normal", Limits { threads: 1, ..Default::default() }),
                ("no sets", Limits { threads: 1, sets: 0, ..Default::default() }),
                ("no states", Limits { threads: 1, states: 0, ..Default::default() }),
                ("no sets, no states", Limits { threads: 1, sets: 0, states: 0 }),
            ] {
                let mut wk = Work::default();
                let got = q.rows_of(&w.pack, 0, &w, &limits, &mut wk).expect("the search answers");
                work.add_all(&wk);
                for (i, want) in want.iter().enumerate() {
                    if got.has(i) != *want && wrong.len() < 5 {
                        wrong.push(format!(
                            "seed {seed}, bounds {name:?}, row {i}: the search says {}, the control says {want}\n  filter: {f:?}\n  input: {:?}\n  output: {:?}",
                            got.has(i),
                            w.rows[i].input,
                            w.rows[i].output
                        ));
                    }
                }
            }
        }
    }
    println!("worlds {worlds}, bytes of text {bytes}, questions {asked}, refused {refused}, with a row {with_rows}, rows met {rows_met}");
    println!("work: {work:?}");
    assert!(wrong.is_empty(), "{} wrong answers (the first ones):\n{}", wrong.len(), wrong.join("\n"));
    // The test must reach the text, and leave text out.
    assert!(work.frames > 0 && work.looked > 0 && work.read_again > 0, "{work:?}");
}
