//! Review of the search inside packs. The control is the ENGINE: the same live texts in a real store with no pack,
//! asked with `Store::count`. No line of the builder's tests is used.
//!
//! Run: cp review/tests/review_pack_search.rs crates/core/tests/ &&
//!      cargo test --release -p magpiedb --test review_pack_search -- --nocapture
//! More worlds: REVIEW_SEEDS=0..200. More questions for each: REVIEW_ASK=400.
use magpiedb::internals::pack::format::*;
use magpiedb::internals::pack::read::Pack;
use magpiedb::internals::pack::search::{Error as SErr, Limits, Question, Rows, Work};
use magpiedb::internals::pack::write::{Shape, Writer, SHAPE};
use magpiedb::{Durability, Filter, Options, Span, Store, Text};
use std::collections::BTreeMap;
use std::path::PathBuf;

struct R(u64);
impl R {
    fn n(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 7
    }
    fn b(&mut self, n: usize) -> usize {
        (self.n() % n.max(1) as u64) as usize
    }
    fn p<'a, T: ?Sized>(&mut self, l: &[&'a T]) -> &'a T {
        l[self.b(l.len())]
    }
    fn yes(&mut self, one_in: usize) -> bool {
        self.b(one_in) == 0
    }
}

struct Tmp(PathBuf);
impl Tmp {
    fn new() -> Tmp {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!("review-pack-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---- texts with a real structure ----
const NAMES: [&str; 24] = ["user", "order", "refund", "get_order", "getUser", "parse", "Token", "token", "tokens", "main", "io", "read", "Reader", "index", "err", "errno", "status", "cache", "e2e", "v1", "x", "nul", "table", "nTable"];
const ODD: [&str; 26] = ["İstanbul", "istanbul", "i̇stanbul", "ISTANBUL", "Straße", "ΣΟΦΟΣ", "\u{212A}g", "日本語の文章", "東京都に行く", "ภาษาไทยง่าย", "한국어문장", "မြန်မာ", "नमस्ते", "e\u{301}cole", "École", "🙂🙂", "a\u{200D}b", "İ", "ß", "ﬁn", "日a本", "กa", "a日", "\u{301}x", "Ⱥx", "１２"];

fn code(r: &mut R, n: usize) -> String {
    let mut s = String::new();
    for _ in 0..n {
        let (a, b, c) = (r.p(&NAMES), r.p(&NAMES), r.p(&NAMES));
        s += &match r.b(6) {
            0 => format!("    let {a} = {b}::{c}({a}, \"{b}\")?;\n"),
            1 => format!("def {a}_{b}(self, {c}=None):\n\treturn self.{a}.{b}[{}]\n", r.b(50)),
            2 => format!("// {a} the {b} of the {c}, the the {a}\n"),
            3 => format!("if ({a} != {b} && {c} > {}) {{ throw new {b}Error('{a}\\n{c}'); }}\n", r.b(9)),
            4 => format!("{a}.{b}.{c}-{a}/{b}@{}.{}.{}\n", r.b(3), r.b(3), r.b(9)),
            _ => "}\n\n".into(),
        };
    }
    s
}
fn trace_of_stack(r: &mut R, n: usize) -> String {
    let mut s = String::from("Traceback (most recent call last):\n");
    for _ in 0..n {
        s += &format!("  File \"/usr/lib/python3/{}/{}.py\", line {}, in {}\n    raise {}Error\n", r.p(&NAMES), r.p(&NAMES), r.b(30), r.p(&NAMES), r.p(&NAMES));
    }
    s
}
/// JSON where texts stand with their escapes: words right after `\n`, `\t`, `\u00e9`, `\"`, `\\`.
fn json(r: &mut R, n: usize) -> String {
    let mut s = String::from("{\"messages\":[");
    for _ in 0..n {
        let inner = if r.yes(3) { trace_of_stack(r, 1) } else if r.yes(2) { code(r, 1) } else { prose(r, 8) };
        let mut v = serde_json::to_string(&inner).unwrap();
        if r.yes(4) {
            v = serde_json::to_string(&v).unwrap(); // JSON in JSON
        }
        s += &format!("{{\"role\":\"{}\",\"content\":{v}}},", r.p(&["user", "assistant", "tool"]));
    }
    s + "]}"
}
fn prose(r: &mut R, n: usize) -> String {
    let mut s = String::new();
    for _ in 0..n {
        s += match r.b(12) {
            0 => r.p(&ODD),
            1..=5 => r.p(&["the", "of", "a", "to", "and", "is"]),
            _ => r.p(&NAMES),
        };
        s += match r.b(20) {
            0 => ", ",
            1 => ".\n",
            2 => "\\u00e9",
            3 => "\\n",
            4 => "",
            5 => "\\",
            6 => "\u{3000}",
            7 => "-",
            _ => " ",
        };
        if r.yes(150) {
            s += &long(r);
            s += " ";
        }
    }
    s
}
fn long(r: &mut R) -> String {
    let n = [254, 255, 256, 257, 300, 1023][r.b(6)];
    if r.yes(4) { "\u{23A}".repeat([126, 127, 128][r.b(3)]) } else { "ab".chars().cycle().take(n).collect() }
}
fn any_text(r: &mut R) -> String {
    let n = 1 + r.b(6);
    match r.b(7) {
        0 => String::new(),
        1 => code(r, n),
        2 => trace_of_stack(r, n),
        3 | 4 => json(r, n),
        _ => prose(r, n * 6),
    }
}

#[derive(Clone)]
struct Src {
    input: String,
    output: String,
    at: i64,
    kind: &'static str,
    dead: bool,
}
struct World {
    packs: Vec<Pack>,
    rows: Vec<Vec<Src>>,
    dead: Vec<Bits>,
    store: Store,
    _dirs: [Tmp; 2],
}
struct See<'a>(&'a World, &'a [usize]);
impl Rows for See<'_> {
    fn dead(&self, p: usize) -> Option<&Bits> {
        Some(&self.0.dead[self.1[p]])
    }
    fn start(&self, p: usize, row: usize) -> Res<i64> {
        Ok(self.0.rows[self.1[p]][row].at)
    }
    fn fact(&self, p: usize, f: &Filter) -> Res<Bits> {
        let rows = &self.0.rows[self.1[p]];
        let mut b = Bits::new(rows.len());
        for (i, x) in rows.iter().enumerate() {
            // A dead row says "yes" to every fact: the page says its bit means nothing.
            if x.dead || Some(x.kind) == f.kind.as_deref() {
                b.set(i)
            }
        }
        Ok(b)
    }
}

/// `big`: 4 packs of 150 to 250 traces each, with the choices of the writer (`SHAPE`: 64 KiB frames, lists 2 to 8).
fn world(seed: u64, big: bool) -> World {
    let r = &mut R(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let npacks = if big { 4 } else { [1, 17, 2, 5, 17, 9][seed as usize % 6] };
    let far = [1i64, 50, 1_000_000][r.b(3)];
    let system = if r.yes(4) { String::new() } else { let n = 5 + r.b(60); prose(r, n) + "\n" + &code(r, 4) };
    let (dirs, mut n) = ([Tmp::new(), Tmp::new()], 0i64);
    let (mut packs, mut rows, mut dead, mut spans) = (vec![], vec![], vec![], vec![]);
    for p in 0..npacks {
        let shape = Shape {
            frame: [1, 700, 4000, 64 << 10][r.b(4)],
            start_text: [0, 500, 1 << 20][r.b(3)],
            page: [1, 60, 900, 32 << 10][r.b(4)],
            every: 1 + r.b(9),
            depth: 1 + r.b(16),
            blocks: [0, 300, 5000, SHAPE.blocks][r.b(4)],
            cut: [1, 3000, SHAPE.cut][r.b(3)],
            level: 1,
            chunk: 1 << 20,
        };
        let shape = if big { Shape { level: 1, ..SHAPE } } else { shape };
        let mut w = Writer::new(&dirs[0].0, shape).unwrap();
        let mut mine: Vec<Option<Src>> = vec![];
        // One word that only this pack has, and it is common there.
        let own = format!("only{p}");
        for _ in 0..if big { 150 + r.b(100) } else { 1 + r.b(8) } {
            n += 1;
            let start = 1_700_000_000_000 + n * far;
            let mut chat = if r.yes(3) { String::new() } else { system.clone() };
            let (mut l, turns, forget) = (vec![], 1 + r.b(12), r.yes(3));
            for t in 0..turns {
                chat += &any_text(r);
                if r.yes(2) {
                    chat += &format!(" {own} ");
                }
                if forget && chat.len() > 200 {
                    // The chat is cut in the middle, at any character.
                    let mut k = 100 + r.b(chat.len() - 100);
                    while !chat.is_char_boundary(k) {
                        k -= 1
                    }
                    chat.truncate(k);
                }
                let output = any_text(r);
                let x = Src { input: if r.yes(15) { String::new() } else { chat.clone() }, output, at: start + (t / 2) as i64, kind: r.p(&["llm", "tool"]), dead: r.yes(7) };
                l.push(x.clone());
                if r.yes(8) {
                    l.push(x)
                }
            }
            for x in &l {
                assert!(w.row(&x.input, &x.output, x.at).unwrap().is_none());
            }
            for (k, x) in w.end_trace().unwrap().iter().zip(l) {
                let k = *k as usize;
                if mine.len() <= k {
                    mine.resize(k + 1, None)
                }
                mine[k] = Some(x);
            }
        }
        let path = dirs[0].0.join(format!("{p}.pack"));
        w.finish(&path, p as u64, 1).unwrap();
        let pack = Pack::open(Box::new(std::fs::File::open(&path).unwrap()), p as u64, 1).unwrap();
        let mine: Vec<Src> = mine.into_iter().map(Option::unwrap).collect();
        assert_eq!(mine.len(), pack.rows());
        let mut d = Bits::new(pack.rows());
        for (i, x) in mine.iter().enumerate() {
            if x.dead {
                d.set(i);
                continue;
            }
            let mut s = Span::new(format!("t{p}-{}", i / 5), format!("s{p}-{i}"), x.kind, x.at);
            (s.input, s.output) = (x.input.clone(), x.output.clone());
            spans.push(s);
        }
        packs.push(pack);
        rows.push(mine);
        dead.push(d);
    }
    let store = Store::open(&dirs[1].0, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    store.write(spans).unwrap();
    store.commit().unwrap();
    World { packs, rows, dead, store, _dirs: dirs }
}

/// A raw piece of a source text: from any character to any character.
fn raw(r: &mut R, w: &World, most: usize) -> String {
    for _ in 0..30 {
        let l = &w.rows[r.b(w.rows.len())];
        let x = &l[r.b(l.len())];
        let t = if r.yes(2) { &x.input } else { &x.output };
        if t.is_empty() {
            continue;
        }
        let (mut a, n) = (r.b(t.len()), 1 + r.b(most));
        while !t.is_char_boundary(a) {
            a -= 1
        }
        if r.yes(2) {
            // From the start of a word.
            a = t[..a].rfind(|c: char| !c.is_alphanumeric()).map_or(0, |i| i + t[i..].chars().next().unwrap().len_utf8());
        }
        let mut b = (a + n).min(t.len());
        while !t.is_char_boundary(b) {
            b += 1
        }
        return t[a..b].into();
    }
    "the".into()
}
const KINDS: [&str; 14] = ["raw phrase", "raw contains", "raw prefix", "raw words", "one letter", "repeated word", "over the positions", "near the positions", "odd script", "case", "long word", "own word", "empty", "words apart"];
fn text(r: &mut R, w: &World, seen: &mut Vec<usize>) -> Text {
    let k = [0, 0, 0, 1, 1, 1, 2, 2, 3, 3, 4, 5, 6, 7, 8, 8, 9, 10, 11, 12, 13][r.b(21)];
    // A phrase near the limit takes seconds here (the report says why): one in 40 of them is asked.
    let k = if k == 7 && !r.yes(40) { 5 } else { k };
    seen.push(k);
    let any = |r: &mut R, s: String| match r.b(4) {
        0 => Text::Words(s),
        1 => Text::Phrase(s),
        2 => Text::Prefix(s),
        _ => Text::Contains(s),
    };
    let most = [4, 15, 40, 120, 600][r.b(5)];
    match k {
        0 => Text::Phrase(raw(r, w, most)),
        1 => Text::Contains(raw(r, w, most)),
        2 => Text::Prefix(raw(r, w, most)),
        3 => Text::Words(raw(r, w, most)),
        4 => {
            let s: String = (0..1 + r.b(3)).map(|_| r.p(&["a", "e", "t", "r", "x", "1", "日", "า", "İ", "국", "n"])).collect();
            any(r, s)
        }
        5 => {
            let x = r.p(&["the", "a", "🙂", "日", "refund", "ab"]);
            let s = vec![x; 2 + r.b(4)].join(r.p(&[" ", "-", "\\n"]));
            any(r, s)
        }
        6 => {
            let s = vec!["the"; 4096 + r.b(3)].join(" ");
            any(r, s)
        }
        7 => {
            let s = vec!["the"; 4095 - r.b(2)].join(" ");
            if r.yes(2) { Text::Phrase(s) } else { Text::Contains(s) }
        }
        8 => {
            let (a, b) = (r.p(&ODD), r.p(&ODD));
            let s = if r.yes(2) { a.to_string() } else { format!("{a}{}{b}", r.p(&["", " "])) };
            any(r, s)
        }
        9 => {
            let s = raw(r, w, 25);
            let s = if r.yes(2) { s.to_uppercase() } else { s.to_lowercase() };
            any(r, s)
        }
        10 => {
            let (a, b) = (long(r), r.p(&NAMES));
            let s = match r.b(4) {
                0 => a,
                1 => format!("{b} {a}"),
                2 => format!("{b} {a} {b}"),
                _ => a.chars().take(40).collect(),
            };
            any(r, s)
        }
        11 => {
            let i = r.b(w.packs.len());
            let s = if r.yes(2) { format!("only{i}") } else { format!("only{i} the") };
            any(r, s)
        }
        12 => {
            let s = r.p(&["", " ", "--", "🙂"]).to_string();
            any(r, s)
        }
        _ => {
            let s = format!("{} {}", r.p(&NAMES), r.p(&NAMES));
            any(r, s)
        }
    }
}
fn time(r: &mut R, w: &World) -> i64 {
    let l = &w.rows[r.b(w.rows.len())];
    match r.b(12) {
        0 => i64::MIN,
        1 => i64::MAX,
        2 => 0,
        _ => l[r.b(l.len())].at + r.b(3) as i64 - 1,
    }
}
fn filter(r: &mut R, w: &World, deep: usize, seen: &mut Vec<usize>) -> Filter {
    let mut f = Filter::default();
    if deep == 0 || r.b(3) > 0 {
        f.text = Some(text(r, w, seen))
    }
    if r.yes(5) {
        f.kind = Some(r.p(&["llm", "tool", "none"]).into())
    }
    if r.yes(5) {
        f.from = Some(time(r, w))
    }
    if r.yes(5) {
        f.to = Some(time(r, w))
    }
    if deep > 0 {
        if r.yes(3) {
            f.and = (0..1 + r.b(2)).map(|_| filter(r, w, deep - 1, seen)).collect()
        }
        if r.yes(3) {
            f.or = Some((0..r.b(4)).map(|_| filter(r, w, deep - 1, seen)).collect())
        }
        if r.yes(2) {
            f.not = Some(Box::new(filter(r, w, deep - 1, seen)))
        }
    }
    f
}
fn short(f: &Filter) -> String {
    let s = format!("{f:?}");
    s.chars().take(1500).collect()
}

fn range(var: &str, d: std::ops::Range<u64>) -> std::ops::Range<u64> {
    std::env::var(var).ok().map_or(d, |s| {
        let (a, b) = s.split_once("..").unwrap();
        a.parse().unwrap()..b.parse().unwrap()
    })
}

/// Item 1 of the review. Each question: the engine; the packs in order on 1 thread; shuffled on many threads; with
/// little or no room for sets.
#[test]
fn the_engine_and_the_packs_give_one_count() {
    compare(range("REVIEW_SEEDS", 0..36), false)
}
/// The same on packs of the size of many frames, where a key can be not common (REVIEW_BIG=0..4).
#[test]
fn larger_packs_of_the_shape_of_the_writer() {
    compare(range("REVIEW_BIG", 1000..1003), true)
}
fn compare(seeds: std::ops::Range<u64>, big: bool) {
    let asks: usize = std::env::var("REVIEW_ASK").map_or(300, |s| s.parse().unwrap());
    let (mut asked, mut refused, mut with, mut other_words, mut wrong, mut live) = (0, 0, 0, 0, vec![], 0);
    let mut kinds: BTreeMap<&str, [u64; 2]> = BTreeMap::new();
    let mut work = Work::default();
    for seed in seeds {
        let w = world(seed, big);
        let frames: usize = w.packs.iter().map(|p| p.frames().len()).sum();
        if big {
            println!("seed {seed}: rows {}, frames {frames}, pages of the lists of pack 0: {:?}", w.packs.iter().map(Pack::rows).sum::<usize>(), (1..=w.packs[0].lists()).map(|l| w.packs[0].pages(l)).collect::<Vec<_>>())
        }
        live += w.rows.iter().flatten().filter(|x| !x.dead).count();
        let r = &mut R(seed * 7919 + 3);
        for _ in 0..asks {
            let mut seen = vec![];
            let deep = [0, 0, 1, 2, 3][r.b(5)];
            let f = filter(r, &w, deep, &mut seen);
            asked += 1;
            let (q, n) = match (Question::new(&f), w.store.count(&f)) {
                (Ok(q), Ok(n)) => (q, n),
                (Err(SErr::Query(a)), Err(magpiedb::Error::InvalidQuery(b))) => {
                    refused += 1;
                    other_words += (a != b) as u64;
                    continue;
                }
                (a, b) => {
                    wrong.push(format!("seed {seed}: ONE SIDE REFUSES: packs {:?}, engine {b:?}: {}", a.err(), short(&f)));
                    continue;
                }
            };
            with += (n > 0) as u64;
            seen.iter().for_each(|k| {
                let e = kinds.entry(KINDS[*k]).or_default();
                *e = [e[0] + 1, e[1] + (n > 0) as u64]
            });
            let mut order: Vec<usize> = (0..w.packs.len()).collect();
            let mut first = None;
            for (threads, sets) in [(1, 48 << 20), ([2, 3, 8, 64][r.b(4)], 48 << 20), (4, [0, 8, 40, 200][r.b(4)])] {
                let packs: Vec<&Pack> = order.iter().map(|i| &w.packs[*i]).collect();
                match q.count(&packs, &See(&w, &order), &Limits { threads, sets }) {
                    Ok((got, k)) => {
                        if got != n {
                            wrong.push(format!("seed {seed}: packs {got}, engine {n} (threads {threads}, sets {sets}): {}", short(&f)))
                        }
                        if sets == 48 << 20 && *first.get_or_insert(k) != k {
                            wrong.push(format!("seed {seed}: the work depends on the order: {}", short(&f)))
                        }
                        work.frames += k.frames;
                        work.sure += k.sure;
                        work.block_bytes += k.block_bytes;
                        work.no_room += k.no_room;
                        work.left_out += k.left_out;
                    }
                    Err(e) => wrong.push(format!("seed {seed}: {e}: {}", short(&f))),
                }
                for i in (1..order.len()).rev() {
                    let j = r.b(i + 1);
                    order.swap(i, j)
                }
            }
        }
    }
    println!("asked {asked}, refused by both {refused} (with other words {other_words}), with a row {with}, live rows {live}");
    println!("kinds (asked, with a row): {kinds:?}\nwork: {work:?}\nwrong: {}", wrong.len());
    assert!(wrong.is_empty(), "{}", wrong.iter().take(8).cloned().collect::<Vec<_>>().join("\n"));
}

/// The two borders of the refusals: 63, 64 and 65 words too long to index between two words, and 4,094 to 4,097 positions.
#[test]
fn borders_of_the_refusals() {
    let w = world(3, false);
    let order: Vec<usize> = (0..w.packs.len()).collect();
    let packs: Vec<&Pack> = w.packs.iter().collect();
    let mut said = vec![];
    for n in [62usize, 63, 64, 65] {
        said.push((format!("{n} long words"), format!("the {}end", format!("{} ", "x".repeat(256)).repeat(n))));
    }
    for n in [4094usize, 4095, 4096, 4097] {
        said.push((format!("{n} words"), "zz ".repeat(n)));
    }
    for (what, s) in said {
        for t in [Text::Phrase(s.clone()), Text::Contains(s.clone())] {
            let f = Filter { text: Some(t), ..Default::default() };
            let ours = match Question::new(&f) {
                Ok(q) => q.count(&packs, &See(&w, &order), &Limits::default()).map(|x| x.0).map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            let theirs = w.store.count(&f).map_err(|e| e.to_string());
            println!("{what}: {}", theirs.as_ref().map_or_else(|e| e.chars().take(70).collect(), |n| n.to_string()));
            assert_eq!(ours, theirs, "{what}");
        }
    }
}

/// `testdata/query-examples.json`: its spans in a store and in packs (one pack, and one pack for each trace), and every
/// span filter of its examples that has a text in it. A condition on facts is answered by the engine.
#[test]
fn the_shared_examples_have_the_count_of_the_engine() {
    let all: serde_json::Value = serde_json::from_str(include_str!("../../../testdata/query-examples.json")).unwrap();
    let spans: Vec<Span> = all["spans"].as_array().unwrap().iter().map(|s| serde_json::from_value(s.clone()).unwrap()).collect();
    let dir = Tmp::new();
    let store = Store::open(dir.0.join("store"), Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    store.write(spans.clone()).unwrap();
    store.commit().unwrap();
    struct ByStore<'a>(&'a Store, Vec<Vec<Span>>);
    impl Rows for ByStore<'_> {
        fn dead(&self, _: usize) -> Option<&Bits> {
            None
        }
        fn start(&self, p: usize, row: usize) -> Res<i64> {
            Ok(self.1[p][row].started_at)
        }
        fn fact(&self, p: usize, f: &Filter) -> Res<Bits> {
            let hits = self.0.search(f, Default::default(), 1000).unwrap();
            let mut b = Bits::new(self.1[p].len());
            for (i, s) in self.1[p].iter().enumerate() {
                if hits.iter().any(|h| h.trace_id == s.trace_id && h.span_id == s.span_id) {
                    b.set(i)
                }
            }
            Ok(b)
        }
    }
    let mut traces: BTreeMap<String, Vec<Span>> = BTreeMap::new();
    spans.iter().for_each(|s| traces.entry(s.trace_id.clone()).or_default().push(s.clone()));
    let mut worlds = vec![];
    for groups in [vec![traces.values().cloned().collect::<Vec<_>>()], traces.values().map(|t| vec![t.clone()]).collect()] {
        let (mut packs, mut rows) = (vec![], vec![]);
        for g in groups {
            let (mut w, mut mine) = (Writer::new(&dir.0, Shape { level: 1, ..SHAPE }).unwrap(), BTreeMap::new());
            for t in g {
                t.iter().for_each(|s| assert!(w.row(&s.input, &s.output, s.started_at).unwrap().is_none()));
                w.end_trace().unwrap().iter().zip(t).for_each(|(k, s)| {
                    mine.insert(*k, s);
                });
            }
            let path = dir.0.join(format!("{}-{}", worlds.len(), packs.len()));
            w.finish(&path, 1, 1).unwrap();
            packs.push(Pack::open(Box::new(std::fs::File::open(path).unwrap()), 1, 1).unwrap());
            rows.push(mine.into_values().collect::<Vec<_>>());
        }
        worlds.push((packs, rows));
    }
    fn filters(v: &serde_json::Value, out: &mut Vec<Filter>) {
        match v {
            serde_json::Value::Object(m) => {
                if let Ok(f) = serde_json::from_value::<Filter>(v.clone()) {
                    out.push(f)
                }
                m.values().for_each(|x| filters(x, out))
            }
            serde_json::Value::Array(l) => l.iter().for_each(|x| filters(x, out)),
            _ => {}
        }
    }
    let (mut l, mut asked, mut refused, mut with) = (vec![], 0, 0, 0);
    all["examples"].as_array().unwrap().iter().for_each(|e| filters(&e["arg"], &mut l));
    for f in l {
        let Ok(q) = Question::new(&f) else {
            assert!(store.count(&f).is_err(), "{f:?}");
            refused += 1;
            continue;
        };
        let Ok(n) = store.count(&f) else { continue }; // a fact that the engine refuses: the caller's work
        if !q.has_text() {
            continue;
        }
        for (packs, rows) in &worlds {
            let got = q.count(&packs.iter().collect::<Vec<_>>(), &ByStore(&store, rows.clone()), &Limits::default()).unwrap().0;
            assert_eq!(got, n, "{f:?}");
        }
        asked += 1;
        with += (n > 0) as u64;
    }
    println!("shared examples: {asked} filters with a text, {with} with a row, {refused} refused by both");
    assert!(asked > 20);
}
