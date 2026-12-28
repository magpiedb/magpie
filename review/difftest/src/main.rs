//! One source, two binaries: built against the engine before (2e87311e) and after (a51553d2).
//! Each prints lines that depend only on the seed and on what the engine does; the two outputs are compared with `diff`.
//!
//!   difftest cut <first seed> <batches> [detail]     the cutter: 1,000 texts for each batch
//!   difftest store <first seed> <seeds> <dir>        random stores: answers, spans read back, files
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::Path;

use magpiedb::internals::Cutter;
use magpiedb::testing::{self, BulkLimits};
use magpiedb::*;

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % n.max(1) as u64) as usize
    }
    fn pick<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[self.below(of.len())]
    }
}

const LATIN: &[&str] = &["refund", "Policy", "a", "x9", "ERROR", "the", "Straße", "ΣΟΦΟΣ", "İstanbul", "naïve", "e\u{301}cole", "0", "42", "id7f3a", "hindi\u{94d}x"];
const HAN: &[&str] = &["日", "本", "語", "内", "存", "不", "足", "の", "カ", "ひ", "𠀋"];
const PAIRS: &[&str] = &["ภ", "า", "ษ", "ไ", "ท", "ย", "한", "국", "어", "မြ", "န်", "មា", "ກ", "\u{200b}"];
const SIGNS: &[&str] = &[" ", " ", " ", "\n", ", ", ". ", "-", "_", "\\n", "\\\\", "\\", "\"", "。", "、", "\u{200b}", "\u{301}", "😀", "\u{a0}", "\t", "{\"k\":\"", "\\u00e9", "\\t", "//", ""];

/// One unit of a text: a word of some script (with what stands before it), and how often.
fn unit(r: &mut Rng, kind: usize, out: &mut String) {
    match kind {
        0 => out.push_str(r.pick(LATIN)),
        1 => out.push_str(r.pick(HAN)),
        2 => (0..1 + r.below(6)).for_each(|_| out.push_str(r.pick(PAIRS))),
        3 => out.push_str(&format!("w{}", r.below(50))),
        4 => out.push_str(&format!("{:x}", r.below(1 << 30))),
        // A word of many bytes: near and over the 255 that are indexed.
        5 => {
            let c = r.pick(&["k", "é", "я", "9"]);
            out.push_str(&c.repeat([3, 60, 127, 128, 255, 256, 300][r.below(7)] / c.len()));
        }
        6 => {
            let e = r.pick(&["n", "t", "u00e9", "u12", "x", "r", "b"]);
            out.push_str(&format!("\\{e}{}", r.pick(LATIN)));
        }
        _ => out.push_str(r.pick(&["😀", "\u{301}", "٣", "ၐ", "½", "𝒳", "\u{fe0f}"])),
    }
}

/// A text of about `bytes` bytes of one of many shapes. `shape` 0..12.
fn text(r: &mut Rng, shape: usize, bytes: usize) -> String {
    let mut t = String::new();
    match shape {
        0 => {}
        // One word, or one character again and again.
        1 => {
            let c = r.pick(&["a", "日", "ภ", "한", "é", "\\", " ", "\u{200b}", "\u{301}", "😀", "9", "。"]);
            t = c.repeat(bytes / c.len());
        }
        // A script with no spaces.
        2 => while t.len() < bytes { t.push_str(r.pick(HAN)) },
        3 => while t.len() < bytes { t.push_str(r.pick(PAIRS)) },
        // Plain words.
        4 => while t.len() < bytes { unit(r, 3, &mut t); t.push(' ') },
        // Few words between long runs of one sign.
        5 => while t.len() < bytes {
            let sign = r.pick(SIGNS);
            (0..r.below(120)).for_each(|_| t.push_str(sign));
            let k = r.below(8);
            unit(r, k, &mut t);
        },
        // Words with no sign between them, of every kind.
        6 => while t.len() < bytes { let k = r.below(8); unit(r, k, &mut t) },
        // Escapes, as JSON in a text.
        7 => while t.len() < bytes { unit(r, 6, &mut t); t.push_str(r.pick(&["", " ", "\\", "\\\\", "\\n"])) },
        // A few kinds only.
        8 => {
            let (a, b, signs) = (r.below(8), r.below(8), [r.pick(SIGNS), r.pick(SIGNS)]);
            while t.len() < bytes { let k = [a, b][r.below(2)]; unit(r, k, &mut t); t.push_str(signs[r.below(2)]) }
        }
        // All kinds, all signs.
        _ => while t.len() < bytes { let k = r.below(8); unit(r, k, &mut t); t.push_str(r.pick(SIGNS)) },
    }
    // An end with no word, around the 256 bytes that are taken off; or a start with none.
    match r.below(6) {
        0 => {
            let sign = r.pick(&[".", " ", "。", "\u{301}", "\u{200b}", "\\", "😀"]);
            t.push_str(&sign.repeat((250 + r.below(12)) / sign.len()));
            t.push_str(r.pick(&["", "", "é", "x", "日", "ภา"]));
        }
        1 => {
            let sign = r.pick(&[".", " ", "\\", "\u{200b}", "\u{301}"]);
            t.insert_str(0, &sign.repeat(r.below(300)));
        }
        _ => {}
    }
    t
}

