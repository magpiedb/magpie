//! Gate 6 cases (bench/gate6/run.py; docs/gate6/acceptance.md): the search kinds of gates 4 and 5, the public reads,
//! a fixed upsert workload with synthetic sessions, the reader states and a digest of every measured store, each
//! answer checked against an oracle OUTSIDE its timer. Public API only, plus the counters and the threaded count of
//! `magpiedb::testing` and the cut of `magpiedb::internals` (hidden from the docs; they count and change nothing).
//!
//!   magpie-bench g6-cases   <data dir> <cases.json> [--seed 1] [--per-kind 8]
//!   magpie-bench g6-kinds   <store> <variant> <cases.json> <out.json> [--repeats 7] [--round 0] [--threads 4] [--kinds a,b] [--oracle <kinds.json>]
//!   magpie-bench g6-walk    <store> <variant> <cases.json> <out.json> [--oracle <walk.json>]   (every page of every case)
//!   magpie-bench g6-reads   <store> <variant> <cases.json> <out.json> [--repeats 7] [--export-repeats 1 (0: no export)] [--oracle <reads.json>]
//!   magpie-bench g6-digest  <store> <variant> <out.json> --oracle <reads.json>   (the export of a measured store: lines + multiset)
//!   magpie-bench g6-upserts <new store> <variant> <out.json> [--traces 2000] [--children 6] [--stream 2000] [--session-traces 60] [--repeats 7]
//!   magpie-bench g6-readers <store copy> <variant> <cases.json> <out.json> [--repeats 7] [--callers 4] [--oracle <kinds.json>]
//!
//! The kinds are the 27 kinds of `crates/core/tests/real_search.rs` (gates 4, 4b, 4c, 5), made the same way: from
//! the real cut of a text (`internals::Cutter`), so "over a cut" is a fact of the case (`cuts_crossed`), not a hope;
//! and the extra kinds of gate 6 (common and missing words, a missing phrase, a prefix of several words, AND/OR/NOT
//! contexts, a join of two span conditions in one trace, a sum by model).
//!
//! PRIVATE: cases.json holds words, phrases and ids taken from the data (real text for the real-* sets). It stays
//! in the run's scratch folder. The out files hold case ids, kinds, sha256 of each answer, counts and times only:
//! never a word of the data (AGENTS.md "Cross-area facts").
//!
//! Exit 1 when an answer differs from the oracle or between two runs of one call (also of the concurrent calls of
//! g6-readers), or a call fails where its oracle did not (an error is an answer too: its sha256 and length). The out
//! file is written first, with `status`.
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::time::Instant;

use magpiedb::internals::{Cutter, Tok, CUT_FROM, TARGET};
use magpiedb::{ExportQuery, Filter, GroupBy, Metric, Options, SearchQuery, Sort, Span, Store, StrField, Text, TraceQuery};
use serde::Deserialize;
use serde_json::{json, Value};

type R<T> = magpiedb::Result<T>;

