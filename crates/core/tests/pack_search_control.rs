//! The tests of the review of the pack search (`review/pack-search.md` on the branch `claude/review-pack-search`),
//! moved into the crate, each with what it must hold. What each finding was, and its fix: `review/pack-search-fixes.md`.
//!
//! - `control`: the reviewer's control. The ENGINE answers: the same live texts in a real store with no pack.
//! - `damage`: damaged packs, a caller that fails, no thread left, deep filters, the words of a refusal.
//! - `memory`: what one question holds, counted by an allocator, and the threads of a count.
//!
//! Run: `cargo test --release -p magpiedb --test pack_search_control -- --nocapture`
//! The tables of the review (slow): add `--ignored --test-threads=1 table`.
//! More: `REVIEW_SEEDS=0..200`, `REVIEW_BIG=1000..1006`, `REVIEW_ASK=400`, `REVIEW_CHANGES=6000`. Made-up text only.
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicI64, Ordering::Relaxed};
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

use magpiedb::internals::pack::search::Limits;

// ---- an allocator that counts the bytes of every thread of the process ----
struct Count;
static LIVE: AtomicI64 = AtomicI64::new(0);
static PEAK: AtomicI64 = AtomicI64::new(0);
fn add(n: i64) {
    let l = LIVE.fetch_add(n, Relaxed) + n;
    PEAK.fetch_max(l, Relaxed);
}
unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        add(l.size() as i64);
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        add(l.size() as i64);
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        add(-(l.size() as i64));
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static COUNT: Count = Count;
/// The most bytes that the process held in `f`, over what it held before. Only for a test that runs `alone`.
fn peak<T>(f: impl FnOnce() -> T) -> (T, i64) {
    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    let x = f();
    (x, PEAK.load(Relaxed) - before)
}

/// A test that counts bytes or threads, or changes the process, runs `alone`. Every other test runs `with_others`.
static QUIET: RwLock<()> = RwLock::new(());
fn alone() -> RwLockWriteGuard<'static, ()> {
    QUIET.write().unwrap_or_else(|e| e.into_inner())
}
fn with_others() -> RwLockReadGuard<'static, ()> {
    QUIET.read().unwrap_or_else(|e| e.into_inner())
}

/// The bounds of a call. The one place of this file that names `Limits::states`.
fn lim(threads: usize, sets: usize, states: usize) -> Limits {
    Limits { threads, sets, states }
}

