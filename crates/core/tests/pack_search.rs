//! The search inside packs (gate 6a of the tight pack, ANU-157; `src/pack/search.rs`, `docs/agent-pack-search.md`).
//!
//! THE RULE OF THESE TESTS: every count is the count of a CONTROL that scans the texts that were written into the
//! packs (`World::holds`): the words of the plain analyzer of the engine, and the match rule written again, with no
//! line of `search.rs`. One test also asks a real store with the same texts and no pack: the meaning is the
//! engine's.
//!
//! Made-up text only. One world again: `PACK_SEARCH_SEEDS=3..4 cargo test --release -p magpiedb --test pack_search`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use magpiedb::internals::pack::format::*;
use magpiedb::internals::pack::read::Pack;
use magpiedb::internals::pack::search::{self, Limits, Question, Rows, Work, MAX_STATES};
use magpiedb::internals::pack::write::{Shape, Writer, SHAPE};
use magpiedb::{Filter, Text};
use tantivy::tokenizer::TokenStream;

// ---- made-up texts (the cases of `pack-trial/src/synth.rs` and of `pack_read_write.rs`) ----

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

/// The hard kinds of words: the characters of the mask, letters with two forms, scripts with no spaces, words that
/// follow the letters of an escape, numbers.
const WORDS: [&str; 46] = [
    "the", "of", "a", "is", "to", "error", "file", "run", "test", "refund", "nrefund", "New", "null", "tab", "b", "n", "t", "x1", "0", "404", "straße", "STRASSE", "ẞa", "İstanbul", "istanbul", "\u{212A}elvin", "kelvin",
    "ΣΟΦΟΣ", "σοφος", "é", "e\u{301}t", "été", "naïve", "Ünal", "日本語", "東京都", "ภาษาไทย", "한국어", "🙂", "\u{200B}", "—", "u00e9t", "This", "kiss", "refunded", "policy",
];
/// What stands between two words: also the letters of a JSON escape, after which a word stands there twice.
const BETWEEN: [&str; 20] = [" ", " ", " ", " ", " ", ", ", ". ", "\n", "\t", "", "-", "_", "\\n", "\\\\n", "\\", "\\t", "\\u00e9", "\",\"", ": ", "/"];
const KINDS: [&str; 3] = ["llm", "tool", "agent"];

fn vocabulary(r: &mut Rng) -> Vec<String> {
    let mut v: Vec<String> = WORDS.iter().map(|s| s.to_string()).collect();
    // Around the longest word that the tokenizer keeps (255 bytes), and letters whose small form has more bytes:
    // 127 of them are the longest word of a pack today, 381 bytes.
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
    kind: &'static str,
}
/// One trace: a chat that grows, a chat that keeps a part of an earlier input (cut at any character), rows with
/// nothing in common, rows with the shared prompt, copies of a row, rows with no text.
fn trace(r: &mut Rng, v: &[String], start: i64, common: usize, prompt: &str) -> Vec<Row> {
    let (n, kind, long) = (1 + if r.one_in(8) { r.below(40) } else { r.below(10) }, r.below(4), 1 + r.below(20));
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
        let output = if r.one_in(3) { String::new() } else { text(r, v, 10, common).chars().take(r.below(50)).collect() };
        let row = Row { input, output, at: start + r.below(4) as i64, kind: KINDS[r.below(3)] };
        if r.one_in(6) {
            out.push(row.clone())
        }
        out.push(row);
    }
    out
}