fn sha(b: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, b).as_ref())
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}
fn flag<'a>(a: &'a [String], name: &str) -> Option<&'a str> {
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1)).map(String::as_str)
}
fn num(a: &[String], name: &str, default: u64) -> u64 {
    flag(a, name).map(|v| v.parse().unwrap_or_else(|_| panic!("{name}: a number, not {v:?}"))).unwrap_or(default)
}
fn read_json(p: &Path) -> Value {
    serde_json::from_slice(&fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}
/// An error as an answer: the sha256 and the length of its text (the text can quote the data: stderr only).
fn err_answer(e: impl std::fmt::Display) -> Value {
    let t = e.to_string();
    eprintln!("g6: a call failed: {t}");
    json!({"error_sha256": sha(t.as_bytes()), "error_len": t.len()})
}
/// The answer of rows: their count, the sha256 of their JSON, the sha256 of the next cursor (None: no next page).
fn rows_answer<T: serde::Serialize>(rows: &[T], cursor: Option<&String>) -> Value {
    json!({"rows": rows.len(), "rows_sha256": sha(&serde_json::to_vec(rows).unwrap()), "next_page": cursor.is_some(), "cursor_sha256": cursor.map(|c| sha(c.as_bytes()))})
}

fn arg(a: &[String], i: usize) -> &Path {
    Path::new(a.get(i).unwrap_or_else(|| panic!("{}: argument {i} missing (see bench/magpie/src/gate6.rs)", a[0])))
}

pub fn main(a: &[String], opts: impl Fn(&str, bool) -> Options) -> R<()> {
    let p = |i: usize| arg(a, i);
    match a[0].as_str() {
        "g6-cases" => cases(p(1), p(2), num(a, "--seed", 1), num(a, "--per-kind", 8) as usize),
        "g6-kinds" => kinds(p(1), &a[2], p(3), p(4), a, &opts),
        "g6-walk" => walk(p(1), &a[2], p(3), p(4), a, &opts),
        "g6-reads" => reads(p(1), &a[2], p(3), p(4), a, &opts),
        "g6-digest" => digest(p(1), &a[2], p(3), a, &opts),
        "g6-upserts" => upserts(p(1), &a[2], p(3), a, &opts),
        "g6-readers" => readers(p(1), &a[2], p(3), p(4), a, &opts),
        c => panic!("unknown command {c}"),
    }
}

// ---------- cases ----------

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Line {
    trace_id: String,
    #[serde(default)]
    user_id: Option<String>,
    span_id: String,
    #[serde(default)]
    span_type: Option<String>,
    started_at: i64,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    input: String,
    #[serde(default)]
    output: String,
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

/// The 27 kinds of `crates/core/tests/real_search.rs` (same order, same generation), with a short id each.
pub const INHERITED: [(&str, &str); 27] = [
    ("word", "word"),
    ("phrase_in_2_4", "phrase of 2 to 4 words inside a piece"),
    ("phrase_cut_2_6", "phrase of 2 to 6 words over a cut"),
    ("phrase_in_10_20", "phrase of 10 to 20 words inside a piece"),
    ("phrase_cut_10_20", "phrase of 10 to 20 words over a cut"),
    ("phrase_two_cuts", "phrase over two cuts (a whole piece and words on both sides)"),
    ("contains_word", "contains of one word"),
    ("prefix_word", "prefix of one word"),
    ("contains_words", "contains of several words (gate 5)"),
    ("word_trace", "word, with the trace id of its span"),
    ("phrase_cut_2_6_trace", "phrase of 2 to 6 words over a cut, with the trace id of its span"),
    ("phrase_cut_10_20_trace", "phrase of 10 to 20 words over a cut, with the trace id of its span"),
    ("phrase_cut_2_6_hour", "phrase of 2 to 6 words over a cut, with the hour of its span"),
    ("phrase_cut_2_6_session", "phrase of 2 to 6 words over a cut, with the session id of its span"),
    ("phrase_cut_2_6_user", "phrase of 2 to 6 words over a cut, with the user id of its span"),
    ("word_session", "word, with the session id of its span"),
    ("phrase_cut_2_6_other_trace", "phrase of 2 to 6 words over a cut, with the trace id of another span (a miss)"),
    ("phrase_cut_near_miss_trace", "phrase over a cut with a word that is nowhere, with the trace id of its span (a near miss)"),
    ("phrase_cut_10_20_session", "phrase of 10 to 20 words over a cut, with the session id of its span"),
    ("word_user", "word, with the user id of its span"),
    ("word_hour", "word, with the hour of its span"),
    ("phrase_cut_10_20_user", "phrase of 10 to 20 words over a cut, with the user id of its span"),
    ("phrase_cut_10_20_hour", "phrase of 10 to 20 words over a cut, with the hour of its span"),
    ("contains_word_trace", "contains of one word, with the trace id of its span"),
    ("contains_word_user", "contains of one word, with the user id of its span"),
    ("contains_word_session", "contains of one word, with the session id of its span"),
    ("contains_word_hour", "contains of one word, with the hour of its span"),
];
/// The kinds gate 6 adds (design 4.1: misses, common words, AND/OR/NOT, joins, a sum; gate 5: prefix of several words).
pub const EXTRA: [(&str, &str); 9] = [
    ("word_common", "one of the most frequent words of the sample"),
    ("word_miss", "a word that is nowhere"),
    ("phrase_miss", "phrase over a cut with a word that is nowhere, no key"),
    ("prefix_words", "prefix of several words (gate 5)"),
    ("and_kind", "a word AND the span kind of its span"),
    ("or_words", "one of two words"),
    ("not_kind", "a word AND NOT the span kind of its span"),
    ("join_traces", "traces with a span of a phrase over a cut AND a span of a kind (TraceQuery any_span)"),
    ("agg_model", "the sums by model (total tokens, cost, duration) of the spans of a word"),
];
/// The kinds that need a session id in the data: the base data sets have none; their coverage is the synthetic
/// sessions of g6-upserts (design 3: "add nonempty synthetic session cases, and label real coverage absent").
pub const SESSION_KINDS: [&str; 4] = ["phrase_cut_2_6_session", "word_session", "phrase_cut_10_20_session", "contains_word_session"];

/// A query of an inherited kind from one text, with the byte range of a phrase (for its cuts), or None (the text has
/// no place for it). The body of `needle` of `crates/core/tests/real_search.rs`.
fn needle(kind: usize, text: &str, toks: &[Tok], pieces: &[(usize, u32)], r: &mut Rng) -> Option<(Text, Option<(usize, usize)>)> {
    let raw = |a: usize, b: usize| (text[toks[a].from as usize..toks[b].to as usize].to_string(), Some((toks[a].from as usize, toks[b].to as usize)));
    let word = |r: &mut Rng| -> Option<&str> {
        let t = toks[r.below(toks.len() as u64) as usize];
        let w = &text[t.from as usize..t.to as usize];
        (w.len() < 256 && w.chars().count() >= 4).then_some(w)
    };
    let first_of = |i: usize| -> usize { if i == 0 { 0 } else { toks.partition_point(|t| (t.from as usize) < pieces[i - 1].0) } };
    let phrase = |(s, range): (String, Option<(usize, usize)>)| (Text::phrase(s), range);
    let inside = |n: usize, r: &mut Rng| -> Option<(Text, Option<(usize, usize)>)> {
        let i = r.below(pieces.len() as u64) as usize;
        let (a, b) = (first_of(i), first_of(i + 1).min(toks.len()));
        if b < a + n {
            return None;
        }
        let s = a + r.below((b - a - n + 1) as u64) as usize;
        Some(phrase(raw(s, s + n - 1)))
    };
    let over = |before: usize, after: usize, r: &mut Rng| -> Option<(Text, Option<(usize, usize)>)> {
        if pieces.len() < 2 {
            return None;
        }
        let next = first_of(1 + r.below(pieces.len() as u64 - 1) as usize);
        (next >= before && next + after <= toks.len() && next < toks.len()).then(|| phrase(raw(next - before, next + after - 1)))
    };
    match kind {
        0 | 9 | 15 | 19 | 20 => word(r).map(|w| (Text::words(w), None)),
        1 => inside(2 + r.below(3) as usize, r),
        3 => inside(10 + r.below(11) as usize, r),
        2 | 10 | 12 | 13 | 14 | 16 | 17 => over(1 + r.below(3) as usize, 1 + r.below(3) as usize, r),
        4 | 11 | 18 | 21 | 22 => {
            let b = 1 + r.below(12) as usize;
            over(b, (10 + r.below(11) as usize).saturating_sub(b).max(1), r)
        }
        5 => {
            if pieces.len() < 3 {
                return None;
            }
            let i = 1 + r.below(pieces.len() as u64 - 2) as usize;
            let (a, b) = (first_of(i), first_of(i + 1));
            let (x, y) = (1 + r.below(3) as usize, 1 + r.below(3) as usize);
            (a >= x && b + y <= toks.len() && b > a).then(|| phrase(raw(a - x, b + y - 1)))
        }
        6 | 23..=26 => word(r).filter(|w| w.is_ascii()).map(|w| (Text::contains(&w[1..w.len() - 1]), None)),
        7 => word(r).filter(|w| w.is_ascii()).map(|w| (Text::prefix(&w[..w.len() - 1]), None)),
        _ => {
            let n = 2 + r.below(2) as usize;
            let s = r.below((toks.len().saturating_sub(n) + 1) as u64) as usize;
            if s + n > toks.len() {
                return None;
            }
            let t = raw(s, s + n - 1).0;
            (t.is_ascii() && t.len() > 4).then(|| (Text::contains(&t[1..t.len() - 1]), None))
        }
    }
}

/// The cuts of the store (the end offsets of the pieces but the last) strictly inside a byte range.
fn cuts_inside(pieces: &[(usize, u32)], range: (usize, usize)) -> usize {
    pieces.iter().take(pieces.len().saturating_sub(1)).filter(|p| range.0 < p.0 && p.0 < range.1).count()
}

/// Of a phrase kind: how many cuts its phrase must cross (over a cut: at least 1; over two cuts: at least 2; inside
/// a piece: 0). Checked when the case is made: "over a cut" is a fact of each case.
fn cuts_wanted(id: &str) -> Option<(usize, usize)> {
    if id.starts_with("phrase_in_") {
        Some((0, 0))
    } else if id == "phrase_two_cuts" {
        Some((2, usize::MAX))
    } else if id.starts_with("phrase_cut") || id == "phrase_miss" || id == "join_traces" {
        Some((1, usize::MAX))
    } else {
        None
    }
}

fn cases(data: &Path, out: &Path, seed: u64, per_kind: usize) -> R<()> {
    // One pass: spans per trace (for the reads), a seeded pool of spans with a text the store cuts (reservoir).
    const POOL: usize = 600;
    const TEXT_MAX: usize = 4 << 20; // a text over 4 MiB stays out of the pool (memory of this process only)
    let mut per_trace: HashMap<String, (u64, Vec<String>)> = HashMap::new();
    let mut pool: Vec<Line> = Vec::new();
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let (mut seen, mut lines, mut with_session, mut with_user) = (0u64, 0u64, 0u64, 0u64);
    let fits = |t: &str| t.len() >= CUT_FROM && t.len() <= TEXT_MAX;
    for line in BufReader::with_capacity(8 << 20, File::open(data.join("spans.ndjson"))?).lines() {
        let l: Line = serde_json::from_str(&line?).expect("bad span line");
        lines += 1;
        with_session += l.session_id.is_some() as u64;
        with_user += l.user_id.is_some() as u64;
        let e = per_trace.entry(l.trace_id.clone()).or_default();
        e.0 += 1;
        if e.1.len() < 3 {
            e.1.push(l.span_id.clone());
        }
        if fits(&l.input) || fits(&l.output) {
            seen += 1;
            if pool.len() < POOL {
                pool.push(l);
            } else {
                let j = r.below(seen) as usize;
                if j < POOL {
                    pool[j] = l;
                }
            }
        }
    }
    pool.sort_by(|a, b| (&a.trace_id, &a.span_id).cmp(&(&b.trace_id, &b.span_id)));
    let mut cutter = Cutter::new(TARGET);
    // The cut and the words of a text of the pool, made once.
    let mut made: HashMap<(usize, bool), (Vec<Tok>, Vec<(usize, u32)>)> = HashMap::new();
    // The most frequent words of the pool (for word_common).
    let mut freq: HashMap<String, u64> = HashMap::new();
    for s in &pool {
        for w in s.input.split(|c: char| !c.is_alphanumeric()).chain(s.output.split(|c: char| !c.is_alphanumeric())) {
            if w.chars().count() >= 3 && w.len() < 64 {
                *freq.entry(w.to_lowercase()).or_default() += 1;
            }
        }
    }
    let mut common: Vec<(String, u64)> = freq.into_iter().collect();
    common.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut out_cases: Vec<Value> = Vec::new();
    let mut tries_used: BTreeMap<&str, u64> = BTreeMap::new();
    let all: Vec<(&str, &str)> = INHERITED.iter().chain(EXTRA.iter()).copied().collect();
    for (kind_no, (id, _)) in all.iter().enumerate() {
        let mut n = 0usize;
        let mut tries = 0u64;
        while n < per_kind && tries < 20_000 && !pool.is_empty() {
            tries += 1;
            let i = r.below(pool.len() as u64) as usize;
            let s = &pool[i];
            let input = (r.below(2) == 0 && fits(&s.input)) || !fits(&s.output);
            let text = if input { &s.input } else { &s.output };
            if !fits(text) {
                continue;
            }
            let (toks, pieces) = made.entry((i, input)).or_insert_with(|| {
                let cut = cutter.cut(text);
                let mut toks = Vec::new();
                cutter.words(text, &mut toks);
                (toks, cut.pieces)
            });
            let (toks, pieces): (&[Tok], &[(usize, u32)]) = (toks, pieces);
            if toks.len() < 30 {
                continue;
            }
            let hour = s.started_at.div_euclid(3_600_000) * 3_600_000;
            let base = |t: Text| Filter { text: Some(t), ..Default::default() };
            let mut join: Option<Filter> = None;
            let (filter, range): (Filter, Option<(usize, usize)>) = if kind_no < INHERITED.len() {
                let Some((t, range)) = needle(kind_no, text, toks, pieces, &mut r) else { continue };
                let f = match kind_no {
                    9..=11 | 23 => Filter { trace_id: Some(s.trace_id.clone()), ..base(t) },
                    12 | 20 | 22 | 26 => Filter { from: Some(hour), to: Some(hour + 3_600_000), ..base(t) },
                    19 | 21 | 24 | 14 => match &s.user_id {
                        Some(u) => Filter { user_id: Some(u.clone()), ..base(t) },
                        None => continue,
                    },
                    13 | 15 | 18 | 25 => match &s.session_id {
                        Some(x) => Filter { session_id: Some(x.clone()), ..base(t) },
                        None => continue,
                    },
                    16 => {
                        let other = &pool[r.below(pool.len() as u64) as usize];
                        if other.trace_id == s.trace_id {
                            continue;
                        }
                        Filter { trace_id: Some(other.trace_id.clone()), ..base(t) }
                    }
                    17 => {
                        let Text::Phrase(x) = t else { continue };
                        Filter { trace_id: Some(s.trace_id.clone()), ..base(Text::phrase(format!("{x} zzqnowherezz"))) }
                    }
                    _ => base(t),
                };
                (f, range)
            } else {
                let word = |r: &mut Rng| -> Option<String> {
                    let t = toks[r.below(toks.len() as u64) as usize];
                    let w = &text[t.from as usize..t.to as usize];
                    (w.len() < 256 && w.chars().count() >= 4).then(|| w.to_string())
                };
                match *id {
                    "word_common" => match common.get(n) {
                        Some((w, _)) => (base(Text::words(w.clone())), None),
                        None => break,
                    },
                    "word_miss" => (base(Text::words(format!("zqxv{:x}j", r.below(0xfffff)))), None),
                    "phrase_miss" => {
                        let Some((Text::Phrase(x), range)) = needle(2, text, toks, pieces, &mut r) else { continue };
                        (base(Text::phrase(format!("{x} zzqnowherezz"))), range)
                    }
                    "prefix_words" => {
                        let st = r.below((toks.len() - 3) as u64) as usize;
                        let third: String = text[toks[st + 2].from as usize..toks[st + 2].to as usize].chars().take(3).collect();
                        let two = &text[toks[st].from as usize..toks[st + 1].to as usize];
                        if !two.is_ascii() || third.chars().count() < 3 {
                            continue;
                        }
                        (base(Text::prefix(format!("{two} {third}"))), None)
                    }
                    "and_kind" | "not_kind" => {
                        let (Some(w), Some(k)) = (word(&mut r), s.span_type.clone()) else { continue };
                        if *id == "and_kind" {
                            (Filter { kind: Some(k), ..base(Text::words(w)) }, None)
                        } else {
                            (Filter { not: Some(Box::new(Filter { kind: Some(k), ..Default::default() })), ..base(Text::words(w)) }, None)
                        }
                    }
                    "or_words" => {
                        let (Some(a), Some(b)) = (word(&mut r), word(&mut r)) else { continue };
                        (Filter { or: Some(vec![base(Text::words(a)), base(Text::words(b))]), ..Default::default() }, None)
                    }
                    "join_traces" => {
                        let Some((t, range)) = needle(2, text, toks, pieces, &mut r) else { continue };
                        let Some(k) = pool[r.below(pool.len() as u64) as usize].span_type.clone() else { continue };
                        join = Some(Filter { kind: Some(k), ..Default::default() });
                        (base(t), range)
                    }
                    _ => {
                        let Some(w) = word(&mut r) else { continue };
                        (base(Text::words(w)), None) // agg_model
                    }
                }
            };
            let cuts = range.map(|rg| cuts_inside(pieces, rg));
            if let (Some((lo, hi)), Some(c)) = (cuts_wanted(id), cuts) {
                assert!(c >= lo && c <= hi, "g6-cases: {id} crosses {c} cuts (wanted {lo}..{hi}): the generator is wrong");
            }
            let words = match &filter.text {
                Some(Text::Words(x) | Text::Phrase(x) | Text::Contains(x) | Text::Prefix(x)) => x.split_whitespace().count(),
                None => 0,
            };
            let modes: &[&str] = match *id {
                "join_traces" => &["count", "newest50"],
                "agg_model" => &["rows"],
                _ => &["count", "newest50", "threaded_count"],
            };
            out_cases.push(json!({"id": format!("{id}-{n}"), "kind": id, "filter": filter, "join": join, "cuts_crossed": cuts, "words": words, "modes": modes}));
            n += 1;
        }
        tries_used.insert(*id, tries);
    }
    // The traces of the reads (D): the smallest, the typical (median span count) and the largest trace.
    let mut sizes: Vec<(&String, &(u64, Vec<String>))> = per_trace.iter().collect();
    sizes.sort_by(|a, b| a.1 .0.cmp(&b.1 .0).then(a.0.cmp(b.0)));
    let pick_trace = |i: usize| sizes.get(i).map(|(t, (n, spans))| json!({"trace_id": t, "spans": n, "span_ids": spans}));
    let traces = json!({"tiny": pick_trace(0), "typical": pick_trace(sizes.len() / 2), "largest": pick_trace(sizes.len().saturating_sub(1))});
    let by_kind: BTreeMap<&str, usize> = all.iter().map(|(k, _)| (*k, out_cases.iter().filter(|c| c["kind"] == *k).count())).collect();
    let v = json!({"schema": "g6-cases/2", "private": "holds text of the data: keep in the run's scratch folder, never in results/",
        "seed": seed, "per_kind": per_kind, "spans_in_data": lines, "spans_with_a_cut_text": seen, "spans_with_a_session": with_session,
        "spans_with_a_user": with_user, "pool": pool.len(), "kinds": all.iter().map(|(k, d)| json!({"kind": k, "what": d})).collect::<Vec<_>>(),
        "session_kinds": SESSION_KINDS, "cases_per_kind": by_kind, "tries_per_kind": tries_used, "cases": out_cases, "traces": traces});
    fs::write(out, serde_json::to_string_pretty(&v).unwrap())?;
    println!("{}", json!({"cases": v["cases"].as_array().unwrap().len(), "cases_per_kind": by_kind, "spans_in_data": lines, "spans_with_a_session": with_session}));
    Ok(())
}

// ---------- shared: time, check, compare ----------

/// A call whose clock stops BEFORE its answer is made: `call` returns the raw result, `answer` turns it into a value
/// outside the clock. Every run must give the same answer.
fn timed2<T>(runs: usize, mut call: impl FnMut() -> T, answer: impl Fn(T) -> Value) -> (Vec<f64>, Value, bool) {
    let mut out = Vec::with_capacity(runs);
    let mut times = Vec::with_capacity(runs);
    for _ in 0..runs {
        let t = Instant::now();
        let r = call();
        times.push(ms(t));
        out.push(answer(r));
    }
    let same = out.windows(2).all(|w| w[0] == w[1]);
    (times, out.into_iter().next().unwrap_or(Value::Null), same)
}

fn oracle_map(a: &[String]) -> Option<HashMap<String, Value>> {
    let o = read_json(Path::new(flag(a, "--oracle")?));
    Some(o["results"].as_array().into_iter().flatten().map(|r| (r["key"].as_str().unwrap().to_string(), r["answer"].clone())).collect())
}

/// Writes the out file with its status (ok only when something was checked and every check held), then exits 1 on
/// any failed check.
fn finish(out: &Path, mut v: Value) -> R<()> {
    let rs = v["results"].as_array().cloned().unwrap_or_default();
    let bad: Vec<String> = rs.iter().filter(|r| r["ok"] != true).map(|r| r["key"].as_str().unwrap_or("?").to_string()).collect();
    v["status"] = if bad.is_empty() && !rs.is_empty() { "ok".into() } else { "fail".into() };
    v["failed"] = json!(bad);
    // true: a test feature of the engine changed the default of the option, and gate 6 refuses the build
    v["pieces_default_build"] = magpiedb::testing::PIECES_OFF_DEFAULT.into();
    fs::write(out, serde_json::to_string_pretty(&v).unwrap())?;
    println!("{}", json!({"out": out, "status": v["status"], "results": rs.len(), "failed": bad.len()}));
    if v["status"] != "ok" {
        eprintln!("g6: {} call(s) gave a wrong or unstable answer, or nothing was checked: {:?}", bad.len(), &bad[..bad.len().min(10)]);
        std::process::exit(1);
    }
    Ok(())
}

fn record(key: String, kind: &str, times: Vec<f64>, answer: Value, same: bool, oracle: &Option<HashMap<String, Value>>) -> Value {
    let want = oracle.as_ref().map(|o| o.get(&key).cloned().unwrap_or(Value::Null));
    // An export promises no order for spans with one start time (`Store::export`), and two stores with the same spans
    // in other segments give them in another order (G6-D27: 45 of 809,982 lines of `small`, pieces off against on).
    // So an export equals its oracle by its bytes, its lines and its multiset digest, as `g6-digest` compares it; the
    // sha256 of the stream in order stays in the answer, for the record.
    let same_lines = |w: &Value| kind == "export" && ["bytes", "lines", "multiset"].iter().all(|k| !w[*k].is_null() && w[*k] == answer[*k]);
    let ok = same && want.as_ref().is_none_or(|w| *w == answer || same_lines(w));
    let why = if !same { "UNSTABLE" } else if !ok { if want == Some(Value::Null) { "NOT_IN_ORACLE" } else { "ORACLE_MISMATCH" } } else { "OK" };
    json!({"key": key, "kind": kind, "cold_ms": times.first(), "warm_ms": times.get(1..).unwrap_or(&[]), "answer": answer, "ok": ok, "code": why,
        "checked_against": if oracle.is_some() { "oracle" } else { "none (this file is an oracle)" }})
}

#[derive(Clone)]
struct Case {
    id: String,
    kind: String,
    filter: Filter,
    join: Option<Filter>,
    modes: Vec<String>,
}

fn load_cases(p: &Path) -> (Value, Vec<Case>) {
    let c = read_json(p);
    let list = c["cases"].as_array().expect("cases").iter().map(|x| Case {
        id: x["id"].as_str().unwrap().to_string(),
        kind: x["kind"].as_str().unwrap().to_string(),
        filter: serde_json::from_value::<Filter>(x["filter"].clone()).expect("a case filter"),
        join: (!x["join"].is_null()).then(|| serde_json::from_value::<Filter>(x["join"].clone()).expect("a join filter")),
        modes: x["modes"].as_array().map(|m| m.iter().map(|s| s.as_str().unwrap().to_string()).collect())
            .unwrap_or_else(|| vec!["count".into(), "newest50".into(), "threaded_count".into()]),
    }).collect();
    (c, list)
}

fn file_sha(p: &Path) -> String {
    sha(&fs::read(p).unwrap_or_default())
}

/// The sums of the `agg_model` kind (review of 74856ba, finding 4: a sum that is asked for, not only a count by model).
const AGG_METRICS: [Metric; 3] = [Metric::TotalTokens, Metric::CostNanos, Metric::DurationMs];
const AGG_METRIC_NAMES: [&str; 3] = ["total_tokens", "cost_nanos", "duration_ms"];

/// One mode of one case, raw (its answer is made after the clock by `answer_of`).
enum Raw {
    Count(magpiedb::Result<u64>),
    Spans(magpiedb::Result<magpiedb::SpanList>),
    Traces(magpiedb::Result<magpiedb::TraceList>),
    Groups(magpiedb::Result<Vec<magpiedb::GroupRow>>),
}
fn run_mode(st: &Store, c: &Case, mode: &str, threads: usize) -> Raw {
    let join = |limit: usize| TraceQuery { any_span: vec![c.filter.clone(), c.join.clone().unwrap_or_default()], limit, ..Default::default() };
    match (mode, c.join.is_some()) {
        ("count", false) => Raw::Count(st.count(&c.filter)),
        ("newest50", false) => Raw::Spans(st.search_query(&SearchQuery { filter: c.filter.clone(), sort: Sort::Newest, limit: 50, cursor: None, preview_chars: None })),
        ("threaded_count", false) => Raw::Count(magpiedb::testing::count_on_threads(st, &c.filter, threads)),
        ("count", true) => Raw::Traces(st.find_traces(&join(0))),
        ("newest50", true) => Raw::Traces(st.find_traces(&join(50))),
        ("rows", _) => Raw::Groups(st.aggregate(&c.filter, GroupBy::Field(StrField::Model), &AGG_METRICS)),
        (m, _) => panic!("unknown mode {m}"),
    }
}
fn answer_of(r: Raw) -> Value {
    match r {
        Raw::Count(r) => r.map_or_else(err_answer, |n| json!({"count": n})),
        Raw::Spans(r) => r.map_or_else(err_answer, |l| rows_answer(&l.spans, l.next_cursor.as_ref())),
        Raw::Traces(r) => r.map_or_else(err_answer, |l| json!({"count": l.count, "page": rows_answer(&l.traces, l.next_cursor.as_ref())})),
        Raw::Groups(r) => r.map_or_else(err_answer, |g| {
            // the rows with their sums (compared with the oracle), and the sums asked for (the runner requires them)
            let mut v = rows_answer(&g, None);
            v["metrics"] = json!(AGG_METRIC_NAMES);
            v
        }),
    }
}

// ---------- kinds (rows A, C) ----------

fn kinds(dir: &Path, variant: &str, cases_p: &Path, out: &Path, a: &[String], opts: &dyn Fn(&str, bool) -> Options) -> R<()> {
    let (repeats, round, threads) = (num(a, "--repeats", 7) as usize, num(a, "--round", 0) as usize, num(a, "--threads", 4) as usize);
    let oracle = oracle_map(a);
    let (_, mut list) = load_cases(cases_p);
    if let Some(only) = flag(a, "--kinds") {
        let only: Vec<&str> = only.split(',').collect();
        list.retain(|c| only.contains(&c.kind.as_str()));
    }
    let t = Instant::now();
    let st = Store::open(dir, opts(variant, true))?;
    let open_ms = ms(t);
    // A deterministic order that moves with the round, so no case is always first (warmth).
    if !list.is_empty() {
        let k = (round * 7919) % list.len();
        list.rotate_left(k);
    }
    let mut results = Vec::new();
    // The work of a call over all its runs, counted: the reads of the scan search and the counts of the fast search
    // by name (`testing::FAST_NAMES`). Counts, not times; read outside the clock.
    let scan = |st: &Store| (magpiedb::testing::scan_read(st), magpiedb::testing::fast_counts(st));
    type Work = ([u64; 3], [u64; magpiedb::testing::FAST_COUNT]);
    let with_scan = |mut r: Value, before: Work, after: Work| {
        r["scan_read_delta_all_runs"] = json!((0..3).map(|i| after.0[i] - before.0[i]).collect::<Vec<u64>>());
        r["fast_delta_all_runs"] = magpiedb::testing::FAST_NAMES.iter().enumerate().filter(|(i, _)| after.1[*i] != before.1[*i])
            .map(|(i, n)| (n.to_string(), json!(after.1[i] - before.1[i]))).collect::<serde_json::Map<String, Value>>().into();
        r
    };
    for c in &list {
        for mode in &c.modes {
            let s0 = scan(&st);
            let (times, ans, same) = timed2(1 + repeats, || run_mode(&st, c, mode, threads), answer_of);
            results.push(with_scan(record(format!("{}/{mode}", c.id), &c.kind, times, ans, same, &oracle), s0, scan(&st)));
        }
    }
    finish(out, json!({"schema": "g6-kinds/2", "variant": variant, "pieces": opts(variant, false).pieces, "round": round, "repeats": repeats,
        "threads_of_threaded_count": threads, "open_ms": open_ms, "cases_sha256": file_sha(cases_p), "order_rotation": round,
        "modes": "count = Store::count; newest50 = Store::search_query newest, limit 50, no preview; threaded_count = testing::count_on_threads (a pool of `threads` per call, made inside the clock); join: Store::find_traces any_span (count: limit 0; newest50: limit 50); rows: Store::aggregate by model",
        "timing": "cold_ms = first run of the call in this process (other calls ran before it in the round); warm_ms = the next `repeats` runs; the answer is made and hashed after the clock stops",
        "reader_state_bytes_at_the_end": magpiedb::testing::state_used(&st),
        "budget": magpiedb::testing::ledger(&st),
        "results": results}))
}

// ---------- every page of every case (verify, outside quiet time) ----------

fn walk(dir: &Path, variant: &str, cases_p: &Path, out: &Path, a: &[String], opts: &dyn Fn(&str, bool) -> Options) -> R<()> {
    let oracle = oracle_map(a);
    let (_, list) = load_cases(cases_p);
    let st = Store::open(dir, opts(variant, true))?;
    let mut results = Vec::new();
    for c in list.iter().filter(|c| c.kind != "agg_model") {
        let t = Instant::now();
        let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
        let (mut pages, mut rows, mut cursor): (u64, u64, Option<String>) = (0, 0, None);
        let walked: Result<u64, (u64, magpiedb::Error)> = loop {
            let page = if let Some(j) = &c.join {
                st.find_traces(&TraceQuery { any_span: vec![c.filter.clone(), j.clone()], limit: 50, cursor: cursor.clone(), ..Default::default() })
                    .map(|l| (serde_json::to_vec(&l.traces).unwrap(), l.traces.len() as u64, l.next_cursor, l.count))
            } else {
                st.search_query(&SearchQuery { filter: c.filter.clone(), sort: Sort::Newest, limit: 50, cursor: cursor.clone(), preview_chars: Some(300) })
                    .map(|l| (serde_json::to_vec(&l.spans).unwrap(), l.spans.len() as u64, l.next_cursor, 0))
            };
            match page {
                Err(e) => break Err((pages, e)),
                Ok((bytes, n, next, total)) => {
                    ctx.update(&bytes);
                    ctx.update(next.as_deref().unwrap_or("").as_bytes());
                    pages += 1;
                    rows += n;
                    cursor = next;
                    if pages % 1000 == 0 {
                        eprintln!("g6-walk {}: {pages} pages", c.id);
                    }
                    if cursor.is_none() {
                        break Ok(if c.join.is_some() { total } else { 0 });
                    }
                }
            }
        };
        // The rows of the walk are the count of the same filter (a page lost or given twice is caught).
        let ans = match walked {
            Err((at, e)) => {
                let mut v = err_answer(e);
                v["at_page"] = at.into();
                v
            }
            Ok(trace_total) => {
                let count = if c.join.is_some() { Ok(trace_total) } else { st.count(&c.filter) };
                json!({"pages": pages, "rows": rows, "sha256": hex(ctx.finish().as_ref()), "count": count.as_ref().ok(),
                    "rows_equal_count": count.as_ref().is_ok_and(|n| *n == rows)})
            }
        };
        let mut r = record(format!("walk/{}", c.id), &c.kind, vec![ms(t)], ans.clone(), true, &oracle);
        if ans.get("rows_equal_count") == Some(&json!(false)) {
            r["ok"] = false.into();
            r["code"] = "WALK_ROWS_NOT_THE_COUNT".into();
        }
        results.push(r);
    }
    finish(out, json!({"schema": "g6-walk/1", "variant": variant, "pieces": opts(variant, false).pieces, "cases_sha256": file_sha(cases_p),
        "what": "every page of 50 of every case (spans: previews of 300 characters; joins: trace rows), each page's rows and cursor hashed in order; the rows equal the count",
        "budget": magpiedb::testing::ledger(&st),
        "results": results}))
}

// ---------- the export: a digest any build of the same spans gives ----------

/// The export of a store as a digest: its lines, the sha256 of the stream in order, and a multiset digest (the
/// wrapping sum of the first 16 bytes of the sha256 of each line): equal for the same spans in any order (a store
/// loaded in another order, a reimport, a live load).
pub fn export_digest(st: &Store) -> R<Value> {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    let (mut bytes, mut lines, mut sum) = (0u64, 0u64, 0u128);
    for chunk in st.export(&ExportQuery::default())? {
        let chunk = chunk?;
        bytes += chunk.len() as u64;
        ctx.update(chunk.as_bytes());
        for line in chunk.split_terminator('\n') {
            lines += 1;
            let d = ring::digest::digest(&ring::digest::SHA256, line.as_bytes());
            sum = sum.wrapping_add(u128::from_be_bytes(d.as_ref()[..16].try_into().unwrap()));
        }
    }
    Ok(json!({"bytes": bytes, "lines": lines, "sha256": hex(ctx.finish().as_ref()), "multiset": format!("{sum:032x}")}))
}

fn digest(dir: &Path, variant: &str, out: &Path, a: &[String], opts: &dyn Fn(&str, bool) -> Options) -> R<()> {
    let want = oracle_map(a).expect("g6-digest needs --oracle <reads.json>").get("export").cloned().expect("the oracle has no export");
    let st = Store::open(dir, opts(variant, true))?;
    let t = Instant::now();
    let got = export_digest(&st).unwrap_or_else(err_answer);
    let ok = got["lines"] == want["lines"] && got["multiset"] == want["multiset"] && !want["multiset"].is_null();
    let r = json!({"key": "digest", "kind": "export_digest", "cold_ms": ms(t), "answer": got, "ok": ok, "code": if ok { "OK" } else { "EXPORT_DIFFERS" },
        "checked_against": "the export of the off store of verify (lines and multiset digest)"});
    finish(out, json!({"schema": "g6-digest/1", "variant": variant, "pieces": opts(variant, false).pieces, "budget": magpiedb::testing::ledger(&st), "results": [r]}))
}

// ---------- reads (row D) ----------

fn reads(dir: &Path, variant: &str, cases_p: &Path, out: &Path, a: &[String], opts: &dyn Fn(&str, bool) -> Options) -> R<()> {
    let (repeats, export_repeats) = (num(a, "--repeats", 7) as usize, num(a, "--export-repeats", 1) as usize);
    let oracle = oracle_map(a);
    let (c, list) = load_cases(cases_p);
    let t = Instant::now();
    let st = Store::open(dir, opts(variant, true))?;
    let open_ms = ms(t);
    let mut results = Vec::new();
    for class in ["tiny", "typical", "largest"] {
        let tr = &c["traces"][class];
        let Some(tid) = tr["trace_id"].as_str() else { continue };
        let (times, ans, same) = timed2(1 + repeats, || st.get_trace(tid), |r| r.map_or_else(err_answer, |s| rows_answer(&s, None)));
        results.push(record(format!("get_trace/{class}"), "get_trace", times, ans, same, &oracle));
        for (k, sid) in tr["span_ids"].as_array().into_iter().flatten().enumerate() {
            let sid = sid.as_str().unwrap();
            let (times, ans, same) = timed2(1 + repeats, || st.get_span(tid, sid), |r| r.map_or_else(err_answer, |s| rows_answer(&s.into_iter().collect::<Vec<Span>>(), None)));
            results.push(record(format!("get_span/{class}/{k}"), "get_span", times, ans, same, &oracle));
        }
    }
    // Pages of 50 with previews: every span, and a phrase over a cut; 200 and 7 characters (UTF-8 boundaries).
    let text_case = list.iter().find(|x| x.kind == "phrase_cut_2_6").map(|x| x.filter.clone());
    for (name, f) in [("all", Some(Filter::default())), ("text", text_case)] {
        let Some(f) = f else { continue };
        for chars in [200usize, 7] {
            let q = SearchQuery { filter: f.clone(), sort: Sort::Newest, limit: 50, cursor: None, preview_chars: Some(chars) };
            let (times, ans, same) = timed2(1 + repeats, || st.search_query(&q), |r| r.map_or_else(err_answer, |l| rows_answer(&l.spans, l.next_cursor.as_ref())));
            results.push(record(format!("page50_previews/{name}/{chars}"), "page50_previews", times, ans, same, &oracle));
        }
    }
    let tq = TraceQuery { limit: 50, preview_chars: Some(200), ..Default::default() };
    let (times, ans, same) = timed2(1 + repeats, || st.find_traces(&tq), |r| r.map_or_else(err_answer, |l| json!({"count": l.count, "page": rows_answer(&l.traces, l.next_cursor.as_ref())})));
    results.push(record("trace_page50_previews".into(), "trace_page50_previews", times, ans, same, &oracle));
    // The complete export, read and hashed as it streams (inside the clock: holding it to hash later would change
    // its memory). The same hash work on both sides.
    if export_repeats > 0 {
        let (times, ans, same) = timed2(export_repeats, || export_digest(&st), |r| r.unwrap_or_else(err_answer));
        results.push(record("export".into(), "export", times, ans, same, &oracle));
    }
    finish(out, json!({"schema": "g6-reads/2", "variant": variant, "pieces": opts(variant, false).pieces, "repeats": repeats, "export_repeats": export_repeats,
        "open_ms": open_ms, "cases_sha256": file_sha(cases_p),
        "timing": "cold_ms = first run in this process; export: the stream read and hashed inside the clock (both sides)",
        "budget": magpiedb::testing::ledger(&st), "results": results}))
}

// ---------- upserts and synthetic sessions (row E) ----------

const WORDS: [&str; 24] = ["alpha", "beta", "gamma", "delta", "tool", "call", "result", "user", "assistant", "system", "plan", "step",
    "error", "retry", "fetch", "parse", "write", "read", "token", "model", "trace", "span", "agent", "memory"];
/// The sessions of the synthetic data (every span of trace t is in session `g6s<t % 7>`).
const SESSIONS: u64 = 7;

/// A text of `len` bytes from a seeded word stream (no private text): the words of `WORDS`, a space or ".\n" between.
fn gen_text(len: usize, seed: u64) -> String {
    let mut r = Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) | 1);
    let mut s = String::with_capacity(len + 16);
    while s.len() < len {
        s.push_str(WORDS[r.below(WORDS.len() as u64) as usize]);
        s.push_str(if r.below(9) == 0 { ".\n" } else { " " });
    }
    s
}