fn hash_of(x: impl Hash) -> u64 {
    // (Fixed keys: the same in both binaries.)
    #[allow(deprecated)]
    let mut h = std::hash::SipHasher::new_with_keys(7, 57);
    x.hash(&mut h);
    h.finish()
}

fn cut(first: u64, batches: u64, detail: bool) {
    let (mut texts, mut pieces, mut cut_texts, mut bytes) = (0u64, 0u64, 0u64, 0u64);
    for seed in first..first + batches {
        let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 757);
        let mut all = Vec::new();
        for k in 0..1000 {
            let target = [64, 256, 1024, 1024][k % 4];
            let len = match r.below(10) {
                0 => r.below(300),
                1 => 200 + r.below(120),
                2..=6 => r.below(3000),
                7 | 8 => r.below(20_000),
                _ => r.below(if target == 1024 { 120_000 } else { 30_000 }),
            };
            let shape = r.below(12);
            let t = text(&mut r, shape, len);
            let mut c = Cutter::new(target);
            let plain = c.cut(&t);
            // Places that somebody names: near, far, behind the end.
            let names: Vec<usize> = (0..if k % 3 == 0 { 30 } else { 0 }).map(|_| 1 + r.below(900)).collect();
            let name = |pieces: &[(usize, u32)], _: usize| names.get(pieces.len()).map(|n| pieces.last().map_or(0, |p| p.0) + n);
            let (named, first_known) = c.cut_after(&t, None, name);
            // The cutter is used again for the next text of a write: a second text after it must not see the first.
            let again = c.cut(&t);
            assert!(again.pieces == plain.pieces && again.end == plain.end, "seed {seed} text {k}: the same text is cut in two ways by one cutter");
            texts += 1;
            pieces += plain.pieces.len() as u64;
            cut_texts += (plain.pieces.len() > 1) as u64;
            bytes += t.len() as u64;
            let one = (plain.pieces, plain.end, named.pieces, named.end, first_known);
            if detail {
                println!("cut {seed} {k} target {target} shape {shape} len {} hash {:016x} {:?}", t.len(), hash_of(&t), one);
            }
            all.push(one);
        }
        println!("cut {seed} {:016x}", hash_of(&all));
    }
    println!("cut total: {texts} texts, {bytes} bytes, {pieces} pieces, {cut_texts} texts with more than one piece");
}

/// A message of a chat: units with signs, and the units as phrases to ask for.
fn message(r: &mut Rng, phrases: &mut Vec<String>) -> String {
    let most = if r.below(6) == 0 { 9000 } else { 2500 };
    let (shape, len) = (r.below(12), 150 + r.below(most));
    let mut t = String::new();
    if shape < 4 {
        // Plain chat words, some that every message has.
        while t.len() < len {
            let from = t.len();
            for _ in 0..2 + r.below(4) {
                let k = [3, 3, 0, 4][r.below(4)];
                unit(r, k, &mut t);
                t.push(' ');
            }
            if r.below(12) == 0 {
                phrases.push(t[from..].trim().to_string());
            }
        }
    } else {
        t = text(r, shape, len);
        // Any run of its characters is a phrase to ask for.
        for _ in 0..3 {
            let (mut a, mut b) = (r.below(t.len() + 1), 0);
            while !t.is_char_boundary(a) { a -= 1 }
            b = (a + 4 + r.below(60)).min(t.len()).max(b);
            while !t.is_char_boundary(b) { b -= 1 }
            if a < b && !t[a..b].trim().is_empty() {
                phrases.push(t[a..b].to_string());
            }
        }
    }
    t.push_str(r.pick(&[" ", "\n", "", "。", "\\n"]));
    t
}