/// A folder that goes away with the test.
struct Folder(PathBuf);
impl Folder {
    fn new(tag: &str) -> Folder {
        static N: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!("magpie-pack-search-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Relaxed)));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Folder(d)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---- a world: some packs, and what the control knows of their rows ----

/// The words of one text by position (a word too long to index leaves its position empty).
type Doc = Vec<Vec<String>>;

struct World {
    packs: Vec<Pack>,
    /// The bytes of each pack file.
    files: Vec<Vec<u8>>,
    /// The source row of each row of each pack.
    rows: Vec<Vec<Row>>,
    /// The words of the input and of the output of each row.
    docs: Vec<Vec<[Doc; 2]>>,
    dead: Vec<Option<Bits>>,
    /// Calls of `Rows::start`.
    starts: AtomicU64,
}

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

/// How a world is made.
struct Make {
    seed: u64,
    packs: usize,
    /// 0: no dead row. 1: one row in six. 2: whole traces, and one pack with no live row.
    dead: usize,
    /// The start of trace `i`: all in one hour, or far apart, so a time range leaves out whole packs.
    spread: i64,
}

fn world(m: &Make) -> World {
    let r = &mut Rng(m.seed ^ 0x7365_6172_6368);
    let v = vocabulary(r);
    let common = 1 + r.below(10);
    let prompt: String = if r.one_in(4) {
        String::new()
    } else if r.one_in(5) {
        (0..20 + r.below(40)).map(|_| r.pick(&v).clone() + "\\n").collect()
    } else {
        let n = 10 + r.below(80);
        text(r, &v, n, common.max(6)) + "\n"
    };
    let dir = Folder::new("world");
    let mut a = magpiedb::internals::analyzer();
    let mut w = World { packs: vec![], files: vec![], rows: vec![], docs: vec![], dead: vec![], starts: AtomicU64::new(0) };
    let mut n = 0i64;
    for p in 0..m.packs {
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
            // The room of the product: the check refuses a pack that was made with more.
            room: SHAPE.room,
        };
        let mut wr = Writer::new(&dir.0, shape).expect("a writer");
        let mut rows: Vec<Option<Row>> = vec![];
        let (mut dead, mut any) = (vec![], false);
        for _ in 0..1 + r.below(if m.packs == 1 { 30 } else { 8 }) {
            n += 1;
            let start = 1_767_000_000_000 + n * m.spread + r.below(3) as i64;
            let mut t = trace(r, &v, start, common, &prompt);
            t.sort_by_key(|x| x.at);
            let gone = m.dead == 2 && r.one_in(4);
            for x in &t {
                assert!(wr.row(&x.input, &x.output, x.at).expect("a row").is_none(), "no trace of a world is over a limit");
            }
            for (k, x) in wr.end_trace().expect("the end of a trace").iter().zip(&t) {
                if rows.len() <= *k as usize {
                    rows.resize(*k as usize + 1, None);
                }
                rows[*k as usize] = Some(x.clone());
                if gone || (m.dead == 1 && r.one_in(6)) || (m.dead == 2 && p == m.packs - 1) {
                    dead.push(*k as usize);
                    any = true;
                }
            }
        }
        let path = dir.0.join(format!("{p}.pack"));
        wr.finish(&path, p as u64, 1).expect("a pack");
        let bytes = std::fs::read(&path).unwrap();
        let pack = Pack::open(Box::new(bytes.clone()), p as u64, 1).expect("the pack opens");
        let rows: Vec<Row> = rows.into_iter().map(|x| x.expect("every row of the pack has a source row")).collect();
        assert_eq!(rows.len(), pack.rows());
        let mut b = Bits::new(pack.rows());
        dead.iter().for_each(|k| b.set(*k));
        w.docs.push(rows.iter().map(|x| [doc(&mut a, &x.input), doc(&mut a, &x.output)]).collect());
        w.dead.push(any.then_some(b));
        w.rows.push(rows);
        w.packs.push(pack);
        w.files.push(bytes);
    }
    w
}

/// The world as the search sees it, with the packs in another order: pack `i` of a call is pack `order[i]`.
struct View<'a> {
    w: &'a World,
    order: &'a [usize],
}
impl Rows for View<'_> {
    fn dead(&self, pack: usize) -> Option<&Bits> {
        self.w.dead[self.order[pack]].as_ref()
    }
    fn start(&self, pack: usize, row: usize) -> Res<i64> {
        let p = self.order[pack];
        assert!(!self.w.dead[p].as_ref().is_some_and(|d| d.has(row)), "the time of a dead row is asked");
        self.w.starts.fetch_add(1, Relaxed);
        Ok(self.w.rows[p][row].at)
    }
    fn fact(&self, pack: usize, f: &Filter, _: &Bits) -> Res<Bits> {
        let p = self.order[pack];
        let only = Filter { kind: f.kind.clone(), ..Default::default() };
        assert!(*f == only && f.kind.is_some(), "a fact that this test does not know: {f:?}");
        let mut b = Bits::new(self.w.rows[p].len());
        self.w.rows[p].iter().enumerate().filter(|(_, x)| Some(x.kind) == f.kind.as_deref()).for_each(|(i, _)| b.set(i));
        Ok(b)
    }
}

// ---- the control: the rules written again ----

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F)
}
fn is_pair(c: char) -> bool {
    matches!(c as u32, 0xAC00..=0xD7A3 | 0x0E00..=0x0EFF | 0x1000..=0x109F | 0x1780..=0x17FF | 0x1950..=0x19DF | 0x1A20..=0x1AAF | 0xA9E0..=0xA9FF | 0xAA60..=0xAADF)
}
/// No longer word has this word in it (`contains.rs`).
fn closed(w: &str) -> bool {
    let mut cs = w.chars();
    cs.next().is_some_and(|c| is_cjk(c) || is_pair(c) && cs.next().is_some())
}

/// A word of a question: its offset in its part, and if letters may stand before and after it.
struct Want {
    off: usize,
    word: String,
    before: bool,
    after: bool,
}
/// The parts of a text of a question, or why it is refused.
fn parts(a: &mut tantivy::tokenizer::TextAnalyzer, t: &Text) -> Result<Vec<Vec<Want>>, &'static str> {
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
        if last - first + 1 >= 4096 {
            return Err("positions");
        }
        if words.windows(2).any(|w| w[1].0 > w[0].0 + 64) {
            return Err("too long to index");
        }
        out.push(words.into_iter().map(|(p, w)| Want { off: p - first, before: head && p == first && !closed(&w), after: tail && p == last && !closed(&w), word: w }).collect());
    }
    if out.is_empty() {
        return Err("no searchable words");
    }
    Ok(out)
}
/// A text has a part when at some position every word of the part has a word of the text at its offset.
fn has(d: &Doc, part: &[Want]) -> bool {
    let fits = |have: &str, w: &Want| match (w.before, w.after) {
        (true, true) => have.contains(&w.word),
        (true, false) => have.ends_with(&w.word),
        (false, true) => have.starts_with(&w.word),
        (false, false) => have == w.word,
    };
    (0..d.len()).any(|p| part.iter().all(|w| d.get(p + w.off).is_some_and(|l| l.iter().any(|have| fits(have, w)))))
}