fn up_span(t: u64, i: u32, version: u32, moved: bool, history: &str) -> Span {
    let start = 1_700_000_000_000 + (t as i64) * 7_000 + i as i64 + if moved { 2 * 3_600_000 } else { 0 };
    let mut s = Span::new(format!("g6u{t}"), if i == 0 { "root".to_string() } else { format!("c{i}") }, if i == 0 { "agent_run" } else { "model_generation" }, start);
    if i > 0 {
        s.parent_span_id = Some("root".into());
    }
    s.name = format!("step{i}");
    s.user_id = Some(format!("user{}", t % 50));
    s.session_id = Some(format!("g6s{}", t % SESSIONS));
    s.ended_at = Some(start + 10);
    let own = gen_text(1200, t * 1000 + i as u64 * 10 + version as u64);
    s.input = format!("{history}{own}");
    s.output = gen_text(300, t * 7 + i as u64 + 1_000_000 * version as u64);
    s
}

/// The session fixture (review of 74856ba, finding 3): traces `g6p<k>` in sessions `g6p<k % 3>`, a root with a plain
/// text (words of `WORDS` and single spaces, nothing else) and 3 children that send the root's text again before their
/// own (with pieces: pointers). Every session family is cased on these texts and checked against a brute force.
fn plain_text(len: usize, seed: u64) -> String {
    let mut r = Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) | 1);
    let mut s = String::with_capacity(len + 16);
    while s.len() < len {
        if !s.is_empty() {
            s.push(' ');
        }
        s.push_str(WORDS[r.below(WORDS.len() as u64) as usize]);
    }
    s
}
fn session_span(k: u64, i: u32) -> Span {
    let start = 1_800_000_000_000 + (k as i64) * 1_000 + i as i64;
    let mut s = Span::new(format!("g6p{k}"), if i == 0 { "root".to_string() } else { format!("c{i}") }, if i == 0 { "agent_run" } else { "model_generation" }, start);
    if i > 0 {
        s.parent_span_id = Some("root".into());
    }
    s.name = format!("step{i}");
    s.session_id = Some(format!("g6p{}", k % 3));
    s.ended_at = Some(start + 10);
    let root = plain_text(5000, k * 31 + 7);
    s.input = if i == 0 { root } else { format!("{root} {}", plain_text(1500, k * 1000 + i as u64)) };
    s.output = plain_text(400, k * 77 + i as u64);
    s
}