mod control {
    use magpiedb::internals::pack::format::*;
    use magpiedb::internals::pack::read::Pack;
    use super::{lim, with_others};
    use magpiedb::internals::pack::search::{Error as SErr, Limits, Question, Rows, Work, MAX_STATES};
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
        fn fact(&self, p: usize, f: &Filter, _: &Bits) -> Res<Bits> {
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
                room: SHAPE.room,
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
        let _q = with_others();
        compare(range("REVIEW_SEEDS", 0..36), false)
    }
    /// The same on packs of the size of many frames, where a key can be not common (REVIEW_BIG=0..4).
    #[test]
    fn larger_packs_of_the_shape_of_the_writer() {
        let _q = with_others();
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
                        if a != b && other_words == 0 {
                            println!("seed {seed}: other words.\n  packs:  {a}\n  engine: {b}\n  {}", short(&f));
                        }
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
                for (threads, sets, states) in [(1, 48 << 20, MAX_STATES), ([2, 3, 8, 64][r.b(4)], 48 << 20, MAX_STATES), (4, [0, 8, 40, 200][r.b(4)], [0, 300, 5000, MAX_STATES][r.b(4)])] {
                    let packs: Vec<&Pack> = order.iter().map(|i| &w.packs[*i]).collect();
                    match q.count(&packs, &See(&w, &order), &lim(threads, sets, states)) {
                        Ok((got, k)) => {
                            if got != n {
                                wrong.push(format!("seed {seed}: packs {got}, engine {n} (threads {threads}, sets {sets}, states {states}): {}", short(&f)))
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
        // Finding 8: a filter that both refuse is refused with the same words.
        assert_eq!(other_words, 0, "refusals with other words than the engine's");
    }

    /// Finding 11. The two borders of the refusals: 63, 64 and 65 words too long to index between two words, and 4,094 to
    /// 4,097 positions.
    #[test]
    fn borders_of_the_refusals() {
        let _q = with_others();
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
        let _q = with_others();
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
            fn fact(&self, p: usize, f: &Filter, _: &Bits) -> Res<Bits> {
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
}

#[allow(dead_code)]
mod damage {
    use magpiedb::internals::pack::format::*;
    use magpiedb::internals::pack::read::Pack;
    use super::{alone, lim, with_others};
    use magpiedb::internals::pack::search::{Error as SErr, Limits, Question, Rows, MAX_STATES, MAX_THREADS};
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
        fn fact(&self, _: usize, _: &Filter, _: &Bits) -> Res<Bits> {
            Ok(Bits::full(MAX_PACK_ROWS))
        }
    }
    /// A pack with many shared texts, several frames, small pages and long lists, in the form of `Raw`.
    fn mine() -> Vec<u8> {
        let d = std::env::temp_dir().join(format!("review-dmg-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let mut w = Writer::new(&d, Shape { frame: 900, start_text: 400, page: 200, every: 4, depth: 5, blocks: 2000, cut: 4000, level: 1, chunk: 1 << 20, room: SHAPE.room }).unwrap();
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
            for (sets, states) in [(0, 0), (MAX_SETS, MAX_STATES)] {
                match catch_unwind(AssertUnwindSafe(|| q.count(&[p], &Any, &lim(1, sets, states)))) {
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
        let _q = with_others();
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
        let changes: usize = std::env::var("REVIEW_CHANGES").map_or(1500, |s| s.parse().unwrap());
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
            // With few changed files (a short run) there are few errors: the count of them is asked of a normal run only.
            assert!(opened > changes as u64 / 4 && (changes < 1000 || n[1] > 100), "{name}: opened {opened} of {changes}, errors {}", n[1]);
        }
        assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong[..wrong.len().min(20)].join("\n"));
    }

    /// Finding 9, and item 3 of the review. A panic in the caller's `Rows` goes to the caller after every thread ended.
    /// After the first pack that fails no pack is taken, and the error is the one of the first pack in every run.
    #[test]
    fn f9_no_pack_is_asked_after_the_first_error() {
        // Alone: the test takes the panic hook of the process away for a moment.
        let _a = alone();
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
            fn fact(&self, p: usize, _: &Filter, _: &Bits) -> Res<Bits> {
                if p >= 3 { bad(format!("pack {p}")) } else { Ok(Bits::full(1000)) }
            }
        }
        let p = open(mine()).unwrap();
        let packs = vec![&p; 200];
        let text = Some(Text::Phrase("the order 3 of the user".into()));
        let q = Question::new(&Filter { text: text.clone(), ..Default::default() }).unwrap();
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| ()));
        let panics: Vec<bool> = (0..20).map(|_| catch_unwind(AssertUnwindSafe(|| q.count(&packs, &Bad(true), &Limits { threads: 8, ..Default::default() }))).is_err() && IN.load(Relaxed) == 0).collect();
        std::panic::set_hook(hook);
        assert!(panics.iter().all(|x| *x), "a panic of the caller did not come, or a thread is still in the caller");
        // Packs 3 to 199 fail. Before the first of them ends, each thread can have one in work; after it, each thread can
        // take one more (it looked just before). So: packs 0 to 2, and at most two for each thread.
        let q = Question::new(&Filter { text, kind: Some("x".into()), ..Default::default() }).unwrap();
        for threads in [1usize, 2, 8, 64] {
            ASKED.store(0, Relaxed);
            let e = q.count(&packs, &Bad(false), &Limits { threads, ..Default::default() }).unwrap_err().to_string();
            assert_eq!(e, "pack: pack 3", "the error of the first pack that fails");
            let asked = ASKED.load(Relaxed);
            println!("{threads} threads: an error of pack 3 of 200; packs asked: {asked}");
            assert!(asked as usize <= 3 + 2 * threads.min(MAX_THREADS), "{threads} threads: {asked} of 200 packs were asked after an error of pack 3");
        }
    }

    /// Finding 1. No thread can be made: the count gives its answer on the threads that it has. The child process has a
    /// limit of processes; it runs as user 65534, because such a limit does not hold for root. So the test needs Linux,
    /// root, `setpriv` and `prlimit`: without them it prints SKIPPED, which is not a pass. The unit test
    /// `a_count_goes_on_when_no_thread_can_be_made` of `search.rs` runs everywhere.
    #[test]
    fn f1_no_thread_left() {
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
        let _q = with_others();
        let root = std::fs::read_to_string("/proc/self/status").is_ok_and(|s| s.lines().any(|l| l.starts_with("Uid:") && l.split_whitespace().nth(1) == Some("0")));
        if !root {
            println!("SKIPPED f1_no_thread_left: it needs Linux and root");
            return;
        }
        let exe = std::env::temp_dir().join(format!("review-child-{}", std::process::id()));
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        // `--test-threads=1` runs the test on one thread more than main: 2 threads. The limit of 3 leaves room for one more.
        let child = |limit: usize| -> String {
            let o = std::process::Command::new("setpriv").args(["--reuid=65534", "--regid=65534", "--clear-groups", "prlimit", &format!("--nproc={limit}")]).arg(&exe).args(["damage::f1_no_thread_left", "--exact", "--nocapture", "--test-threads=1"]).env("REVIEW_CHILD", "1").output();
            let Ok(o) = o else { return String::new() };
            let s = String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
            // The line of the child stands after the name of the test.
            s.lines().filter(|l| l.contains("CHILD") || l.contains("panicked") || l.contains("failed to spawn")).map(|l| l.find("CHILD").map_or(l, |at| &l[at..])).collect::<Vec<_>>().join(" | ")
        };
        let (room, none) = (child(20), child(3));
        let _ = std::fs::remove_file(exe);
        println!("limit of 20 threads: {room}\nlimit of 3 threads: {none}");
        if !room.starts_with("CHILD an answer") {
            println!("SKIPPED f1_no_thread_left: the child did not run with room for threads (no `setpriv` or `prlimit`?)");
            return;
        }
        assert_eq!(none, room, "with no thread to have, the count gives the answer that it gives with threads");
    }

    /// Finding 7. The engine refuses a filter of more than 32 levels below its top (`query::check_levels`). `Question::new`
    /// refuses the same filters with the same words, before it calls itself for each level.
    #[test]
    fn f7_the_levels_of_a_filter_have_the_limit_of_the_engine() {
        let _q = with_others();
        let deep = |n: usize| (0..n).fold(Filter { text: Some(Text::Words("the".into())), ..Default::default() }, |f, _| Filter { not: Some(Box::new(f)), ..Default::default() });
        let d = std::env::temp_dir().join(format!("review-deep-{}", std::process::id()));
        let st = magpiedb::Store::open(&d, magpiedb::Options { durability: magpiedb::Durability::None, ..Default::default() }).unwrap();
        let (mut taken, mut refused) = (0, 0);
        for n in [10, 31, 32, 33, 40, 200, 500] {
            let f = deep(n);
            let (theirs, ours) = (st.count(&f).map(|_| ()).map_err(|e| e.to_string()), Question::new(&f).map(|_| ()).map_err(|e| e.to_string()));
            println!("{} levels: engine {:?}", n + 1, theirs.as_ref().map_err(|e| e.chars().take(60).collect::<String>()));
            assert_eq!(ours, theirs, "{} levels", n + 1);
            (taken, refused) = (taken + ours.is_ok() as u32, refused + ours.is_err() as u32);
        }
        assert!(taken >= 3 && refused >= 3, "both sides of the limit are tried");
        drop(st);
        let _ = std::fs::remove_dir_all(d);
    }

    /// Finding 8. Two texts that are refused, in one filter: the words name the text that the engine names.
    #[test]
    fn f8_the_words_of_two_refusals_are_the_words_of_the_engine() {
        let _q = with_others();
        let d = std::env::temp_dir().join(format!("review-two-{}", std::process::id()));
        let st = magpiedb::Store::open(&d, magpiedb::Options { durability: magpiedb::Durability::None, ..Default::default() }).unwrap();
        let t = |s: &str| Filter { text: Some(Text::Words(s.into())), ..Default::default() };
        let long = |n: usize| Filter { text: Some(Text::Phrase("zz ".repeat(n))), ..Default::default() };
        let cases = [
            ("a text and an `and`", Filter { and: vec![t("--")], ..t("++") }),
            ("a text and an `or`", Filter { or: Some(vec![t("--")]), ..t("++") }),
            ("a text and a `not`", Filter { not: Some(Box::new(t("--"))), ..t("++") }),
            ("a text and a phrase too long below it", Filter { and: vec![long(5000)], ..t("++") }),
            ("a phrase too long and a text below it", Filter { not: Some(Box::new(t("--"))), ..long(5000) }),
            ("`and`, `or` and `not` with no text above", Filter { and: vec![t("--")], or: Some(vec![t("==")]), not: Some(Box::new(t("~~"))), ..Default::default() }),
            ("two in one `and`", Filter { and: vec![t("--"), t("==")], ..Default::default() }),
            ("two levels down", Filter { and: vec![Filter { or: Some(vec![t("--")]), ..t("==") }], ..t("the") }),
        ];
        for (what, f) in cases {
            let (theirs, ours) = (st.count(&f).map(|_| ()).map_err(|e| e.to_string()), Question::new(&f).map(|_| ()).map_err(|e| e.to_string()));
            println!("{what}: {theirs:?}");
            assert!(theirs.is_err(), "{what}: the engine must refuse it");
            assert_eq!(ours, theirs, "{what}");
        }
        drop(st);
        let _ = std::fs::remove_dir_all(d);
    }
}

mod memory {
    use super::{alone, lim, peak, with_others};
    use magpiedb::internals::pack::format::*;
    use magpiedb::internals::pack::read::Pack;
    use magpiedb::internals::pack::search::{Limits, Question, Rows, Work, MAX_STATES, MAX_THREADS};
    use magpiedb::internals::pack::write::{Shape, Writer, SHAPE};
    use magpiedb::{Filter, Text};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

    const MIB: i64 = 1 << 20;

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
    /// One pack of these rows. Each inner list is one trace.
    fn pack(shape: Shape, traces: impl Iterator<Item = Vec<(String, String)>>) -> Pack {
        static N: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!("review-mem-{}-{}", std::process::id(), N.fetch_add(1, Relaxed)));
        std::fs::create_dir_all(&d).unwrap();
        let mut w = Writer::new(&d, shape).unwrap();
        let mut t = 0;
        for l in traces {
            for (a, b) in &l {
                t += 1;
                assert!(w.row(a, b, t).unwrap().is_none(), "a trace over a limit");
            }
            w.end_trace().unwrap();
        }
        w.finish(&d.join("p"), 1, 1).unwrap();
        let b = std::fs::read(d.join("p")).unwrap();
        let _ = std::fs::remove_dir_all(&d);
        Pack::open(Box::new(b), 1, 1).unwrap()
    }
    /// The count, the work, and the most bytes that the call held (every thread of the process: the caller runs alone).
    fn ask(what: &str, packs: &[&Pack], text: Text, limits: Limits) -> (u64, Work, i64) {
        let q = Question::new(&Filter { text: Some(text), ..Default::default() }).unwrap();
        let ((n, w), peak) = peak(|| q.count(packs, &All, &limits).unwrap());
        println!(
            "{what}: {n} rows, peak {:.1} MB, pages {}, frames {}, plain {:.2} MB, text {:.2} MB, no_room {}, read_again {}",
            peak as f64 / 1e6, w.pages, w.frames, w.plain as f64 / 1e6, w.text_bytes as f64 / 1e6, w.no_room, w.read_again
        );
        (n, w, peak)
    }
    /// Made-up prose: words of a small set, so that every key is common.
    fn prose(seed: u64, n: usize, words: u64) -> Vec<String> {
        let mut x = seed | 1;
        (0..n).map(|_| {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            format!("w{}", (x >> 33) % words)
        }).collect()
    }
    const LV: Shape = Shape { level: 1, ..SHAPE };
    fn one() -> Limits {
        Limits { threads: 1, ..Default::default() }
    }

    // ---- finding 2: the sets of rows ----

    /// Many small spans, and one with a long text (the pack of the review, table B).
    fn pack_b(rows: usize) -> (Pack, Vec<String>) {
        let base = prose(3, 5000, 3000);
        let text = base.join(" ");
        let p = pack(Shape { depth: 3, ..LV }, (0..rows / 1000).map(|t| (0..if t == rows / 1000 - 1 { 1000 + rows % 1000 } else { 1000 }).map(|i| if t == 0 && i == 0 { (text.clone(), String::new()) } else { (format!("w{} ok", i % 50), String::new()) }).collect()));
        println!("-- {} rows, {} frames, a set of rows is {} bytes", p.rows(), p.frames().len(), p.rows().div_ceil(8));
        (p, base)
    }
    /// What a count may hold over `Limits::sets` for one pack in work: the working sets of the condition in work, SURE
    /// and MAY of the pack, the question, one unpacked frame and the matchers. Not a bound of the code: a number that
    /// the fixed code is far under and the code of the review far over.
    fn over_sets(p: &Pack) -> i64 {
        40 * p.rows().div_ceil(8) as i64 + 3 * MIB
    }
    /// Finding 2. A pasted text as the question: what the call holds is under `Limits::sets` and a fixed rest, and the
    /// count is the same with any room. On the code of the review a phrase of 1,000 words held 50 MB here with
    /// `sets: 0`.
    #[test]
    fn f2_the_sets_of_a_long_question_are_under_the_limit() {
        let _a = alone();
        let (p, words) = pack_b(100_000);
        for (kind, n) in [("words", 100), ("words", 1000), ("words", 2000), ("phrase", 100), ("phrase", 1000)] {
            let text = || if kind == "words" { Text::Words(words[..n].join(" ")) } else { Text::Phrase(words[..n].join(" ")) };
            for sets in [MAX_SETS, 1 << 20, 0] {
                let (rows, _, peak) = ask(&format!("B {kind} of {n} words, room for {sets} bytes of sets"), &[&p], text(), lim(1, sets, MAX_STATES));
                assert_eq!(rows, 1, "the one row with the long text");
                assert!(peak <= sets as i64 + over_sets(&p), "{kind} of {n} words: the call held {peak} bytes with room for {sets} bytes of sets");
            }
        }
        let eight = [&p; 8];
        let (rows, _, peak) = ask("B words of 1000 words, 8 packs on 4 threads", &eight, Text::Words(words[..1000].join(" ")), lim(4, 1 << 20, MAX_STATES));
        assert_eq!(rows, 8);
        assert!(peak <= 4 * (MIB + over_sets(&p)), "8 packs on 4 threads: {peak} bytes");
    }
    /// The table B of the review again, on a pack of the most rows. Slow: the pack has 524,288 rows.
    #[test]
    #[ignore = "slow: a pack of the most rows. The table of review/pack-search-fixes.md"]
    fn table_b_sets_of_rows() {
        let _a = alone();
        for rows in [100_000usize, MAX_PACK_ROWS] {
            let (p, words) = pack_b(rows);
            for n in [10usize, 100, 1000, 2000] {
                let (_, _, peak) = ask(&format!("B words question of {n} words"), &[&p], Text::Words(words[..n].join(" ")), one());
                assert!(peak <= MAX_SETS as i64 + over_sets(&p));
            }
            for n in [10usize, 100, 1000] {
                let (_, _, peak) = ask(&format!("B phrase of {n} words"), &[&p], Text::Phrase(words[..n].join(" ")), one());
                assert!(peak <= MAX_SETS as i64 + over_sets(&p));
                let (_, _, peak) = ask(&format!("B phrase of {n} words, Limits::sets 0"), &[&p], Text::Phrase(words[..n].join(" ")), lim(1, 0, MAX_STATES));
                assert!(peak <= over_sets(&p));
            }
            ask("B words question of 1000 words, 8 packs on 4 threads", &[&p; 8], Text::Words(words[..1000].join(" ")), Limits::default());
        }
    }
    /// Finding 2, "ask equal parts of a text once": `the the the` as words reads the pages of `the`, once.
    #[test]
    fn f2_equal_parts_of_a_text_are_asked_once() {
        let _q = with_others();
        let p = pack(LV, (0..3).map(|i| vec![(format!("the order {i} of the user. the the"), String::new())]));
        let once = Question::new(&Filter { text: Some(Text::Words("the".into())), ..Default::default() }).unwrap().count(&[&p], &All, &one()).unwrap();
        for text in ["the the the", "the THE the the the the the the", "The\nthe"] {
            let more = Question::new(&Filter { text: Some(Text::Words(text.into())), ..Default::default() }).unwrap().count(&[&p], &All, &one()).unwrap();
            assert_eq!(more, once, "{text:?}: the count and the work of `the`");
        }
        assert_eq!(once.0, 3);
    }

    // ---- finding 3: the kept states of a frame ----

    /// One trace where each input is the one before it, a little SHORTER, with another end (the pack of the review,
    /// table A). All places where a row stops sharing are in the first row, so all states are kept at once.
    fn pack_shorter(base: &[&str], rows: usize) -> Pack {
        let p = pack(LV, std::iter::once((0..rows).map(|i| (base[..base.len() - i - 1].join(" ") + &format!(" end{i} "), "ok".to_string())).collect()));
        println!("-- {rows} rows in one trace: {} frames, the most plain bytes of a frame {:?}", p.frames().len(), p.frames().iter().map(|f| f.plain).max());
        p
    }
    /// Texts like a log: every part between spaces is `a.b.c.d`, a phrase of its own with a state of its own.
    fn log() -> Vec<String> {
        prose(9, 12_000, 60).chunks(4).map(|c| c.join(".")).collect()
    }
    /// What the look at one frame may hold over `Limits::states`: the frame, one input, the matchers of the parts twice,
    /// the rows to ask and the rows found for each part. As `over_sets`: a number for the test, not a bound of the code.
    fn over_states() -> i64 {
        6 * MIB
    }
    /// Finding 3. The kept states of a frame are under `Limits::states`, and the count is the same with any room. On the
    /// code of the review the first question held 100 MB here.
    #[test]
    fn f3_the_kept_states_of_a_frame_are_under_the_limit() {
        let _a = alone();
        let rows = 2000usize;
        // A pasted piece of a log as WORDS: 300 parts.
        let log = log();
        let full: Vec<&str> = log.iter().chain(&log).chain(&log).chain(&log).map(String::as_str).collect();
        let p = pack_shorter(&full, rows);
        let (n, w, peak) = ask(&format!("A words question of 300 log parts, {rows} rows"), &[&p], Text::Words(log[500..800].join(" ")), one());
        assert_eq!(n, rows as u64, "every row has the 300 parts");
        assert!(w.frames >= 1 && w.looked > 0, "the text was looked at");
        assert!(peak <= MAX_STATES as i64 + over_states(), "300 log parts: the call held {peak} bytes");
        // A phrase of 3,000 words: one part, and a state of it has up to 3,000 first positions.
        let base = prose(7, 12_000, 400);
        let base: Vec<&str> = base.iter().map(String::as_str).collect();
        let p = pack_shorter(&base, rows);
        let phrase = base[base.len() - rows - 10 - 3000..][..3000].join(" ");
        let (n, w, peak) = ask(&format!("A phrase of 3000 words, {rows} rows"), &[&p], Text::Phrase(phrase.clone()), one());
        assert_eq!(n, rows as u64, "every row has the phrase");
        assert!(peak <= MAX_STATES as i64 + over_states(), "a phrase of 3,000 words: the call held {peak} bytes");
        assert_eq!(w.read_again, 0, "a kept state is small: all have room");
        // With little room for states the call holds less still, and the rows read their start again.
        let (few, w, peak) = ask("the same with room for 64 KiB of states", &[&p], Text::Phrase(phrase), lim(1, MAX_SETS, 64 << 10));
        assert_eq!(few, n);
        assert!(w.read_again > 0 && peak <= (64 << 10) + over_states(), "{peak} bytes, {w:?}");
    }
    /// Finding 3. A row whose state had no room reads the shared start of its input again: the same rows are found
    /// with no room, with a little room and with all of it. One row in three has not the phrase.
    #[test]
    fn f3_a_row_with_no_kept_state_reads_its_input_again() {
        let _q = with_others();
        let base = prose(11, 3000, 200);
        let rows = 300usize;
        // Three shapes of sharing in one frame: shorter and shorter, longer and longer, and a row that shares nothing.
        let texts: Vec<(String, String)> = (0..rows).map(|i| {
            let k = match i % 3 {
                0 => base.len() - i - 1,
                1 => 400 + i,
                _ => 150 + i % 7,
            };
            (base[..k].join(" ") + &format!(" end{i} "), if i % 5 == 0 { base[2000..2040].join(" ") } else { "ok".into() })
        }).collect();
        let p = pack(LV, std::iter::once(texts.clone()));
        let mut apart = false;
        for (from, n) in [(100, 3), (395, 12), (600, 40), (2000, 40)] {
            let phrase = base[from..from + n].join(" ");
            let has = |t: &str| format!(" {t} ").contains(&format!(" {phrase} "));
            let want = texts.iter().filter(|(a, b)| has(a) || has(b)).count() as u64;
            let mut again = vec![];
            for states in [0, 700, 20_000, MAX_STATES] {
                let (n, w) = Question::new(&Filter { text: Some(Text::Phrase(phrase.clone())), ..Default::default() }).unwrap().count(&[&p], &All, &lim(1, 0, states)).unwrap();
                assert_eq!(n, want, "the phrase of {n} words from word {from}, room for {states} bytes of states");
                again.push(w.read_again);
            }
            println!("phrase of {n} words from word {from}: {want} rows; rows that read their start again, by room: {again:?}");
            assert!(want > 0 && again[0] > 0 && again[3] == 0, "{want} rows, {again:?}");
            apart |= want < rows as u64;
        }
        assert!(apart, "a phrase must tell rows apart");
    }
    /// The table A of the review again. Slow.
    #[test]
    #[ignore = "slow: the table of review/pack-search-fixes.md"]
    fn table_a_kept_states() {
        let _a = alone();
        let base = prose(7, 12_000, 400);
        let base: Vec<&str> = base.iter().map(String::as_str).collect();
        for rows in [500usize, 2000, 8000] {
            let p = pack_shorter(&base, rows);
            for n in [10usize, 100, 1000, 3000] {
                let from = base.len() - rows - 10 - n;
                let (got, _, peak) = ask(&format!("A phrase of {n} words, {rows} rows"), &[&p], Text::Phrase(base[from..][..n].join(" ")), one());
                assert_eq!(got, rows as u64);
                assert!(peak <= MAX_STATES as i64 + over_states());
            }
        }
        let log = log();
        let full: Vec<&str> = log.iter().chain(&log).chain(&log).chain(&log).map(String::as_str).collect();
        for rows in [2000usize, 8000] {
            let p = pack_shorter(&full, rows);
            for n in [10usize, 100, 300, 1000] {
                let (got, _, peak) = ask(&format!("A words question of {n} log parts, {rows} rows"), &[&p], Text::Words(log[500..500 + n].join(" ")), one());
                assert_eq!(got, rows as u64);
                assert!(peak <= MAX_STATES as i64 + over_states() + 2 * MIB * (n as i64 / 1000));
            }
            let (_, _, peak) = ask(&format!("A words question of 300 log parts, {rows} rows, 4 packs on 4 threads"), &[&p; 4], Text::Words(log[500..800].join(" ")), Limits::default());
            assert!(peak <= 4 * (MAX_STATES as i64 + over_states()));
        }
        // A2. The same questions on the normal shape of a chat: each input is the one before it and more.
        let base = prose(7, 40_000, 400);
        for rows in [500usize, 2000] {
            let p = pack(LV, std::iter::once((0..rows).map(|i| (base[..300 + i * 15].join(" ") + " ", "ok".to_string())).collect()));
            println!("-- growing chat: {} rows, {} frames", p.rows(), p.frames().len());
            for n in [100usize, 1000, 3000] {
                ask(&format!("A2 phrase of {n} words, {rows} rows"), &[&p], Text::Phrase(base[300..][..n].join(" ")), one());
            }
        }
    }

    // ---- finding 10: the threads of a count ----

    /// Finding 10. `Limits::threads` has an upper bound: a count never has more than `MAX_THREADS` threads at work, with
    /// the thread of the caller. On the code of the review `threads: 100_000` made a thread for each pack.
    #[test]
    fn f10_the_threads_of_a_count_have_an_upper_bound() {
        let _a = alone();
        /// Each pack takes a moment, so that the threads of a call are there at one time.
        struct Slow(AtomicU64, AtomicU64);
        impl Rows for Slow {
            fn dead(&self, _: usize) -> Option<&Bits> {
                let now = self.0.fetch_add(1, Relaxed) + 1;
                self.1.fetch_max(now, Relaxed);
                std::thread::sleep(std::time::Duration::from_millis(3));
                self.0.fetch_sub(1, Relaxed);
                None
            }
            fn start(&self, _: usize, _: usize) -> Res<i64> {
                Ok(0)
            }
            fn fact(&self, _: usize, _: &Filter, _: &Bits) -> Res<Bits> {
                unreachable!()
            }
        }
        let made: Vec<Pack> = (0..200).map(|i| pack(LV, (0..3).map(|t| (0..5).map(|k| (format!("the refund {i} {t} {k} of an order"), String::new())).collect()))).collect();
        let packs: Vec<&Pack> = made.iter().collect();
        let q = Question::new(&Filter { text: Some(Text::Phrase("refund 7".into())), ..Default::default() }).unwrap();
        let tasks = || std::fs::read_dir("/proc/self/task").map_or(0, |d| d.count() as u64);
        let mut first = None;
        for threads in [1usize, 4, MAX_THREADS, 64, 100_000] {
            // The threads of the process, seen from another thread while the call runs (Linux), and the packs in work at
            // one time, counted by the caller's own `Rows` (everywhere).
            let (before, most, stop) = (tasks(), std::sync::Arc::new(AtomicU64::new(0)), std::sync::Arc::new(AtomicBool::new(false)));
            let (m, s) = (most.clone(), stop.clone());
            let h = std::thread::spawn(move || while !s.load(Relaxed) {
                m.fetch_max(std::fs::read_dir("/proc/self/task").map_or(0, |d| d.count() as u64), Relaxed);
            });
            let slow = Slow(AtomicU64::new(0), AtomicU64::new(0));
            let got = q.count(&packs, &slow, &Limits { threads, ..Default::default() }).unwrap();
            stop.store(true, Relaxed);
            h.join().unwrap();
            let (seen, at_once) = (most.load(Relaxed), slow.1.load(Relaxed));
            println!("Limits::threads {threads}: packs in work at one time {at_once}; threads of the process {seen}, {before} before the call and its watcher");
            assert_eq!(got, *first.get_or_insert(got), "the count and the work on {threads} threads");
            assert!(at_once as usize <= threads.min(MAX_THREADS), "{at_once} packs were in work at one time");
            if before > 0 {
                // The watcher is one thread, and the caller is in `before`.
                assert!(seen <= before + 1 + (threads.min(MAX_THREADS) as u64 - 1), "{seen} threads");
            }
            if threads >= MAX_THREADS {
                assert!(at_once as usize >= MAX_THREADS / 2, "the threads that are asked for are used: {at_once}");
            }
        }
        assert_eq!(first.unwrap().0, 15, "`refund 7` is in the 15 rows of pack 7 and in no other row");
    }
}
