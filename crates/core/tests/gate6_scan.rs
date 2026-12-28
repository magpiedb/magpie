//! The streaming scan search of pieces (gate 6, step 4; `src/scan_stream.rs`, `src/owner_stream.rs`,
//! `src/store_stream.rs`) against the scan of today (`src/scan.rs`), its reference, and against a byte budget.
//!
//! THE RULE OF THE TESTS OF ANSWERS: the same store, the same searcher, the same query of `Store::build`, once with
//! the scans of today and once with the streaming scan in their place (`scan_stream::testing::query`). The live
//! documents found are the same, by every way Tantivy asks a weight, and the two scans read the same texts: the same
//! count of texts, the same bytes and the same sum over their bytes (`testing::scan_read`: FNV of each text, added
//! up), so a text with one byte too few or too many, or a piece read twice, fails also when no answer shows it.
//!
//! THE RULE OF THE TESTS OF MEMORY: an allocator of this file counts every byte that every thread of the process
//! has in use (`LIVE`, `PEAK`); the tests of this file run one at a time (`alone`). A peak is the most bytes in use
//! during a call, minus the bytes in use before it. A count, not the memory of the process: no stack, no mapped
//! file, no slack of the allocator, and not what the zstd library allocates for itself when Tantivy unpacks a whole
//! block.
//!
//! `cargo test --release -p magpiedb --test gate6_scan -- --test-threads=2`
//! `GATE6_SCAN_OUT=<file>`: `the_streaming_scan_holds_the_budget` writes its numbers there.
//! The real stores: `GATE6_STORES=<name>=<store with pieces>,.. GATE6_SCAN_OUT=<file> cargo test --release -p magpiedb
//! --test gate6_scan the_real_stores -- --ignored --nocapture`.

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};

use magpiedb::scan_stream::testing as stream;
use magpiedb::scan_stream::testing::{Way, Workspace, NAMES};
use magpiedb::testing::{self, HandPiece, HandText};
use magpiedb::*;
use tantivy::query::Query;

/// Seeds on four threads.
#[path = "shared/seeds.rs"]
mod seeds;
use seeds::each_seed;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        PEAK.fetch_max(LIVE.fetch_add(l.size(), Relaxed) + l.size(), Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        PEAK.fetch_max(LIVE.fetch_add(l.size(), Relaxed) + l.size(), Relaxed);
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        if new > l.size() {
            PEAK.fetch_max(LIVE.fetch_add(new - l.size(), Relaxed) + new - l.size(), Relaxed);
        } else {
            LIVE.fetch_sub(l.size() - new, Relaxed);
        }
        unsafe { System.realloc(p, l, new) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// The tests of this file run one at a time: the allocator counts the whole process.
fn alone() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The most bytes in use during `call`, over the bytes in use before it.
fn peak_of<R>(call: impl FnOnce() -> R) -> (R, usize) {
    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    let out = call();
    (out, PEAK.load(Relaxed).saturating_sub(before))
}

/// The scan workspace that the design proposes for one store.
const BUDGET: usize = 64 << 20;

/// Numbers by a seed. `below` takes `&self`: a call can stand inside the arguments of another one.
struct Rng(std::cell::Cell<u64>);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(std::cell::Cell::new(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x2545_F491_4F6C_DD1D))
    }
    fn below(&self, n: usize) -> usize {
        let mut s = self.0.get();
        s ^= s >> 12;
        s ^= s << 25;
        s ^= s >> 27;
        self.0.set(s);
        (s.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as usize % n.max(1)
    }
    fn chance(&self, percent: usize) -> bool {
        self.below(100) < percent
    }
    fn pick<'a, T>(&self, of: &'a [T]) -> &'a T {
        &of[self.below(of.len())]
    }
}

/// A folder of this test alone: made at once with a name that no other run has, removed when the value goes.
struct Dir(PathBuf);

