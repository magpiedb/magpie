//! Not a test: the fast search of pieces on real stores (ANU-72 build step 3, gate 4; F70). For each kind of text
//! query: are the answers of a store with pieces the answers of the same data with pieces off, how often a segment
//! fell back to the scan, what D tested, and the DIRECTION of the time against pieces off. The clocks are rough (3
//! runs, the median, on a machine that may be busy): a direction, never a timed result. Never a text of the data:
//! a query goes into the file as its kind and its number of words only.
//!
//! `SEARCH_ON=<store, pieces on> SEARCH_OFF=<store of the same data, pieces off> SEARCH_OUT=<file> [SEARCH_N=12]
//!  [SEARCH_SEED=1] cargo test --release -p magpiedb --test real_search -- --ignored --nocapture`
//!
//! The queries are made from texts of spans of the store with pieces off (chosen at random among the 200,000 newest):
//! a word; a phrase inside one piece (2 to 4 words, and 10 to 20); a phrase over a cut of the text (the cut of the
//! store, `internals::Cutter`: 2 to 6 words, and 10 to 20); a phrase over two cuts (a whole piece and words on both
//! sides); `contains` and `prefix` of one word, `contains` of several words (gate 5: the scan); a phrase over a cut
//! and a word next to a filter on the trace id of their span, and a phrase next to the hour of its span.

use std::time::Instant;

use magpiedb::internals::{Cutter, Tok, CUT_FROM, TARGET};
use magpiedb::*;
use serde_json::{json, Value};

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

const KINDS: [&str; 27] = [
    "word",
    "phrase of 2 to 4 words inside a piece",
    "phrase of 2 to 6 words over a cut",
    "phrase of 10 to 20 words inside a piece",
    "phrase of 10 to 20 words over a cut",
    "phrase over two cuts (a whole piece and words on both sides)",
    "contains of one word",
    "prefix of one word",
    "contains of several words (gate 5: the scan)",
    "word, with the trace id of its span",
    "phrase of 2 to 6 words over a cut, with the trace id of its span",
    "phrase of 10 to 20 words over a cut, with the trace id of its span",
    "phrase of 2 to 6 words over a cut, with the hour of its span",
    // Gate 4b (docs/DESIGN-PIECES.md "Gate 4b", points 8 and 10).
    "phrase of 2 to 6 words over a cut, with the session id of its span",
    "phrase of 2 to 6 words over a cut, with the user id of its span",
    "word, with the session id of its span",
    "phrase of 2 to 6 words over a cut, with the trace id of another span (a miss)",
    "phrase of 2 to 6 words over a cut with a word that is nowhere, with the trace id of its span (a near miss)",
    "phrase of 10 to 20 words over a cut, with the session id of its span",
    // The full measure of gate 4b (F77): each kind alone and with a trace id, a user, a session, an hour.
    "word, with the user id of its span",
    "word, with the hour of its span",
    "phrase of 10 to 20 words over a cut, with the user id of its span",
    "phrase of 10 to 20 words over a cut, with the hour of its span",
    "contains of one word, with the trace id of its span",
    "contains of one word, with the user id of its span",
    "contains of one word, with the session id of its span",
    "contains of one word, with the hour of its span",
];