/// A query of a session family and its brute-force test on one span (the texts are plain: words and single spaces).
enum Fam {
    Words(Vec<String>),
    Phrase(Vec<String>),
    Contains(String),
}
fn fam_hit(s: &Span, f: &Fam) -> bool {
    let toks = |t: &str| t.split(' ').filter(|w| !w.is_empty()).map(str::to_string).collect::<Vec<String>>();
    let (i, o) = (toks(&s.input), toks(&s.output));
    match f {
        Fam::Words(ws) => ws.iter().all(|w| i.contains(w) || o.contains(w)),
        Fam::Phrase(ps) => [&i, &o].iter().any(|t| t.windows(ps.len()).any(|w| w == ps.as_slice())),
        Fam::Contains(x) => i.iter().chain(o.iter()).any(|t| t.contains(x.as_str())),
    }
}
/// The count and the 50 newest (started_at down, then span id, then trace id up) of a family in a session.
fn session_truth(spans: &[&Span], session: &str, f: &Fam) -> (u64, Vec<(String, String, i64)>) {
    let mut hit: Vec<&&Span> = spans.iter().filter(|s| s.session_id.as_deref() == Some(session) && fam_hit(s, f)).collect();
    hit.sort_by(|a, b| b.started_at.cmp(&a.started_at).then(a.span_id.cmp(&b.span_id)).then(a.trace_id.cmp(&b.trace_id)));
    (hit.len() as u64, hit.iter().take(50).map(|s| (s.trace_id.clone(), s.span_id.clone(), s.started_at)).collect())
}
/// A phrase of the input of `s` over its first cut (the store's cut): `before` words before the cut, `after` after.
/// Returns the phrase and the cuts it crosses.
fn phrase_over_cut(s: &Span, before: usize, after: usize) -> (Vec<String>, usize) {
    let mut cutter = Cutter::new(TARGET);
    let cut = cutter.cut(&s.input);
    let mut toks = Vec::new();
    cutter.words(&s.input, &mut toks);
    let at = cut.pieces[0].0;
    let next = toks.partition_point(|t| (t.from as usize) < at);
    let (a, b) = (next - before, next + after - 1);
    let words = (a..=b).map(|k| s.input[toks[k].from as usize..toks[k].to as usize].to_string()).collect();
    (words, cuts_inside(&cut.pieces, (toks[a].from as usize, toks[b].to as usize)))
}