impl Dir {
    fn new(what: &str) -> Dir {
        magpiedb::testing::CUT_ALL.set(true); // every store of this thread cuts every long text (`src/seen.rs`): what comes after the cut
        static N: AtomicU64 = AtomicU64::new(0);
        loop {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let d = std::env::temp_dir().join(format!("magpie-gate6-scan-{what}-{}-{nanos}-{}", std::process::id(), N.fetch_add(1, Relaxed)));
            if std::fs::create_dir(&d).is_ok() {
                return Dir(d);
            }
        }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn backslash() -> char {
    char::from(92u8)
}

/// One part of a made-up text: made-up words (so the cutter of the store finds places to cut), words of every
/// kind of script of the tokenizer, JSON escapes, words too long to index, signs.
fn part(rng: &Rng, vocab: usize) -> String {
    let b = backslash();
    match rng.below(40) {
        0 => "The refund policy says: e-mail us, can't wait.".into(),
        1 => "มนุษย์ทั้งหลายเกิดมามีอิสระ".into(),
        2 => "모든 인간은 태어날 때부터 자유로우며".into(),
        3 => "人人生而自由，在尊严和权利上一律平等".into(),
        4 => "すべての人間は、生まれながらにして".into(),
        5 => "सभी मनुष्यों को गौरव".into(),
        6 => format!("មនុស្សទាំងអស់{}កើតមក", '\u{200B}'),
        7 => format!(r#"{{"a":"x{b}nRefund policy{b}{b}n {b}u00e9t{b}u00e9","path":"C:{b}{b}new{b}tab"}}"#),
        8 => format!("{b}n{b}t{b}{b}n{b}{b}{b}nword{b}u0041b"),
        9 => "b".repeat([255, 256, 300, 1100, 2600][rng.below(5)]),
        10 => "id 0xdeadbeef 42 --- ... !!!".into(),
        11 => "Straße ΟΔΟΣ İstanbul café".into(),
        12 => format!("cafe{} nai{}ve ที่นี่", '\u{301}', '\u{308}'),
        13 => "İ".repeat([127, 128, 600][rng.below(3)]),
        14 => format!("{}", b).repeat(1 + rng.below(9)),
        15 => "\u{200B}".repeat(1 + rng.below(4)),
        _ => format!("w{}", rng.below(vocab)),
    }
}

/// A made-up text of about `bytes` bytes.
fn material(rng: &Rng, bytes: usize, vocab: usize) -> String {
    let joins = [" ", " ", " ", " ", "\n", ", ", ". ", " -- ", "", "\u{3000}"];
    let mut text = String::new();
    while text.len() < bytes {
        text.push_str(&part(rng, vocab));
        text.push_str(rng.pick(&joins));
    }
    text
}

/// The largest place at or under `at` that is between two characters.
fn floor(text: &str, mut at: usize) -> usize {
    at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

// ---------------------------------------------------------------------------------------------------------------
// The words of a text in parts.

fn small_texts() -> Vec<String> {
    let b = backslash();
    let big = "k".repeat(256);
    let mut texts: Vec<String> = vec![
        String::new(),
        " ".into(),
        "?!".into(),
        "one".into(),
        "one two three".into(),
        format!("head {big} tail"),
        format!("head {b}n{big}"),
        format!("head {b}n{}", "k".repeat(255)),
        format!("{} x", "ß".repeat(128)),
        format!("ไทย{big}错"),
        "ภาษาไทย ok ที่นี่".into(),
        format!("ไทย{z}{z} ไทย{z}", z = '\u{200B}'),
        format!("ก{z}{z}{z}ข{z}", z = '\u{200B}'),
        "한국어를 배운다 그 물".into(),
        "appไทย中文ไทย".into(),
        "错误: 内存不足 OOM".into(),
        "か\u{3099} ひらがな".into(),
        "हिन्दी क़लम தமிழ்".into(),
        format!("cafe{} nai{}ve", '\u{301}', '\u{308}'),
        format!("{}a 1{}{} x", '\u{301}', '\u{FE0F}', '\u{20E3}'),
        format!(r#"{{"a":"x{b}nRefund policy"}}"#),
        format!("{b}tab {b}u00e9t{b}u00e9"),
        format!("C:{b}{b}new {b}n"),
        format!("{b}{b}{b}nword {b}{b}{b}{b}tword"),
        format!("x{b}"),
        format!("x{b}{b}{b}"),
        "Straße ΣΊΣΥΦΟΣ İstanbul".into(),
        "great \u{2764}\u{FE0F} work".into(),
        format!("a{}b{}c", '\u{3000}', '\u{2028}'),
        "，。、！".into(),
        "中，文。字、的！".into(),
    ];
    let rng = Rng::new(11);
    for _ in 0..60 {
        let n = 20 + rng.below(160);
        texts.push(material(&rng, n, 50));
    }
    texts
}

/// `Words` gives the words of the store's analyzer on the whole text, for every way to give the text in parts:
/// small texts of every rule of the tokenizer cut at EVERY byte (also inside a character, after a backslash, inside a
/// pair), with windows of 1, 5 and 16 bytes (a round of the pass at every byte or so); long texts with words of
/// 255 to 5,000 bytes, runs of backslashes and of zero width spaces, cut at random places, with windows from 8 bytes
/// to the window of the store.
#[test]
fn the_words_of_a_text_in_parts() {
    let _one = alone();
    let (mut cuts, mut words) = (0u64, 0u64);
    for text in small_texts() {
        let want = stream::whole_words(&text);
        let bytes = text.as_bytes();
        for window in [1, 5, 16] {
            for at in 0..=bytes.len() {
                let got = stream::words(&[&bytes[..at], &bytes[at..]], window).unwrap();
                assert!(got == want, "a text of {} bytes cut at byte {at}, window {window}: {:?}\n got {:?}\nwant {:?}", bytes.len(), text, got, want);
                cuts += 1;
            }
        }
        // one byte at a time
        let parts: Vec<&[u8]> = bytes.chunks(1).collect();
        assert!(stream::words(&parts, 3).unwrap() == want, "byte by byte: {text:?}");
        words += want.len() as u64;
    }
    let rng = Rng::new(5);
    let (mut long_texts, mut long_words) = (0, 0u64);
    for round in 0..400 {
        let mut text = material(&rng, 200 + rng.below(if round % 10 == 0 { 120_000 } else { 9_000 }), 400);
        if round % 7 == 0 {
            // words far too long to index: with letters of every length, an escape in front, a mark inside
            let b = backslash();
            let unit = ["q", "é", "中x", "ßİ", "a\u{301}"][rng.below(5)];
            let long = unit.repeat(1 + (1_000 + rng.below(4_000)) / unit.len());
            let at = floor(&text, rng.below(text.len()));
            text.insert_str(at, &format!(" {}{long} ", if rng.chance(50) { format!("{b}n") } else { String::new() }));
            long_words += 1;
        }
        if round % 9 == 0 {
            let at = floor(&text, rng.below(text.len()));
            text.insert_str(at, &backslash().to_string().repeat(600 + rng.below(3_000)));
        }
        if round % 11 == 0 {
            let at = floor(&text, rng.below(text.len()));
            text.insert_str(at, &format!("ก{}ข", "\u{200B}".repeat(700 + rng.below(2_000))));
        }
        if round % 13 == 0 {
            // no plain sign for a long way: Han, Thai, signs that are not ASCII
            let at = floor(&text, rng.below(text.len()));
            text.insert_str(at, &"人人生而自由，在尊严和权利上一律平等。มนุษย์ทั้งหลาย、".repeat(40 + rng.below(200)));
        }
        let want = stream::whole_words(&text);
        let bytes = text.as_bytes();
        for window in [8, 61, 600, 4096, 0] {
            let mut parts: Vec<&[u8]> = Vec::new();
            let mut at = 0;
            while at < bytes.len() {
                let n = (1 + rng.below([3, 40, 700, 9_000][rng.below(4)])).min(bytes.len() - at);
                parts.push(&bytes[at..at + n]);
                at += n;
            }
            let got = stream::words(&parts, window).unwrap();
            if got != want {
                let first = got.iter().zip(&want).position(|(a, b)| a != b).unwrap_or(got.len().min(want.len()));
                panic!("round {round}, window {window}, a text of {} bytes in {} parts: {} words for {}; the first that differs is word {first}: {:?} for {:?}", bytes.len(), parts.len(), got.len(), want.len(), got.get(first).map(|w| (w.0, w.1.len())), want.get(first).map(|w| (w.0, w.1.len())));
            }
            cuts += parts.len() as u64;
        }
        (words, long_texts) = (words + want.len() as u64, long_texts + 1);
    }
    println!("the words of a text in parts: {cuts} cuts, {words} words, {long_texts} long texts, {long_words} with a word far too long");
    assert!(cuts > 60_000 && words > 300_000 && long_words > 40);
    // A part that ends inside a character at the END of the text is not a text.
    assert!(stream::words(&["é".as_bytes(), &"é".as_bytes()[..1]], 4).is_err());
}

// ---------------------------------------------------------------------------------------------------------------
// The matcher against Tantivy's own queries.

/// Texts of several words taken from a text: (the query text, how it was made).
fn needles(rng: &Rng, text: &str, n: usize) -> Vec<Text> {
    let chunks: Vec<&str> = text.split_whitespace().collect();
    let mut out = Vec::new();
    if chunks.is_empty() {
        return out;
    }
    for _ in 0..n {
        let from = rng.below(chunks.len());
        let len = 1 + rng.below([1, 2, 3, 6, 12][rng.below(5)]);
        let take = &chunks[from..(from + len).min(chunks.len())];
        let mut q = take.join(" ");
        if q.len() > 3_000 {
            q.truncate(floor(&q, 3_000));
        }
        match rng.below(10) {
            0 => {
                // not in the text (most of the time): two words change places, or a letter changes
                let mut words: Vec<&str> = take.to_vec();
                if words.len() > 1 {
                    words.swap(0, 1);
                    out.push(Text::phrase(words.join(" ")));
                } else {
                    out.push(Text::phrase(format!("{q}zq")));
                }
            }
            1 | 2 => out.push(Text::phrase(q)),
            3 | 4 => {
                // letters off both ends
                let (a, b) = (floor(&q, rng.below(q.len().min(4) + 1)), floor(&q, q.len() - rng.below(q.len().min(4) + 1)));
                out.push(Text::contains(if a < b { q[a..b].to_string() } else { q }));
            }
            5 | 6 => {
                let b = floor(&q, q.len() - rng.below(q.len().min(4) + 1));
                out.push(Text::prefix(if b > 0 { q[..b].to_string() } else { q }));
            }
            7 => out.push(Text::contains(take[0].chars().skip(1).take(1 + rng.below(6)).collect::<String>())),
            8 => {
                // The end of a part of the text, and a word that does not follow it: no text has it. (A word after a
                // JSON escape is two words at one position, and both end with these letters: a matcher that counts
                // them as two requirements finds this.)
                let end: String = take[0].chars().skip(1).collect();
                out.push(match rng.below(3) {
                    0 => Text::contains(format!("{end} zq9zq")),
                    1 => Text::contains(format!("{end} zq9zq zq8")),
                    _ => Text::prefix(format!("{} zq9zq", take[0])),
                });
            }
            _ => {
                // words: parts from several places of the text
                let more = chunks[rng.below(chunks.len())];
                out.push(Text::words(format!("{} {more}", take[0])));
            }
        }
    }
    out
}

/// The matcher of the streaming scan against today's queries on a small index of the store's schema: one text
/// field of one document holds the whole text as one value (what the scan of today makes), and the query that
/// `Store::build` makes for a `phrase`, a `contains`, a `prefix` or `words` finds the document, or does not. The
/// matcher says the same for the text given in parts, for each part of the query text. Made-up texts of every
/// script, with JSON escapes and words too long to index.
#[test]
fn the_matcher_is_todays_query() {
    let _one = alone();
    let dir = Dir::new("matcher");
    let store = Store::open(&dir.0, Options { commit_interval: None, durability: Durability::None, pieces: false, ..Default::default() }).unwrap();
    let schema = internals::store_schema();
    let input = schema.get_field("input").unwrap();
    let rng = Rng::new(21);
    let (mut asked, mut found, mut refused, mut by_kind) = (0, 0, 0, [0u32; 4]);
    for round in 0..160 {
        let text = material(&rng, 100 + rng.below(if round % 8 == 0 { 30_000 } else { 2_500 }), [30, 300, 5_000][round % 3]);
        let index = tantivy::Index::create_in_ram(schema.clone());
        index.tokenizers().register(internals::TOKENIZER, internals::field_analyzer());
        let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 20 << 20).unwrap();
        let mut d = tantivy::TantivyDocument::default();
        d.add_text(input, &text);
        w.add_document(d).unwrap();
        w.commit().unwrap();
        let searcher = magpiedb::internals::searcher(&index).unwrap();
        let bytes = text.as_bytes();
        for q in needles(&rng, &text, 30) {
            let filter = Filter { text: Some(q.clone()), ..Default::default() };
            let today = match stream::reference(&store, &filter) {
                Ok(today) => searcher.search(&*today, &tantivy::collector::Count),
                Err(_) => {
                    refused += 1; // no searchable word, or a hole of 64 positions: no query is made
                    continue;
                }
            };
            let Ok(today) = today else {
                refused += 1; // the word limit of several pieces
                continue;
            };
            let (parts, inside, kind): (Vec<&str>, Option<bool>, usize) = match &q {
                Text::Words(t) => (t.split_whitespace().collect(), None, 0),
                Text::Phrase(t) => (vec![t], None, 1),
                Text::Contains(t) => (vec![t], Some(true), 2),
                Text::Prefix(t) => (vec![t], Some(false), 3),
            };
            // the text in parts cut at random bytes
            let mut cut: Vec<&[u8]> = Vec::new();
            let mut at = 0;
            while at < bytes.len() {
                let n = (1 + rng.below(900)).min(bytes.len() - at);
                cut.push(&bytes[at..at + n]);
                at += n;
            }
            let window = [16, 200, 0][rng.below(3)];
            let got = parts.iter().filter(|p| !stream::whole_words(p).is_empty()).all(|p| stream::matches(&cut, p, inside, window).unwrap());
            assert_eq!(got, today == 1, "round {round}: {q:?} in a text of {} bytes: {:?}", text.len(), &text[..floor(&text, 300)]);
            (asked, found) = (asked + 1, found + today);
            by_kind[kind] += today as u32;
        }
    }
    println!("the matcher is today's query: {asked} queries, {found} found their text (words, phrase, contains, prefix: {by_kind:?}), {refused} refused by the store");
    assert!(asked > 3_000 && by_kind.iter().all(|n| *n > 150), "{asked} asked, found by kind {by_kind:?}");
    store.close().unwrap();
}

// ---------------------------------------------------------------------------------------------------------------
// Generated stores.

struct Case {
    _dir: Dir,
    store: Store,
    /// The size of the blocks of its document store.
    block: usize,
    /// The writer of pointers made the store: its pieces end between two words, and the fast search of the store
    /// (fast.rs) can be asked too. A store laid out by hand with a piece cut inside a word is outside what the fast
    /// search is built for (it searches piece by piece): only the two scans, which read whole texts, agree there.
    written: bool,
    /// The texts that were written (some belong to spans that are gone).
    texts: Vec<String>,
}

fn open(dir: &Dir, pieces: bool, block: usize) -> Store {
    Store::open(&dir.0, Options { commit_interval: None, durability: Durability::None, pieces, docstore_block_bytes: block, ..Default::default() }).unwrap()
}

/// A store that the writer of pointers fills (`Options::pieces`): traces of calls that send their history again, so
/// most texts point to pieces of earlier spans; several commits (owners in other segments), spans written again
/// with another text (hours that are rebuilt whole), a trace deleted, a span an hour later.
fn written(seed: u64) -> Case {
    let rng = Rng::new(seed);
    let dir = Dir::new("written");
    let block = [4096, 1 << 16, 1 << 20][seed as usize % 3];
    let store = open(&dir, true, block);
    let (mut texts, vocab) = (Vec::new(), [200, 3_000][seed as usize % 2]);
    let traces = 2 + rng.below(3);
    let mut all: Vec<Vec<Span>> = Vec::new();
    for t in 0..traces {
        let system = material(&rng, 600 + rng.below(3_000), vocab);
        let (mut history, mut spans) = (system.clone(), Vec::new());
        for i in 0..3 + rng.below(9) {
            let hour = if rng.chance(8) { 1 } else { 0 };
            let mut s = Span::new(format!("t{t}"), format!("s{i:02}"), ["model_generation", "tool_call"][i % 2], t as i64 * 7_200_000 + hour * 3_600_000 + i as i64);
            s.ended_at = Some(s.started_at + 1);
            history.push_str(&material(&rng, 80 + rng.below(1_500), vocab));
            s.input = if rng.chance(85) { history.clone() } else { material(&rng, 30 + rng.below(700), vocab) };
            s.output = material(&rng, 20 + rng.below(if rng.chance(20) { 6_000 } else { 900 }), vocab);
            if rng.chance(70) {
                history.push_str(&s.output);
            }
            spans.push(s);
        }
        all.push(spans);
    }
    // In turns: a few spans of each trace, a commit now and then.
    let most = all.iter().map(Vec::len).max().unwrap_or(0);
    for i in 0..most {
        for spans in &all {
            if let Some(s) = spans.get(i) {
                texts.extend([s.input.clone(), s.output.clone()]);
                store.write([s.clone()]).unwrap();
            }
        }
        if rng.chance(30) {
            store.commit().unwrap();
        }
    }
    store.commit().unwrap();
    // A span written again with another text, and one with the same texts; a trace deleted.
    for spans in &all {
        if rng.chance(50) {
            let mut s = rng.pick(spans).clone();
            if rng.chance(60) {
                s.output = material(&rng, 300 + rng.below(2_000), vocab);
                texts.push(s.output.clone());
            }
            store.upsert([s]).unwrap();
        }
    }
    if rng.chance(40) {
        store.delete_trace("t0").unwrap();
    }
    store.commit().unwrap();
    Case { _dir: dir, store, block, written: true, texts }
}

/// A store laid out by hand (`testing::BY_HAND`): the pieces of a text are cut at ANY byte between two characters
/// (inside a word, after a backslash), a text can be pointers only, point to a piece of its own (of the same text
/// or of the other one), have one value of many kilobytes, and end bytes of any kind. What the writer of pointers
/// never makes, and a reader must still put together as the reference does.
fn by_hand(seed: u64) -> Case {
    let rng = Rng::new(seed ^ 0xABCD);
    let dir = Dir::new("by-hand");
    let block = [4096, 1 << 15, 1 << 20][seed as usize % 3];
    let store = open(&dir, false, block);
    let (mut texts, mut next) = (Vec::new(), 1u64);
    let vocab = [60, 2_000][seed as usize % 2];
    for t in 0..2 + rng.below(3) {
        // The pieces that the spans of this trace (one hour) own so far.
        let mut pool: Vec<(u64, String)> = Vec::new();
        for i in 0..3 + rng.below(10) {
            let mut s = Span::new(format!("h{t}"), format!("s{i:02}"), ["model_generation", "tool_call"][i % 2], t as i64 * 3_600_000 + i as i64);
            s.ended_at = Some(s.started_at + 1);
            let mut layouts: [Option<HandText>; 2] = [None, None];
            let mut own: Vec<(u64, String)> = Vec::new();
            // The output can point to a piece of the input of its span, and each text to an earlier piece of its own.
            let counts = [1 + rng.below(9), rng.below(6)];
            let source = material(&rng, 400 + rng.below(if rng.chance(12) { 300_000 } else { 6_000 }), vocab);
            let mut at = 0;
            for which in 0..2 {
                if counts[which] == 0 {
                    if which == 1 && rng.chance(50) {
                        s.output = material(&rng, 10 + rng.below(300), vocab); // a plain text, no layout
                        texts.push(s.output.clone());
                    }
                    continue;
                }
                let (mut text, mut layout) = (String::new(), HandText { first: next, pieces: Vec::new() });
                for _ in 0..counts[which] {
                    let from_pool = !pool.is_empty() && rng.chance(45);
                    let from_own = !own.is_empty() && rng.chance(10);
                    if from_pool || from_own {
                        let (n, bytes) = if from_own { rng.pick(&own).clone() } else { rng.pick(&pool).clone() };
                        text.push_str(&bytes);
                        layout.pieces.push(HandPiece::Pointer(n, bytes.len()));
                    } else {
                        let left = source.len() - at;
                        let len = if left < 8 { 0 } else { 1 + rng.below([40, 400, 3_000, left][rng.below(4)].min(left)) };
                        let end = floor(&source, at + len).max(at);
                        if end == at {
                            continue; // the source is used up
                        }
                        let bytes = &source[at..end];
                        at = end;
                        text.push_str(bytes);
                        layout.pieces.push(HandPiece::Own(bytes.len()));
                        own.push((next, bytes.to_string()));
                        next += 1;
                    }
                }
                if layout.pieces.is_empty() {
                    continue;
                }
                // End bytes: none, signs, or (what no writer makes) words.
                text.push_str(["", "", " .\n", "?!", " end words"][rng.below(5)]);
                texts.push(text.clone());
                layouts[which] = Some(layout);
                *[&mut s.input, &mut s.output][which] = text;
            }
            if layouts.iter().all(Option::is_none) && s.input.is_empty() && s.output.is_empty() {
                continue;
            }
            testing::BY_HAND.with_borrow_mut(|m| m.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push_back(layouts));
            store.write([s]).unwrap();
            pool.extend(own);
            if rng.chance(25) {
                store.commit().unwrap();
            }
        }
    }
    store.close().unwrap();
    testing::BY_HAND.with_borrow_mut(|m| m.clear());
    // The close waits for the merges, so the scans of a seed read the same segments in every run. Before, a merge that ended
    // after the last commit was not seen, and no scan had so many blocks in one segment that the pool let one go.
    let store = open(&dir, false, block);
    assert!(store.segment_count() < 8, "seed {seed}: {} segments, a merge is not done", store.segment_count());
    Case { _dir: dir, store, block, written: false, texts }
}

#[derive(Default)]
struct Tally {
    queries: u64,
    with_spans: u64,
    spans: u64,
    refused_alike: u64,
    /// The scan of today refused for the words of one batch, and answered with a batch for each text.
    batch_refusals: u64,
    /// .. and refused with a batch for each text too.
    text_refusals: u64,
    texts_read: u64,
    /// The runs where the texts read by the two scans were compared.
    compared_reads: u64,
    /// The workspace of the run is a small one: a run may end with the error that names the workspace.
    small: bool,
    /// The runs that ended so, and the runs with a small workspace that answered.
    no_room: u64,
    small_answers: u64,
    /// The filters whose reference was the fast search (the reader budget of the store as it is).
    fast: u64,
    by_way: BTreeMap<String, u64>,
}

impl Tally {
    /// The counts of another run (`small` is of one run, not a count).
    fn add(&mut self, t: Tally) {
        let Tally { queries, with_spans, spans, refused_alike, batch_refusals, text_refusals, texts_read, compared_reads, small: _, no_room, small_answers, fast, by_way } = t;
        self.queries += queries;
        self.with_spans += with_spans;
        self.spans += spans;
        self.refused_alike += refused_alike;
        self.batch_refusals += batch_refusals;
        self.text_refusals += text_refusals;
        self.texts_read += texts_read;
        self.compared_reads += compared_reads;
        self.no_room += no_room;
        self.small_answers += small_answers;
        self.fast += fast;
        for (way, n) in by_way {
            *self.by_way.entry(way).or_default() += n;
        }
    }
}

fn is_word_limit(e: &Error) -> bool {
    matches!(e, Error::InvalidQuery(m) if m.contains("different words in one segment"))
}

/// The parts of the text conditions of a filter (each is a scan of the input and one of the output).
fn text_parts(f: &Filter) -> usize {
    let own = f.text.as_ref().map_or(0, |t| match t {
        Text::Words(t) => t.split_whitespace().filter(|p| !stream::whole_words(p).is_empty()).count(),
        _ => 1,
    });
    own + f.and.iter().map(text_parts).sum::<usize>() + f.or.iter().flatten().map(text_parts).sum::<usize>() + f.not.iter().map(|n| text_parts(n)).sum::<usize>()
}

/// One query by one way, with the scans of today and with the streaming scan: the same documents, and (`reads`) the
/// same texts read. A query that both refuse is refused by the same error.
///
/// `reads` is false for a query with two text parts or more. Tantivy makes the scorers of an AND one after the
/// other and stops at the first document that none of them can have (`boolean_weight.rs`,
/// `create_aligned_scorers_for_intersection`); how far a scorer says it can skip depends on its kind, so with
/// another kind of scorer for the first part the second part is asked for other segments. The answers are the
/// same; the count of the texts read is not.
fn same(store: &Store, today: &dyn Query, streaming: &dyn Query, way: Option<Way>, reads: bool, what: &str, tally: &mut Tally) {
    let run = |q: &dyn Query| -> (Result<Vec<(u32, u32)>>, [u64; 3]) {
        let before = testing::scan_read(store);
        let out = match way {
            Some(way) => stream::docs(store, q, way),
            None => stream::count(store, q, 1).map(|n| vec![(u32::MAX, n as u32)]),
        };
        let after = testing::scan_read(store);
        (out, std::array::from_fn(|i| after[i].wrapping_sub(before[i])))
    };
    let (want, read_today) = run(today);
    let (got, read_stream) = run(streaming);
    let name = match way {
        Some(Way::Danger(_)) => "scorer_danger".to_string(),
        Some(way) => format!("{way:?}"),
        None => "count".to_string(),
    };
    *tally.by_way.entry(name).or_default() += 1;
    match (want, got) {
        (Ok(want), Ok(got)) => {
            assert!(got == want, "{what}, {way:?}: the streaming scan found {} documents, the scan of today {}; the first that differs: {:?}", got.len(), want.len(), got.iter().zip(&want).find(|(a, b)| a != b));
            if reads {
                assert_eq!(read_stream, read_today, "{what}, {way:?}: [texts, bytes, the sum of the texts] that the two scans read");
                tally.compared_reads += 1;
            }
            tally.small_answers += u64::from(tally.small);
            tally.with_spans += u64::from(!want.is_empty() && want[0] != (u32::MAX, 0));
            tally.spans += want.len() as u64;
            tally.texts_read += read_stream[0];
        }
        (Err(a), Err(b)) => {
            assert_eq!(a.to_string(), b.to_string(), "{what}, {way:?}: both refuse, by the same error");
            tally.refused_alike += 1;
        }
        (Err(a), Ok(got)) if is_word_limit(&a) => {
            // The small index of one batch of the scan of today had more words for the pieces than the limit: a
            // refusal of the batch, not of the segment (today's query, which both ask first, did not refuse). With
            // a batch for each text the reference answers, and the answer is the streaming scan's.
            let was = testing::scan_batch_bytes(store, 1);
            let again = match way {
                Some(way) => stream::docs(store, today, way),
                None => stream::count(store, today, 1).map(|n| vec![(u32::MAX, n as u32)]),
            };
            testing::scan_batch_bytes(store, was);
            match again {
                Ok(want) => {
                    assert!(got == want, "{what}, {way:?}: after a refusal of one batch");
                    tally.batch_refusals += 1;
                }
                Err(e) => {
                    assert!(is_word_limit(&e), "{what}: {e}");
                    tally.text_refusals += 1;
                }
            }
        }
        // A small workspace: no room is an error that says so, never an answer.
        (Ok(_), Err(e)) if tally.small && e.to_string().contains("the scan search has no room") => tally.no_room += 1,
        (want, got) => panic!("{what}, {way:?}: the scan of today gave {:?}, the streaming scan {:?}", want.map(|w| w.len()).map_err(|e| e.to_string()), got.map(|g| g.len()).map_err(|e| e.to_string())),
    }
    tally.queries += 1;
}

/// The filters of one case: text conditions of every mode from the texts of the store, alone and with other
/// conditions.
fn filters(rng: &Rng, texts: &[String], n: usize) -> Vec<Filter> {
    let mut out = Vec::new();
    let long: Vec<&String> = texts.iter().filter(|t| t.len() >= 256).collect();
    for _ in 0..n {
        let text = if !long.is_empty() && rng.chance(80) { *rng.pick(&long) } else { rng.pick(texts) };
        for q in needles(rng, text, 2) {
            let plain = Filter { text: Some(q), ..Default::default() };
            out.push(match rng.below(12) {
                0 => Filter { kind: Some("tool_call".into()), ..plain },
                1 => Filter { not: Some(Box::new(plain)), ..Default::default() },
                2 => Filter { or: Some(vec![plain, Filter { kind: Some("tool_call".into()), ..Default::default() }]), ..Default::default() },
                3 => {
                    let from = rng.pick(texts);
                    let other = needles(rng, from, 1).pop().map(|q| Filter { text: Some(q), ..Default::default() }).unwrap_or_default();
                    Filter { and: vec![plain, other], ..Default::default() }
                }
                _ => plain,
            });
        }
    }
    out
}

/// A workspace of the kind `how`: the budget of the design; 6 MiB with a window of 61 bytes; a SMALL one (three
/// blocks of the store and 512 kB: the pool must let blocks go, and a span that is a large block alone can have no
/// room). Every second one keeps the matches of a segment as a list (a small segment has the bits at once).
fn workspace(how: usize, block: usize) -> Arc<Workspace> {
    let ws = Workspace::new([BUDGET, 6 << 20, 3 * block + (512 << 10)][how % 3]);
    ws.set_window([0, 61, 900][how % 3]);
    ws.set_list_only(how % 2 == 1);
    ws
}

/// Every filter of a case with both scans, by the ways that Tantivy asks a weight: a collector over the whole
/// query, a count, and each scan alone by its scorer (walked, and walked by seeks), `for_each`,
/// `for_each_pruning`, `scorer_danger` and `count`. With the candidates of a store (the texts with a pointer) and
/// with the test switch of the scan (every cut text).
///
/// THE REFERENCE. Since gate 4 a text with a pointer is answered by the fast search (fast.rs), and by the scan of
/// scan.rs only when the fast search has no room. So the store gets a reader budget of one byte: the fast search
/// has no room, and the reference is the scan of scan.rs (whole texts in a small index), whose reads are compared.
/// On a store that the writer of pointers made, every fifth filter runs against the query of the store as it is,
/// with the reader budget of the store as it is: then the count of the word limit and the fast prefix of gate 5 and
/// the fast search of gate 4 answer, a third answer to the same question (the texts read are not compared: they
/// read none; a refusal for the word limit there is counted, the streaming scan alone has no such count in front of
/// it). Not on a store laid out by hand (`Case::written`): those ways search piece by piece.
fn check(case: &Case, seed: u64, tally: &mut Tally, counts: &mut [u64; NAMES.len()]) {
    let rng = Rng::new(seed ^ 0x5EED);
    let store = &case.store;
    for (i, filter) in filters(&rng, &case.texts, 14).into_iter().enumerate() {
        for every in [false, true] {
            let fast = case.written && i % 5 == 4 && !every;
            let budget = testing::state_budget(store, if fast { 0 } else { 1 });
            let was = testing::scan_search(store, every);
            let ws = workspace(i + usize::from(every), case.block);
            tally.small = (i + usize::from(every)) % 3 == 2;
            // A turn of the scan lock for each text, or for 4 MiB of text.
            let run_bytes = testing::scan_batch_bytes(store, if i % 4 == 3 { 1 } else { 0 });
            let what = format!("seed {seed}, filter {i} ({:?}), every cut text: {every}", filter.text.as_ref().map(|t| match t {
                Text::Words(t) => ("words", t.len()),
                Text::Phrase(t) => ("phrase", t.len()),
                Text::Contains(t) => ("contains", t.len()),
                Text::Prefix(t) => ("prefix", t.len()),
            }));
            // Against the fast search: the query of the store as it is (a narrowed level too).
            let reference = if fast { testing::query(store, &filter) } else { stream::reference(store, &filter) };
            match (reference, stream::query(store, &filter, &ws)) {
                (Ok(today), Ok(streaming)) => {
                    let one_part = text_parts(&filter) == 1 && !fast;
                    tally.fast += u64::from(fast);
                    same(store, &*today, &*streaming, Some(Way::Collect), one_part, &what, tally);
                    same(store, &*today, &*streaming, None, one_part, &what, tally);
                    if filter.text.is_some() {
                        let which = rng.below(2);
                        let (today, streaming) = (stream::scan_alone(store, &filter, which, None).unwrap(), stream::scan_alone(store, &filter, which, Some(&ws)).unwrap());
                        let way = [Some(Way::Scorer), Some(Way::Seek), Some(Way::Each), Some(Way::Pruning), Some(Way::Danger(rng.below(40) as u32)), Some(Way::Collect), None][(i + usize::from(every)) % 7];
                        same(store, &*today, &*streaming, way, !fast, &format!("{what}, the scan of text {which} alone"), tally);
                    }
                }
                (Err(a), Err(b)) => {
                    assert_eq!(a.to_string(), b.to_string(), "{what}: both refuse to make the query");
                    tally.refused_alike += 1;
                }
                (Ok(_), Err(e)) if tally.small && e.to_string().contains("the scan search has no room") => tally.no_room += 1,
                (a, b) => panic!("{what}: the query of today {:?}, the streaming one {:?}", a.map(drop).map_err(|e| e.to_string()), b.map(drop).map_err(|e| e.to_string())),
            }
            assert!(ws.peak() <= ws.limit(), "{what}: the workspace held {} of {}", ws.peak(), ws.limit());
            for (sum, n) in counts.iter_mut().zip(ws.counts()) {
                *sum += n;
            }
            testing::scan_batch_bytes(store, run_bytes);
            testing::scan_search(store, was);
            testing::state_budget(store, budget);
        }
    }
}

/// `check` for the stores of all these seeds, and the sums of what each counted.
fn check_all(seeds: u64, make: fn(u64) -> Case) -> (Tally, [u64; NAMES.len()]) {
    let (mut all, mut counts) = (Tally::default(), [0u64; NAMES.len()]);
    for (t, c) in each_seed(seeds, |seed| {
        let (mut tally, mut counts) = (Tally::default(), [0u64; NAMES.len()]);
        check(&make(seed), seed, &mut tally, &mut counts);
        (tally, counts)
    }) {
        all.add(t);
        counts.iter_mut().zip(c).for_each(|(sum, n)| *sum += n);
    }
    (all, counts)
}

/// The seeds of a test: all of them, or the first `GATE6_SEEDS` (a run of a planted bug). True: all.
fn seeds(all: u64) -> (u64, bool) {
    match std::env::var("GATE6_SEEDS").ok().and_then(|n| n.parse::<u64>().ok()) {
        Some(n) if n < all => (n, false),
        _ => (all, true),
    }
}

fn print(name: &str, tally: &Tally, counts: &[u64; NAMES.len()]) {
    println!(
        "{name}: {} runs of a query ({} with spans, {} spans in all), {} refused alike, {} refused by the scan of today for one batch and answered with a batch for each text, {} refused for one text; {} texts read by the streaming scan, the texts read compared in {} runs; with a small workspace {} runs answered and {} had no room; {} filters against the fast search; by way {:?}",
        tally.queries, tally.with_spans, tally.spans, tally.refused_alike, tally.batch_refusals, tally.text_refusals, tally.texts_read, tally.compared_reads, tally.small_answers, tally.no_room, tally.fast, tally.by_way
    );
    for (name, n) in NAMES.iter().zip(counts) {
        println!("    {n:>12}  {name}");
    }
}

/// Stores that the writer of pointers made (24 seeds): every answer of the streaming scan is the answer of the scan
/// of today, and the two read the same texts.
#[test]
fn the_streaming_scan_is_the_scan_of_today_on_written_stores() {
    let _one = alone();
    let (seeds, all) = seeds(24);
    let (tally, counts) = check_all(seeds, written);
    print("written stores", &tally, &counts);
    if !all {
        return; // fewer seeds (a run of a planted bug): the answers were compared, the floors are for the whole run
    }
    // The floors: a generator that can make a shape is no proof that it does.
    assert!(tally.queries > 1_500 && tally.with_spans > 500 && tally.texts_read > 10_000 && tally.compared_reads > 1_000, "{} runs, {} with spans, {} texts, the texts read compared in {}", tally.queries, tally.with_spans, tally.texts_read, tally.compared_reads);
    assert!(counts[3] > 20_000, "{} pointer pieces were read", counts[3]);
    assert!(tally.by_way.values().all(|n| *n > 60), "{:?}", tally.by_way);
}

/// Stores laid out by hand (40 seeds): pieces cut at any byte, pointers to the span itself, texts of pointers only,
/// values of many kilobytes, end bytes with words.
#[test]
fn the_streaming_scan_is_the_scan_of_today_on_stores_by_hand() {
    let _one = alone();
    let (seeds, all) = seeds(40);
    let (tally, counts) = check_all(seeds, by_hand);
    print("stores by hand", &tally, &counts);
    if !all {
        return;
    }
    assert!(counts[7] > 0 && tally.small_answers > 500, "{} blocks were dropped for room, {} runs with a small workspace answered", counts[7], tally.small_answers);
    assert!(tally.queries > 2_500 && tally.with_spans > 800 && tally.texts_read > 10_000 && tally.compared_reads > 1_500, "{} runs, {} with spans, {} texts, the texts read compared in {}", tally.queries, tally.with_spans, tally.texts_read, tally.compared_reads);
    assert!(counts[3] > 5_000 && counts[18] > 0 && counts[19] > 0, "{} pointer pieces, {} long words, {} rounds with no plain sign near the end", counts[3], counts[18], counts[19]);
    assert!(tally.by_way.values().all(|n| *n > 100), "{:?}", tally.by_way);
}

// ---------------------------------------------------------------------------------------------------------------
// Memory.

fn hand_span(trace: &str, id: String, at: i64, first: u64, pieces: &[(Option<u64>, &str)]) -> (Span, HandText) {
    let mut s = Span::new(trace, id, "model_generation", at);
    let mut layout = HandText { first, pieces: Vec::new() };
    for (to, text) in pieces {
        s.input.push_str(text);
        layout.pieces.push(match to {
            None => HandPiece::Own(text.len()),
            Some(n) => HandPiece::Pointer(*n, text.len()),
        });
    }
    (s, layout)
}

/// Repeats `unit(k)` for k = 0, 1, .. until the text has about `bytes` bytes (ends with a space).
fn fill(bytes: usize, unit: impl Fn(usize) -> String) -> String {
    let mut t = String::new();
    let mut k = 0;
    while t.len() < bytes {
        t.push_str(&unit(k));
        k += 1;
    }
    let cut = floor(&t, bytes.min(t.len()) - 1);
    t.truncate(cut);
    t + " "
}

/// One kind of text for the tests of memory: its spans with the layouts of their inputs, a query that the scan
/// answers, and the spans it finds.
struct Kind {
    name: &'static str,
    spans: Vec<(Span, HandText)>,
    query: Text,
    finds: u64,
    /// The scan of today is run too (not for the largest texts: it would take hundreds of megabytes).
    today: bool,
    /// The scan of today is expected over the budget (the reason for this step).
    over: bool,
    /// With a workspace of 12 MiB a block of the store has no room: a document is read as a stream.
    stream: bool,
    /// One run of texts reads from far more blocks than the pool keeps.
    pool: bool,
}

/// `n` texts of about `bytes` bytes each: a pointer to the piece of one owner, then a piece of its own.
fn kind(name: &'static str, n: usize, bytes: usize, owner: String, own: impl Fn(usize, usize) -> String, query: Text, finds: u64) -> Kind {
    let mut spans = vec![hand_span("t", "owner".into(), 0, 1, &[(None, &owner)])];
    for i in 0..n {
        spans.push(hand_span("t", format!("s{i}"), 1 + i as i64, 10 + i as u64, &[(Some(1), &owner), (None, &own(i, bytes - owner.len()))]));
    }
    Kind { name, spans, query, finds, today: true, over: false, stream: false, pool: false }
}

/// The kinds of F67 (the bytes of one batch of the reference scan by kind of text), the two shapes of F69, a
/// span of 30 MB (F35), and a segment where every candidate matches. One kind is made at a time: the texts of all
/// of them are 200 MB.
const KINDS: usize = 11;
/// The text of 6 MB of F67.
const SIX_MB: usize = 4;

fn make(i: usize) -> Kind {
    let han = "人人生而自由在尊嚴和權利上一律平等他們賦有理性和良心並應以兄弟關係的精神相對待";
    let b = backslash();
    let any = u64::MAX; // the count is the count of the scan of today
    match i {
        0 => kind("few words, many times: 40 texts of 100 kB", 40, 100_000, fill(1_000, |_| "alpha beta gamma delta ".into()), |_, n| fill(n, |_| "alpha beta gamma delta ".into()), Text::phrase("delta alpha beta"), any),
        1 => kind("many different words: 40 texts of 100 kB", 40, 100_000, fill(1_000, |k| format!("own{k}x ")), |i, n| fill(n, |k| format!("w{i}x{k}y ")), Text::phrase("w7x100y w7x101y"), 1),
        2 => kind("Han: 40 texts of 100 kB", 40, 100_000, fill(1_000, |k| han.chars().nth(k % 38).unwrap().to_string()), |i, n| fill(n, |k| han.chars().nth((k * 7 + i) % 38).unwrap().to_string()), Text::phrase("生而自由"), any),
        3 => kind("escape variants: 40 texts of 100 kB", 40, 100_000, fill(1_000, |k| format!(r#""k{k}":"x{b}nRefund{k} y{b}tTab{k}" "#)), |i, n| fill(n, |k| format!(r#""k{i}_{k}":"x{b}nRefund{k} y{b}tTab{i}" "#)), Text::phrase(format!("x{b}nRefund7 y")), any),
        SIX_MB => Kind { over: true, ..kind("one text of 6 MB (F67: 115 MB with the scan of today)", 1, 6_000_000, fill(1_000, |k| format!("own{k}x ")), |_, n| fill(n, |k| format!("big{k}z ")), Text::phrase("big100z big101z"), 1) },
        5 => Kind { over: true, ..kind("one text of 12 MB, every word another one", 1, 12_000_000, fill(1_000, |k| format!("own{k}x ")), |_, n| fill(n, |k| format!("big{k}z ")), Text::phrase("big100z big101z"), 1) },
        6 => kind("31 texts of 1 MB, few different words (F69)", 31, 1_000_000, fill(1_000, |k| format!("w{} ", k % 50)), |i, n| fill(n, |k| format!("w{} ", (k * 7 + i) % 50)), Text::phrase("w7 w14 w21"), any),
        7 => kind("every candidate matches: 20,000 texts of 1.2 kB", 20_000, 1_200, fill(1_000, |k| format!("own{k}x ")), |i, n| fill(n, |k| format!("t{i}k{k} ")), Text::phrase("own3x own4x"), 20_001),
        8 => {
            // A large map: 5,000 owners in the trace and hour, 20 texts of 200 pointers each.
            let mut large = Kind { name: "a large map: 5,000 owners in one trace and hour, 20 texts of 200 pointers", spans: Vec::new(), query: Text::phrase("piece4949 of the"), finds: any, today: true, over: false, stream: false, pool: false };
            let piece = |o: u64| format!("piece{o} of the trace with many owners and a few more words ");
            for i in 0..5_000u64 {
                large.spans.push(hand_span("t", format!("owner{i}"), i as i64, 1 + i, &[(None, &piece(i))]));
            }
            for k in 0..20u64 {
                let texts: Vec<String> = (0..200u64).map(|j| piece((k * 250 + j) % 5_000)).collect();
                let pieces: Vec<(Option<u64>, &str)> = (0..200u64).map(|j| (Some(1 + (k * 250 + j) % 5_000), texts[j as usize].as_str())).collect();
                large.spans.push(hand_span("t", format!("p{k}"), 10_000 + k as i64, 100_000 + k, &pieces));
            }
            large
        }
        9 => {
            // Pointers into 40 blocks: 40 owners of 1 MB each (a block of the store each), and 20 texts that point
            // to a piece of 1 kB of every owner. One run of texts reads them all, and each block is unpacked for
            // 1 kB of it: the pool keeps 8 MiB of blocks, not all 40.
            let mut k = Kind { name: "pointers into 40 blocks of 1 MB: 20 texts of 40 pointers", spans: Vec::new(), query: Text::phrase("o7k3 o7k4"), finds: any, today: true, over: false, stream: false, pool: true };
            let small: Vec<String> = (0..40).map(|o| fill(1_000, |w| format!("o{o}k{w} "))).collect();
            for (o, piece) in small.iter().enumerate() {
                let large = fill(1_000_000, |w| format!("l{o}w{} ", w % 3_000));
                k.spans.push(hand_span("t", format!("owner{o}"), o as i64, 1 + 2 * o as u64, &[(None, piece), (None, &large)]));
            }
            for t in 0..20u64 {
                let pieces: Vec<(Option<u64>, &str)> = (0..40).map(|o| (Some(1 + 2 * ((o + t as usize) % 40) as u64), small[(o + t as usize) % 40].as_str())).collect();
                k.spans.push(hand_span("t", format!("p{t}"), 1_000 + t as i64, 100_000 + t, &pieces));
            }
            k
        }
        _ => {
            // A span of 30 MB whose text is 600 own pieces of 50 kB, every word another one, and a span that points
            // to all of them (F35's large span, F69's first shape). Not more pieces: the writer by hand looks at every
            // word of the text for each piece (30,000 pieces took it 50 minutes).
            let pieces: Vec<String> = (0..600).map(|p| fill(50_000, |k| format!("p{p}w{k} "))).collect();
            let owner: Vec<(Option<u64>, &str)> = pieces.iter().map(|p| (None, p.as_str())).collect();
            let mut pointer: Vec<(Option<u64>, &str)> = pieces.iter().enumerate().map(|(i, p)| (Some(1 + i as u64), p.as_str())).collect();
            pointer.push((None, "and one piece of its own at the end "));
            Kind { name: "a span of 30 MB in 600 own pieces, and a span that points to all of them", spans: vec![hand_span("t", "owner".into(), 0, 1, &owner), hand_span("t", "pointer".into(), 1, 100_000, &pointer)], query: Text::phrase("p599w3 p599w4"), finds: 2, today: false, over: false, stream: true, pool: false }
        }
    }
}

/// What one kind took: the store, read-only (no writer thread allocates while a call is counted).
struct Measured {
    name: &'static str,
    text_bytes: usize,
    finds: u64,
    /// The first streaming count after the open, the second, and the reservations of the workspace at their peak.
    cold: usize,
    warm: usize,
    reserved: usize,
    counts: [u64; NAMES.len()],
    /// The same count with a workspace of 12 MiB: its peak, its reservations, its counts.
    small: Option<(usize, usize, [u64; NAMES.len()])>,
    today: Option<usize>,
    over: bool,
    stream: bool,
    pool: bool,
}

fn measure(k: Kind) -> Measured {
    let dir = Dir::new("memory");
    let st = open(&dir, false, 1 << 20);
    testing::BY_HAND.with_borrow_mut(|m| {
        for (s, l) in &k.spans {
            m.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push_back([Some(l.clone()), None]);
        }
    });
    // The texts with a pointer: what the scan reads for one count ([texts, bytes, the sum of the texts]).
    let pointed: Vec<&Span> = k.spans.iter().filter(|(_, l)| l.pieces.iter().any(|p| matches!(p, HandPiece::Pointer(..)))).map(|(s, _)| s).collect();
    let want_read = [pointed.len() as u64, pointed.iter().map(|s| s.input.len() as u64).sum(), pointed.iter().fold(0u64, |sum, s| sum.wrapping_add(testing::text_sum(&s.input)))];
    let text_bytes = want_read[1] as usize;
    st.write(k.spans.into_iter().map(|(s, _)| s)).unwrap();
    st.commit().unwrap();
    testing::BY_HAND.with_borrow_mut(|m| m.clear());
    st.close().unwrap();
    let st = Store::open(&dir.0, Options { read_only: true, ..Default::default() }).unwrap();
    // The reference is the scan of scan.rs: the fast search of this store has no room (a reader budget of one byte).
    testing::state_budget(&st, 1);
    let f = Filter { text: Some(k.query.clone()), ..Default::default() };
    let count = |limit: usize| {
        let ws = Workspace::new(limit);
        let read = testing::scan_read(&st);
        let (found, peak) = peak_of(|| stream::count(&st, &*stream::query(&st, &f, &ws).unwrap(), 1).unwrap());
        let now = testing::scan_read(&st);
        let read: [u64; 3] = std::array::from_fn(|i| now[i].wrapping_sub(read[i]));
        // The scan read each text with a pointer once, whole: its bytes and the sum over them are those written.
        assert_eq!(read, want_read, "{}: [texts, bytes, the sum of the texts] of one count with a workspace of {limit}", k.name);
        assert_eq!(ws.used(), 0, "{}: nothing is reserved after the call", k.name);
        (found, peak, ws)
    };
    let (found, cold, _) = count(BUDGET);
    let (again, warm, ws) = count(BUDGET);
    assert_eq!(found, again);
    let today = k.today.then(|| {
        let (n, peak) = peak_of(|| stream::count(&st, &*stream::reference(&st, &f).unwrap(), 1).unwrap());
        assert_eq!(n, found, "{}: the count of the scan of today", k.name);
        peak
    });
    assert!(k.finds == u64::MAX || found == k.finds, "{}: found {found} spans, not {}", k.name, k.finds);
    // The largest texts again in a workspace of 12 MiB: the block of 30 MB has no room, and is read as a stream.
    let small = (text_bytes >= 6_000_000).then(|| {
        let (n, peak, ws) = count(12 << 20);
        assert_eq!(n, found, "{}: the count with a workspace of 12 MiB", k.name);
        (peak, ws.peak(), ws.counts())
    });
    println!(
        "{}: {text_bytes} text bytes with a pointer, {found} spans found. The streaming scan: {cold} bytes at the peak of the first count, {warm} of the second, {} reserved at most. {} {}",
        k.name,
        ws.peak(),
        today.map_or("The scan of today: not run.".into(), |t| format!("The scan of today: {t} bytes.")),
        small.map_or(String::new(), |(peak, reserved, counts)| format!("With a workspace of 12 MiB: {peak} bytes, {reserved} reserved, {} documents read as a stream.", counts[8]))
    );
    st.close().unwrap();
    Measured { name: k.name, text_bytes, finds: found, cold, warm, reserved: ws.peak(), counts: ws.counts(), small, today, over: k.over, stream: k.stream, pool: k.pool }
}

/// What a streaming count may have in use outside its workspace: today's query, the handles that Tantivy opens for
/// a segment and keeps (word lists, columns), a store reader. Measured below for each kind; 4 MiB holds them all.
const OUTSIDE: usize = 4 << 20;

/// THE BOUND. For each kind of text: one count of a text condition that the streaming scan answers has, at its
/// peak, no more bytes in use than the workspace reserved plus `OUTSIDE`, and under the budget of 64 MiB. The texts
/// of 6 MB and more are counted again with a workspace of 12 MiB, where the block of the 30 MB span has no room and
/// is read as a stream. The scan of today on the same store and query: over the budget for the two kinds that the
/// design names as the reason for this step (FAILING FIRST: `the_scan_of_today_holds_the_budget` is this bound on
/// the scan of today, and fails).
#[test]
fn the_streaming_scan_holds_the_budget() {
    let _one = alone();
    let mut rows = Vec::new();
    // `GATE6_KINDS=4,7`: only these kinds (the planted bugs run one or two).
    let only: Option<Vec<usize>> = std::env::var("GATE6_KINDS").ok().map(|k| k.split(',').filter_map(|n| n.parse().ok()).collect());
    for i in (0..KINDS).filter(|i| only.as_ref().is_none_or(|o| o.contains(i))) {
        let m = measure(make(i));
        assert!(m.cold <= BUDGET && m.warm <= BUDGET, "{}: {} bytes at the peak, over the budget of {BUDGET}", m.name, m.cold.max(m.warm));
        assert!(m.warm <= m.reserved + OUTSIDE && m.cold <= m.reserved + OUTSIDE, "{}: {} bytes in use at the peak (first count {}), {} reserved: more than {OUTSIDE} outside the workspace", m.name, m.warm, m.cold, m.reserved);
        if let Some((peak, reserved, counts)) = m.small {
            assert!(reserved <= 12 << 20 && peak <= reserved + OUTSIDE, "{}: with a workspace of 12 MiB, {peak} bytes at the peak and {reserved} reserved", m.name);
            assert!(!m.stream || counts[8] > 0, "{}: the block of 30 MB was read as a stream", m.name);
        }
        // The pool keeps 8 MiB of blocks: with the two blocks in work and the buffers of the scan, under 12 MiB.
        assert!(!m.pool || (m.reserved <= 12 << 20 && m.counts[7] > 20), "{}: {} bytes reserved at most, {} blocks dropped from the pool", m.name, m.reserved, m.counts[7]);
        if m.over {
            assert!(m.today.is_some_and(|t| t > BUDGET), "{}: the scan of today took {:?} bytes: the case does not show the bound", m.name, m.today);
        }
        rows.push(m);
    }
    assert!(only.is_some() || rows.iter().any(|m| m.counts[17] > 0), "a result was kept as a bit set");
    if let Ok(path) = std::env::var("GATE6_SCAN_OUT") {
        let named = |c: &[u64; NAMES.len()]| NAMES.iter().zip(c).map(|(n, v)| (n.to_string(), serde_json::json!(v))).collect::<serde_json::Map<_, _>>();
        let kinds: Vec<serde_json::Value> = rows
            .iter()
            .map(|m| {
                serde_json::json!({
                    "kind": m.name, "text_bytes_with_a_pointer": m.text_bytes, "spans_found": m.finds,
                    "streaming_scan": {"peak_bytes_first_count": m.cold, "peak_bytes_second_count": m.warm, "reserved_at_most": m.reserved, "in_use_outside_the_workspace": m.cold.max(m.warm).saturating_sub(m.reserved), "counts": named(&m.counts)},
                    "streaming_scan_workspace_12_MiB": m.small.map(|(peak, reserved, counts)| serde_json::json!({"peak_bytes": peak, "reserved_at_most": reserved, "counts": named(&counts)})),
                    "scan_of_today_peak_bytes": m.today, "scan_of_today_over_the_budget": m.today.map(|t| t > BUDGET),
                })
            })
            .collect();
        let result = serde_json::json!({
            "what": "Gate 6 step 4 (ANU-72): the bytes in use at the peak of one count of a text condition, by kind of text, with the streaming scan (crates/core/src/scan_stream.rs, a workspace of 64 MiB) and with the scan of today (the reference of the tests, scan_reference.rs) on the same read-only store and query. Counted by an allocator of the test (crates/core/tests/gate6_scan.rs, the_streaming_scan_holds_the_budget): the peak of the bytes in use in the whole process during the call, minus the bytes in use before it. No times.",
            "limits": "One machine, one run. Stores laid out by hand (testing::BY_HAND): made-up words, never a text of a data set. One segment, a store opened read-only, zstd 9 and blocks of 1 MiB (the defaults). A count of allocated bytes as the allocator is asked for them: no stack, no mapped file, no slack of the allocator, and not what the zstd library allocates for itself while Tantivy unpacks a whole block. The scan of today is not run for the span of 30 MB.",
            "budget_bytes": BUDGET, "allowed_outside_the_workspace_bytes": OUTSIDE,
            "kinds": kinds,
        });
        std::fs::write(path, serde_json::to_string_pretty(&result).unwrap() + "\n").unwrap();
    }
}

/// FAILING FIRST: the bound of `the_streaming_scan_holds_the_budget` on the scan of today, for the text of 6 MB of
/// F67. It fails (run it to see the number): `cargo test --release -p magpiedb --test gate6_scan
/// the_scan_of_today_holds_the_budget -- --ignored --nocapture`.
#[test]
#[ignore]
fn the_scan_of_today_holds_the_budget() {
    let _one = alone();
    let m = measure(make(SIX_MB));
    let today = m.today.unwrap();
    assert!(today <= BUDGET, "{}: the scan of today has {today} bytes in use at the peak of one count, over the budget of {BUDGET}; the streaming scan {}", m.name, m.cold.max(m.warm));
}

/// A store for the tests of pressure: blocks of 4 kB, two traces, owners in several blocks and segments, one
/// document of 60 kB (a block alone), texts of pointers to many owners.
fn pressed() -> (Case, Vec<Filter>) {
    let rng = Rng::new(77);
    let dir = Dir::new("pressed");
    let store = open(&dir, false, 4096);
    let (mut texts, mut next) = (Vec::new(), 1u64);
    for t in 0..2 {
        let mut pool: Vec<(u64, String)> = Vec::new();
        for i in 0..24 {
            let mut s = Span::new(format!("p{t}"), format!("s{i:02}"), "model_generation", t as i64 * 3_600_000 + i as i64);
            let mut layout = HandText { first: next, pieces: Vec::new() };
            // pointers to pieces of the spans before, then own pieces
            for _ in 0..rng.below(pool.len().min(14) + 1) {
                let (n, bytes) = rng.pick(&pool).clone();
                s.input.push_str(&bytes);
                layout.pieces.push(HandPiece::Pointer(n, bytes.len()));
            }
            let mut own: Vec<(u64, String)> = Vec::new();
            for _ in 0..1 + rng.below(3) {
                let bytes = material(&rng, if i == 5 { 60_000 } else { 200 + rng.below(1_500) }, 900);
                s.input.push_str(&bytes);
                layout.pieces.push(HandPiece::Own(bytes.len()));
                own.push((next, bytes));
                next += 1;
                // A pointer to an own piece that came before: a reader that goes forward only must start again.
                if rng.chance(40) {
                    let (n, bytes) = rng.pick(&own).clone();
                    s.input.push_str(&bytes);
                    layout.pieces.push(HandPiece::Pointer(n, bytes.len()));
                }
            }
            texts.push(s.input.clone());
            testing::BY_HAND.with_borrow_mut(|m| m.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push_back([Some(layout), None]));
            store.write([s]).unwrap();
            pool.extend(own);
            if i % 9 == 8 {
                store.commit().unwrap();
            }
        }
    }
    store.commit().unwrap();
    testing::BY_HAND.with_borrow_mut(|m| m.clear());
    // A text condition alone: with another condition in front of it Tantivy can find no span before it asks the text.
    let filters = filters(&rng, &texts, 6).into_iter().filter(|f| f.text.is_some() && f.and.is_empty() && f.kind.is_none()).take(5).collect();
    (Case { _dir: dir, store, block: 4096, written: false, texts }, filters)
}

/// PRESSURE AT EVERY RESERVATION. A query is run once with room, and its reservations are counted; then again and
/// again with the first, the second, .. reservation refused (whatever the room). Each run gives the answer of the
/// scan of today, or the error that names the workspace: never another answer. Where the refused reservation has a
/// slower way, the answer comes by that way, and the counts show it: a block with no room in an empty pool is read
/// as a stream, a map with no room is a walk of the columns. And the same with workspaces from 16 kB up: no answer
/// below some size, the right answer from there on, and never more reserved than the workspace has.
#[test]
fn a_refused_reservation_is_a_slower_way_or_an_error() {
    let _one = alone();
    let (case, mut filters) = pressed();
    let store = &case.store;
    testing::state_budget(store, 1); // the reference is the scan of scan.rs
    filters.retain(|f| stream::reference(store, f).is_ok()); // a needle of signs only has no word
    assert!(filters.len() >= 3);
    let (mut runs, mut answers, mut errors, mut by_stream, mut by_walk, mut dropped) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    for filter in &filters {
        let want = stream::docs(store, &*stream::reference(store, filter).unwrap(), Way::Collect).unwrap();
        let ws = Workspace::new(BUDGET);
        let got = stream::docs(store, &*stream::query(store, filter, &ws).unwrap(), Way::Collect).unwrap();
        assert_eq!(got, want);
        let takes = ws.takes();
        assert!(takes > 20, "{takes} reservations");
        for n in 1..=takes {
            let ws = Workspace::new(BUDGET);
            ws.fail_at(n);
            let out = stream::query(store, filter, &ws).and_then(|q| stream::docs(store, &*q, Way::Collect));
            runs += 1;
            match out {
                Ok(got) => {
                    assert_eq!(got, want, "reservation {n} of {takes} refused");
                    let c = ws.counts();
                    assert_eq!(c[16], 1, "reservation {n} was refused");
                    (answers, by_stream, by_walk, dropped) = (answers + 1, by_stream + u64::from(c[8] > 0), by_walk + u64::from(c[12] > 0 && c[13] > 0), dropped + u64::from(c[7] > 0));
                }
                Err(e) => {
                    assert!(e.to_string().contains("the scan search has no room"), "reservation {n} of {takes} refused: {e}");
                    errors += 1;
                }
            }
            assert_eq!(ws.used(), 0, "reservation {n} refused: nothing stays reserved");
        }
        // Workspaces of every size.
        let mut first_answer = None;
        for limit in (0..40).map(|i| (16usize << 10) + i * (24 << 10)) {
            let ws = Workspace::new(limit);
            ws.set_window(256);
            let (out, peak) = peak_of(|| stream::query(store, filter, &ws).and_then(|q| stream::docs(store, &*q, Way::Collect)));
            assert!(ws.peak() <= limit && ws.used() == 0);
            match out {
                Ok(got) => {
                    assert_eq!(got, want, "a workspace of {limit} bytes");
                    first_answer.get_or_insert(limit);
                    assert!(peak <= ws.peak() + OUTSIDE, "a workspace of {limit}: {peak} bytes in use, {} reserved", ws.peak());
                }
                Err(e) => {
                    assert!(e.to_string().contains("the scan search has no room"), "a workspace of {limit} bytes: {e}");
                    assert!(first_answer.is_none(), "a workspace of {limit} bytes has no room, and a smaller one ({first_answer:?}) had");
                }
            }
        }
        assert!(first_answer.is_some_and(|l| l <= 400 << 10), "the first workspace that answers: {first_answer:?}");
        println!("a query of {takes} reservations: the smallest workspace of the steps that answers has {} bytes", first_answer.unwrap());
    }
    println!("{runs} runs with one reservation refused: {answers} answered right ({by_stream} with a document read as a stream, {by_walk} with owners found by a walk, {dropped} after a block was dropped), {errors} errors that name the workspace");
    assert!(answers > 100 && errors > 100 && by_stream > 0 && by_walk > 0, "{answers} answers, {errors} errors, {by_stream} by a stream, {by_walk} by a walk");
}

/// A scan that waits holds nothing of the workspace; one scan is in work at a time; four callers at once and a
/// query on four search threads give the answers of the scan of today; a scorer that is kept holds its matches in
/// the workspace until it is dropped; and the bytes in use with four callers stay under the budget.
#[test]
fn scans_at_once_take_turns() {
    let _one = alone();
    let case = by_hand(3);
    let store = &case.store;
    let rng = Rng::new(9);
    let filters: Vec<Filter> = filters(&rng, &case.texts, 20).into_iter().filter(|f| f.text.is_some()).collect();
    let was = testing::scan_search(store, true);
    let today = |f: &Filter| stream::reference(store, f).and_then(|q| stream::count(store, &*q, 1));
    let want: Vec<u64> = filters.iter().map(|f| today(f).unwrap_or(u64::MAX)).collect();
    let ws = Workspace::new(BUDGET);
    // A waiting scan. The first scan takes the scan lock and is held there; the second one waits for the lock.
    // A filter whose scan of the input alone finds a span.
    let f = filters.iter().zip(&want).filter(|(_, n)| **n > 0 && **n != u64::MAX).map(|(f, _)| f.clone()).find(|f| !stream::docs(store, &*stream::scan_alone(store, f, 0, None).unwrap(), Way::Collect).unwrap().is_empty()).expect("a filter with a span found in its input");
    let n = today(&f).unwrap();
    let hold = Arc::new(testing::Hold { waiting: false.into(), release: false.into() });
    testing::scan_hold(store, hold.clone());
    let turns = testing::scan_turns(store);
    std::thread::scope(|scope| {
        let run = || stream::count(store, &*stream::query(store, &f, &ws).unwrap(), 1).unwrap();
        let (a, b) = (scope.spawn(run), scope.spawn(run));
        while !hold.waiting.load(Relaxed) || testing::scan_turns(store)[1] == turns[1] {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        // One scan has the lock (and has made nothing yet), one waits: the workspace holds nothing.
        assert_eq!(ws.used(), 0, "bytes reserved while both scans wait");
        hold.release.store(true, Relaxed);
        assert_eq!((a.join().unwrap(), b.join().unwrap()), (n, n));
    });
    assert_eq!(testing::scan_turns(store)[0], 1, "one scan in work at a time");
    assert_eq!(ws.used(), 0);
    // Four callers at once, each with every filter; and each filter on four search threads.
    let (_, peak) = peak_of(|| {
        std::thread::scope(|scope| {
            for t in 0..4 {
                let (filters, want, ws) = (&filters, &want, &ws);
                scope.spawn(move || {
                    for (i, f) in filters.iter().enumerate().filter(|(i, _)| i % 4 == t || want[*i] > 0) {
                        match stream::query(store, f, ws).and_then(|q| stream::count(store, &*q, 1)) {
                            Ok(n) => assert_eq!(n, want[i], "caller {t}, filter {i}"),
                            Err(e) => assert_eq!(want[i], u64::MAX, "caller {t}, filter {i}: {e}"),
                        }
                    }
                });
            }
        })
    });
    assert!(peak <= BUDGET && ws.peak() <= BUDGET, "{peak} bytes in use with four callers");
    assert_eq!(ws.most_at_once(), 1, "one scan at a time holds a part of the workspace of the store");
    for (i, f) in filters.iter().enumerate().filter(|(i, _)| want[*i] != u64::MAX) {
        assert_eq!(stream::count(store, &*stream::query(store, f, &ws).unwrap(), 4).unwrap(), want[i], "filter {i} on four search threads");
        assert_eq!(testing::count_on_threads(store, f, 4).unwrap(), want[i]);
    }
    assert_eq!(testing::scan_turns(store)[0], 1, "one scan in work at a time");
    // A scorer that is kept holds its matches in the workspace; they go back when it is dropped.
    let q = stream::scan_alone(store, &f, 0, Some(&ws)).unwrap();
    let base = ws.used();
    let [held, after] = stream::held(store, &*q, &ws).unwrap();
    assert!(held > base && after == base, "{held} bytes reserved while the scorers are kept, {after} after, {base} before");
    drop(q);
    assert_eq!(ws.used(), 0);
    println!("scans at once: {} filters, four callers at once had {peak} bytes in use at the peak, the workspace {} reserved at most; turns [most at once, waited, all] {:?}", filters.len(), ws.peak(), testing::scan_turns(store));
    testing::scan_search(store, was);
}

/// The matches that a scorer keeps are in the workspace, to the byte: a list of 4 bytes a match that grows in steps
/// (room for 64, 128, .. matches), and from the size on where one bit for each document of the segment is smaller,
/// the bits. One segment of 6,000 documents: 100 matches are a list with room for 128 (512 bytes), 200 matches are
/// 6,000 bits (752 bytes), and all of it goes back when the scorer is dropped.
#[test]
fn a_scorer_keeps_its_matches_in_the_workspace() {
    let _one = alone();
    let dir = Dir::new("kept");
    let store = open(&dir, false, 1 << 20);
    let owned = fill(300, |k| format!("own{k}x "));
    let mut spans = vec![hand_span("t", "owner".into(), 0, 1, &[(None, &owned)])];
    for i in 0..5_999u64 {
        let own = format!("s{i} {} {} every ", if i < 100 { "few" } else { "" }, if i < 200 { "more" } else { "" });
        spans.push(hand_span("t", format!("s{i}"), 1 + i as i64, 10 + i, &[(Some(1), &owned), (None, &own)]));
    }
    testing::BY_HAND.with_borrow_mut(|m| {
        for (s, l) in &spans {
            m.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push_back([Some(l.clone()), None]);
        }
    });
    store.write(spans.into_iter().map(|(s, _)| s)).unwrap();
    store.commit().unwrap();
    testing::BY_HAND.with_borrow_mut(|m| m.clear());
    assert_eq!(store.segments().unwrap().iter().filter(|s| s.index == "spans").count(), 1, "one segment");
    let ws = Workspace::new(BUDGET);
    for (word, matches, bytes, what) in [("few", 100, 128 * 4, "a list with room for 128 matches"), ("more", 200, 6_000usize.div_ceil(64) * 8, "one bit for each of the 6,000 documents"), ("zq9", 0, 0, "nothing")] {
        let f = Filter { text: Some(Text::words(word)), ..Default::default() };
        let q = stream::scan_alone(&store, &f, 0, Some(&ws)).unwrap();
        assert_eq!(stream::docs(&store, &*q, Way::Scorer).unwrap().len(), matches, "{word}");
        let base = ws.used();
        let [held, after] = stream::held(&store, &*q, &ws).unwrap();
        assert_eq!((held - base, after), (bytes, base), "{word}: the scorer holds {what}, and nothing after it is dropped");
    }
}

/// The scan of THE STORE (`Store::build`, scan.rs `ScanWeight`; the fast search of the store has no room). One
/// segment of 6,000 documents with a pointer, 200 of them with the word.
/// (1) Through the store: a count and a page read every text, find the 200 inside the workspace of the store, and
/// give every byte back. (The query of a text is its two fields together, and Tantivy asks each field for a
/// scorer: the scorer keeps the matches of the segment in the workspace, as
/// `a_scorer_keeps_its_matches_in_the_workspace` says.)
/// (2) The weight of the scan asked alone, in each way Tantivy asks a weight with no scorer (a count, a collector,
/// each document, each document over a score): the answer goes to the caller as the texts are read, and NO list of
/// the matches is kept; asked for a scorer, one is.
#[test]
fn the_scan_of_the_store_keeps_a_list_of_its_matches_only_for_a_scorer() {
    let _one = alone();
    let dir = Dir::new("no-list");
    let store = open(&dir, false, 1 << 20);
    let owned = fill(300, |k| format!("own{k}x "));
    let mut spans = vec![hand_span("t", "owner".into(), 0, 1, &[(None, &owned)])];
    for i in 0..5_999u64 {
        let own = format!("s{i} {} every ", if i < 200 { "more" } else { "" });
        spans.push(hand_span("t", format!("s{i}"), 1 + i as i64, 10 + i, &[(Some(1), &owned), (None, &own)]));
    }
    testing::BY_HAND.with_borrow_mut(|m| {
        for (s, l) in &spans {
            m.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push_back([Some(l.clone()), None]);
        }
    });
    store.write(spans.into_iter().map(|(s, _)| s)).unwrap();
    store.commit().unwrap();
    testing::BY_HAND.with_borrow_mut(|m| m.clear());
    assert_eq!(store.segments().unwrap().iter().filter(|s| s.index == "spans").count(), 1, "one segment");
    testing::state_budget(&store, 1); // the fast search has no room: the scan answers
    let ws = testing::scan_workspace(&store);
    let name = |n: &str| NAMES.iter().position(|x| *x == n).unwrap();
    let (texts, kept) = (name("texts read as a stream"), name("results of a segment kept as a bit set"));
    let f = Filter { text: Some(Text::words("more")), ..Default::default() };
    // (1)
    let before = ws.counts();
    assert_eq!(store.count(&f).unwrap(), 200);
    let page = store.search_query(&SearchQuery { filter: f.clone(), limit: 1_000, ..Default::default() }).unwrap();
    assert_eq!(page.spans.len(), 200);
    assert_eq!(ws.counts()[texts] - before[texts], 2 * 5_999, "a count and a page: each read every text with a pointer once");
    assert_eq!(ws.used(), 0, "every byte of the scan went back");
    assert!(ws.peak() > 0 && ws.peak() <= ws.limit(), "the scan ran inside the workspace of the store: {} of {}", ws.peak(), ws.limit());
    // (2)
    let q = stream::store_scan(&store, &f, 0).unwrap();
    for way in [None, Some(Way::Collect), Some(Way::Each), Some(Way::Pruning), Some(Way::Scorer)] {
        let before = ws.counts();
        let found = match way {
            None => stream::count(&store, &*q, 1).unwrap() as usize,
            Some(way) => stream::docs(&store, &*q, way).unwrap().len(),
        };
        let now = ws.counts();
        assert_eq!((found, now[texts] - before[texts]), (200, 5_999), "{way:?}");
        assert_eq!(now[kept] - before[kept], u64::from(way == Some(Way::Scorer)), "{way:?} (None: a count): lists of the matches of a segment kept");
        assert_eq!(ws.used(), 0, "{way:?}: every byte went back");
    }
}

/// A text that points to a piece that no live span of its trace and hour owns (laid out by hand: the pointer names a
/// number that was never given): both scans refuse, and say that the store is damaged. Never a shorter text.
#[test]
fn a_lost_owner_is_an_error_of_both_scans() {
    let _one = alone();
    let dir = Dir::new("lost");
    let store = open(&dir, false, 1 << 20);
    let owned = fill(900, |k| format!("own{k}x "));
    let spans = [
        hand_span("t", "owner".into(), 0, 1, &[(None, &owned)]),
        hand_span("t", "pointer".into(), 1, 10, &[(Some(1), &owned), (None, "and a piece of its own ")]),
        hand_span("t", "lost".into(), 2, 20, &[(Some(999), &owned), (None, "and a piece of its own ")]),
    ];
    let f = Filter { text: Some(Text::phrase("own3x own4x")), ..Default::default() };
    let ws = Workspace::new(BUDGET);
    testing::state_budget(&store, 1); // the reference is the scan of scan.rs, which reads the text
    for (i, (span, layout)) in spans.into_iter().enumerate() {
        testing::BY_HAND.with_borrow_mut(|m| m.entry((span.trace_id.clone(), span.span_id.clone())).or_default().push_back([Some(layout), None]));
        store.write([span]).unwrap();
        store.commit().unwrap();
        let today = stream::reference(&store, &f).and_then(|q| stream::count(&store, &*q, 1));
        let streaming = stream::query(&store, &f, &ws).and_then(|q| stream::count(&store, &*q, 1));
        if i < 2 {
            // The owner by its own text, the pointer by the scan.
            assert_eq!((today.unwrap(), streaming.unwrap()), (i as u64 + 1, i as u64 + 1));
            continue;
        }
        let (today, streaming) = (today.unwrap_err().to_string(), streaming.unwrap_err().to_string());
        assert!(today.contains("the store is damaged") && today.contains("has no live owner"), "{today}");
        assert!(streaming.contains("the store is damaged") && streaming.contains("has no live owner"), "{streaming}");
        assert_eq!(ws.used(), 0, "an error leaves nothing reserved");
    }
    testing::BY_HAND.with_borrow_mut(|m| m.clear());
}

/// THE REAL STORES (ignored: it needs stores that a load with `Options::pieces` made). For each store of
/// `GATE6_STORES` (`<name>=<folder>,..`), opened read-only: text conditions on words of the words fields W (words
/// that only pointer pieces of a span have: the spans with them are candidates of the scan) at three ranks by
/// document count, as `words`, `prefix` and `contains`, and a phrase of words of a span with a pointer. Each with the
/// scan of today and with the streaming scan: the same count, the same documents, the same texts read; and the
/// bytes in use at the peak of each count. Only the kind and the length of a query go into the result file, never a
/// text.
#[test]
#[ignore]
fn the_real_stores() {
    let _one = alone();
    let stores = std::env::var("GATE6_STORES").expect("GATE6_STORES=<name>=<store folder>,..");
    let mut out = Vec::new();
    for entry in stores.split(',').filter(|e| !e.is_empty()) {
        let (name, path) = entry.split_once('=').expect("<name>=<store folder>");
        let st = Store::open(path, Options { read_only: true, ..Default::default() }).unwrap();
        // Words of W, by document count: read from the index of the store itself.
        let index = internals::open_index(path).unwrap(); // the index files are packed: never Tantivy's own open
        let searcher = magpiedb::internals::searcher(&index).unwrap();
        let w_in = index.schema().get_field("w_in").unwrap();
        let mut words: Vec<(u32, String)> = Vec::new();
        for seg in searcher.segment_readers().iter().take(4) {
            let inv = seg.inverted_index(w_in).unwrap();
            let mut terms = inv.terms().stream().unwrap();
            while terms.advance() {
                if let Ok(w) = std::str::from_utf8(terms.key()) {
                    if w.len() >= 4 && w.len() <= 20 && words.len() < 200_000 {
                        words.push((terms.value().doc_freq, w.to_string()));
                    }
                }
            }
        }
        words.sort();
        words.dedup_by(|a, b| a.1 == b.1);
        assert!(words.len() >= 3, "{name}: the store has words of pointer pieces");
        let picks = [words[0].1.clone(), words[words.len() / 2].1.clone(), words[words.len() - 1].1.clone()];
        let mut queries: Vec<(String, Text)> = Vec::new();
        for (rank, w) in ["a rare word of W", "a word of W of the middle", "the most common word of W"].iter().zip(&picks) {
            queries.push((format!("{rank}, as words"), Text::words(w)));
            queries.push((format!("{rank}, its first letters as prefix"), Text::prefix(&w[..floor(w, w.len() - 1)])));
            queries.push((format!("{rank}, its middle as contains"), Text::contains(&w[floor(w, 1)..floor(w, w.len() - 1)])));
        }
        // A phrase of a span with a pointer: three words that follow each other in the input of a span that the rare
        // word finds.
        if let Some(span) = st.search(&Filter { text: Some(Text::words(&picks[0])), ..Default::default() }, Sort::Newest, 1).unwrap().first() {
            if let Some(s) = st.get_span(&span.trace_id, &span.span_id).unwrap() {
                let chunks: Vec<&str> = s.input.split_whitespace().collect();
                if chunks.len() > 40 {
                    queries.push(("a phrase of three words of a span with a pointer".into(), Text::phrase(chunks[chunks.len() / 2..chunks.len() / 2 + 3].join(" "))));
                }
            }
        }
        let most: usize = std::env::var("GATE6_QUERIES").ok().and_then(|n| n.parse().ok()).unwrap_or(usize::MAX);
        let mut rows = Vec::new();
        for (what, q) in queries.into_iter().take(most) {
            let f = Filter { text: Some(q.clone()), ..Default::default() };
            let len = match &q {
                Text::Words(t) | Text::Phrase(t) | Text::Contains(t) | Text::Prefix(t) => t.len(),
            };
            let ws = Workspace::new(BUDGET);
            let read = |call: &dyn Fn() -> Result<Vec<(u32, u32)>>| {
                let before = testing::scan_read(&st);
                let cpu = cpu_seconds();
                let (out, peak) = peak_of(call);
                let after = testing::scan_read(&st);
                (out, peak, std::array::from_fn::<u64, 3, _>(|i| after[i].wrapping_sub(before[i])), cpu_seconds() - cpu)
            };
            let (got, peak_stream, read_stream, cpu_stream) = read(&|| stream::docs(&st, &*stream::query(&st, &f, &ws)?, Way::Collect));
            // The reference: the scan of scan.rs (the fast search of the store has no room: a reader budget of 1 byte).
            let budget = testing::state_budget(&st, 1);
            let (want, peak_today, read_today, cpu_today) = read(&|| stream::docs(&st, &*stream::reference(&st, &f)?, Way::Collect));
            testing::state_budget(&st, budget);
            // And the search of the store as it is (the fast search of gate 4): the same count.
            let fast = st.count(&f);
            if let (Ok(fast), Ok(got)) = (&fast, &got) {
                assert_eq!(*fast as usize, got.len(), "{name}, {what}: the count of the store's own search");
            }
            let same = match (&want, &got) {
                (Ok(w), Ok(g)) => {
                    assert!(g == w, "{name}, {what}: {} documents, the scan of today {}", g.len(), w.len());
                    assert_eq!(read_stream, read_today, "{name}, {what}: the texts read");
                    "the same documents and the same texts read"
                }
                (Err(a), Err(b)) => {
                    assert_eq!(a.to_string(), b.to_string(), "{name}, {what}");
                    "both refuse, by the same error"
                }
                (Err(a), Ok(_)) if is_word_limit(a) => "the scan of today refuses for the words of one batch; the streaming scan answers",
                (a, b) => panic!("{name}, {what}: the scan of today {:?}, the streaming scan {:?}", a.as_ref().map(Vec::len).map_err(|e| e.to_string()), b.as_ref().map(Vec::len).map_err(|e| e.to_string())),
            };
            assert!(peak_stream <= BUDGET && ws.peak() <= BUDGET, "{name}, {what}: {peak_stream} bytes at the peak");
            println!("{name}: {what} ({len} bytes): {} spans, {} texts read ({} bytes); peak {peak_stream} bytes streaming ({} reserved), {peak_today} today; CPU {cpu_stream:.1} s streaming, {cpu_today:.1} s today; {same}", got.as_ref().map_or(0, Vec::len), read_stream[0], read_stream[1], ws.peak());
            rows.push(serde_json::json!({
                "query": what, "query_bytes": len, "spans_found": got.as_ref().map(Vec::len).ok(), "result": same, "count_of_the_fast_search_of_the_store": fast.ok(),
                "texts_read": read_stream[0], "text_bytes_read": read_stream[1],
                "streaming_scan": {"peak_bytes": peak_stream, "reserved_at_most": ws.peak(), "cpu_seconds": cpu_stream, "counts": NAMES.iter().zip(ws.counts()).map(|(n, v)| (n.to_string(), serde_json::json!(v))).collect::<serde_json::Map<_, _>>()},
                "scan_of_today": {"peak_bytes": peak_today, "cpu_seconds": cpu_today},
            }));
        }
        out.push(serde_json::json!({"store": name, "spans": st.span_count(), "segments": st.segment_count(), "queries": rows}));
        st.close().unwrap();
    }
    if let Ok(path) = std::env::var("GATE6_SCAN_OUT") {
        let result = serde_json::json!({
            "what": "Gate 6 step 4 (ANU-72): text conditions on real stores loaded with Options::pieces, each answered by the scan of today (the reference of the tests, scan_reference.rs) and by the streaming scan (scan_stream.rs, a workspace of 64 MiB) on the same read-only store: the documents found and the texts read are compared (crates/core/tests/gate6_scan.rs, the_real_stores), and the bytes in use at the peak of each call are counted by an allocator of the test. CPU seconds of the process for each call: a count of work on a machine that other jobs use, not a time.",
            "limits": "One machine, one run, other jobs on the machine. The queries are words of the data set: only their kind and their length are here. The first query of a store opens what Tantivy keeps for its segments: its peak holds that too. The scan of today and the streaming scan run one after the other on the same open store, the streaming scan first.",
            "budget_bytes": BUDGET, "stores": out,
        });
        std::fs::write(path, serde_json::to_string_pretty(&result).unwrap() + "\n").unwrap();
    }
}

/// The CPU seconds of this process so far (user and system).
fn cpu_seconds() -> f64 {
    // SAFETY: `getrusage` fills the struct it is given.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        usage
    };
    let seconds = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    seconds(usage.ru_utime) + seconds(usage.ru_stime)
}