/// A filter, ready for the control: the same tree, with the parts of each text.
struct Ready {
    kind: Option<String>,
    from: Option<i64>,
    to: Option<i64>,
    parts: Vec<Vec<Want>>,
    and: Vec<Ready>,
    or: Option<Vec<Ready>>,
    not: Option<Box<Ready>>,
}
fn ready(a: &mut tantivy::tokenizer::TextAnalyzer, f: &Filter) -> Result<Ready, &'static str> {
    Ok(Ready {
        kind: f.kind.clone(),
        from: f.from,
        to: f.to,
        parts: match &f.text {
            Some(t) => parts(a, t)?,
            None => vec![],
        },
        and: f.and.iter().map(|c| ready(a, c)).collect::<Result<_, _>>()?,
        or: match &f.or {
            Some(l) => Some(l.iter().map(|c| ready(a, c)).collect::<Result<_, _>>()?),
            None => None,
        },
        not: match &f.not {
            Some(c) => Some(Box::new(ready(a, c)?)),
            None => None,
        },
    })
}
impl World {
    /// Does a row meet the filter? The texts of the source, never a pack.
    fn holds(&self, f: &Ready, p: usize, row: usize) -> bool {
        let (x, d) = (&self.rows[p][row], &self.docs[p][row]);
        f.kind.as_deref().is_none_or(|k| k == x.kind)
            && f.from.is_none_or(|t| x.at >= t)
            && f.to.is_none_or(|t| x.at < t)
            && f.parts.iter().all(|part| has(&d[0], part) || has(&d[1], part))
            && f.and.iter().all(|c| self.holds(c, p, row))
            && f.or.as_ref().is_none_or(|l| l.iter().any(|c| self.holds(c, p, row)))
            && f.not.as_ref().is_none_or(|c| !self.holds(c, p, row))
    }
    /// The live rows of each pack that meet the filter.
    fn control(&self, f: &Ready) -> Vec<Vec<usize>> {
        (0..self.packs.len()).map(|p| (0..self.rows[p].len()).filter(|r| !self.dead[p].as_ref().is_some_and(|d| d.has(*r)) && self.holds(f, p, *r)).collect()).collect()
    }
    fn all(&self) -> Vec<&Pack> {
        self.packs.iter().collect()
    }
}

// ---- random questions ----