fn limits() -> BulkLimits {
    BulkLimits { workers: 3, text_bytes: 200 << 10, held_bytes: 1 << 30, heap_bytes: 256 << 20, start_bytes: 0, commit_text: 1 << 40, commit_facts: 1 << 40, pieces_bytes: 0, commit_log: 1 << 40, max_wait_ms: 10_000, slow_ms: 0, fail_group: 0 }
}

fn everything(st: &Store, phrases: &[String]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let export: String = st.export(&ExportQuery::default()).unwrap().collect::<Result<_>>().unwrap();
    let mut lines: Vec<&str> = export.lines().collect();
    lines.sort_unstable();
    out.insert("export".into(), lines.join("\n"));
    out.insert("counts".into(), format!("{} {}", st.span_count(), st.trace_count()));
    for t in &st.find_traces(&TraceQuery { limit: 100_000, ..Default::default() }).unwrap().traces {
        let mut spans = st.get_trace(&t.trace_id).unwrap();
        spans.sort_by_key(|s| serde_json::to_string(s).unwrap());
        out.insert(format!("trace {}", t.trace_id), serde_json::to_string(&(t, spans)).unwrap());
    }
    for (i, p) in phrases.iter().enumerate() {
        let words: Vec<&str> = p.split_whitespace().collect();
        let mut asks = vec![Text::phrase(p.clone())];
        if i % 3 == 0 {
            asks.push(Text::words(p.clone()));
            asks.push(Text::contains(p.clone()));
        }
        if words.len() > 2 {
            // Two words with one left out between them: a phrase that must not match where the three are.
            asks.push(Text::phrase(format!("{} {}", words[0], words[2])));
            asks.push(Text::phrase(format!("{} {}", words[1], words[0])));
        }
        for text in asks {
            let filter = Filter { text: Some(text.clone()), ..Default::default() };
            let count = format!("{:?}", st.count(&filter));
            let page = st.search_query(&SearchQuery { filter, limit: 1000, preview_chars: Some(120), ..Default::default() });
            let mut rows: Vec<String> = match page {
                Ok(p) => p.spans.iter().map(|h| format!("{h:?}")).collect(),
                Err(e) => vec![format!("error {e}")],
            };
            rows.sort_unstable();
            out.insert(format!("ask {i} {text:?}"), format!("{count}\n{}", rows.join("\n")));
        }
    }
    out
}

fn files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for sub in ["", "traces"] {
        let Ok(list) = std::fs::read_dir(testing::live(dir).join(sub)) else { continue };
        for e in list.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let Some((_, kind)) = name.rsplit_once('.') else { continue };
            if e.path().is_file() && !name.starts_with('.') && !["json", "lock"].contains(&kind) {
                let bytes = std::fs::read(e.path()).unwrap_or_default();
                out.push(format!("{sub}/*.{kind} {} {:016x}", bytes.len(), hash_of(&bytes)));
            }
        }
    }
    out.sort();
    out
}