/// A query of a kind from one text, or None (the text has no place for it).
fn needle(kind: usize, text: &str, toks: &[Tok], pieces: &[(usize, u32)], r: &mut Rng) -> Option<Text> {
    let raw = |a: usize, b: usize| text[toks[a].from as usize..toks[b].to as usize].to_string();
    let word = |r: &mut Rng| -> Option<&str> {
        let t = toks[r.below(toks.len() as u64) as usize];
        let w = &text[t.from as usize..t.to as usize];
        (w.len() < 256 && w.chars().count() >= 4).then_some(w)
    };
    // The tokens of piece i, and the first token after cut i.
    let first_of = |i: usize| -> usize { if i == 0 { 0 } else { toks.partition_point(|t| (t.from as usize) < pieces[i - 1].0) } };
    let inside = |n: usize, r: &mut Rng| -> Option<Text> {
        let i = r.below(pieces.len() as u64) as usize;
        let (a, b) = (first_of(i), first_of(i + 1).min(toks.len()));
        if b < a + n {
            return None;
        }
        let s = a + r.below((b - a - n + 1) as u64) as usize;
        Some(Text::phrase(raw(s, s + n - 1)))
    };
    let over = |before: usize, after: usize, r: &mut Rng| -> Option<Text> {
        if pieces.len() < 2 {
            return None;
        }
        let next = first_of(1 + r.below(pieces.len() as u64 - 1) as usize);
        (next >= before && next + after <= toks.len() && next < toks.len()).then(|| Text::phrase(raw(next - before, next + after - 1)))
    };
    match kind {
        0 | 9 | 15 | 19 | 20 => word(r).map(Text::words),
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
            (a >= x && b + y <= toks.len() && b > a).then(|| Text::phrase(raw(a - x, b + y - 1)))
        }
        6 | 23..=26 => word(r).filter(|w| w.is_ascii()).map(|w| Text::contains(&w[1..w.len() - 1])),
        7 => word(r).filter(|w| w.is_ascii()).map(|w| Text::prefix(&w[..w.len() - 1])),
        _ => {
            // contains of 2 or 3 words: inside a word at both ends
            let n = 2 + r.below(2) as usize;
            let s = r.below((toks.len().saturating_sub(n) + 1) as u64) as usize;
            if s + n > toks.len() {
                return None;
            }
            let t = raw(s, s + n - 1);
            (t.is_ascii() && t.len() > 4).then(|| Text::contains(&t[1..t.len() - 1]))
        }
    }
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// The answer of a filter, IN MEMORY ONLY (its rows hold texts of the data: never into the file).
#[derive(PartialEq)]
struct Answer {
    /// Its count, the ids of the 50 newest, the count on 4 search threads.
    ids: String,
    /// The 50 newest, every field of each row: with previews of 60 characters, and with whole texts.
    rows: Result<[Vec<SpanRef>; 2], String>,
    /// The walk of its pages of 20 (previews of 300 characters: past what a document keeps, so the owners give them),
    /// each page's rows and cursor, at most `PAGES` pages.
    pages: Result<Vec<(Vec<SpanRef>, Option<String>)>, String>,
}

const PAGES: usize = 50;

/// The answer of a filter and the median times of three runs of the count, the list and a count on 4 search
/// threads, in ms.
fn run(st: &Store, f: &Filter, runs: usize) -> (Answer, [f64; 3]) {
    let count = st.count(f).map_err(|e| e.to_string());
    let list = st.search(f, Sort::Newest, 50).map(|v| v.iter().map(|s| format!("{}/{}", s.trace_id, s.span_id)).collect::<Vec<_>>()).map_err(|e| e.to_string());
    let threads = testing::count_on_threads(st, f, 4).map_err(|e| e.to_string());
    let q = |limit: usize, chars: usize, cursor: Option<String>| SearchQuery { filter: f.clone(), sort: Sort::Newest, limit, cursor, preview_chars: Some(chars) };
    let rows = [60, usize::MAX].map(|n| st.search_query(&q(50, n, None)).map(|p| p.spans).map_err(|e| e.to_string()));
    let rows = match rows {
        [Ok(a), Ok(b)] => Ok([a, b]),
        [a, b] => Err(format!("{:?} {:?}", a.err(), b.err())),
    };
    let pages = (|| -> Result<Vec<(Vec<SpanRef>, Option<String>)>, String> {
        let (mut out, mut cursor) = (Vec::new(), None);
        loop {
            let p = st.search_query(&q(20, 300, cursor)).map_err(|e| e.to_string())?;
            cursor = p.next_cursor.clone();
            out.push((p.spans, p.next_cursor));
            if cursor.is_none() || out.len() == PAGES {
                return Ok(out);
            }
        }
    })();
    let answer = Answer { ids: format!("{count:?} {list:?} {threads:?}"), rows, pages };
    let time = |q: &dyn Fn()| median((0..runs).map(|_| (Instant::now(), q()).0.elapsed().as_secs_f64() * 1e3).collect());
    (answer, [time(&|| drop(st.count(f))), time(&|| drop(st.search(f, Sort::Newest, 50))), time(&|| drop(testing::count_on_threads(st, f, 4)))])
}