/// A piece of a text of the world, from one word start on: `n` of its words with what stands between them.
fn piece(r: &mut Rng, w: &World, n: usize) -> String {
    for _ in 0..20 {
        let p = r.below(w.rows.len());
        let x = &w.rows[p][r.below(w.rows[p].len())];
        let t = if r.one_in(3) { &x.output } else { &x.input };
        let l: Vec<&str> = t.split(' ').filter(|s| !s.is_empty()).collect();
        if l.is_empty() {
            continue;
        }
        let at = r.below(l.len());
        return l[at..l.len().min(at + n)].join(" ");
    }
    "refund".into()
}
/// Cuts up to `n` characters from the start (`front`) or the end of a text.
fn shorter(r: &mut Rng, s: &str, front: bool, n: usize) -> String {
    let cs: Vec<char> = s.chars().collect();
    let k = r.below(n + 1).min(cs.len().saturating_sub(1));
    if front { cs[k..].iter().collect() } else { cs[..cs.len() - k].iter().collect() }
}
const KINDS_OF_TEXT: [&str; 9] = ["word", "words", "phrase", "prefix", "contains", "not there", "apart", "long", "not ASCII"];
/// A text of a question, and its kind.
fn a_text(r: &mut Rng, w: &World) -> (Text, usize) {
    let kind = r.below(KINDS_OF_TEXT.len());
    let t = match kind {
        0 => Text::Words(piece(r, w, 1)),
        1 => Text::Words({
            let n = 2 + r.below(3);
            (0..n).map(|_| if r.one_in(4) { piece(r, w, 2).replace(' ', "-") } else { piece(r, w, 1) }).collect::<Vec<_>>().join(if r.one_in(5) { "\u{3000}" } else { " " })
        }),
        2 => Text::Phrase({
            let n = 2 + r.below(8);
            piece(r, w, n)
        }),
        3 => Text::Prefix({
            let n = 1 + r.below(4);
            let p = piece(r, w, n);
            shorter(r, &p, false, 3)
        }),
        4 => Text::Contains({
            let n = 1 + r.below(4);
            let p = piece(r, w, n);
            let p = shorter(r, &p, true, 3);
            shorter(r, &p, false, 3)
        }),
        5 => match r.below(4) {
            0 => Text::Words("zzznothere".into()),
            1 => Text::Phrase(format!("{} zzznothere", piece(r, w, 1))),
            2 => Text::Contains("zqzq9".into()),
            _ => Text::Prefix("zzzno".into()),
        },
        // Words of the world that mostly do not follow each other.
        6 => {
            let s = format!("{} {} {}", piece(r, w, 1), piece(r, w, 1), piece(r, w, 1));
            match r.below(3) {
                0 => Text::Phrase(s),
                1 => Text::Prefix(s),
                _ => Text::Contains(s),
            }
        }
        // Long words: 255 bytes (kept), 256 and 300 (left out, they take a position), the longest word of a pack
        // (381 bytes), and 1,023 bytes, the limit of the format, which the tokenizer never gives.
        7 => {
            let long: String = match r.below(6) {
                0 => "qz".chars().cycle().take(255).collect(),
                1 => "qz".chars().cycle().take(256).collect(),
                2 => "qz".chars().cycle().take(300).collect(),
                3 => "\u{23A}".repeat(127),
                4 => "\u{23E}".repeat(127),
                _ => "a".repeat(1023),
            };
            let s = match r.below(4) {
                0 => long,
                1 => format!("{} {long}", piece(r, w, 1)),
                2 => format!("{} {long} {}", piece(r, w, 1), piece(r, w, 1)),
                _ => shorter(r, &long, false, 40),
            };
            match r.below(4) {
                0 => Text::Words(s),
                1 => Text::Phrase(s),
                2 => Text::Prefix(s),
                _ => Text::Contains(s),
            }
        }
        _ => {
            let s = (*r.pick(&["straße", "STRASSE", "ß", "İstanbul", "i", "\u{212A}elvin", "k", "σοφος", "ΣΟΦΟΣ", "σοφοσ", "é", "e\u{301}t", "naïve", "ünal", "日本語", "本", "東京", "ภาษาไทย", "ษา", "า", "한국어", "국", "日本語 東京都", "ภาษาไทย 한국어"])).to_string();
            match r.below(4) {
                0 => Text::Words(s),
                1 => Text::Phrase(s),
                2 => Text::Prefix(s),
                _ => Text::Contains(s),
            }
        }
    };
    (t, kind)
}
/// A time near the times of the rows: the borders that cut a frame are the hard ones.
fn a_time(r: &mut Rng, w: &World) -> i64 {
    let p = r.below(w.rows.len());
    let t = w.rows[p][r.below(w.rows[p].len())].at;
    match r.below(8) {
        0 => t - 1_000_000_000,
        1 => t + 1_000_000_000,
        _ => t + r.below(4) as i64 - 1,
    }
}
const SHAPES: [&str; 10] = ["text", "text and time", "text and kind", "not text", "or", "two texts", "text and not text", "tree", "time alone under or", "not of or"];
/// A filter, its shape, and the kinds of its texts.
fn a_filter(r: &mut Rng, w: &World) -> (Filter, usize, Vec<usize>) {
    let mut kinds = vec![];
    let mut t = |r: &mut Rng| {
        let (t, k) = a_text(r, w);
        kinds.push(k);
        Some(t)
    };
    let range = |r: &mut Rng| match r.below(4) {
        0 => (Some(a_time(r, w)), None),
        1 => (None, Some(a_time(r, w))),
        _ => {
            let (a, b) = (a_time(r, w), a_time(r, w));
            if r.one_in(6) { (Some(a.max(b)), Some(a.min(b))) } else { (Some(a.min(b)), Some(a.max(b) + 1)) }
        }
    };
    let shape = r.below(SHAPES.len());
    let f = match shape {
        0 => Filter { text: t(r), ..Default::default() },
        1 => {
            let (from, to) = range(r);
            Filter { text: t(r), from, to, ..Default::default() }
        }
        2 => Filter { text: t(r), kind: Some(KINDS[r.below(3)].into()), ..Default::default() },
        3 => {
            let (from, to) = if r.one_in(2) { range(r) } else { (None, None) };
            Filter { not: Some(Box::new(Filter { text: t(r), ..Default::default() })), from, to, ..Default::default() }
        }
        4 => {
            let n = r.below(4);
            let mut l: Vec<Filter> = (0..n).map(|_| Filter { text: t(r), ..Default::default() }).collect();
            if r.one_in(3) {
                l.push(Filter { kind: Some(KINDS[r.below(3)].into()), ..Default::default() })
            }
            Filter { or: Some(l), ..Default::default() }
        }
        5 => match r.below(2) {
            0 => Filter { and: vec![Filter { text: t(r), ..Default::default() }, Filter { text: t(r), ..Default::default() }], ..Default::default() },
            _ => Filter { text: t(r), and: vec![Filter { text: t(r), ..Default::default() }], ..Default::default() },
        },
        6 => Filter { text: t(r), not: Some(Box::new(Filter { text: t(r), ..Default::default() })), ..Default::default() },
        7 => {
            fn tree(r: &mut Rng, w: &World, depth: usize, t: &mut dyn FnMut(&mut Rng) -> Option<Text>) -> Filter {
                let mut f = Filter::default();
                if r.below(3) < 2 || depth == 0 {
                    f.text = t(r)
                }
                if r.one_in(4) {
                    f.kind = Some(KINDS[r.below(3)].into())
                }
                if r.one_in(4) {
                    f.from = Some(a_time(r, w))
                }
                if r.one_in(4) {
                    f.to = Some(a_time(r, w))
                }
                if depth > 0 {
                    if r.one_in(3) {
                        f.and = (0..1 + r.below(2)).map(|_| tree(r, w, depth - 1, t)).collect()
                    }
                    if r.one_in(3) {
                        f.or = Some((0..r.below(3)).map(|_| tree(r, w, depth - 1, t)).collect())
                    }
                    if r.one_in(3) {
                        f.not = Some(Box::new(tree(r, w, depth - 1, t)))
                    }
                }
                f
            }
            tree(r, w, 2, &mut t)
        }
        8 => {
            let (from, to) = range(r);
            Filter { or: Some(vec![Filter { from, to, ..Default::default() }, Filter { text: t(r), ..Default::default() }]), ..Default::default() }
        }
        _ => {
            let (from, to) = range(r);
            let inner = Filter { or: Some(vec![Filter { text: t(r), ..Default::default() }, Filter { text: t(r), from, to, ..Default::default() }]), ..Default::default() };
            Filter { not: Some(Box::new(inner)), kind: r.one_in(2).then(|| KINDS[r.below(3)].to_string()), ..Default::default() }
        }
    };
    (f, shape, kinds)
}

/// Which refusal a message is.
fn refusal(m: &str) -> &'static str {
    ["positions", "too long to index", "no searchable words"].into_iter().find(|k| m.contains(k)).unwrap_or("another")
}

/// What a run of questions saw: the test fails when a kind was not tried, or never had a row.
#[derive(Default)]
struct Seen {
    questions: u64,
    refused: u64,
    empty: u64,
    /// by kind of text: questions, and those with a row
    texts: BTreeMap<&'static str, [u64; 2]>,
    shapes: BTreeMap<&'static str, [u64; 2]>,
    work: Work,
    rows: u64,
    no_room: u64,
    read_again: u64,
}