fn store(first: u64, seeds: u64, dir: &Path) {
    for seed in first..first + seeds {
        let mut r = Rng(seed.wrapping_mul(0x2545_f491_4f6c_dd1d) ^ 759);
        // The calls of this seed: writes of chat steps, commits, a rebuild of a dirty hour.
        let durability = [Durability::None, Durability::None, Durability::Os][seed as usize % 3];
        let load = seed % 4 != 3;
        let mut phrases = Vec::new();
        let mut chats: Vec<Vec<String>> = Vec::new();
        let mut writes: Vec<(Vec<Span>, u8)> = Vec::new();
        let mut id = 0;
        for w in 0..3 + r.below(4) {
            let mut spans = Vec::new();
            // (DIFF_BIG: more writes of 512 KiB or more, which the thread next to the caller of a load makes.)
            let large = r.below(3) == 0 || (std::env::var_os("DIFF_BIG").is_some() && (w == 1 || r.below(2) == 0));
            let chats_of_write = if large { 40 + r.below(40) } else { 1 + r.below(8) };
            for _ in 0..chats_of_write {
                let c = if chats.is_empty() || r.below(4) == 0 { chats.push(Vec::new()); chats.len() - 1 } else { r.below(chats.len()) };
                let steps = 1 + r.below(if large { 6 } else { 3 });
                for _ in 0..steps {
                    let said = message(&mut r, &mut phrases);
                    let (input, output) = match r.below(8) {
                        0 => (String::new(), said.clone()),
                        1 => (chats[c].concat(), String::new()),
                        2 => (said.clone(), said.clone()),
                        _ => (chats[c].concat(), said.clone()),
                    };
                    chats[c].push(said);
                    id += 1;
                    let at = 1000 * c as i64 + id + 3_600_000 * (r.below(9) == 0) as i64;
                    let mut s = Span { input, output, ended_at: Some(at + 3), ..Span::new(format!("t{c}"), format!("s{id}"), "llm", at) };
                    s.name = ["chat", "tool", ""][r.below(3)].into();
                    s.error = (r.below(9) == 0).then(|| "\0 \"e\\ 日本".to_string());
                    s.attributes = (r.below(5) == 0).then(|| serde_json::json!({"input": "not the input", "n": [1.5, {"output": "x"}]}));
                    spans.push(s);
                }
            }
            writes.push((spans, [0, 0, 1, 2, 3][r.below(5)] * (w > 0) as u8));
        }
        while phrases.len() > 60 {
            phrases.swap_remove(r.below(phrases.len()));
        }
        let fill = |st: &Store, pieces: bool| {
            for (spans, then) in &writes {
                if *then == 2 && pieces {
                    testing::dirty(st, 1);
                }
                st.write(spans.clone()).unwrap();
                if *then == 2 && pieces {
                    let _ = testing::read_back(st);
                    testing::dirty(st, 0);
                }
                if *then == 1 {
                    st.commit().unwrap();
                }
                if *then == 3 {
                    // An upsert of the first spans of the write, with one text changed.
                    let mut again: Vec<Span> = spans.iter().take(3).cloned().collect();
                    again.iter_mut().for_each(|s| s.output.push_str(" again w1 w2"));
                    st.upsert(again).unwrap();
                }
            }
            st.commit().unwrap();
        };
        let open = |name: &str, pieces: bool| {
            let d = dir.join(format!("{seed}-{name}"));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            testing::BULK.set((load && pieces).then(limits));
            testing::READ_BACK.set(pieces);
            let o = Options { commit_interval: None, durability, pieces, load_memory_bytes: if pieces { Options::default().load_memory_bytes } else { Some(0) }, ..Default::default() };
            let st = Store::open(&d, o).unwrap();
            testing::BULK.set(None);
            testing::READ_BACK.set(false);
            (st, d)
        };
        let ((st, d), (plain, plain_dir)) = (open("pieces", true), open("plain", false));
        fill(&st, true);
        fill(&plain, false);
        let (got, want) = (everything(&st, &phrases), everything(&plain, &phrases));
        let mut hits = 0;
        for (k, a) in &got {
            hits += (k.starts_with("ask") && a.lines().count() > 1) as usize;
            if want.get(k) != Some(a) {
                println!("store {seed} WRONG ANSWER (not that of a store with no pieces): {k}\n  pieces: {:?}\n  plain:  {:?}", a.chars().take(600).collect::<String>(), want.get(k).map(|b| b.chars().take(600).collect::<String>()));
            }
            println!("store {seed} answer {:016x} {}", hash_of(a), k.chars().take(80).collect::<String>().escape_debug());
        }
        let spans: usize = writes.iter().map(|w| w.0.len()).sum();
        let n = testing::rebuild_counts(&st);
        let aside = testing::cuts_aside(&st);
        println!("store {seed} calls: {} writes, {spans} spans, {:?}, load {load}, {} asks with a hit of {}", writes.len(), durability, hits, got.keys().filter(|k| k.starts_with("ask")).count());
        // (Not compared between the builds by hand: how often the thread next to the caller ran depends on timing.)
        eprintln!("store {seed} rebuilt hours {} spans {}, cuts aside {aside:?}, read back {:?}", n[1], n[3], testing::read_back_counts(&st));
        st.close().unwrap();
        plain.close().unwrap();
        for f in files(&d) {
            println!("store {seed} file {f}");
        }
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&plain_dir);
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let n = |i: usize| a[i].parse::<u64>().unwrap();
    match a[1].as_str() {
        "cut" => cut(n(2), n(3), a.len() > 4),
        "store" => store(n(2), n(3), Path::new(&a[4])),
        _ => panic!("cut or store"),
    }
}