fn upserts(dir: &Path, variant: &str, out: &Path, a: &[String], opts: &dyn Fn(&str, bool) -> Options) -> R<()> {
    let (traces, children, stream, repeats) = (num(a, "--traces", 2000), num(a, "--children", 6) as u32, num(a, "--stream", 2000), num(a, "--repeats", 7) as usize);
    let session_traces = num(a, "--session-traces", 60);
    if dir.exists() {
        panic!("{} exists: refused (a load never deletes a folder)", dir.display());
    }
    let o = Options { commit_interval: None, ..opts(variant, false) };
    let pieces = o.pieces;
    let mut expect: BTreeMap<(String, String), Span> = BTreeMap::new();
    let (mut write_ms, mut commit_ms, mut single_ms, mut calls, mut versions) = (0f64, Vec::new(), Vec::new(), 0u64, 0u64);
    let t_all = Instant::now();
    let st = Store::open(dir, o)?;
    // Scenarios by trace number (each a fixed number of operations):
    //   0 one commit: parent, its children, the parent again (same text: kept), the parent changed: one commit
    //   1 across commits: the same steps, a commit after each
    //   2 moved hour, one commit: as 0, the changed parent moved 2 hours later
    //   3 moved hour, across commits
    let mut batch: Vec<Span> = Vec::new();
    let flush = |st: &Store, batch: &mut Vec<Span>, write_ms: &mut f64, calls: &mut u64| -> R<()> {
        if !batch.is_empty() {
            let t = Instant::now();
            st.upsert(std::mem::take(batch))?;
            *write_ms += ms(t);
            *calls += 1;
        }
        Ok(())
    };
    let commit = |st: &Store, commit_ms: &mut Vec<f64>| -> R<()> {
        let t = Instant::now();
        st.commit()?;
        commit_ms.push(ms(t));
        Ok(())
    };
    for t in 0..traces {
        let (across, moved) = (t % 2 == 1, (t / 2) % 2 == 1);
        let parent = up_span(t, 0, 0, false, "");
        let hist = format!("{}\n", parent.input);
        let kids: Vec<Span> = (1..=children).map(|i| up_span(t, i, 0, false, &hist)).collect();
        let changed = up_span(t, 0, 1, moved, "");
        let steps: Vec<Vec<Span>> = vec![vec![parent.clone()], kids.clone(), vec![parent.clone()], vec![changed.clone()]];
        for step in steps {
            versions += step.len() as u64;
            batch.extend(step);
            if across {
                flush(&st, &mut batch, &mut write_ms, &mut calls)?;
                commit(&st, &mut commit_ms)?;
            } else if batch.len() >= 1000 {
                flush(&st, &mut batch, &mut write_ms, &mut calls)?;
            }
        }
        for s in kids.into_iter().chain([changed]) {
            expect.insert((s.trace_id.clone(), s.span_id.clone()), s);
        }
        if !across && t % 64 == 63 {
            flush(&st, &mut batch, &mut write_ms, &mut calls)?;
            commit(&st, &mut commit_ms)?;
        }
    }
    flush(&st, &mut batch, &mut write_ms, &mut calls)?;
    commit(&st, &mut commit_ms)?;
    // The session fixture: written in bulk, part of the fixed work of both sides.
    for k in 0..session_traces {
        for i in 0..4u32 {
            let s = session_span(k, i);
            expect.insert((s.trace_id.clone(), s.span_id.clone()), s.clone());
            batch.push(s);
            versions += 1;
        }
        if batch.len() >= 1000 {
            flush(&st, &mut batch, &mut write_ms, &mut calls)?;
        }
    }
    flush(&st, &mut batch, &mut write_ms, &mut calls)?;
    commit(&st, &mut commit_ms)?;
    // Streaming: one span per call, each call timed alone (latency), into traces that grow by one child at a time.
    for k in 0..stream {
        let t = traces + k / 16;
        let i = (k % 16) as u32;
        let s = if i == 0 { up_span(t, 0, 0, false, "") } else { up_span(t, i, 0, false, &format!("{}\n", up_span(t, 0, 0, false, "").input)) };
        expect.insert((s.trace_id.clone(), s.span_id.clone()), s.clone());
        let c = Instant::now();
        st.upsert([s])?;
        single_ms.push(ms(c));
        versions += 1;
    }
    commit(&st, &mut commit_ms)?;
    let counts = super_counts(&st);
    let budget = magpiedb::testing::ledger(&st);
    let t = Instant::now();
    st.close()?;
    let close_ms = ms(t);
    let total_ms = ms(t_all);
    // The check, outside every clock: the export equals the expected last version of every span.
    let ro = Store::open(dir, opts(variant, true))?;
    let mut got: Vec<Span> = Vec::new();
    for chunk in ro.export(&ExportQuery::default())? {
        for line in chunk?.split_terminator('\n') {
            got.push(serde_json::from_str(line).expect("an export line"));
        }
    }
    got.sort_by(|a, b| (&a.trace_id, &a.span_id).cmp(&(&b.trace_id, &b.span_id)));
    let want: Vec<&Span> = expect.values().collect();
    let first_diff = got.iter().zip(&want).position(|(g, w)| g != *w);
    let ok = got.len() == want.len() && first_diff.is_none();
    let mut results = vec![json!({"key": "upserts", "kind": "upserts", "ok": ok, "code": if ok { "OK" } else { "EXPORT_DIFFERS" },
        "answer": {"spans": got.len(), "export_sha256": sha(&serde_json::to_vec(&got).unwrap())}, "first_difference_at": first_diff,
        "checked_against": "the model: the last version of every span written"})];
    // Synthetic sessions (design 3: nonempty session cases; review of 74856ba, finding 3): in each of 3 sessions, every
    // session family of real_search.rs: a word (and a word that is nowhere), a phrase of 2 to 6 and of 10 to 20 words
    // over a cut (the cut of the store, proved: `cuts_crossed`), contains of one word. Count, newest 50 and threaded
    // count, timed as the kinds are, each answer checked against the brute force of the model.
    for sess in 0..3u64.min(session_traces) {
        let session = format!("g6p{sess}");
        let child = session_span(sess, 1); // the first trace of the session; its child holds the root's text again
        let (short, short_cuts) = phrase_over_cut(&child, 2, 2);
        let (long, long_cuts) = phrase_over_cut(&child, 6, 8);
        let word = WORDS[(sess as usize * 5 + 3) % WORDS.len()];
        let inner = WORDS[(sess as usize * 7 + 4) % WORDS.len()];
        let inner = &inner[1..inner.len() - 1];
        let families: Vec<(&str, &str, Fam, Text, Option<usize>)> = vec![
            ("word_session", "word", Fam::Words(vec![word.to_string()]), Text::words(word), None),
            ("word_session", "miss", Fam::Words(vec!["zqxvnowhere".to_string()]), Text::words("zqxvnowhere"), None),
            ("phrase_cut_2_6_session", "phrase", Fam::Phrase(short.clone()), Text::phrase(short.join(" ")), Some(short_cuts)),
            ("phrase_cut_10_20_session", "phrase", Fam::Phrase(long.clone()), Text::phrase(long.join(" ")), Some(long_cuts)),
            ("contains_word_session", "contains", Fam::Contains(inner.to_string()), Text::contains(inner), None),
        ];
        for (kind, what, fam, text, cuts) in families {
            assert!(cuts.is_none_or(|c| c >= 1), "g6-upserts: a session phrase over a cut crosses no cut: the fixture is wrong");
            let (count, newest) = session_truth(&want, &session, &fam);
            let f = Filter { session_id: Some(session.clone()), text: Some(text), ..Default::default() };
            let id = format!("session/{sess}/{kind}/{what}");
            let case = Case { id: id.clone(), kind: kind.into(), filter: f, join: None, modes: vec![] };
            for mode in ["count", "newest50", "threaded_count"] {
                let (times, ans, same) = timed2(1 + repeats, || run_mode(&ro, &case, mode, 4), |r| match r {
                    Raw::Spans(Ok(l)) => json!({"rows": l.spans.iter().map(|s| (s.trace_id.clone(), s.span_id.clone(), s.started_at)).collect::<Vec<_>>()}),
                    other => answer_of(other),
                });
                let truth = if mode == "newest50" { json!({"rows": newest}) } else { json!({"count": count}) };
                let good = same && ans == truth;
                let mut r = record(format!("{id}/{mode}"), kind, times, ans, same, &None);
                r["ok"] = good.into();
                r["code"] = if good { "OK" } else if !same { "UNSTABLE" } else { "MODEL_MISMATCH" }.into();
                r["checked_against"] = "the brute force of the model (the plain texts of the session fixture)".into();
                r["synthetic"] = true.into();
                r["cuts_crossed"] = json!(cuts);
                if mode == "newest50" {
                    r["answer"] = json!({"rows_sha256": sha(r["answer"].to_string().as_bytes())});
                }
                r["truth_hits"] = count.into();
                results.push(r);
            }
        }
    }
    let mut sorted_single = single_ms.clone();
    sorted_single.sort_by(f64::total_cmp);
    let pct = |p: f64| sorted_single.get(((sorted_single.len() as f64 - 1.0) * p).round() as usize).copied();
    let v = json!({"schema": "g6-upserts/2", "variant": variant, "pieces": pieces, "traces": traces, "children": children, "stream_spans": stream,
        "span_versions_written": versions, "bulk_calls": calls, "repeats": repeats, "sessions": SESSIONS, "session_traces": session_traces,
        "seconds": {"total_open_to_close": total_ms / 1000.0, "bulk_upsert_calls": write_ms / 1000.0, "commits": commit_ms.iter().sum::<f64>() / 1000.0,
            "single_span_calls": single_ms.iter().sum::<f64>() / 1000.0, "close": close_ms / 1000.0},
        "single_span_call_ms": {"p50": pct(0.5), "p99": pct(0.99), "max": pct(1.0)}, "commits": commit_ms.len(),
        "writer_counts": counts, "budget": {"writer": budget, "checker": magpiedb::testing::ledger(&ro)}, "results": results});
    finish(out, v)
}