/// One question on a world, every way: the control, each pack alone, the count on one thread, the count with the
/// packs in another order on several threads, and the count with no room for a set.
fn ask(r: &mut Rng, w: &World, a: &mut tantivy::tokenizer::TextAnalyzer, seen: &mut Seen) {
    let (f, shape, kinds) = a_filter(r, w);
    seen.questions += 1;
    let order: Vec<usize> = (0..w.packs.len()).collect();
    let view = View { w, order: &order };
    let q = match (Question::new(&f), ready(a, &f)) {
        (Err(search::Error::Query(m)), Err(why)) => {
            assert_eq!(refusal(&m), why, "{f:?}: refused for another reason: {m}");
            seen.refused += 1;
            return;
        }
        (Ok(q), Ok(c)) => (q, c),
        (Ok(_), Err(why)) => panic!("{f:?}: the control refuses it ({why}), the search does not"),
        (Err(e), _) => panic!("{f:?}: only the search refuses it: {e}"),
    };
    let (q, c) = q;
    let want = w.control(&c);
    let total: u64 = want.iter().map(|l| l.len() as u64).sum();
    // Each pack alone, row by row: steps 2 to 4, and the work that step 3 names before a frame is read.
    let limits = Limits { threads: 1, ..Default::default() };
    for (p, pack) in w.packs.iter().enumerate() {
        let mut work = Work::default();
        let got = match q.lists(pack, p, &view, &limits, &mut work).unwrap_or_else(|e| panic!("{f:?}: pack {p}: {e}")) {
            None => vec![],
            Some(asked) => {
                let mut sure = asked.sure.clone();
                sure.and(&asked.may);
                assert!(sure.empty(), "{f:?}: pack {p}: a row is sure and to look at");
                let (mut got, named) = (asked.sure.iter(0, pack.rows()).collect::<Vec<usize>>(), asked.work(pack));
                for frame in asked.frames(pack) {
                    got.extend(q.look(pack, &asked, frame, &mut work).unwrap_or_else(|e| panic!("{f:?}: pack {p}: {e}")).iter().map(|x| *x as usize));
                }
                assert_eq!(work.plain, named, "{f:?}: pack {p}: the work that is named before a frame opens is the work");
                got.sort_unstable();
                got
            }
        };
        assert_eq!(got, want[p], "{f:?}: the rows of pack {p} (the control is the second)");
    }
    let (n, work) = q.count(&w.all(), &view, &limits).unwrap_or_else(|e| panic!("{f:?}: {e}"));
    assert_eq!(n, total, "{f:?}: the count");
    // Another order of the packs, on several threads: the same count and the same work.
    let mut other = order.clone();
    for i in (1..other.len()).rev() {
        other.swap(i, r.below(i + 1));
    }
    let packs: Vec<&Pack> = other.iter().map(|p| &w.packs[*p]).collect();
    let threads = 2 + r.below(7);
    let (n2, work2) = q.count(&packs, &View { w, order: &other }, &Limits { threads, ..Default::default() }).unwrap_or_else(|e| panic!("{f:?}: {e}"));
    assert_eq!((n2, work2), (n, work), "{f:?}: the packs in the order {other:?} on {threads} threads");
    // No room for a set of rows, or for a kept state of the matchers: more text is read, the same count.
    if r.one_in(3) {
        let sets = [0, 1 + r.below(64), r.below(1200)][r.below(3)];
        let states = [0, r.below(400), r.below(6000), MAX_STATES][r.below(4)];
        let (n3, work3) = q.count(&w.all(), &view, &Limits { threads: 3, sets, states }).unwrap_or_else(|e| panic!("{f:?}: {e}"));
        assert_eq!(n3, total, "{f:?}: the count with room for {sets} bytes of sets and {states} bytes of states");
        seen.no_room += work3.no_room;
        seen.read_again += work3.read_again;
    }
    seen.rows += n;
    seen.empty += (n == 0) as u64;
    let w0 = seen.work;
    seen.work = Work {
        left_out: w0.left_out + work.left_out,
        pages: w0.pages + work.pages,
        no_room: w0.no_room + work.no_room,
        block_bytes: w0.block_bytes + work.block_bytes,
        sure: w0.sure + work.sure,
        frames: w0.frames + work.frames,
        plain: w0.plain + work.plain,
        looked: w0.looked + work.looked,
        text_bytes: w0.text_bytes + work.text_bytes,
        read_again: w0.read_again + work.read_again,
    };
    let e = seen.shapes.entry(SHAPES[shape]).or_default();
    (e[0], e[1]) = (e[0] + 1, e[1] + (n > 0) as u64);
    for k in kinds {
        let e = seen.texts.entry(KINDS_OF_TEXT[k]).or_default();
        (e[0], e[1]) = (e[0] + 1, e[1] + (n > 0) as u64);
    }
}

fn seeds(default: std::ops::Range<u64>) -> std::ops::Range<u64> {
    match std::env::var("PACK_SEARCH_SEEDS") {
        Ok(s) => {
            let (a, b) = s.split_once("..").expect("PACK_SEARCH_SEEDS=a..b");
            a.parse().unwrap()..b.parse().unwrap()
        }
        Err(_) => default,
    }
}
/// The worlds of the random test: 1 pack and 17 packs, and some between; no dead row, some, whole traces and a
/// whole pack; all rows in one hour, or packs far apart in time.
fn make(seed: u64) -> Make {
    Make { seed, packs: [1, 17, 3, 17, 1, 6][seed as usize % 6], dead: [0, 1, 2, 2, 1, 0, 1][seed as usize % 7], spread: [1, 3, 100_000][seed as usize % 3] }
}
const PER_WORLD: usize = 220;