#[test]
#[ignore]
fn search() {
    let on = Store::open(std::env::var("SEARCH_ON").expect("SEARCH_ON=<store with pieces>"), Options { read_only: true, ..Default::default() }).unwrap();
    let off = Store::open(std::env::var("SEARCH_OFF").expect("SEARCH_OFF=<store with pieces off>"), Options { read_only: true, ..Default::default() }).unwrap();
    let out = std::env::var("SEARCH_OUT").expect("SEARCH_OUT=<file>");
    let n: usize = std::env::var("SEARCH_N").ok().and_then(|v| v.parse().ok()).unwrap_or(12);
    let mut r = Rng(std::env::var("SEARCH_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or(1) * 0x9E37_79B9_7F4A_7C15 | 1);
    assert_eq!(on.span_count(), off.span_count(), "the two stores hold the same spans");
    // SEARCH_FUEL=<steps>: the fuel of a call of the direct path of gate 4b (narrow.rs `FUEL` when not set).
    if let Some(steps) = std::env::var("SEARCH_FUEL").ok().and_then(|v| v.parse::<u64>().ok()) {
        testing::narrow_fuel(&on, steps);
    }
    let refs = off.search(&Filter::default(), Sort::Newest, 200_000).unwrap();
    let mut cutter = Cutter::new(TARGET);
    let mut toks = Vec::new();
    // (kind, filter) for each query; the texts are read from the store with pieces off.
    let mut queries: Vec<(usize, Filter, usize)> = Vec::new();
    let mut tries;
    for kind in 0..KINDS.len() {
        let want = if kind == 8 { 2 } else { n };
        let mut made = 0;
        // Tries for each kind: a data set with no session or user ids has none of those kinds.
        tries = 0;
        while made < want && tries < 20_000 {
            tries += 1;
            let s = &refs[r.below(refs.len() as u64) as usize];
            let Some(span) = off.get_span(&s.trace_id, &s.span_id).unwrap() else { continue };
            let text = if r.below(2) == 0 && span.input.len() >= CUT_FROM { &span.input } else { &span.output };
            if text.len() < CUT_FROM {
                continue;
            }
            let cut = cutter.cut(text);
            cutter.words(text, &mut toks);
            if toks.len() < 30 {
                continue;
            }
            let Some(t) = needle(kind, text, &toks, &cut.pieces, &mut r) else { continue };
            let words = match &t {
                Text::Words(x) | Text::Phrase(x) | Text::Contains(x) | Text::Prefix(x) => x.split_whitespace().count(),
            };
            let hour = span.started_at.div_euclid(3_600_000) * 3_600_000;
            let f = match kind {
                9..=11 | 23 => Filter { trace_id: Some(span.trace_id.clone()), text: Some(t), ..Default::default() },
                12 | 20 | 22 | 26 => Filter { from: Some(hour), to: Some(hour + 3_600_000), text: Some(t), ..Default::default() },
                19 | 21 | 24 => match &span.user_id {
                    Some(u) => Filter { user_id: Some(u.clone()), text: Some(t), ..Default::default() },
                    None => continue,
                },
                25 => match &span.session_id {
                    Some(s) => Filter { session_id: Some(s.clone()), text: Some(t), ..Default::default() },
                    None => continue,
                },
                13 | 15 | 18 => match &span.session_id {
                    Some(s) => Filter { session_id: Some(s.clone()), text: Some(t), ..Default::default() },
                    None => continue,
                },
                14 => match &span.user_id {
                    Some(u) => Filter { user_id: Some(u.clone()), text: Some(t), ..Default::default() },
                    None => continue,
                },
                16 => {
                    let other = &refs[r.below(refs.len() as u64) as usize];
                    if other.trace_id == span.trace_id {
                        continue;
                    }
                    Filter { trace_id: Some(other.trace_id.clone()), text: Some(t), ..Default::default() }
                }
                17 => {
                    let Text::Phrase(x) = t else { continue };
                    Filter { trace_id: Some(span.trace_id.clone()), text: Some(Text::phrase(&format!("{x} zzqnowherezz"))), ..Default::default() }
                }
                _ => Filter { text: Some(t), ..Default::default() },
            };
            queries.push((kind, f, words));
            made += 1;
        }
    }
    // SEARCH_DUMP=<kind>[,<kind>...] SEARCH_DUMP_FILE=<file>: write the filters of each kind, one JSON line each, for
    // `profile`, `cold` and `split` (a `{kind}` in the file name: one file for each kind). The file holds texts of the
    // data set: write it outside the repo (/tmp), never into results/.
    if let (Ok(kinds), Ok(file)) = (std::env::var("SEARCH_DUMP"), std::env::var("SEARCH_DUMP_FILE")) {
        assert!(!file.contains("results"), "the filters hold texts of the data: not in results/");
        for kind in kinds.split(',').map(|k| k.trim().parse::<usize>().expect("SEARCH_DUMP=<kind>[,<kind>...]")) {
            let lines: Vec<String> = queries.iter().filter(|q| q.0 == kind).map(|q| serde_json::to_string(&q.1).unwrap()).collect();
            std::fs::write(file.replace("{kind}", &kind.to_string()), lines.join("\n")).unwrap();
            eprintln!("{} filters of kind {kind} written", lines.len());
        }
        return;
    }
    // SEARCH_LOOP=<kind>: run the queries of that kind on the store with pieces again and again (for a profiler).
    if let Some(kind) = std::env::var("SEARCH_LOOP").ok().and_then(|v| v.parse::<usize>().ok()) {
        let t = Instant::now();
        while t.elapsed().as_secs() < 30 {
            for (_, f, _) in queries.iter().filter(|q| q.0 == kind) {
                drop(on.count(f));
            }
        }
        return;
    }
    let mut per: Vec<Value> = Vec::new();
    let mut rows: Vec<Value> = Vec::new();
    let mut first = None;
    for (kind, f, words) in &queries {
        let before = testing::fast_counts(&on);
        let runs = if *kind == 8 { 1 } else { 3 };
        let (a_on, t_on) = run(&on, f, runs);
        if first.is_none() {
            first = Some(testing::state_used(&on));
        }
        let fast: Vec<u64> = testing::fast_counts(&on).iter().zip(before).map(|(a, b)| a - b).collect();
        let (a_off, t_off) = run(&off, f, runs);
        let count = off.count(f).unwrap_or(0);
        // Only bools and counts go into the file: the rows hold texts of the data.
        let (ids, full, pages) = (a_on.ids == a_off.ids, a_on.rows == a_off.rows, a_on.pages == a_off.pages);
        let walked = a_off.pages.as_ref().map_or(0, Vec::len);
        let capped = a_off.pages.as_ref().is_ok_and(|v| v.last().is_some_and(|p| p.1.is_some()));
        rows.push(json!({
            "kind": kind, "words": words, "spans": count, "same_answer": a_on == a_off,
            "same_count_ids_threads": ids, "same_rows_of_newest_50": full, "same_pages": pages, "pages": walked, "pages_capped": capped,
            "on_ms": t_on, "off_ms": t_off, "fast": fast
        }));
    }
    for (kind, name) in KINDS.iter().enumerate() {
        let of: Vec<&Value> = rows.iter().filter(|x| x["kind"] == kind).collect();
        let sum = |key: &str, i: usize| of.iter().map(|x| x[key][i].as_f64().unwrap()).sum::<f64>();
        let fast = |i: usize| of.iter().map(|x| x["fast"][i].as_u64().unwrap()).sum::<u64>();
        per.push(json!({
            "kind": name,
            "queries": of.len(),
            "found a span": of.iter().filter(|x| x["spans"].as_u64() > Some(0)).count(),
            "answers not the same": of.iter().filter(|x| x["same_answer"] == false).count(),
            "of them: count, ids of the newest 50 or count on 4 threads": of.iter().filter(|x| x["same_count_ids_threads"] == false).count(),
            "of them: full rows of the newest 50": of.iter().filter(|x| x["same_rows_of_newest_50"] == false).count(),
            "of them: pages of 20 and their cursors": of.iter().filter(|x| x["same_pages"] == false).count(),
            "pages of 20 walked (pieces off)": of.iter().map(|x| x["pages"].as_u64().unwrap()).sum::<u64>(),
            "walks capped at 50 pages": of.iter().filter(|x| x["pages_capped"] == true).count(),
            "count on/off": sum("on_ms", 0) / sum("off_ms", 0),
            "newest 50 on/off": sum("on_ms", 1) / sum("off_ms", 1),
            "count on 4 threads on/off": sum("on_ms", 2) / sum("off_ms", 2),
            "segments answered by the fast search": fast(0) + fast(1) + fast(2),
            "segments that fell back to the scan": fast(3) + fast(4) + fast(5),
            "segments answered by the scan (gate 5)": fast(6),
            "spans tested by D": fast(11),
            "of them answers": fast(12),
            "segments answered by the direct path (gate 4b)": fast(15),
            "segments where the shortest key chose the whole answer": fast(16),
            "direct path stopped: no fuel": fast(17),
            "direct path stopped: no room": fast(18),
            "candidates tested by the direct path": fast(19),
            "candidates with a pointer tested by holds": fast(22),
            "candidates with a pointer refused by the word check (gate 4c, D301)": fast(31),
            "segments started by the rarest word (gate 4c, D300)": fast(32),
            "candidates of the word start (gate 4c, D300)": fast(33),
            "steps spent by the direct path": fast(27),
            "steps of the direct path over their charge": fast(23),
            "the largest count on/off of one query": of.iter().map(|x| x["on_ms"][0].as_f64().unwrap() / x["off_ms"][0].as_f64().unwrap()).fold(0.0, f64::max),
            "the largest newest 50 on/off of one query": of.iter().map(|x| x["on_ms"][1].as_f64().unwrap() / x["off_ms"][1].as_f64().unwrap()).fold(0.0, f64::max),
        }));
    }
    let report = json!({
        "what": "ANU-72 gate 4 and 4b, the fast search on a real store against the same data with pieces off: answers, falls to the scan, and the direction of the time (rough clocks, median of 3 runs, a machine that may be busy: NOT a timed result)",
        "spans": on.span_count(),
        "segments": on.segments().unwrap().iter().filter(|s| s.index == "spans").count(),
        "reader state bytes after the first query": first,
        "reader state bytes at the end": testing::state_used(&on),
        "fast counts of the store": testing::FAST_NAMES.iter().zip(testing::fast_counts(&on)).map(|(n, v)| json!([n, v])).collect::<Vec<_>>(),
        "kinds": per,
        "queries": rows,
    });
    std::fs::write(&out, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    for p in report["kinds"].as_array().unwrap() {
        eprintln!("{p}");
    }
    assert!(rows.iter().all(|x| x["same_answer"] == true), "an answer of the store with pieces is not the answer with pieces off");
}

/// Not a test: ONE store, opened read-only, and the filters of one kind (`SEARCH_DUMP` above), each counted again
/// and again in one warm process, so that a profiler (`sample <pid> 25`) sees the work of a query and not the
/// making of the queries. It prints `LOOP START pid=<pid>` when the loop starts, and the mean time of one count.
///
/// `PROFILE_STORE=<store> PROFILE_QUERIES=<file> [PROFILE_N=10000] [PROFILE_SECONDS=90] [PROFILE_FUEL=<steps>]
///  cargo test --release -p magpiedb --test real_search -- --ignored --exact profile --nocapture`
#[test]
#[ignore]
fn profile() {
    let st = Store::open(std::env::var("PROFILE_STORE").expect("PROFILE_STORE=<store>"), Options { read_only: true, ..Default::default() }).unwrap();
    let text = std::fs::read_to_string(std::env::var("PROFILE_QUERIES").expect("PROFILE_QUERIES=<file>")).unwrap();
    let filters: Vec<Filter> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let n: usize = std::env::var("PROFILE_N").ok().and_then(|v| v.parse().ok()).unwrap_or(10_000);
    let seconds: u64 = std::env::var("PROFILE_SECONDS").ok().and_then(|v| v.parse().ok()).unwrap_or(90);
    if let Some(steps) = std::env::var("PROFILE_FUEL").ok().and_then(|v| v.parse::<u64>().ok()) {
        testing::narrow_fuel(&st, steps);
    }
    // The first pass on a store just opened: cold (the kept parts are made here). Its mean, and its counts.
    let (cold, before) = (Instant::now(), testing::fast_counts(&st));
    for f in &filters {
        drop(st.count(f));
    }
    let n_cold = testing::fast_counts(&st);
    eprintln!(
        "COLD first pass mean_us={:.1} column opens={} positions opens={} direct segments={} no fuel={}",
        cold.elapsed().as_secs_f64() * 1e6 / filters.len().max(1) as f64,
        n_cold[28] - before[28],
        n_cold[30] - before[30],
        n_cold[15] - before[15],
        n_cold[17] - before[17]
    );
    let before = testing::fast_counts(&st);
    eprintln!("LOOP START pid={} filters={}", std::process::id(), filters.len());
    let t = Instant::now();
    let mut done = 0u64;
    'outer: for _ in 0..n {
        for f in &filters {
            drop(st.count(f));
            done += 1;
        }
        if t.elapsed().as_secs() >= seconds {
            break 'outer;
        }
    }
    let n_now = testing::fast_counts(&st);
    let fast: Vec<String> = testing::FAST_NAMES.iter().zip(n_now.iter().zip(before)).filter(|(_, (a, b))| *a > b).map(|(name, (a, b))| format!("{name}: {}", (a - b) / done.max(1))).collect();
    eprintln!("LOOP END counts={done} mean_us={:.1} per count: {fast:?}", t.elapsed().as_secs_f64() * 1e6 / done.max(1) as f64);
}

/// Not a test: the cold cases of F77 on COPIES of two stores of one data set (the test writes and merges them): the
/// filters of `SEARCH_DUMP` (one kind) on each store, warm; on a read-only store opened next to the writer, the first
/// pass after a commit and a refresh, then warm; four calls at once (each of 4 threads counts every filter 5 times);
/// the first pass after a merge (`purge_deleted` after a delete of one trace); the first pass after a close and a
/// read-only open. The counts of every pass are
/// compared, store with pieces against store without. Rough clocks (a direction); the JSON has no text of the data.
///
/// `COLD_ON=<copy, pieces> COLD_OFF=<copy, no pieces> COLD_QUERIES=<file> COLD_OUT=<file>
///  cargo test --release -p magpiedb --test real_search -- --ignored --exact cold --nocapture`
#[test]
#[ignore]
fn cold() {
    let text = std::fs::read_to_string(std::env::var("COLD_QUERIES").expect("COLD_QUERIES")).unwrap();
    let filters: Vec<Filter> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let pass = |st: &Store| -> (f64, Vec<u64>) {
        let t = Instant::now();
        let counts: Vec<u64> = filters.iter().map(|f| st.count(f).unwrap()).collect();
        (t.elapsed().as_secs_f64() * 1e6 / filters.len() as f64, counts)
    };
    let mut out = serde_json::Map::new();
    let mut answers: Vec<Vec<Vec<u64>>> = Vec::new();
    for side in ["COLD_ON", "COLD_OFF"] {
        let dir = std::env::var(side).expect(side);
        let mut row = serde_json::Map::new();
        let mut seen = Vec::new();
        let w = Store::open(&dir, Options::default()).unwrap();
        pass(&w);
        let warm: Vec<f64> = (0..3).map(|_| pass(&w).0).collect();
        row.insert("warm us".into(), json!(median(warm)));
        // A read-only store next to the writer: warm, then a commit of the writer (a new segment) and a refresh.
        let follower = Store::open(&dir, Options { read_only: true, ..Default::default() }).unwrap();
        pass(&follower);
        let mut s = Span::new("zz-cold-new", "s0", "model_generation", 1);
        s.input = "zzcoldword only".into();
        w.write(vec![s]).unwrap();
        w.commit().unwrap();
        follower.refresh().unwrap();
        let (cold, c) = pass(&follower);
        seen.push(c);
        row.insert("first pass after a read-only refresh us".into(), json!(cold));
        row.insert("then warm us".into(), json!(pass(&follower).0));
        drop(follower);
        // Four calls at once: each thread counts every filter 5 times.
        let t = Instant::now();
        std::thread::scope(|sc| {
            for _ in 0..4 {
                sc.spawn(|| {
                    for _ in 0..5 {
                        pass(&w);
                    }
                });
            }
        });
        row.insert("four calls at once, us a query (wall time / all counts)".into(), json!(t.elapsed().as_secs_f64() * 1e6 / (20 * filters.len()) as f64));
        // A merge: the trace of the first filter is deleted on both stores and `purge_deleted` writes the segments
        // that hold it again (new segment ids), then the first pass on the writer. (`close` does not merge: the
        // first version of this test took a close and an open for a merge, and its segment ids did not change.)
        let ids = |st: &Store| -> Vec<String> { st.segments().unwrap().into_iter().filter(|x| x.index == "spans").map(|x| x.id).collect() };
        let before = ids(&w);
        let gone = filters.iter().find_map(|f| f.trace_id.clone()).expect("a filter with a trace id");
        w.delete_trace(&gone).unwrap();
        w.commit().unwrap();
        w.purge_deleted().unwrap();
        let after = ids(&w);
        let (cold, c) = pass(&w);
        seen.push(c);
        row.insert("span segments before and after the merge, and of them new".into(), json!([before.len(), after.len(), after.iter().filter(|x| !before.contains(x)).count()]));
        row.insert("first pass after a merge us".into(), json!(cold));
        row.insert("then warm us, after the merge".into(), json!(pass(&w).0));
        // A fresh open: the writer closes and a read-only store opens; every segment is new to its reader state.
        w.close().unwrap();
        let w = Store::open(&dir, Options { read_only: true, ..Default::default() }).unwrap();
        let (cold, c) = pass(&w);
        seen.push(c);
        row.insert("first pass after a close and an open us".into(), json!(cold));
        row.insert("then warm us".into(), json!(pass(&w).0));
        row.insert("fast counts".into(), json!(testing::FAST_NAMES.iter().zip(testing::fast_counts(&w)).filter(|x| x.1 > 0).map(|(n, v)| json!([n, v])).collect::<Vec<_>>()));
        answers.push(seen);
        out.insert(side.into(), serde_json::Value::Object(row));
    }
    out.insert("answers the same".into(), json!(answers[0] == answers[1]));
    std::fs::write(std::env::var("COLD_OUT").expect("COLD_OUT"), serde_json::to_string_pretty(&out).unwrap()).unwrap();
    eprintln!("{}", serde_json::to_string_pretty(&out).unwrap());
    assert_eq!(answers[0], answers[1], "the answers with pieces are the answers without");
}

/// Not a test: where the fuel of the direct path goes, for each filter of some kinds (gate 4c, part 2). For each
/// filter, on the store with pieces, warm (one count first): the charges of ONE count by primitive (`testing::fuel_log`:
/// the sum and the number of charges of each, and the reservations in bytes), the counts of the fast search of that
/// count, and the median time of 5 counts three ways: the fuel of the code, a fuel of 2^32 (the direct path never
/// stops), and the policy Whole (no direct path); with `SPLIT_OFF`, the time on the store with pieces off too. Rough
/// clocks (a direction); the JSON has counts and names of primitives only, no text of the data.
///
/// `SPLIT_STORE=<store, pieces> [SPLIT_OFF=<store, pieces off>] SPLIT_QUERIES=<file with {kind}> SPLIT_KINDS=14,21
///  SPLIT_OUT=<file> cargo test --release -p magpiedb --test real_search -- --ignored --exact split --nocapture`
#[test]
#[ignore]
fn split() {
    let st = Store::open(std::env::var("SPLIT_STORE").expect("SPLIT_STORE=<store>"), Options { read_only: true, ..Default::default() }).unwrap();
    let off = std::env::var("SPLIT_OFF").ok().map(|d| Store::open(d, Options { read_only: true, ..Default::default() }).unwrap());
    let files = std::env::var("SPLIT_QUERIES").expect("SPLIT_QUERIES=<file with {kind}>");
    let kinds: Vec<usize> = std::env::var("SPLIT_KINDS").expect("SPLIT_KINDS=14,21").split(',').map(|k| k.trim().parse().unwrap()).collect();
    let time = |st: &Store, f: &Filter| median((0..5).map(|_| (Instant::now(), drop(st.count(f))).0.elapsed().as_secs_f64() * 1e3).collect());
    let mut rows = Vec::new();
    for kind in kinds {
        let text = std::fs::read_to_string(files.replace("{kind}", &kind.to_string())).unwrap();
        for (qi, line) in text.lines().enumerate() {
            let f: Filter = serde_json::from_str(line).unwrap();
            let words = match &f.text {
                Some(Text::Words(x) | Text::Phrase(x) | Text::Contains(x) | Text::Prefix(x)) => x.split_whitespace().count(),
                None => 0,
            };
            let count = st.count(&f).unwrap();
            let mut ways = serde_json::Map::new();
            for (way, fuel, policy) in [("fuel of the code", 0, testing::Narrow::Adaptive), ("fuel 2^32", 1u64 << 32, testing::Narrow::Adaptive), ("whole", 0, testing::Narrow::Whole)] {
                let was = (testing::narrow_fuel(&st, fuel), testing::narrow(&st, policy));
                testing::log_fuel(&st, true);
                let before = testing::fast_counts(&st);
                assert_eq!(st.count(&f).unwrap(), count, "the same count");
                let fast: Vec<u64> = testing::fast_counts(&st).iter().zip(before).map(|(a, b)| a - b).collect();
                let log = testing::fuel_log_all(&st);
                testing::log_fuel(&st, false);
                let ms = time(&st, &f);
                testing::narrow_fuel(&st, was.0);
                testing::narrow(&st, was.1);
                let mut by: std::collections::BTreeMap<String, [u64; 2]> = std::collections::BTreeMap::new();
                for (p, n) in &log {
                    let e = by.entry(p.clone()).or_default();
                    e[0] += n;
                    e[1] += 1;
                }
                let charged: u64 = log.iter().filter(|x| x.0 != "Room").map(|x| x.1).sum();
                ways.insert(way.into(), json!({
                    "ms": ms,
                    "steps charged": charged,
                    "by primitive [sum, charges]": by,
                    "fast": testing::FAST_NAMES.iter().zip(&fast).filter(|x| *x.1 > 0).map(|(n, v)| json!([n, v])).collect::<Vec<_>>(),
                }));
            }
            let off_ms = off.as_ref().map(|o| {
                assert_eq!(o.count(&f).unwrap(), count, "the count of pieces off");
                time(o, &f)
            });
            eprintln!("kind {kind} query {qi}: {count} spans, {words} words, off {off_ms:?} ms, {}", serde_json::Value::Object(ways.clone()));
            rows.push(json!({ "kind": KINDS[kind], "query": qi, "words": words, "spans": count, "off ms": off_ms, "ways": ways }));
        }
    }
    let report = json!({
        "what": "gate 4c part 2: the charges of one warm count by primitive, and rough times (median of 5 counts, a machine that may be busy: NOT a timed result)",
        "spans": st.span_count(),
        "segments": st.segments().unwrap().iter().filter(|s| s.index == "spans").count(),
        "queries": rows,
    });
    std::fs::write(std::env::var("SPLIT_OUT").expect("SPLIT_OUT=<file>"), serde_json::to_string_pretty(&report).unwrap()).unwrap();
}