fn super_counts(st: &Store) -> Value {
    let named = |names: &[&str], values: &[u64]| -> Value { names.iter().zip(values).map(|(n, v)| (n.to_string(), json!(v))).collect::<serde_json::Map<String, Value>>().into() };
    json!({"pieces": named(&magpiedb::testing::PIECE_NAMES, &magpiedb::testing::piece_counts(st)),
        "rebuilds": named(&magpiedb::testing::REBUILD_NAMES, &magpiedb::testing::rebuild_counts(st))})
}

// ---------- reader states (row J) ----------

fn readers(dir: &Path, variant: &str, cases_p: &Path, out: &Path, a: &[String], opts: &dyn Fn(&str, bool) -> Options) -> R<()> {
    let (repeats, callers) = (num(a, "--repeats", 7) as usize, num(a, "--callers", 4) as usize);
    let oracle = oracle_map(a);
    let (case_file, list) = load_cases(cases_p);
    // One case of each family: reader states, not the kind table.
    let pick: Vec<Case> = ["word", "phrase_cut_2_6", "phrase_cut_10_20", "phrase_cut_2_6_trace", "contains_word", "prefix_words"].iter()
        .filter_map(|k| list.iter().find(|x| x.kind == *k).cloned()).collect();
    let mut results = Vec::new();
    let mut expected: HashMap<String, Value> = HashMap::new();
    let state = |name: &str, st: &Store, results: &mut Vec<Value>, check: bool, expected: &mut HashMap<String, Value>| {
        for c in &pick {
            let (times, ans, same) = timed2(1 + if name == "warm" { repeats } else { 0 }, || st.count(&c.filter), |r| r.map_or_else(err_answer, |n| json!({"count": n})));
            let o = if check { &oracle } else { &None };
            // the oracle's key is the call's (`<case>/count`, as g6-kinds writes it); the state goes in front after
            let mut r = record(format!("{}/count", c.id), &c.kind, times, ans.clone(), same, o);
            r["key"] = format!("{name}/{}/count", c.id).into();
            r["state"] = name.into();
            if name == "fresh_open" && r["ok"] == true {
                expected.insert(c.id.clone(), ans);
            }
            results.push(r);
        }
    };
    let t = Instant::now();
    let reader = Store::open(dir, opts(variant, true))?;
    let open_ms = ms(t);
    state("fresh_open", &reader, &mut results, true, &mut expected);
    state("warm", &reader, &mut results, true, &mut expected);
    // The reader's caches evicted: the parts no search holds are dropped (`testing::state_budget` at 1 byte, then
    // back), then the first call of each case again. The bytes of the reader state before and after.
    let used_warm = magpiedb::testing::state_used(&reader);
    let was = magpiedb::testing::state_budget(&reader, 1);
    magpiedb::testing::state_budget(&reader, was);
    let used_evicted = magpiedb::testing::state_used(&reader);
    state("after_eviction", &reader, &mut results, true, &mut expected);
    let used_after = magpiedb::testing::state_used(&reader);
    // One caller and `callers` callers: the same calls (every picked case, `repeats` times each). Each call timed
    // alone; its answer made after its clock and checked against the case's checked answer (fresh_open): a wrong
    // answer or an error that only a concurrent call gives fails the file (finding 1 of the review of a028a3a).
    let run_calls = |st: &Store| -> Vec<(String, f64, Value)> {
        let mut v = Vec::new();
        for _ in 0..repeats.max(1) {
            for c in &pick {
                let t = Instant::now();
                let r = st.count(&c.filter);
                let el = ms(t);
                v.push((c.id.clone(), el, r.map_or_else(err_answer, |n| json!({"count": n}))));
            }
        }
        v
    };
    let t = Instant::now();
    let one = run_calls(&reader);
    let one_wall = ms(t);
    let t = Instant::now();
    let many: Vec<Vec<(String, f64, Value)>> = std::thread::scope(|sc| {
        let hs: Vec<_> = (0..callers).map(|_| sc.spawn(|| run_calls(&reader))).collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let many_wall = ms(t);
    let all_many: Vec<(String, f64, Value)> = many.concat();
    for (mode, calls) in [("callers_one", &one), ("callers_many", &all_many)] {
        for c in &pick {
            let mine: Vec<&(String, f64, Value)> = calls.iter().filter(|x| x.0 == c.id).collect();
            let want = expected.get(&c.id);
            let wrong = mine.iter().filter(|x| Some(&x.2) != want).count();
            let ok = want.is_some() && wrong == 0 && !mine.is_empty();
            results.push(json!({"key": format!("{mode}/{}/count", c.id), "kind": c.kind, "state": mode, "calls": mine.len(), "wrong_or_error": wrong,
                "times_ms": mine.iter().map(|x| x.1).collect::<Vec<_>>(), "answer": want, "ok": ok,
                "code": if ok { "OK" } else if want.is_none() { "NO_CHECKED_ANSWER" } else { "CONCURRENT_MISMATCH" },
                "checked_against": "the case's answer at the fresh open, itself checked against the oracle"}));
        }
    }
    let med = |v: &[f64]| {
        let mut s = v.to_vec();
        s.sort_by(f64::total_cmp);
        s.get(s.len() / 2).copied()
    };
    let times = |v: &[(String, f64, Value)]| v.iter().map(|x| x.1).collect::<Vec<f64>>();
    // An old reader held across a commit, then the first call after its refresh. The writer is this process's; the
    // store folder is a copy that the runner made (it is changed here).
    let writer = Store::open(dir, Options { commit_interval: None, ..opts(variant, false) })?;
    let before: Vec<Value> = pick.iter().map(|c| reader.count(&c.filter).map_or_else(err_answer, |n| json!({"count": n}))).collect();
    let add: Vec<Span> = (0..100u32).map(|i| up_span(9_000_000, i, 0, false, "")).collect();
    writer.upsert(add)?;
    let t = Instant::now();
    writer.commit()?;
    let commit_ms = ms(t);
    let held: Vec<Value> = pick.iter().map(|c| reader.count(&c.filter).map_or_else(err_answer, |n| json!({"count": n}))).collect();
    results.push(json!({"key": "old_reader_held/answers_unchanged", "kind": "state", "ok": held == before, "code": if held == before { "OK" } else { "OLD_READER_CHANGED" }, "answer": {"same": held == before}}));
    reader.refresh()?;
    let mut after = Vec::new();
    state("first_after_refresh", &reader, &mut after, false, &mut HashMap::new());
    for r in &mut after {
        // The answer after the refresh is the writer's answer of the same call (the writer sees its commit). The
        // runner also compares it between the off and the on side of the pair.
        let key = r["key"].as_str().unwrap().to_string();
        let f = &pick.iter().find(|p| key.contains(&format!("/{}/", p.id))).unwrap().filter;
        let w = writer.count(f).map_or_else(err_answer, |n| json!({"count": n}));
        let ok = r["answer"] == w;
        r["ok"] = ok.into();
        r["code"] = if ok { "OK" } else { "REFRESH_MISMATCH" }.into();
        r["checked_against"] = "the writer of the same store after its commit".into();
    }
    results.extend(after);
    // The first call after a merge (the design of gate 6, 4.2 and row J; docs/gate6/acceptance.md, decision of the
    // runner G6-D25): the store's own merge path, through public calls only: the writer deletes the tiny trace
    // of the case file and purges (`Store::purge_deleted`, also `POST /v1/purge` of the server: the segments with a
    // deleted document, and their neighbours in time, are written again into new segments by the store's merge
    // code, and it waits until that is done). The reader, warm on the old segments, refreshes and meets the new
    // segments cold: the first call of each case then. Its answer is the writer's answer of the same call after the
    // purge (the tiny trace may have matched it), and the runner compares it between the off and the on side.
    let ids = |st: &Store| -> R<std::collections::BTreeSet<String>> { Ok(st.segments()?.into_iter().map(|s| format!("{}/{}", s.index, s.id)).collect()) };
    let tiny = case_file["traces"]["tiny"]["trace_id"].as_str().map(str::to_string);
    let seen_before = ids(&reader)?;
    let used_before_merge = magpiedb::testing::state_used(&reader);
    let mut merge = json!({"ran": false});
    if let Some(tiny) = &tiny {
        writer.delete_trace(tiny)?;
        let t = Instant::now();
        let purged = writer.purge_deleted()?;
        let purge_ms = ms(t);
        reader.refresh()?;
        let seen_after = ids(&reader)?;
        let new_segments = seen_after.difference(&seen_before).count();
        merge = json!({"ran": true, "purge_ms": purge_ms, "segments_rewritten": purged.segments_rewritten, "docs_rewritten": purged.docs_rewritten,
            "docs_removed": purged.docs_removed, "segments_with_deleted_after": purged.segments_with_deleted,
            "segments_new_to_the_reader": new_segments, "segments_gone_from_the_reader": seen_before.difference(&seen_after).count(),
            "reader_state_bytes_before": used_before_merge});
        let merged = purged.segments_rewritten > 0 && new_segments > 0;
        results.push(json!({"key": "first_after_merge/merged", "kind": "state", "ok": merged, "code": if merged { "OK" } else { "NO_MERGE" },
            "answer": {"merged": merged}, "checked_against": "the purge wrote at least one segment again and the reader met a new segment"}));
        let mut first = Vec::new();
        state("first_after_merge", &reader, &mut first, false, &mut HashMap::new());
        for r in &mut first {
            let key = r["key"].as_str().unwrap().to_string();
            let f = &pick.iter().find(|p| key.contains(&format!("/{}/", p.id))).unwrap().filter;
            let w = writer.count(f).map_or_else(err_answer, |n| json!({"count": n}));
            let ok = r["answer"] == w;
            r["ok"] = ok.into();
            r["code"] = if ok { "OK" } else { "MERGE_MISMATCH" }.into();
            r["checked_against"] = "the writer of the same store after its purge".into();
        }
        results.extend(first);
        merge["reader_state_bytes_after_the_first_calls"] = magpiedb::testing::state_used(&reader).into();
    } else {
        results.push(json!({"key": "first_after_merge/merged", "kind": "state", "ok": false, "code": "NO_TINY_TRACE", "answer": {"merged": false},
            "checked_against": "the case file names no tiny trace to delete"}));
    }
    let budget = json!({"reader": magpiedb::testing::ledger(&reader), "writer": magpiedb::testing::ledger(&writer)});
    writer.close()?;
    finish(out, json!({"schema": "g6-readers/3", "variant": variant, "pieces": opts(variant, false).pieces, "repeats": repeats, "callers": callers,
        "open_ms": open_ms, "commit_of_100_spans_ms": commit_ms, "cases_sha256": file_sha(cases_p),
        "callers_one": {"calls": one.len(), "wall_ms": one_wall, "median_call_ms": med(&times(&one)), "calls_per_s": one.len() as f64 / (one_wall / 1000.0)},
        "callers_many": {"callers": callers, "calls": all_many.len(), "wall_ms": many_wall, "median_call_ms": med(&times(&all_many)), "calls_per_s": all_many.len() as f64 / (many_wall / 1000.0)},
        "reader_state_bytes": {"warm": used_warm, "after_eviction": used_evicted, "after_the_calls_after_eviction": used_after},
        "first_after_merge": merge, "budget": budget,
        "results": results}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// G6-D27: an export equals its oracle when it has the same lines in another order, and only then.
    #[test]
    fn an_export_is_compared_by_its_lines_not_by_their_order() {
        let export = |sha: &str, multiset: &str, lines: u64| json!({"bytes": 100, "lines": lines, "sha256": sha, "multiset": multiset});
        let oracle = Some(HashMap::from([("export".to_string(), export("aa", "m1", 5)), ("page".to_string(), json!({"rows_sha256": "aa"}))]));
        let code = |key: &str, kind: &str, answer: Value| record(key.into(), kind, vec![1.0], answer, true, &oracle)["code"].as_str().unwrap().to_string();
        assert_eq!(code("export", "export", export("aa", "m1", 5)), "OK");
        assert_eq!(code("export", "export", export("bb", "m1", 5)), "OK", "the same lines in another order");
        assert_eq!(code("export", "export", export("bb", "m2", 5)), "ORACLE_MISMATCH", "other lines");
        assert_eq!(code("export", "export", export("bb", "m1", 6)), "ORACLE_MISMATCH", "another number of lines");
        assert_eq!(code("export", "export", json!({"error": "x"})), "ORACLE_MISMATCH", "an error is not an export");
        assert_eq!(code("page", "page50_previews", json!({"rows_sha256": "bb"})), "ORACLE_MISMATCH", "every other answer is exact");
    }
}