#[test]
fn random_questions_have_the_count_of_the_control() {
    let (mut seen, mut a) = (Seen::default(), magpiedb::internals::analyzer());
    let (mut worlds, mut rows, mut dead, mut starts) = (0, 0u64, 0u64, 0);
    for seed in seeds(0..12) {
        let w = world(&make(seed));
        worlds += 1;
        rows += w.rows.iter().map(|l| l.len() as u64).sum::<u64>();
        dead += w.dead.iter().flatten().map(Bits::count).sum::<u64>();
        let r = &mut Rng(seed.wrapping_mul(977) + 5);
        for _ in 0..PER_WORLD {
            ask(r, &w, &mut a, &mut seen);
        }
        starts += w.starts.load(Relaxed);
    }
    println!("worlds {worlds}, rows {rows}, of them dead {dead}");
    println!("questions {}, refused by both {}, answered {}, of them with no row {}, rows counted {}", seen.questions, seen.refused, seen.questions - seen.refused, seen.empty, seen.rows);
    println!("kinds of text (questions, with a row): {:?}", seen.texts);
    println!("shapes (questions, with a row): {:?}", seen.shapes);
    println!("work of the counts on one thread: {:?}", seen.work);
    println!("in the runs with a small bound: sets with no room {}, rows that read their start again {}; times of rows asked: {starts}", seen.no_room, seen.read_again);
    if std::env::var("PACK_SEARCH_SEEDS").is_err() {
        assert!(seen.questions >= 2000, "2,000 questions or more");
        for k in KINDS_OF_TEXT {
            let e = seen.texts.get(k).copied().unwrap_or_default();
            assert!(e[0] >= 50 && (e[1] > 0 || k == "not there"), "the kind of text {k:?} was asked {} times, {} with a row", e[0], e[1]);
        }
        for k in SHAPES {
            let e = seen.shapes.get(k).copied().unwrap_or_default();
            assert!(e[0] >= 50 && e[1] > 0, "the shape {k:?} was asked {} times, {} with a row", e[0], e[1]);
        }
        let w = &seen.work;
        assert!(seen.refused > 0 && seen.empty > 100 && dead > 0, "refusals, empty results and dead rows are tried");
        assert!(w.left_out > 0 && w.sure > 0 && w.frames > 0 && w.block_bytes > 0 && seen.no_room > 0 && seen.read_again > 0 && starts > 0, "every way of the search is taken: {w:?}");
    }
}

// ---- the real engine ----

/// The same texts in a small store with no pack: the count of the engine is the count of the search inside packs.
#[test]
fn the_counts_are_the_counts_of_the_engine() {
    use magpiedb::{Durability, Options, Span, Store};
    let (mut asked, mut refused, mut with_rows) = (0, 0, 0);
    for seed in [101u64, 102, 103] {
        let w = world(&Make { seed, packs: [1, 3, 5][seed as usize % 3], dead: 0, spread: 3 });
        let dir = Folder::new("engine");
        let st = Store::open(&dir.0, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).expect("a store");
        let mut spans = vec![];
        for (p, rows) in w.rows.iter().enumerate() {
            for (i, x) in rows.iter().enumerate() {
                let run = w.packs[p].run_of(i).unwrap();
                let mut s = Span::new(format!("t{p}-{run}"), format!("s{p}-{i}"), x.kind, x.at);
                (s.input, s.output) = (x.input.clone(), x.output.clone());
                spans.push(s);
            }
        }
        st.write(spans).expect("the spans are written");
        st.commit().expect("a commit");
        let order: Vec<usize> = (0..w.packs.len()).collect();
        let r = &mut Rng(seed);
        for _ in 0..150 {
            let (f, _, _) = a_filter(r, &w);
            asked += 1;
            match (Question::new(&f), st.count(&f)) {
                (Ok(q), Ok(n)) => {
                    let (got, _) = q.count(&w.all(), &View { w: &w, order: &order }, &Limits::default()).unwrap_or_else(|e| panic!("{f:?}: {e}"));
                    assert_eq!(got, n, "{f:?}: the packs say {got}, the engine {n}");
                    with_rows += (n > 0) as u64;
                }
                (Err(search::Error::Query(m)), Err(magpiedb::Error::InvalidQuery(e))) => {
                    assert_eq!(m, e, "{f:?}: the words of the refusal");
                    refused += 1;
                }
                (a, b) => panic!("{f:?}: the search {:?}, the engine {:?}", a.map(|_| ()).map_err(|e| e.to_string()), b.map_err(|e| e.to_string())),
            }
        }
    }
    println!("questions {asked}, refused by both with the same words {refused}, with a row {with_rows}");
    assert!(refused > 0 && with_rows > 100);
}

// ---- single rules ----

fn words(s: &str) -> Filter {
    Filter { text: Some(Text::Words(s.into())), ..Default::default() }
}
fn alone(w: &World) -> View<'_> {
    const ORDER: [usize; 32] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31];
    View { w, order: &ORDER[..w.packs.len()] }
}

/// A time range that no row is in: every pack is left out, and no page and no frame is read.
#[test]
fn a_pack_with_no_row_inside_costs_no_read() {
    let w = world(&Make { seed: 7, packs: 17, dead: 1, spread: 100_000 });
    let q = Question::new(&Filter { from: Some(0), to: Some(1000), ..words("the") }).unwrap();
    let (n, work) = q.count(&w.all(), &alone(&w), &Limits::default()).unwrap();
    assert_eq!((n, work), (0, Work { left_out: 17, ..Default::default() }));
    // And a range that holds the rows of some packs: the others are left out.
    let mid = w.rows[8][0].at;
    let q = Question::new(&Filter { from: Some(mid - 150_000), to: Some(mid + 150_000), ..words("the") }).unwrap();
    let (_, work) = q.count(&w.all(), &alone(&w), &Limits::default()).unwrap();
    assert!(work.left_out >= 10 && work.left_out < 17 && work.pages > 0, "{work:?}");
    // A pack with only dead rows is left out too.
    let w = world(&Make { seed: 8, packs: 3, dead: 2, spread: 1 });
    let q = Question::new(&words("the")).unwrap();
    let mut work = Work::default();
    assert!(q.lists(&w.packs[2], 2, &alone(&w), &Limits::default(), &mut work).unwrap().is_none());
    assert_eq!(work, Work { left_out: 1, ..Default::default() });
}

/// One whole word, and one piece of a word, are answered by list 1 alone: no frame opens.
#[test]
fn one_word_opens_no_frame() {
    let w = world(&Make { seed: 9, packs: 3, dead: 1, spread: 1 });
    for t in [Text::Words("refund".into()), Text::Contains("efun".into()), Text::Prefix("ref".into()), Text::Words("refund the error".into())] {
        let q = Question::new(&Filter { text: Some(t.clone()), ..Default::default() }).unwrap();
        let (n, work) = q.count(&w.all(), &alone(&w), &Limits::default()).unwrap();
        assert!(n > 0 && work.frames == 0 && work.looked == 0 && work.sure == n, "{t:?}: {n} rows, {work:?}");
    }
}

/// A pack that cannot be read is an error of the call, also under `not`, and never a smaller count (rule 5).
#[test]
fn a_damaged_pack_is_an_error_also_under_not() {
    let w = world(&Make { seed: 11, packs: 2, dead: 0, spread: 1 });
    // One changed byte in every frame of pack 1, and in every page of its list 1.
    let good = &w.packs[1];
    let mut frames = w.files[1].clone();
    good.frames().iter().for_each(|f| frames[f.at as usize + f.len as usize / 2] ^= 0x10);
    let frames = Pack::open(Box::new(frames), 1, 1).expect("the frames are read later");
    let names = good.footer().part(WORD_NAMES).unwrap();
    let mut pages = w.files[1].clone();
    (names.at..names.at + names.len).step_by(7).for_each(|i| pages[i as usize] ^= 0x10);
    let pages = Pack::open(Box::new(pages), 1, 1).expect("the pages are read later");
    let r = &mut Rng(11);
    let (mut looked, mut errors, mut same) = (0, 0, 0);
    for i in 0..300 {
        let k = 2 + r.below(3);
        let text = Text::Phrase(piece(r, &w, k));
        let f = if i % 2 == 0 { Filter { text: Some(text), ..Default::default() } } else { Filter { not: Some(Box::new(Filter { text: Some(text), ..Default::default() })), ..Default::default() } };
        let Ok(q) = Question::new(&f) else { continue };
        let limits = Limits { threads: 2, sets: 0, ..Default::default() };
        let (n, work) = q.count(&[&w.packs[0], good], &alone(&w), &limits).unwrap();
        let mut alone_work = Work::default();
        q.rows_of(good, 1, &alone(&w), &limits, &mut alone_work).unwrap();
        match q.count(&[&w.packs[0], &frames], &alone(&w), &limits) {
            Err(search::Error::Pack(Fault::Wrong(_))) => {
                assert!(alone_work.frames > 0, "{f:?}: an error and no frame of the pack was needed");
                errors += 1;
            }
            Ok(got) => {
                assert!(alone_work.frames == 0 && got == (n, work), "{f:?}: a damaged frame was needed, and the call gave {got:?}");
                same += 1;
            }
            Err(e) => panic!("{f:?}: {e}"),
        }
        looked += (alone_work.frames > 0) as u64;
        if alone_work.pages > 0 {
            assert!(matches!(q.count(&[&w.packs[0], &pages], &alone(&w), &limits), Err(search::Error::Pack(Fault::Wrong(_)))), "{f:?}: a damaged page was read with no error");
        }
    }
    assert!(errors > 50 && same > 0 && looked == errors, "{errors} errors, {same} answers with no frame");
}

/// A set of the caller that does not fit the pack is refused, not read past its end.
#[test]
fn a_set_of_another_size_is_refused() {
    struct Small;
    impl Rows for Small {
        fn dead(&self, _: usize) -> Option<&Bits> {
            static B: Bits = Bits(vec![]);
            Some(&B)
        }
        fn start(&self, _: usize, _: usize) -> Res<i64> {
            Ok(0)
        }
        fn fact(&self, _: usize, _: &Filter, _: &Bits) -> Res<Bits> {
            Ok(Bits::new(1))
        }
    }
    let w = (12..).map(|seed| world(&Make { seed, packs: 1, dead: 0, spread: 1 })).find(|w| w.packs[0].rows() > 64).unwrap();
    let q = Question::new(&words("the")).unwrap();
    assert!(matches!(q.count(&w.all(), &Small, &Limits::default()), Err(search::Error::Pack(Fault::Wrong(_)))));
}

/// The limit of the format, a word of 1,023 bytes: the tokenizer never gives one, so the file is of the second
/// writer (`writer.py cases`). The lists answer for it; a question cannot name it whole.
#[test]
fn a_word_of_1023_bytes_is_found_by_its_start_and_its_middle() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/packs/cases/65-limit-the-bytes-of-a-word.pack");
    let bytes = std::fs::read(path).expect("the case file");
    let foot = Footer::read(bytes.len() as u64, |at, n| Ok(bytes[at as usize..at as usize + n].to_vec())).expect("its footer");
    let pack = Pack::open(Box::new(bytes), foot.id, foot.generation).expect("the file opens");
    struct All;
    impl Rows for All {
        fn dead(&self, _: usize) -> Option<&Bits> {
            None
        }
        fn start(&self, _: usize, _: usize) -> Res<i64> {
            Ok(0)
        }
        fn fact(&self, _: usize, _: &Filter, _: &Bits) -> Res<Bits> {
            unreachable!()
        }
    }
    let mut long = false;
    pack.all_lists(|w, _, _| long |= w.len() == 1023, |_, _, _, _, _| ()).unwrap();
    assert!(long, "the file has a word of 1,023 bytes");
    let count = |t: Text| Question::new(&Filter { text: Some(t), ..Default::default() }).map(|q| q.count(&[&pack], &All, &Limits::default()).unwrap());
    let (n, work) = count(Text::Prefix("a".repeat(200))).unwrap();
    assert!(n == 1 && work.frames == 0, "{n} rows, {work:?}");
    assert_eq!(count(Text::Contains("a".repeat(255))).unwrap().0, 1);
    assert_eq!(count(Text::Contains("b".repeat(20))).unwrap().0, 0);
    // The whole word is no word of a question: the tokenizer leaves it out.
    assert!(matches!(count(Text::Words("a".repeat(1023))), Err(search::Error::Query(m)) if m.contains("no searchable words")));
}

/// The examples that all packages share: every filter of a span with a text is read, or refused as the engine does.
#[test]
fn the_shared_query_examples_are_read() {
    let all: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/query-examples.json")).unwrap()).unwrap();
    fn filters(v: &serde_json::Value, out: &mut Vec<Filter>) {
        match v {
            serde_json::Value::Object(m) => {
                for (k, x) in m {
                    if k == "filter" {
                        if let Ok(f) = serde_json::from_value::<Filter>(x.clone()) {
                            out.push(f)
                        }
                    }
                    filters(x, out)
                }
            }
            serde_json::Value::Array(l) => l.iter().for_each(|x| filters(x, out)),
            _ => {}
        }
    }
    let mut l = vec![];
    filters(&all, &mut l);
    let with_text: Vec<&Filter> = l.iter().filter(|f| serde_json::to_string(f).unwrap().contains("\"text\":{")).collect();
    assert!(with_text.len() >= 5, "{} filters with a text", with_text.len());
    for f in with_text {
        assert!(Question::new(f).is_ok_and(|q| q.has_text()), "{f:?}");
    }
}

/// The normal packs of the second writer (`pack-trial/writer.py`, made from the format page alone): files that the
/// writer of the engine did not make, one with longer lists of a kind that is left out, one with no longer list,
/// one with no start text and no block. The control scans the texts that the reader gives of the file itself.
#[test]
fn the_packs_of_the_second_writer_have_the_count_of_their_texts() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/packs");
    let normal: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("normal.json")).unwrap()).unwrap();
    let (mut a, mut files, mut asked, mut with_rows, mut left_out) = (magpiedb::internals::analyzer(), 0, 0, 0, 0);
    for n in normal.as_array().unwrap() {
        let name = n["file"].as_str().unwrap();
        // Its lists are right only for ASCII text (`pack-join.md`, part 2, G): the check before a publish refuses it.
        if name == "utf8.pack" {
            continue;
        }
        let bytes = std::fs::read(dir.join("normal").join(name)).unwrap();
        let foot = Footer::read(bytes.len() as u64, |at, n| Ok(bytes[at as usize..at as usize + n].to_vec())).expect("a footer");
        let pack = Pack::open(Box::new(bytes.clone()), foot.id, foot.generation).unwrap_or_else(|e| panic!("{name}: {e}"));
        let (mut rows, mut input) = (vec![], vec![]);
        for i in 0..pack.frames().len() {
            let u = pack.frame(i).unwrap();
            for row in u.rows() {
                input.clear();
                u.input(row, &mut input);
                rows.push(Row { input: String::from_utf8(input.clone()).unwrap(), output: String::from_utf8(u.output(row).unwrap().to_vec()).unwrap(), at: 0, kind: KINDS[0] });
            }
        }
        left_out += pack.lists_left_out() as u64;
        let docs = rows.iter().map(|x| [doc(&mut a, &x.input), doc(&mut a, &x.output)]).collect();
        let w = World { packs: vec![pack], files: vec![bytes], rows: vec![rows], docs: vec![docs], dead: vec![None], starts: AtomicU64::new(0) };
        files += 1;
        let r = &mut Rng(files);
        for i in 0..150 {
            let t = |r: &mut Rng| Filter { text: Some(a_text(r, &w).0), ..Default::default() };
            let f = match i % 4 {
                0 => t(r),
                1 => Filter { not: Some(Box::new(t(r))), ..Default::default() },
                2 => Filter { and: vec![t(r), t(r)], ..Default::default() },
                _ => Filter { or: Some(vec![t(r), t(r)]), ..Default::default() },
            };
            let (Ok(q), Ok(c)) = (Question::new(&f), ready(&mut a, &f)) else { continue };
            let want = w.control(&c)[0].len() as u64;
            let (n, _) = q.count(&w.all(), &alone(&w), &Limits { threads: 1, sets: if i % 3 == 0 { 0 } else { MAX_SETS }, states: if i % 2 == 0 { 0 } else { MAX_STATES } }).unwrap_or_else(|e| panic!("{name}: {f:?}: {e}"));
            assert_eq!(n, want, "{name}: {f:?}");
            asked += 1;
            with_rows += (n > 0) as u64;
        }
    }
    println!("files {files}, questions {asked}, with a row {with_rows}, files with lists left out {left_out}");
    assert!(files == 8 && asked > 800 && with_rows > 300 && left_out == 1);
}
