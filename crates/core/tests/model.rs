//! Model-based (differential) test. A random stream of `write`, `upsert`, `delete_trace`, `write_scores`, `drop_before`,
//! `delete_traces`, `purge_deleted`, `commit`, close/drop/reopen, crashes (directory copies, torn log records) and read-only opens goes into a
//! real Store and into a naive in-memory reference that implements the documented semantics from scratch (it never calls the crate's private code). After every
//! commit, every trace, every score list and many random queries are compared exactly.
//!
//! The reference:
//! - live spans: `write` appends (duplicates stay), `upsert` removes every live span with the same
//!   (trace_id, span_id) and appends, `delete_trace` removes the trace's spans and scores. A commit makes the
//!   current state visible. Accepted writes survive close, drop and (with a write log) crashes.
//! - `drop_before` (retention) rounds its cutoff down to a whole hour and removes every span that started before
//!   it; a trace that had spans and has none left loses its scores. It commits, so it survives a crash with no log.
//! - `delete_traces` removes whole traces with their scores: every trace with a span of the user or of the session,
//!   every listed trace (its scores also when it has no span), or every trace that the filter matches (the rule of
//!   `find_traces`). It commits. An empty id, a filter with no condition and an invalid filter are refused.
//!   `purge_deleted` changes no answer and leaves no segment with a deleted document.
//! - trace summaries are computed from the live spans at query time (trace.rs `Running` rules): root = the span
//!   with no parent, earliest (ties: smallest span id), else the earliest span; started_at = earliest start;
//!   ended_at = latest end; user/session from the root, else from the earliest span that has one; saturating sums.
//! - session rows likewise (session.rs rules): the traces with that session; first trace = earliest (start, then
//!   trace id), last = latest start (ties: smallest trace id); user of the earliest trace that has one; previews =
//!   the first `SESSION_PREVIEW_CHARS` characters of the first trace's root input and the last trace's root output.
//! - span conditions of `find_traces` are evaluated span by span (no facts), so the fact fast path and the join
//!   are both checked against the plain meaning.
//! - filter trees (`and`, `or`, `not`) are evaluated as written, node by node: on one span for a span filter, on
//!   one trace for a trace filter. `root` is evaluated on the root span of the summary; the ranges of totals on
//!   the summary's numbers (a trace with no ended span has no duration and is in no duration range).
//! - text: a phrase query is one part; in a words query each part between white space is a phrase of its own (one
//!   word: that word), in input or in output, and every part must be found. A contains query is one part: a word
//!   of its first position must be the end of a word of the text (`ends_with`), a word of its last position the
//!   start of one (`starts_with`), one position alone is anywhere in a word (`contains`); the words between are
//!   whole words. A prefix query: only the last position may go on.
//! - words: the tokenizer.rs rules (runs of alphanumeric chars and the marks that follow them; Han/Hiragana/Katakana
//!   chars one word each; Thai, Khmer and Hangul runs as pairs of chars; ß = ss, ς = σ, İ = i; words of 256 bytes
//!   or more, measured after these three and before lowercasing, dropped but keep their position; char-wise
//!   lowercase).
//! - attributes: path split on '.', arrays are transparent, numbers compare by value (1 == 1.0, as the index
//!   normalizes them).
//! - aggregates: every group is computed from the live spans. A span is in the group of each of its tags, and of
//!   each value at an attribute path (once per value; none: the `Missing` group). Percentiles by the nearest-rank
//!   rule over the values of the group (duration, cost, tokens; spans with no value do not count). With `then_by`
//!   the series (one value over all buckets) are ranked by their own count, sum or percentile, cut at `limit`, and
//!   the rows come by bucket and then by that rank.
//! - usage: cached and reasoning tokens are parts of the input and output tokens and are never added to a total; a
//!   span with a part above its whole is refused. The time to first token of a trace is the earliest first token of
//!   its spans (span start + its time), counted from the start of the trace. A percentile of a time to first token or
//!   of a part of the cost leaves out the spans that have none; a percentile of a token count takes every span.
//! - cost: a `cost` that is not given is the sum of the given parts. With a price table (half of the seeds), a span
//!   with no cost and no part, a model of the table and tokens gets its two parts from the table, in whole
//!   pico-dollars per token, each part rounded half up to nano-dollars, and `cost_computed`; if the cost is above the
//!   largest cost, it gets none. This is done once, at write time: an export loaded into a store with a table of
//!   three times the prices gives the same answers.
//! - `error_text` is `text` on the error message alone.
//! - `input_text` is `text` on the input alone, `output_text` on the output alone: every part of the text must be in
//!   that one text (ANU-162).
//! - scores: one per target (a trace, a span of it, or a session), name, source, author and eval id; a later one with
//!   the same key replaces. A label with no value is a category with the value 0. The scores on a session go with a
//!   `delete_traces` that names the session or takes its last trace, and with a `drop_before` that takes its last
//!   trace; `delete_trace` leaves them, and so does a trace that moves to another session.
//! - sums of scores (`aggregate_scores`): every group is computed from the live scores and the live traces as they
//!   are at the commit. The key of the trace comes from its live spans (every model, tag, environment and service
//!   of a span; the user, session and name of the summary; the attributes of the root span); a score with no live
//!   trace has no key, and does not count with a trace filter. A score on a span counts once. The average is the
//!   sum as a real number (one big whole number, not the store's method), rounded once, divided by the count of the
//!   scores that are not a category.
//! - the light list of a trace (`trace_spans`) is `get_trace` without the text; `get_span` is one span of it.
//! - `export` is the live spans, each as often as it is live, oldest first; `export_scores` is the scores. On a
//!   third of the commits the lines go into an empty store with `write` and `write_scores`, and that store is
//!   compared with the reference like the first one.
//!
//! Copies (gate T, D140): `write` of a span id that is there stores a second copy. Most are exact copies (a retry);
//! the generator also makes copies with other content (`Gen::other_copy`): one start and another fact part, one
//! start and other texts, another start. Where an answer takes one copy, the reference takes the least by the copy
//! order (`copy_cmp`). The generator keeps one invariant so that the reference needs no line of `export`: copies
//! that are equal in the fact part and the kept texts are exact copies.
//!
//! Run: `cargo test --release -p magpiedb --test model`. One seed: `MODEL_SEED=17 cargo test ...`.
//! Bugs this test found are kept as small regression tests at the end of the file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::sync::atomic::{AtomicUsize, Ordering};

use magpiedb::*;
use serde_json::{json, Value};

#[path = "shared/documents.rs"]
mod documents;
#[path = "shared/invariants.rs"]
mod invariants;

/// `MODEL_LOG=1`: print every operation (for minimizing a failure).
macro_rules! log {
    ($($t:tt)*) => {
        if std::env::var_os("MODEL_LOG").is_some() {
            eprintln!($($t)*)
        }
    };
}

// ---------------------------------------------------------------- PRNG

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03 | 1)
    }
    fn next(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn chance(&mut self, pct: u64) -> bool {
        self.below(100) < pct
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len() as u64) as usize]
    }
    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.below((hi - lo + 1) as u64) as i64
    }
}

// ---------------------------------------------------------------- vocabularies

const KINDS: &[&str] = &["agent_run", "model_generation", "tool_call", "retrieval"];
const MODELS: &[&str] = &["gpt-4o", "claude", "Claude"];
const USERS: &[&str] = &["u1", "u2", "ü3"];
const SESSIONS: &[&str] = &["s1", "s2", "sé 3"];
const NAMES: &[&str] = &["", "plan", "Plan", "search web"];
const SERVICES: &[&str] = &["api", "worker"];
const ENVS: &[&str] = &["prod", "dev"];
const TAGS: &[&str] = &["prod", "eu", "beta", "Prod", ""];
const WORDS: &[&str] = &[
    "alpha", "beta", "gamma", "refund", "Refund", "REFUND", "policy", "denied", "naïve", "NAÏVE", "Straße", "İstanbul",
    "σίσυφος", "ΣΊΣΥΦΟΣ", "can't", "x_y", "3.14", "v2", "emoji🙂ok", "错误", "内存不足", "内存", "東京タワー", "ひらがな",
    "abc東京def", "한국어", "Ünïcödé", "ok",
    // pairs (Thai, Korean, Khmer with a zero width space), marks inside a word (Hindi, an accent as its own char), ß
    "ภาษาไทย", "ที่นี่", "한국어를", "ខ្មែរ\u{200B}ភាសា", "हिन्दी", "cafe\u{301}", "STRASSE", "Ⱥb",
];
/// 255 bytes (kept), 256 (dropped), 2-byte chars at 254 and 256 bytes, 1 + 254 = 255, 'Ⱥ' x127 = 254 bytes that
/// grows when lowercased (kept: the limit is checked before lowercasing), 'İ' x128 = 256 bytes that is 128 as 'i'
/// (kept: the limit is checked after the three case rules), 301, and a CJK char that splits a run.
fn long_words() -> Vec<String> {
    vec![
        "l".repeat(255),
        "m".repeat(256),
        "é".repeat(127),
        "é".repeat(128),
        format!("x{}", "é".repeat(127)),
        "Ⱥ".repeat(127),
        "İ".repeat(128),
        format!("Q{}", "q".repeat(300)),
        format!("{}東{}", "a".repeat(255), "b".repeat(256)),
    ]
}
// Also JSON escapes as written in JSON text (a backslash and a letter), and a written backslash.
/// The last three end a line for some line readers (U+2028 and U+2029: Node's `readline`; U+0085 too: Python's
/// `str.splitlines`): an export line must not hold them as they are.
const SEPS: &[&str] = &[" ", "  ", ", ", ". ", "\n", "\t", "--", "/", "🙂", "_", "!?", "、", "。", "・", "\\n", "\\t", "\\\\", "\\u00e9", "\\b", "\u{2028}", "\u{2029}", "\u{85}", "\r\n"];
const PHRASE: &[&str] = &["refund", "policy", "denied"];
const NEEDLE: &str = "zqxneedle";
/// The kinds of contains and prefix queries that `Gen::inside_text` makes. `inside_text_kinds` counts them.
const INSIDE_KINDS: &[&str] = &[
    "start of a word", "end of a word", "middle of a word", "whole word", "across two words", "across a sign", "Han piece", "Thai or Khmer piece",
    "Korean piece", "upper case", "one character", "nowhere", "long word", "prefix mode",
    // near misses: the phrase of the texts with one piece cut so that the rule of its place does not hold
    "near miss: the first piece is not the end of a word", "near miss: the last piece is not the start of a word",
    "near miss: a piece between is not a whole word", "near miss: prefix mode, the first word is not whole",
];
/// How many of each kind the model runs (`run_case`) made in this process.
static INSIDE_MADE: [AtomicUsize; 18] = [const { AtomicUsize::new(0) }; 18];
// "user.plan" is a flat key with a dot: the path "user.plan" finds it, like {"user": {"plan": ..}}.
const KEYS: &[&str] = &["k", "user", "plan", "with space", "ключ", "日本", "$x", "a-b", "a/b", "UPPER", "🙂", "n", "user.plan"];
const SCORE_NAMES: &[&str] = &["helpful", "toxicity", "Helpful", "ü-score"];
const SCORE_VALUES: &[f64] = &[0.0, 0.5, 1.0, -2.5, 0.25, 1e300, -1e-300, 3.0];
// On and near hour lines too: sums over whole hours read saved rows, the rest reads spans (rollup.rs).
/// The sums that came with the usage fields (ANU-43).
const USAGE: &[Metric] =
    &[Metric::CacheReadTokens, Metric::CacheWriteTokens, Metric::ReasoningTokens, Metric::InputCostNanos, Metric::OutputCostNanos, Metric::TimeToFirstTokenMs];
const BASE_TIMES: &[i64] = &[-86_400_001, -7_200_000, -1000, 0, 5, 999, 3_599_999, 3_600_000, 1_700_000_000_000];
const EXTREME_TIMES: &[i64] = &[i64::MIN, i64::MIN + 1, i64::MAX - 1, i64::MAX];

/// What the generator may produce.
#[derive(Clone, Copy, Debug)]
struct Cfg {
    /// Tokens near u64::MAX, cost 1.8e10, timestamps at the i64 limits.
    big_numbers: bool,
    /// Percent of the operations that are a `drop_before`.
    drop_pct: u64,
    /// Percent of the operations that are a `delete_traces` (some with a `purge_deleted` after).
    delete_pct: u64,
    /// Traces that grow: four in five of the `delete_trace` operations are an `upsert` in their place, and four in
    /// ten of the replaced spans are the one that holds a value of the summary (`Gen::aim`).
    big_traces: bool,
    /// The stores keep a repeated piece once (`Options::pieces`, ANU-72 build step 3), the generator makes texts
    /// long enough to be cut, and queries for the words on the two sides of a cut (`Gen::cut_text`,
    /// `Gen::cut_needles`). Only `model_cut` has it on. With it off the generator takes the same random numbers as
    /// before it was there, so the cases of the other tests did not change.
    cut: bool,
    /// Spans get the keys that `serde_json` itself reads in another way in some builds (`Gen::reserved`): in their
    /// attributes and in their events. Only `model_json` has it on; with it off the generator is as before.
    json: bool,
    /// Check 5 of docs/DESIGN-PIECES.md 12.1 (ANU-72 build step 3, change 3a-2): a forced rebuild changes nothing.
    /// The stores of the case mark trace hours dirty by themselves (`testing::DIRTY`: one seed in four marks with
    /// every span, the others with one span in three), so their commits, also the commit of a replay, rebuild
    /// hours. Every answer must still be the reference's. And a control store gets the same calls with no rebuild
    /// and no cut: after every commit the two hold the same documents (`shared/documents.rs`). Only
    /// `model_rebuild` has it on; it changes no random number of the generator.
    rebuild: bool,
    /// D322: percent of the `delete_traces` calls that reach the writer and are REFUSED there, at their turn, as the
    /// word limit of `contains` and `prefix` refuses a filter whose segments changed after the call
    /// (`testing::refuse_deletes`). The call must give the error, no trace may go, and no crash copy or reopen after
    /// it may run that delete (a copy has no switch: there the delete would pass). Only `model_refused_deletes` has
    /// it above 0; with 0 the generator takes the same random numbers as before it was there.
    refuse_pct: u64,
    /// The tight pack (ANU-157, gate 5; docs/agent-pack-job.md), only in a build with the test format: after a commit
    /// the store of the case runs a pack job (`testing::pack_now`), and for one seed in three its own thread runs
    /// jobs all the time (`Options::pack_after`). Every answer must still be the reference's, and rule I4 must hold.
    /// The case asks every query, text conditions and deletes by them too (gates 6b and 7). The rebuild
    /// of the whole store and the copy of a commit point run too (gate 9a). Only `model_packs` has it on; with it off the generator takes the same random numbers as before it was there.
    packs: bool,
}
const SAFE: Cfg = Cfg { big_numbers: false, drop_pct: 0, delete_pct: 0, big_traces: false, cut: false, json: false, rebuild: false, refuse_pct: 0, packs: false };

// ---------------------------------------------------------------- reference: text

/// Han, Hiragana, Katakana (tokenizer.rs): one word per character.
fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F)
}

/// Combining marks that `char::is_alphanumeric` does not count. The store has the table of all of them; the
/// reference knows those that the generator can write: accents as their own char, the Devanagari nukta and
/// virama, the Thai tone marks, the Khmer sign that joins two letters.
fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x093C | 0x094D | 0x0E47..=0x0E4E | 0x17D2)
}

/// Letters and marks that are indexed as pairs (tokenizer.rs). Of its scripts the generator writes Thai, Khmer
/// and Hangul syllables.
fn is_pair(c: char) -> bool {
    matches!(c as u32, 0xAC00..=0xD7A3) || matches!(c as u32, 0x0E00..=0x0E7F | 0x1780..=0x17FF) && (c.is_alphabetic() || is_mark(c))
}

/// The three case rules of tokenizer.rs.
fn fold(w: &str) -> String {
    w.replace(['ß', 'ẞ'], "ss").replace('ς', "σ").replace('İ', "i")
}

fn lower(w: &str) -> String {
    fold(w).chars().flat_map(char::to_lowercase).collect()
}

/// (position, word). Dropped long words keep their position.
fn tokens(text: &str) -> Vec<(usize, String)> {
    // (word, the word without its JSON escape letters if it follows an odd number of backslashes)
    let mut words: Vec<(String, Option<String>)> = Vec::new();
    let mut cur = String::new();
    let (mut slashes, mut escaped) = (0usize, false);
    let strip = |w: &str| -> Option<String> {
        let b = w.as_bytes();
        let n = match b.first() {
            Some(b'b' | b'f' | b'n' | b'r' | b't') => 1,
            Some(b'u') if b.len() >= 5 && b[1..5].iter().all(u8::is_ascii_hexdigit) => 5,
            _ => 0,
        };
        (n > 0 && n < b.len()).then(|| w[n..].to_string())
    };
    let done = |cur: &mut String, escaped: bool, words: &mut Vec<(String, Option<String>)>| {
        if !cur.is_empty() {
            let w = std::mem::take(cur);
            let v = if escaped { strip(&w) } else { None };
            words.push((w, v));
        }
    };
    let cs: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        i += 1;
        if is_pair(c) {
            done(&mut cur, escaped, &mut words);
            slashes = 0;
            // the run: the pair chars that follow, over zero width spaces
            let mut run = vec![c];
            loop {
                let mut j = i;
                while cs.get(j) == Some(&'\u{200B}') {
                    j += 1;
                }
                match cs.get(j) {
                    Some(&n) if is_pair(n) => {
                        run.push(n);
                        i = j + 1;
                    }
                    _ => break,
                }
            }
            if run.len() == 1 {
                words.push((c.to_string(), None)); // alone: one word
            }
            words.extend(run.windows(2).map(|p| (p.iter().collect(), None)));
            continue;
        }
        // a mark continues a word and does not start one
        if (c.is_alphanumeric() || is_mark(c) && !cur.is_empty()) && !is_cjk(c) {
            if cur.is_empty() {
                escaped = slashes % 2 == 1;
            }
            slashes = 0;
            cur.push(c);
            continue;
        }
        done(&mut cur, escaped, &mut words);
        if c.is_alphanumeric() {
            words.push((c.to_string(), None));
            slashes = 0;
        } else {
            slashes = if c == '\\' { slashes + 1 } else { 0 };
        }
    }
    done(&mut cur, escaped, &mut words);
    let mut out = Vec::new();
    for (p, (w, v)) in words.into_iter().enumerate() {
        for x in std::iter::once(w).chain(v) {
            if fold(&x).len() < 256 {
                out.push((p, lower(&x)));
            }
        }
    }
    out
}

/// (the text, it is one part (not split at white space), a word may have letters before the first position, a
/// word may have letters after the last position)
fn text_of(t: &Text) -> (&str, bool, bool, bool) {
    match t {
        Text::Words(t) => (t, false, false, false),
        Text::Phrase(t) => (t, true, false, false),
        Text::Contains(t) => (t, true, true, true),
        Text::Prefix(t) => (t, true, false, true),
    }
}

/// The query words at their relative offsets, all next to each other in this order. `open`: (before, after) of
/// `text_of`.
fn phrase_in(doc: &[(usize, String)], q: &[(usize, String)], (before, after): (bool, bool)) -> bool {
    let first = q.iter().map(|x| x.0).min().unwrap();
    let last = q.iter().map(|x| x.0).max().unwrap();
    let same = |d: &str, p: usize, w: &str| match (before && p == first, after && p == last) {
        (true, true) => d.contains(w),
        (true, false) => d.ends_with(w),
        (false, true) => d.starts_with(w),
        (false, false) => d == w,
    };
    doc.iter().any(|(p, _)| q.iter().all(|(qp, qw)| doc.iter().any(|(dp, dw)| *dp == p + qp - first && same(dw, *qp, qw))))
}

// ---------------------------------------------------------------- reference: attributes

#[derive(PartialEq, Debug)]
enum Num {
    Int(i128),
    Float(f64),
}

/// The value of a JSON number: whole floats are integers (the index stores them so).
fn num(n: &serde_json::Number) -> Num {
    if let Some(i) = n.as_i64() {
        return Num::Int(i as i128);
    }
    if let Some(u) = n.as_u64() {
        return Num::Int(u as i128);
    }
    let f = n.as_f64().unwrap();
    if f.fract() == 0.0 && f >= i64::MIN as f64 && f < 1.8e19 {
        Num::Int(f as i128)
    } else {
        Num::Float(f)
    }
}

fn same_leaf(have: &Value, want: &Value) -> bool {
    match (have, want) {
        (Value::String(a), Value::String(b)) => a == b,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Number(a), Value::Number(b)) => num(a) == num(b),
        _ => false,
    }
}

fn leaf_at(v: &Value, segs: &[&str], want: &Value) -> bool {
    match v {
        Value::Array(xs) => xs.iter().any(|x| leaf_at(x, segs, want)),
        // A key with dots is a path of its own: {"user.plan": x} is {"user": {"plan": x}}.
        Value::Object(m) => m.iter().any(|(k, x)| {
            let parts: Vec<&str> = k.split('.').collect();
            segs.len() > parts.len() - 1 && segs[..parts.len()] == parts[..] && leaf_at(x, &segs[parts.len()..], want)
        }),
        leaf => segs.is_empty() && same_leaf(leaf, want),
    }
}

fn attr_match(attrs: Option<&Value>, path: &str, want: &Value) -> bool {
    let segs: Vec<&str> = path.split('.').collect();
    matches!(attrs, Some(a @ Value::Object(_)) if leaf_at(a, &segs, want))
}

/// Every (path, leaf) of an attributes value.
fn leaves(v: &Value, path: &mut Vec<String>, out: &mut Vec<(String, Value)>) {
    match v {
        Value::Array(xs) => xs.iter().for_each(|x| leaves(x, path, out)),
        Value::Object(m) => {
            for (k, x) in m {
                path.push(k.clone());
                leaves(x, path, out);
                path.pop();
            }
        }
        leaf if !path.is_empty() => out.push((path.join("."), leaf.clone())),
        _ => {}
    }
}

/// The values at an attribute path, as group keys: the same walk as `leaf_at`. Whole numbers are integers.
fn values_at(v: &Value, segs: &[&str], out: &mut Vec<GroupKey>) {
    match v {
        Value::Array(xs) => xs.iter().for_each(|x| values_at(x, segs, out)),
        Value::Object(m) => {
            for (k, x) in m {
                let parts: Vec<&str> = k.split('.').collect();
                if segs.len() > parts.len() - 1 && segs[..parts.len()] == parts[..] {
                    values_at(x, &segs[parts.len()..], out);
                }
            }
        }
        Value::String(x) if segs.is_empty() => out.push(GroupKey::Str(x.clone())),
        Value::Bool(x) if segs.is_empty() => out.push(GroupKey::Bool(*x)),
        Value::Number(n) if segs.is_empty() => out.push(GroupKey::Num(match num(n) {
            Num::Int(i) => i64::try_from(i).map_or(magpiedb::Num::UInt(i as u64), magpiedb::Num::Int),
            Num::Float(x) => magpiedb::Num::Float(x),
        })),
        _ => {}
    }
}

/// The groups of a span for one key: one, or one per tag or attribute value (each once). None of them: `Missing`.
fn group_keys(g: &GroupBy, s: &Span) -> Vec<GroupKey> {
    let field = |v: Option<&str>| v.map(|v| GroupKey::Str(v.to_string())).into_iter().collect();
    let mut keys: Vec<GroupKey> = match g {
        GroupBy::All => vec![GroupKey::All],
        GroupBy::Time { bucket_ms } => {
            let start = s.started_at.div_euclid(*bucket_ms) as i128 * *bucket_ms as i128;
            vec![GroupKey::Time(start.max(i64::MIN as i128) as i64)]
        }
        GroupBy::Field(StrField::TraceId) => field(Some(&s.trace_id)),
        GroupBy::Field(StrField::Kind) => field(Some(&s.kind)),
        GroupBy::Field(StrField::Model) => field(s.model.as_deref()),
        GroupBy::Field(StrField::UserId) => field(s.user_id.as_deref()),
        GroupBy::Field(StrField::SessionId) => field(s.session_id.as_deref()),
        GroupBy::Field(StrField::Name) => field((!s.name.is_empty()).then_some(&s.name)),
        GroupBy::Field(StrField::Tag) => s.tags.iter().filter(|t| !t.is_empty()).map(|t| GroupKey::Str(t.clone())).collect(),
        GroupBy::Attribute(path) => {
            let mut out = Vec::new();
            if let Some(a @ Value::Object(_)) = &s.attributes {
                values_at(a, &path.split('.').collect::<Vec<_>>(), &mut out);
            }
            out
        }
    };
    keys.sort();
    keys.dedup();
    if keys.is_empty() {
        keys.push(GroupKey::Missing);
    }
    keys
}

// ---------------------------------------------------------------- reference: spans

/// The filter can be run (the store must refuse the others).
fn valid(f: &Filter) -> bool {
    f.text.iter().chain(&f.error_text).chain(&f.input_text).chain(&f.output_text).all(|t| !tokens(text_of(t).0).is_empty())
        && f.attributes.iter().all(|(_, v)| matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_)))
        && f.and.iter().chain(f.or.iter().flatten()).chain(f.not.as_deref()).all(valid)
}

/// A text on one side (ANU-162): one `text` of four moves to `input_text`, one to `output_text`. Which one is
/// said by the bytes of the text: no number of the generator is used, so every other choice of a seed stays as it
/// was before the two fields.
fn one_side(f: &mut Filter) {
    if let Some(t) = f.text.take() {
        match text_of(&t).0.len() % 4 {
            0 => f.input_text = Some(t),
            1 => f.output_text = Some(t),
            _ => f.text = Some(t),
        }
    }
}

/// `one_side` taken back, in every span filter of a trace filter: a delete by a filter with a text on one side is
/// refused at the call (`tests/side_text.rs` holds that), and the deletes of the model must run.
fn both_sides(tf: &mut TraceFilter) {
    fn span(f: &mut Filter) {
        if f.text.is_none() {
            f.text = f.input_text.take().or(f.output_text.take());
        }
        f.and.iter_mut().chain(f.or.iter_mut().flatten()).chain(f.not.as_deref_mut()).for_each(span);
    }
    tf.root.iter_mut().chain(&mut tf.any_span).for_each(span);
    tf.and.iter_mut().chain(tf.or.iter_mut().flatten()).chain(tf.not.as_deref_mut()).for_each(both_sides);
}

/// The least queries with a text on one side that match a span, in `model_small`.
const SIDE_TEXT_FLOOR: usize = 1;
/// Span filters with a text on one side that count and search checked, and those that matched a span.
static SIDE_TEXT: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

fn has_side_text(f: &Filter) -> bool {
    f.input_text.is_some() || f.output_text.is_some() || f.and.iter().chain(f.or.iter().flatten()).chain(f.not.as_deref()).any(has_side_text)
}

/// Every span filter in the trace filter can be run.
fn valid_trace(tf: &TraceFilter) -> bool {
    tf.root.iter().chain(&tf.any_span).all(valid) && tf.and.iter().chain(tf.or.iter().flatten()).chain(tf.not.as_deref()).all(valid_trace)
}

/// Assumes `valid(f)`.
fn matches(f: &Filter, s: &Span) -> bool {
    // `text` looks in the input and in the output, `error_text` in the error message and nowhere else, `input_text`
    // in the input and nowhere else, `output_text` in the output and nowhere else
    let texts = [
        (&f.text, [s.input.as_str(), s.output.as_str()]),
        (&f.error_text, [s.error.as_deref().unwrap_or(""), ""]),
        (&f.input_text, [s.input.as_str(), ""]),
        (&f.output_text, [s.output.as_str(), ""]),
    ];
    for (t, texts) in texts {
        let Some(t) = t else { continue };
        let (raw, one_part, before, after) = text_of(t);
        let (di, d_o) = (tokens(texts[0]), tokens(texts[1]));
        // a phrase is one part; words: each part between spaces is a phrase of its own
        let parts: Vec<&str> = if one_part { vec![raw] } else { raw.split_whitespace().collect() };
        let ok = parts.into_iter().map(tokens).all(|q| q.is_empty() || phrase_in(&di, &q, (before, after)) || phrase_in(&d_o, &q, (before, after)));
        if !ok {
            return false;
        }
    }
    let eq = |want: &Option<String>, have: Option<&str>| want.as_deref().is_none_or(|w| have == Some(w));
    let name = (!s.name.is_empty()).then_some(s.name.as_str());
    eq(&f.trace_id, Some(&s.trace_id))
        && eq(&f.kind, Some(&s.kind))
        && eq(&f.model, s.model.as_deref())
        && eq(&f.user_id, s.user_id.as_deref())
        && eq(&f.session_id, s.session_id.as_deref())
        && eq(&f.name, name)
        && eq(&f.service, s.service.as_deref())
        && eq(&f.environment, s.environment.as_deref())
        && f.tag.as_ref().is_none_or(|t| s.tags.contains(t))
        && f.has_error.is_none_or(|e| (s.status == Status::Error || s.error.is_some()) == e)
        && f.from.is_none_or(|x| s.started_at >= x)
        && f.to.is_none_or(|x| s.started_at < x)
        && (!f.root_only || s.parent_span_id.is_none())
        && f.attributes.iter().all(|(p, v)| attr_match(s.attributes.as_ref(), p, v))
        && f.and.iter().all(|c| matches(c, s))
        && f.or.as_ref().is_none_or(|any| any.iter().any(|c| matches(c, s)))
        && f.not.as_ref().is_none_or(|n| !matches(n, s))
}

fn nanos(c: f64) -> u64 {
    (c * 1e9).round() as u64
}

/// The price table of the test stores that have one (dollars per million tokens). "gpt-4o" has prices for cached
/// tokens, "claude" has none (they are then the input price), "Claude" is not in it.
const PRICE_TABLE: &str = r#"{"perMillionTokens": {
    "gpt-4o": {"input": 2.5, "output": 10, "cacheRead": 1.25, "cacheWrite": 3.125},
    "claude": {"input": 0.000001, "output": 0.25}}}"#;
/// Three times every price: for the store that an export is loaded into (`round_trip`).
const PRICE_TABLE_X3: &str = r#"{"perMillionTokens": {
    "gpt-4o": {"input": 7.5, "output": 30, "cacheRead": 3.75, "cacheWrite": 9.375},
    "claude": {"input": 0.000003, "output": 0.75}}}"#;
/// `PRICE_TABLE` in pico-dollars per token: (model, input, output, cache read, cache write).
const PICO: &[(&str, u128, u128, u128, u128)] = &[("gpt-4o", 2_500_000, 10_000_000, 1_250_000, 3_125_000), ("claude", 1, 250_000, 1, 1)];
/// Spans whose cost the reference computed from the table, and those of them above 2^51 nano-dollars.
static PRICED: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

/// The documented cost of a span at write time (`s` is normalized). `table`: the store has `PRICE_TABLE`.
fn settle_cost(s: &mut Span, table: bool) {
    let no_cost = s.cost.is_none() && s.input_cost.is_none() && s.output_cost.is_none();
    let price = PICO.iter().find(|p| Some(p.0) == s.model.as_deref());
    if let (true, true, Some(&(_, input, output, read, write)), true) = (table, no_cost, price, s.input_tokens > 0 || s.output_tokens > 0) {
        let plain = (s.input_tokens - s.cache_read_tokens - s.cache_write_tokens) as u128;
        let half_up = |pico: u128| (pico + 500) / 1000;
        // whole nano-dollars, then dollars in a float
        let i = half_up(plain * input + s.cache_read_tokens as u128 * read + s.cache_write_tokens as u128 * write) as f64 / 1e9;
        let o = half_up(s.output_tokens as u128 * output) as f64 / 1e9;
        // 1.8e10 dollars: the largest cost. Above it the span gets none.
        if (nanos(i) as u128 + nanos(o) as u128) as f64 / 1e9 <= 1.8e10 {
            (s.input_cost, s.output_cost, s.cost_computed) = (Some(i), Some(o), true);
            PRICED[0].fetch_add(1, Ordering::Relaxed);
            PRICED[1].fetch_add(usize::from(i + o > 2251799.813685248), Ordering::Relaxed);
        }
    }
    if s.cost.is_none() && (s.input_cost.is_some() || s.output_cost.is_some()) {
        s.cost = Some((s.input_cost.map_or(0, nanos) + s.output_cost.map_or(0, nanos)) as f64 / 1e9);
    }
}

fn failed(s: &Span) -> bool {
    s.status == Status::Error || s.error.is_some()
}

/// What the store hands back for a span it was given.
fn stored(s: &Span) -> Span {
    let mut s = s.clone();
    for c in [&mut s.cost, &mut s.input_cost, &mut s.output_cost] {
        *c = c.map(|c| nanos(c) as f64 / 1e9);
    }
    if s.attributes == Some(Value::Null) {
        s.attributes = None;
    }
    if s.events == Some(Value::Null) {
        s.events = None;
    }
    s
}

/// The documented summary of a trace, from scratch. `spans` is not empty.
fn summarize(trace_id: &str, spans: &[&Span]) -> TraceRef {
    let earliest = |pred: &dyn Fn(&Span) -> bool| -> Option<&Span> {
        spans.iter().copied().filter(|s| pred(s)).min_by(|a, b| (a.started_at, &a.span_id).cmp(&(b.started_at, &b.span_id)).then_with(|| copy_cmp(a, b)))
    };
    let root = earliest(&|s| s.parent_span_id.is_none()).or_else(|| earliest(&|_| true)).unwrap();
    let sum = |f: &dyn Fn(&Span) -> u64| spans.iter().fold(0u64, |a, s| a.saturating_add(f(s)));
    let started_at = spans.iter().map(|s| s.started_at).min().unwrap();
    // the earliest first token of a span, counted from the start of the trace
    let first_token = spans.iter().filter_map(|s| s.time_to_first_token_ms.map(|t| s.started_at as i128 + t as i128)).min();
    TraceRef {
        trace_id: trace_id.to_string(),
        root_span_id: root.span_id.clone(),
        started_at,
        ended_at: spans.iter().filter_map(|s| s.ended_at).max(),
        name: (!root.name.is_empty()).then(|| root.name.clone()),
        user_id: root.user_id.clone().or_else(|| earliest(&|s| s.user_id.is_some()).and_then(|s| s.user_id.clone())),
        session_id: root.session_id.clone().or_else(|| earliest(&|s| s.session_id.is_some()).and_then(|s| s.session_id.clone())),
        span_count: spans.len() as u64,
        error_count: spans.iter().filter(|s| failed(s)).count() as u64,
        input_tokens: sum(&|s| s.input_tokens),
        output_tokens: sum(&|s| s.output_tokens),
        cost_nanos: sum(&|s| s.cost.map_or(0, nanos)),
        cache_read_tokens: sum(&|s| s.cache_read_tokens),
        cache_write_tokens: sum(&|s| s.cache_write_tokens),
        reasoning_tokens: sum(&|s| s.reasoning_tokens),
        input_cost_nanos: sum(&|s| s.input_cost.map_or(0, nanos)),
        output_cost_nanos: sum(&|s| s.output_cost.map_or(0, nanos)),
        time_to_first_token_ms: first_token.map(|t| u64::try_from(t - started_at as i128).unwrap_or(u64::MAX)),
        input_preview: None,
        output_preview: None,
        step_spans: None,
        step_branch: None,
    }
}

/// The copy order (D140, trace.rs `fact_cmp`): of copies of one span id on one key, an answer takes the least by the
/// fact part (root flag, kind, name, model, user, session, service, environment, failed, end, the token counts, the
/// costs in nano-dollars, the cache, reasoning and cost parts, time to first token, has input, has output; false
/// before true, not set before a value), then by the kept texts (the first `KEPT_PREVIEW_CHARS` characters of the
/// input, then of the output). The store then takes the line of `export`; the generator makes no copies that only
/// that line orders (checked here).
fn copy_cmp(a: &Span, b: &Span) -> std::cmp::Ordering {
    let fact = |s: &Span| {
        let parts = [s.cache_read_tokens, s.cache_write_tokens, s.reasoning_tokens, s.input_cost.map_or(0, nanos), s.output_cost.map_or(0, nanos)];
        let name = (!s.name.is_empty()).then(|| s.name.clone());
        let text = (s.parent_span_id.is_none(), s.kind.clone(), name, s.model.clone(), s.user_id.clone(), s.session_id.clone(), s.service.clone(), s.environment.clone(), failed(s), s.ended_at);
        (text, (s.input_tokens, s.output_tokens, s.cost.map_or(0, nanos), parts, s.time_to_first_token_ms, !s.input.is_empty(), !s.output.is_empty()))
    };
    let kept = |s: &Span| (preview(&s.input, KEPT_PREVIEW_CHARS), preview(&s.output, KEPT_PREVIEW_CHARS));
    let o = fact(a).cmp(&fact(b)).then_with(|| kept(a).cmp(&kept(b)));
    assert!(o.is_ne() || a == b, "the generator made copies that only the line of `export` orders:\n{a:?}\n{b:?}");
    o
}

/// The first `n` characters.
fn preview(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// The documented previews of a trace (`TraceQuery::preview_chars`, session rows): the root's input and output. If
/// the root has no input: that of the earliest span that has one (start, then span id). If it has no output: that of
/// the span that ended last among those that have one (ties: earlier start, then smaller span id).
fn trace_texts(spans: &[&Span], n: usize) -> (String, String) {
    let (input, output) = text_sources(spans);
    (preview(input.map_or("", |s| &s.input), n), preview(output.map_or("", |s| &s.output), n))
}

/// The root of a trace: the earliest span with no parent, or else the earliest span (ties: the smaller span id).
fn root_of<'a>(spans: &[&'a Span]) -> &'a Span {
    let earliest = |pred: &dyn Fn(&Span) -> bool| -> Option<&'a Span> {
        spans.iter().copied().filter(|s| pred(s)).min_by(|a, b| (a.started_at, &a.span_id).cmp(&(b.started_at, &b.span_id)).then_with(|| copy_cmp(a, b)))
    };
    earliest(&|s| s.parent_span_id.is_none()).or_else(|| earliest(&|_| true)).unwrap()
}

/// The span that gives the input preview of a trace, and the span that gives its output preview (the rule of
/// `trace_texts`). None: no span has such a text.
fn text_sources<'a>(spans: &[&'a Span]) -> (Option<&'a Span>, Option<&'a Span>) {
    let root = root_of(spans);
    let first = spans.iter().copied().filter(|s| !s.input.is_empty()).min_by(|a, b| (a.started_at, &a.span_id).cmp(&(b.started_at, &b.span_id)).then_with(|| copy_cmp(a, b)));
    let last = spans
        .iter()
        .copied()
        .filter(|s| s.ended_at.is_some() && !s.output.is_empty())
        .min_by(|a, b| b.ended_at.cmp(&a.ended_at).then(a.started_at.cmp(&b.started_at)).then(a.span_id.cmp(&b.span_id)).then_with(|| copy_cmp(a, b)));
    (if root.input.is_empty() { first } else { Some(root) }, if root.output.is_empty() { last } else { Some(root) })
}

fn trace_previews(t: &mut TraceRef, spans: &[&Span], n: usize) {
    let (input, output) = trace_texts(spans, n);
    (t.input_preview, t.output_preview) = (Some(input), Some(output));
}

/// A search row as the store gives it.
fn span_ref(s: &Span, n: Option<usize>) -> SpanRef {
    SpanRef {
        trace_id: s.trace_id.clone(),
        span_id: s.span_id.clone(),
        started_at: s.started_at,
        input_preview: n.map(|n| preview(&s.input, n)),
        output_preview: n.map(|n| preview(&s.output, n)),
    }
}

// ---------------------------------------------------------------- reference: store

/// Trace, span, name, source, session, author, eval id.
type ScoreKey = [String; 7];

/// The documented write-time normalization: `Some("")` is "not set" (so an empty parent makes a root and an
/// empty error message is no failure), empty tags are dropped.
fn norm(s: &Span) -> Span {
    let mut s = s.clone();
    for o in [&mut s.parent_span_id, &mut s.model, &mut s.user_id, &mut s.session_id, &mut s.service, &mut s.environment, &mut s.error] {
        if o.as_deref() == Some("") {
            *o = None;
        }
    }
    s.tags.retain(|t| !t.is_empty());
    s
}

/// A span as the store keeps it: normalized, its cost settled (`table`: the store has `PRICE_TABLE`).
fn written(s: &Span, table: bool) -> Span {
    let mut s = norm(s);
    settle_cost(&mut s, table);
    s
}

fn score_key(s: &Score) -> ScoreKey {
    // `s` is normalized: "" never occurs in an optional field, so None and Some("") cannot collide. A score on a
    // session has the trace id "".
    let o = |v: &Option<String>| v.clone().unwrap_or_default();
    [s.trace_id.clone(), o(&s.span_id), s.name.clone(), o(&s.source), o(&s.session_id), o(&s.author_id), o(&s.eval_id)]
}

/// The score meets every condition of the filter.
fn score_meets(c: &ScoreFilter, s: &Score) -> bool {
    let eq = |want: &Option<String>, have: &Option<String>| want.as_ref().is_none_or(|w| have.as_ref() == Some(w));
    s.name == c.name
        && c.min.is_none_or(|m| s.value >= m)
        && c.max.is_none_or(|m| s.value <= m)
        && eq(&c.label, &s.label)
        && eq(&c.source, &s.source)
        && eq(&c.author_id, &s.author_id)
        && eq(&c.eval_id, &s.eval_id)
        && c.from.is_none_or(|t| s.at >= t)
        && c.to.is_none_or(|t| s.at < t)
}

/// The sum of numbers as a real number, rounded once to the nearest number (ties to even). Every value goes into
/// one big whole number of units of 2^-1074, one pile for the numbers above zero and one for those below. (The
/// store keeps parts that do not overlap, score_agg.rs: another method.)
fn exact_sum(values: &[f64]) -> f64 {
    // 2,098 bits hold any number; the rest holds the carries of many numbers
    const LIMBS: usize = 40;
    let mut piles = [[0u64; LIMBS]; 2];
    for v in values {
        let bits = v.to_bits();
        let (exp, frac) = ((bits >> 52) & 0x7ff, bits & ((1 << 52) - 1));
        assert!(exp < 0x7ff, "not a finite number: {v}");
        // the value is m * 2^(shift - 1074)
        let (m, shift) = if exp == 0 { (frac, 0) } else { (frac | 1 << 52, exp - 1) };
        let pile = &mut piles[(bits >> 63) as usize];
        let (mut i, mut x) = ((shift / 64) as usize, (m as u128) << (shift % 64));
        while x != 0 {
            let sum = pile[i] as u128 + (x & u64::MAX as u128);
            pile[i] = sum as u64;
            x = (x >> 64) + (sum >> 64);
            i += 1;
        }
    }
    let below = piles[0].iter().rev().lt(piles[1].iter().rev());
    let (big, small) = if below { (&piles[1], &piles[0]) } else { (&piles[0], &piles[1]) };
    let mut mag = [0u64; LIMBS];
    let mut borrow = false;
    for i in 0..LIMBS {
        let (d, b1) = big[i].overflowing_sub(small[i]);
        let (d, b2) = d.overflowing_sub(borrow as u64);
        (mag[i], borrow) = (d, b1 || b2);
    }
    let bit = |i: u64| mag[(i / 64) as usize] >> (i % 64) & 1;
    let Some(top) = (0..LIMBS).rev().find(|i| mag[*i] != 0) else { return 0.0 };
    let h = top as u64 * 64 + 63 - mag[top].leading_zeros() as u64;
    let sign = (below as u64) << 63;
    if h < 53 {
        return f64::from_bits(sign | mag[0]); // it fits: a number with the smallest exponent (or below it)
    }
    // the 53 bits from the top, rounded by the bits below them
    let mut s = h - 52;
    let mut t = (0..53).fold(0u64, |t, j| t | bit(s + j) << j);
    let rest = (0..s - 1).any(|i| bit(i) == 1);
    if bit(s - 1) == 1 && (rest || t & 1 == 1) {
        t += 1;
        if t == 1 << 53 {
            (t, s) = (t >> 1, s + 1);
        }
    }
    assert!(s + 1 < 0x7ff, "the sum does not fit a number");
    f64::from_bits(sign | (s + 1) << 52 | t & ((1 << 52) - 1))
}

/// The values of a trace field or of an attribute of the root span, for a trace (its summary `t`, its live spans).
/// Each value once. Empty: the trace has none.
fn trace_keys(g: &ScoreGroupBy, t: &TraceRef, spans: &[&Span]) -> Vec<GroupKey> {
    let each = |of: &dyn Fn(&Span) -> Vec<String>| -> Vec<GroupKey> {
        let all: BTreeSet<String> = spans.iter().flat_map(|s| of(s)).collect();
        all.into_iter().map(GroupKey::Str).collect()
    };
    let one = |v: &Option<String>| v.iter().cloned().map(GroupKey::Str).collect();
    match g {
        ScoreGroupBy::TraceField(TraceField::Model) => each(&|s| s.model.iter().cloned().collect()),
        ScoreGroupBy::TraceField(TraceField::Tag) => each(&|s| s.tags.clone()),
        ScoreGroupBy::TraceField(TraceField::Environment) => each(&|s| s.environment.iter().cloned().collect()),
        ScoreGroupBy::TraceField(TraceField::Service) => each(&|s| s.service.iter().cloned().collect()),
        ScoreGroupBy::TraceField(TraceField::UserId) => one(&t.user_id),
        ScoreGroupBy::TraceField(TraceField::SessionId) => one(&t.session_id),
        ScoreGroupBy::TraceField(TraceField::Name) => one(&t.name),
        // The root span that the summary names: the values of every live copy of its span id (score_agg.rs
        // `RootValues`), each once.
        ScoreGroupBy::RootAttribute(path) => {
            let all: BTreeSet<GroupKey> = spans.iter().filter(|s| s.span_id == t.root_span_id).flat_map(|root| group_keys(&GroupBy::Attribute(path.clone()), root)).filter(|k| *k != GroupKey::Missing).collect();
            all.into_iter().collect()
        }
        ScoreGroupBy::All | ScoreGroupBy::Time { .. } => vec![],
    }
}

/// What the scores of a group add up to.
#[derive(Default)]
struct ScoreSums {
    count: u64,
    /// The values of the scores that are not a category.
    values: Vec<f64>,
    labels: BTreeMap<String, u64>,
}

impl ScoreSums {
    fn avg(&self) -> Option<f64> {
        (!self.values.is_empty()).then(|| exact_sum(&self.values) / self.values.len() as f64)
    }
}

/// The sum of scores can be run (the store must refuse the others).
fn score_agg_valid(q: &ScoreAggregateQuery) -> bool {
    let bucket = |g: &ScoreGroupBy| !matches!(g, ScoreGroupBy::Time { bucket_ms } if *bucket_ms <= 0);
    let keys = match (&q.group_by, &q.then_by) {
        (g, None) => bucket(g),
        // a second key: only a field of the trace or an attribute of its root, under time buckets
        (g @ ScoreGroupBy::Time { .. }, Some(ScoreGroupBy::TraceField(_) | ScoreGroupBy::RootAttribute(_))) => bucket(g),
        _ => false,
    };
    !q.score.name.is_empty() && keys && q.percentiles.iter().all(|p| pct_fraction(*p).is_some()) && q.traces.as_ref().is_none_or(valid_trace)
}

/// The documented order of `sort` for sums of scores (items come in by key; ties stay so; no average: last), then
/// the cut at `limit`. `v`: the count and the average of an item.
fn order_scores<T>(mut items: Vec<T>, v: impl Fn(&T) -> (u64, Option<f64>), sort: Option<ScoreSort>, limit: Option<usize>) -> Vec<T> {
    if let Some(ScoreSort { by, order }) = sort {
        let way = |o: std::cmp::Ordering| if order == Order::Desc { o.reverse() } else { o };
        match by {
            ScoreSortBy::Count => items.sort_by(|a, b| way(v(a).0.cmp(&v(b).0))),
            ScoreSortBy::Avg => {
                let (mut with, without): (Vec<T>, Vec<T>) = items.into_iter().partition(|x| v(x).1.is_some());
                with.sort_by(|a, b| way(v(a).1.unwrap().total_cmp(&v(b).1.unwrap())));
                items = with.into_iter().chain(without).collect();
            }
        }
    }
    items.truncate(limit.unwrap_or(usize::MAX));
    items
}

#[derive(Clone, Default)]
struct State {
    /// Live spans, in write order.
    spans: Vec<Span>,
    scores: BTreeMap<ScoreKey, Score>,
    /// The store has `PRICE_TABLE`.
    priced: bool,
}

impl State {
    fn write(&mut self, v: &[Span]) {
        self.spans.extend(v.iter().map(|s| written(s, self.priced)));
    }
    fn upsert(&mut self, v: &[Span]) {
        for s in v {
            self.spans.retain(|x| !(x.trace_id == s.trace_id && x.span_id == s.span_id));
            self.spans.push(written(s, self.priced));
        }
    }
    fn delete(&mut self, t: &str) {
        self.spans.retain(|x| x.trace_id != t);
        self.scores.retain(|k, _| k[0] != t); // a score on a session stays, also when its session has no trace left
    }
    /// `Store::drop_before`: what the store must report (it also counts the segments that went whole).
    fn drop_before(&mut self, cutoff: i64) -> DropReport {
        let cutoff = cutoff.checked_sub(cutoff.rem_euclid(3_600_000)).unwrap_or(i64::MIN);
        let before = self.spans.len();
        let had = self.session_ids();
        let old: BTreeSet<String> = self.spans.iter().filter(|s| s.started_at < cutoff).map(|s| s.trace_id.clone()).collect();
        self.spans.retain(|s| s.started_at >= cutoff);
        let cut: BTreeSet<&String> = old.iter().filter(|t| self.spans.iter().any(|s| s.trace_id == **t)).collect();
        self.scores.retain(|k, _| !old.contains(&k[0]) || cut.contains(&k[0]));
        // A session that lost its last trace loses the scores on it.
        let left = self.session_ids();
        self.scores.retain(|k, _| !had.contains(&k[4]) || left.contains(&k[4]));
        DropReport {
            cutoff,
            spans_dropped: (before - self.spans.len()) as u64,
            traces_dropped: (old.len() - cut.len()) as u64,
            traces_cut: cut.len() as u64,
            segments_removed: 0,
        }
    }
    /// `Store::delete_traces`: the (traces, spans, scores) that go.
    fn delete_traces(&mut self, what: &DeleteTraces) -> (u64, u64, u64) {
        let gone: BTreeSet<String> = self
            .by_trace()
            .iter()
            .filter(|(tid, spans)| match what {
                DeleteTraces::UserId(u) => spans.iter().any(|s| s.user_id.as_ref() == Some(u)),
                DeleteTraces::SessionId(x) => spans.iter().any(|s| s.session_id.as_ref() == Some(x)),
                DeleteTraces::TraceIds(ids) => ids.iter().any(|i| i == *tid),
                DeleteTraces::Filter(tf) => self.trace_matches(tf, &summarize(tid, spans), spans),
            })
            .map(|(tid, _)| tid.to_string())
            .collect();
        // The scores of a listed trace go also when it has no span.
        let listed: BTreeSet<&String> = match what {
            DeleteTraces::TraceIds(ids) => ids.iter().collect(),
            _ => BTreeSet::new(),
        };
        let (spans, scores) = (self.spans.len(), self.scores.len());
        let had = self.session_ids();
        self.spans.retain(|s| !gone.contains(&s.trace_id));
        // The scores on a session go when the delete names the session, and when it took the session's last trace.
        let left = self.session_ids();
        let named = match what {
            DeleteTraces::SessionId(x) => Some(x),
            _ => None,
        };
        self.scores.retain(|k, _| {
            let of_trace = !k[0].is_empty() && (gone.contains(&k[0]) || listed.contains(&k[0]));
            let of_session = !k[4].is_empty() && (named == Some(&k[4]) || had.contains(&k[4]) && !left.contains(&k[4]));
            !of_trace && !of_session
        });
        (gone.len() as u64, (spans - self.spans.len()) as u64, (scores - self.scores.len()) as u64)
    }
    /// The sessions that have a trace (session.rs: the session of a trace is the one of its summary).
    fn session_ids(&self) -> BTreeSet<String> {
        self.by_trace().iter().filter_map(|(tid, spans)| summarize(tid, spans).session_id).collect()
    }
    fn write_scores(&mut self, v: &[Score]) {
        for s in v {
            let mut s = s.clone();
            for o in [&mut s.span_id, &mut s.session_id, &mut s.label, &mut s.source, &mut s.comment, &mut s.author_id, &mut s.eval_id] {
                if o.as_deref() == Some("") {
                    *o = None;
                }
            }
            // No value: a category with the value 0. (A valid score has no value only when it has a label and is not
            // said to be a number or a boolean.)
            if s.value.is_nan() {
                (s.value, s.score_type) = (0.0, Some(ScoreType::Category));
            }
            s.value += 0.0; // -0.0 is 0.0
            self.scores.insert(score_key(&s), s);
        }
    }
    fn live(&self, t: &str) -> Vec<Span> {
        self.spans.iter().filter(|s| s.trace_id == t).cloned().collect()
    }
    fn by_trace(&self) -> BTreeMap<&str, Vec<&Span>> {
        let mut m: BTreeMap<&str, Vec<&Span>> = BTreeMap::new();
        for s in &self.spans {
            m.entry(s.trace_id.as_str()).or_default().push(s);
        }
        m
    }

    fn search(&self, f: &Filter, sort: Sort) -> Option<Vec<&Span>> {
        if !valid(f) {
            return None;
        }
        let mut hits: Vec<&Span> = self.spans.iter().filter(|s| matches(f, s)).collect();
        // ties: span id, then trace id; copies of one span (one key) by the copy order (D143)
        hits.sort_by(|a, b| {
            let time = if sort == Sort::Newest { b.started_at.cmp(&a.started_at) } else { a.started_at.cmp(&b.started_at) };
            time.then(a.span_id.cmp(&b.span_id)).then(a.trace_id.cmp(&b.trace_id)).then_with(|| copy_cmp(a, b))
        });
        Some(hits)
    }

    fn get_trace(&self, t: &str) -> Vec<Span> {
        let mut v: Vec<&Span> = self.spans.iter().filter(|s| s.trace_id == t).collect();
        v.sort_by(|a, b| (a.started_at, &a.span_id).cmp(&(b.started_at, &b.span_id)).then_with(|| copy_cmp(a, b)));
        v.into_iter().map(stored).collect()
    }

    fn get_scores(&self, t: &str) -> Vec<Score> {
        Self::in_order(self.scores.values().filter(|s| s.trace_id == t).cloned().collect())
    }

    /// The scores on a session itself, not those of its traces.
    fn get_session_scores(&self, session: &str) -> Vec<Score> {
        Self::in_order(self.scores.values().filter(|s| s.session_id.as_deref() == Some(session)).cloned().collect())
    }

    fn in_order(mut v: Vec<Score>) -> Vec<Score> {
        v.sort_by(|a, b| (a.at, &a.name, &a.span_id, &a.source, &a.author_id, &a.eval_id).cmp(&(b.at, &b.name, &b.span_id, &b.source, &b.author_id, &b.eval_id)));
        v
    }

    /// The groups of the matching scores, by (key, key2). Assumes `score_agg_valid(q)`.
    ///
    /// Every score with the name that meets the score filter counts once per key: a score on a span once, as a score
    /// on its trace. With a trace filter only the scores of a live trace that meets it. The keys of the trace come
    /// from the live spans, as they are now; a score with no live trace (on a session, or before its trace), and a
    /// trace with no value, are in the group with no key.
    fn score_groups(&self, q: &ScoreAggregateQuery) -> BTreeMap<(GroupKey, Option<GroupKey>), ScoreSums> {
        let by_trace = self.by_trace();
        let (time, by) = match (&q.group_by, &q.then_by) {
            (ScoreGroupBy::All, _) => (None, None),
            (ScoreGroupBy::Time { bucket_ms }, then) => (Some(*bucket_ms), then.as_ref()),
            (g, _) => (None, Some(g)),
        };
        let mut out: BTreeMap<(GroupKey, Option<GroupKey>), ScoreSums> = BTreeMap::new();
        for s in self.scores.values().filter(|s| score_meets(&q.score, s)) {
            let trace = by_trace.get_key_value(s.trace_id.as_str()).map(|(tid, spans)| (summarize(tid, spans), spans));
            if let Some(tf) = &q.traces {
                if !trace.as_ref().is_some_and(|(t, spans)| self.trace_matches(tf, t, spans)) {
                    continue;
                }
            }
            let mut of_trace = match (&trace, by) {
                (Some((t, spans)), Some(g)) => trace_keys(g, t, spans),
                _ => vec![],
            };
            if of_trace.is_empty() {
                of_trace.push(GroupKey::Missing);
            }
            let bucket = time.map(|b| GroupKey::Time((s.at.div_euclid(b) as i128 * b as i128).max(i64::MIN as i128) as i64));
            let keys: Vec<(GroupKey, Option<GroupKey>)> = match (bucket, by) {
                (None, None) => vec![(GroupKey::All, None)],
                (Some(b), None) => vec![(b, None)],
                (None, Some(_)) => of_trace.into_iter().map(|k| (k, None)).collect(),
                (Some(b), Some(_)) => of_trace.into_iter().map(|k| (b.clone(), Some(k))).collect(),
            };
            for key in keys {
                let g = out.entry(key).or_default();
                g.count += 1;
                if s.score_type != Some(ScoreType::Category) {
                    g.values.push(s.value);
                }
                if let Some(l) = &s.label {
                    *g.labels.entry(l.clone()).or_default() += 1;
                }
            }
        }
        out
    }

    /// The answer of `Store::aggregate_scores`. None = the store must return an error.
    fn aggregate_scores(&self, q: &ScoreAggregateQuery) -> Option<Vec<ScoreRow>> {
        if !score_agg_valid(q) {
            return None;
        }
        let ps: Vec<(u128, u128)> = q.percentiles.iter().map(|p| pct_fraction(*p).unwrap()).collect();
        let groups = self.score_groups(q);
        let rows: Vec<ScoreRow> = groups
            .iter()
            .map(|((key, key2), g)| {
                let mut v = g.values.clone();
                v.sort_by(f64::total_cmp);
                let n = v.len() as u128;
                // nearest rank: ceil(p / 100 * n), at least 1
                let percentiles = ps.iter().map(|&(num, den)| (n > 0).then(|| v[((num * n).div_ceil(den * 100).max(1) - 1) as usize])).collect();
                ScoreRow { key: key.clone(), key2: key2.clone(), count: g.count, avg: g.avg(), percentiles, labels: g.labels.clone() }
            })
            .collect();
        if q.then_by.is_none() {
            return Some(order_scores(rows, |r| (r.count, r.avg), q.sort, q.limit));
        }
        // Two keys: the series (one value of the second key over all buckets) in the order of their own count or
        // average, cut at `limit`; the rows by bucket, then by the place of their series.
        let mut series: BTreeMap<GroupKey, ScoreSums> = BTreeMap::new();
        for ((_, key2), g) in &groups {
            let s = series.entry(key2.clone().expect("two keys")).or_default();
            s.count += g.count;
            s.values.extend(&g.values);
        }
        let series: Vec<GroupKey> = order_scores(series.into_iter().collect(), |(_, g)| (g.count, g.avg()), q.sort, q.limit).into_iter().map(|(k, _)| k).collect();
        let place = |r: &ScoreRow| series.iter().position(|k| Some(k) == r.key2.as_ref());
        let mut rows: Vec<ScoreRow> = rows.into_iter().filter(|r| place(r).is_some()).collect();
        rows.sort_by(|a, b| a.key.cmp(&b.key).then(place(a).cmp(&place(b))));
        Some(rows)
    }

    /// The trace (its summary `t`, its live spans) meets the trace filter. Assumes `valid_trace(tf)`.
    fn trace_matches(&self, tf: &TraceFilter, t: &TraceRef, spans: &[&Span]) -> bool {
        let eq = |want: &Option<String>, have: Option<&str>| want.as_deref().is_none_or(|w| have == Some(w));
        let any = |p: &dyn Fn(&Span) -> bool| spans.iter().any(|s| p(s));
        let within = |r: Option<NumRange>, v: Option<u64>| r.is_none_or(|r| v.is_some_and(|v| r.min.is_none_or(|m| v >= m) && r.max.is_none_or(|m| v <= m)));
        let duration = t.ended_at.map(|e| (e as i128 - t.started_at as i128) as u64);
        eq(&tf.trace_id, Some(&t.trace_id))
            && eq(&tf.user_id, t.user_id.as_deref())
            && eq(&tf.session_id, t.session_id.as_deref())
            && eq(&tf.name, t.name.as_deref())
            && tf.has_error.is_none_or(|e| (t.error_count > 0) == e)
            && tf.from.is_none_or(|x| t.started_at >= x)
            && tf.to.is_none_or(|x| t.started_at < x)
            && tf.tag.as_ref().is_none_or(|g| any(&|s| s.tags.contains(g)))
            && tf.service.as_ref().is_none_or(|v| any(&|s| s.service.as_ref() == Some(v)))
            && tf.environment.as_ref().is_none_or(|v| any(&|s| s.environment.as_ref() == Some(v)))
            && within(tf.span_count, Some(t.span_count))
            && within(tf.error_count, Some(t.error_count))
            && within(tf.input_tokens, Some(t.input_tokens))
            && within(tf.output_tokens, Some(t.output_tokens))
            && within(tf.total_tokens, Some(t.input_tokens.saturating_add(t.output_tokens)))
            && within(tf.cost_nanos, Some(t.cost_nanos))
            && within(tf.duration_ms, duration)
            && self.root_matches(&tf.root, t, spans)
            && tf.any_span.iter().all(|c| any(&|s| matches(c, s)))
            && self.scores_match(&tf.any_score, &t.trace_id)
            && tf.and.iter().all(|c| self.trace_matches(c, t, spans))
            && tf.or.as_ref().is_none_or(|v| v.iter().any(|c| self.trace_matches(c, t, spans)))
            && tf.not.as_ref().is_none_or(|n| !self.trace_matches(n, t, spans))
    }

    /// The root span of the summary meets the filter. The rule of the store (query.rs `root_join`): of the spans that
    /// meet it and can be the root (no parent; in a trace with no such span, every span), those with the earliest
    /// start; the trace matches when the summary's root span id is one of them. With copies of the root span id
    /// that differ (D140), a copy that meets it is enough.
    fn root_matches(&self, root: &Option<Filter>, t: &TraceRef, spans: &[&Span]) -> bool {
        root.as_ref().is_none_or(|f| {
            let roots = spans.iter().any(|s| s.parent_span_id.is_none());
            let can: Vec<&Span> = spans.iter().copied().filter(|s| (!roots || s.parent_span_id.is_none()) && matches(f, s)).collect();
            let first = can.iter().map(|s| s.started_at).min();
            can.iter().any(|s| Some(s.started_at) == first && s.span_id == t.root_span_id)
        })
    }

    /// For each condition, a score of the trace meets it.
    fn scores_match(&self, conds: &[ScoreFilter], tid: &str) -> bool {
        conds.iter().all(|c| self.scores.values().any(|s| s.trace_id == tid && score_meets(c, s)))
    }

    fn find_traces(&self, tq: &TraceQuery) -> Option<TraceList> {
        if !(tq.any_span.iter().chain(&tq.root).all(valid) && valid_trace(&tq.filter)) {
            return None;
        }
        let mut out: Vec<TraceRef> = Vec::new();
        for (tid, spans) in self.by_trace() {
            let t = summarize(tid, &spans);
            let ok = self.trace_matches(&tq.filter, &t, &spans)
                && self.root_matches(&tq.root, &t, &spans)
                && tq.any_span.iter().all(|c| spans.iter().any(|s| matches(c, s)))
                && self.scores_match(&tq.any_score, tid);
            if ok {
                out.push(t);
            }
        }
        out.sort_by(|a, b| match tq.sort {
            Sort::Newest => b.started_at.cmp(&a.started_at).then(a.trace_id.cmp(&b.trace_id)),
            Sort::Oldest => a.started_at.cmp(&b.started_at).then(a.trace_id.cmp(&b.trace_id)),
        });
        let count = out.len() as u64;
        out.truncate(tq.limit);
        if let Some(n) = tq.preview_chars {
            let by = self.by_trace();
            out.iter_mut().for_each(|t| trace_previews(t, &by[t.trace_id.as_str()], n));
        }
        Some(TraceList { count, traces: out, next_cursor: None })
    }

    /// Every session (session.rs rules) from the live spans, with its traces oldest first.
    fn sessions(&self) -> BTreeMap<String, SessionTraces> {
        let by = self.by_trace();
        let mut groups: BTreeMap<String, Vec<TraceRef>> = BTreeMap::new();
        for (tid, spans) in &by {
            let t = summarize(tid, spans);
            if let Some(s) = t.session_id.clone() {
                groups.entry(s).or_default().push(t);
            }
        }
        // Of copies, the least by the copy order (`text_sources`).
        let texts = |t: &TraceRef| trace_texts(&by[t.trace_id.as_str()], SESSION_PREVIEW_CHARS);
        groups
            .into_iter()
            .map(|(id, mut traces)| {
                traces.sort_by(|a, b| a.started_at.cmp(&b.started_at).then(a.trace_id.cmp(&b.trace_id)));
                let first = &traces[0];
                let last = traces.iter().min_by(|a, b| b.started_at.cmp(&a.started_at).then(a.trace_id.cmp(&b.trace_id))).unwrap();
                let sum = |f: &dyn Fn(&TraceRef) -> u64| traces.iter().fold(0u64, |a, t| a.saturating_add(f(t)));
                let session = SessionRef {
                    session_id: id.clone(),
                    user_id: traces.iter().find_map(|t| t.user_id.clone()),
                    started_at: first.started_at,
                    ended_at: traces.iter().filter_map(|t| t.ended_at).max(),
                    trace_count: traces.len() as u64,
                    span_count: sum(&|t| t.span_count),
                    error_count: sum(&|t| t.error_count),
                    input_tokens: sum(&|t| t.input_tokens),
                    output_tokens: sum(&|t| t.output_tokens),
                    cost_nanos: sum(&|t| t.cost_nanos),
                    cache_read_tokens: sum(&|t| t.cache_read_tokens),
                    cache_write_tokens: sum(&|t| t.cache_write_tokens),
                    reasoning_tokens: sum(&|t| t.reasoning_tokens),
                    input_cost_nanos: sum(&|t| t.input_cost_nanos),
                    output_cost_nanos: sum(&|t| t.output_cost_nanos),
                    first_trace_id: first.trace_id.clone(),
                    last_trace_id: last.trace_id.clone(),
                    first_input: texts(first).0,
                    last_output: texts(last).1,
                };
                (id, SessionTraces { session, traces })
            })
            .collect()
    }

    /// Every matching session, in order: all the pages of `q`.
    fn find_sessions(&self, q: &SessionQuery) -> SessionList {
        let f = &q.filter;
        let mut v: Vec<SessionRef> = self
            .sessions()
            .into_values()
            .map(|s| s.session)
            .filter(|s| {
                f.user_id.as_ref().is_none_or(|u| s.user_id.as_ref() == Some(u))
                    && f.from.is_none_or(|x| s.started_at >= x)
                    && f.to.is_none_or(|x| s.started_at < x)
            })
            .collect();
        v.sort_by(|a, b| match q.sort {
            Sort::Newest => b.started_at.cmp(&a.started_at).then(a.session_id.cmp(&b.session_id)),
            Sort::Oldest => a.started_at.cmp(&b.started_at).then(a.session_id.cmp(&b.session_id)),
        });
        SessionList { count: v.len() as u64, sessions: v, next_cursor: None }
    }

    /// The groups of the matching spans under the keys that `keys` gives each span: count, sums and exact
    /// percentiles. Assumes `agg_valid(q)`.
    fn agg_groups<K: Ord>(&self, q: &AggregateQuery, keys: impl Fn(&Span) -> Vec<K>) -> BTreeMap<K, Sums> {
        let ps: Vec<(u128, u128)> = q.percentiles.iter().map(|p| pct_fraction(p.p).unwrap()).collect();
        // per group: count, sums, and for each percentile the values of its spans
        let mut acc: BTreeMap<K, (u64, Vec<u128>, Vec<Vec<u64>>)> = BTreeMap::new();
        for s in self.spans.iter().filter(|s| matches(&q.filter, s)) {
            let duration = s.ended_at.map(|e| (e as i128 - s.started_at as i128) as u64);
            for key in keys(s) {
                let e = acc.entry(key).or_insert_with(|| (0, vec![0; q.metrics.len()], vec![vec![]; ps.len()]));
                e.0 += 1;
                for (sum, m) in e.1.iter_mut().zip(&q.metrics) {
                    *sum += match m {
                        Metric::InputTokens => s.input_tokens as u128,
                        Metric::OutputTokens => s.output_tokens as u128,
                        Metric::TotalTokens => s.input_tokens as u128 + s.output_tokens as u128,
                        Metric::CostNanos => s.cost.map_or(0, nanos) as u128,
                        Metric::DurationMs => duration.unwrap_or(0) as u128,
                        Metric::ErrorCount => failed(s) as u128,
                        Metric::CacheReadTokens => s.cache_read_tokens as u128,
                        Metric::CacheWriteTokens => s.cache_write_tokens as u128,
                        Metric::ReasoningTokens => s.reasoning_tokens as u128,
                        Metric::InputCostNanos => s.input_cost.map_or(0, nanos) as u128,
                        Metric::OutputCostNanos => s.output_cost.map_or(0, nanos) as u128,
                        Metric::TimeToFirstTokenMs => s.time_to_first_token_ms.unwrap_or(0) as u128,
                    };
                }
                for (vals, p) in e.2.iter_mut().zip(&q.percentiles) {
                    // a span with no value does not count
                    vals.extend(match p.of.unwrap_or(Metric::DurationMs) {
                        Metric::DurationMs => duration,
                        Metric::CostNanos => s.cost.map(nanos),
                        Metric::InputTokens => Some(s.input_tokens),
                        Metric::OutputTokens => Some(s.output_tokens),
                        Metric::TotalTokens => Some(s.input_tokens + s.output_tokens),
                        // a count of tokens is a value of every span; a cost or a time only of the spans that have one
                        Metric::CacheReadTokens => Some(s.cache_read_tokens),
                        Metric::CacheWriteTokens => Some(s.cache_write_tokens),
                        Metric::ReasoningTokens => Some(s.reasoning_tokens),
                        Metric::InputCostNanos => s.input_cost.map(nanos),
                        Metric::OutputCostNanos => s.output_cost.map(nanos),
                        Metric::TimeToFirstTokenMs => s.time_to_first_token_ms,
                        Metric::ErrorCount => unreachable!("not valid"),
                    });
                }
            }
        }
        acc.into_iter()
            .map(|(key, (count, sums, vals))| {
                let percentiles = vals
                    .into_iter()
                    .zip(&ps)
                    .map(|(mut v, &(num, den))| {
                        v.sort_unstable();
                        let n = v.len() as u128;
                        // nearest rank: ceil(p / 100 * n), at least 1
                        (n > 0).then(|| v[((num * n).div_ceil(den * 100).max(1) - 1) as usize])
                    })
                    .collect();
                (key, Sums { count, sums, percentiles })
            })
            .collect()
    }

    /// Every row by (key, key2), before `sort` and `limit`; approximate percentiles hold the exact value. None = the
    /// store must return an error (invalid filter, bucket, second key, percentile or sort, or a sum that does not
    /// fit u64).
    fn aggregate(&self, q: &AggregateQuery) -> Option<Vec<GroupRow>> {
        if !agg_valid(q) {
            return None;
        }
        let pairs = |s: &Span| -> Vec<(GroupKey, Option<GroupKey>)> {
            let first = group_keys(&q.group_by, s);
            match &q.then_by {
                None => first.into_iter().map(|k| (k, None)).collect(),
                Some(then) => first.iter().flat_map(|k| group_keys(then, s).into_iter().map(move |k2| (k.clone(), Some(k2)))).collect(),
            }
        };
        self.agg_groups(q, pairs)
            .into_iter()
            .map(|((key, key2), g)| {
                let sums = g.sums.into_iter().map(u64::try_from).collect::<Result<Vec<u64>, _>>().ok()?;
                Some(GroupRow { key, key2, count: g.count, sums, percentiles: g.percentiles })
            })
            .collect()
    }

    /// The series of a query with two keys (one value of `then_by` over all buckets), in the documented order of
    /// `sort` (by their own count, sum or exact percentile; ties by key; no value last), cut at `limit`.
    fn series(&self, q: &AggregateQuery) -> Vec<GroupKey> {
        let then = q.then_by.as_ref().expect("two keys");
        let all: Vec<(GroupKey, Sums)> = self.agg_groups(q, |s| group_keys(then, s)).into_iter().collect();
        let value = |g: &Sums| match q.sort.map(|s| s.by) {
            None => Some(0),
            Some(GroupSortBy::Count) => Some(g.count as u128),
            Some(GroupSortBy::Sum(i)) => Some(g.sums[i]),
            Some(GroupSortBy::Percentile(i)) => g.percentiles[i].map(u128::from),
        };
        let (mut with, without): (Vec<_>, Vec<_>) = all.into_iter().partition(|(_, g)| value(g).is_some());
        match q.sort.map(|s| s.order) {
            None => {}
            Some(Order::Asc) => with.sort_by_key(|(_, g)| value(g).unwrap()), // stable: ties stay by key
            Some(Order::Desc) => with.sort_by_key(|(_, g)| std::cmp::Reverse(value(g).unwrap())),
        }
        with.into_iter().chain(without).map(|(k, _)| k).take(q.limit.unwrap_or(usize::MAX)).collect()
    }
}

/// What the spans of a group add up to. Sums in 128 bits: the sum of a whole series may not fit a row.
struct Sums {
    count: u64,
    sums: Vec<u128>,
    percentiles: Vec<Option<u64>>,
}

/// The aggregate can be run (the store must refuse the others).
fn agg_valid(q: &AggregateQuery) -> bool {
    let bucket = |g: &GroupBy| !matches!(g, GroupBy::Time { bucket_ms } if *bucket_ms <= 0);
    let keys = match (&q.group_by, &q.then_by) {
        (g, None) => bucket(g),
        // a second key: only a field or an attribute, under time buckets
        (g @ GroupBy::Time { .. }, Some(GroupBy::Field(_) | GroupBy::Attribute(_))) => bucket(g),
        _ => false,
    };
    let sort = match q.sort.map(|s| s.by) {
        Some(GroupSortBy::Sum(i)) => i < q.metrics.len(),
        Some(GroupSortBy::Percentile(i)) => i < q.percentiles.len(),
        _ => true,
    };
    valid(&q.filter) && keys && sort && q.percentiles.iter().all(|p| pct_fraction(p.p).is_some() && p.of != Some(Metric::ErrorCount))
}

/// p as an exact fraction, from its shortest decimal form (99.9 -> 999/10). None: not from 0 to 100 with at most
/// 4 decimals.
fn pct_fraction(p: f64) -> Option<(u128, u128)> {
    if !(0.0..=100.0).contains(&p) {
        return None;
    }
    let s = format!("{p}");
    let (int, frac) = s.split_once('.').unwrap_or((&s, ""));
    (frac.len() <= 4).then(|| (format!("{int}{frac}").parse().unwrap(), 10u128.pow(frac.len() as u32)))
}

/// The documented order of `sort` (rows come in by key), then the cut at `limit`.
fn sort_rows(mut rows: Vec<GroupRow>, sort: Option<GroupSort>, limit: Option<usize>) -> Vec<GroupRow> {
    if let Some(GroupSort { by, order }) = sort {
        let v = |r: &GroupRow| match by {
            GroupSortBy::Count => Some(r.count),
            GroupSortBy::Sum(i) => Some(r.sums[i]),
            GroupSortBy::Percentile(i) => r.percentiles[i],
        };
        let (mut with, without): (Vec<GroupRow>, Vec<GroupRow>) = rows.into_iter().partition(|r| v(r).is_some());
        match order {
            Order::Asc => with.sort_by_key(|r| v(r).unwrap()), // stable: ties stay by key
            Order::Desc => with.sort_by_key(|r| std::cmp::Reverse(v(r).unwrap())),
        }
        rows = with.into_iter().chain(without).collect();
    }
    rows.truncate(limit.unwrap_or(usize::MAX));
    rows
}

/// The reference store: `cur` has every operation, `vis` what the last commit made visible.
#[derive(Default)]
struct Model {
    cur: State,
    vis: State,
}

// ---------------------------------------------------------------- generator

struct Gen {
    r: Rng,
    cfg: Cfg,
    tids: Vec<String>,
    base: Vec<i64>,
    n: u64,
    /// A trace that only ever gets scores.
    orphan: String,
    /// Put before the session id of every score on a session. Writers that run at the same time each get their own
    /// (`concurrent_case`): two of them with a score of the same key on one session would leave the one that came
    /// last, and the order of two threads is not known. (It happened for the first time with the texts of ANU-71:
    /// the random numbers moved, and seed 5 made two such scores.)
    score_sessions: String,
    /// How many contains and prefix queries of each kind this generator made.
    inside: [usize; 18],
    /// `cfg.cut`: long texts made before (a new one can start with one of them), queries for the words over a cut
    /// of a live text (made again for each list of queries), and the store's cutter: it says where the cuts are.
    /// The test has no copy of the cut rules: it checks them from the outside, by texts and answers.
    longs: Vec<String>,
    /// (kind, the query, the span of `State::spans` it came from, its text: 0 input, 1 output).
    needles: Vec<(usize, Text, usize, usize)>,
    cutter: magpiedb::internals::Cutter,
    /// Random numbers for the queries that build step 3 added to `cut_needles` (one word of a cut text). An `Rng`
    /// of their own: `r` gives every case of build step 2 the numbers it had.
    r2: Rng,
    /// The random numbers of the copies with other content (`other_copy`).
    r3: Rng,
    /// The shapes of pointers (ANU-72 change 3b-2), in `cfg.cut` cases: a text that starts with an earlier long text
    /// of its own trace, the same block twice in one text, the input of one span as the output of another, an
    /// update with the same input and a new output (the parent pattern). An `Rng` of their own: `r` gives every
    /// case the numbers it had (the texts of a cut case change, the calls do not).
    r4: Rng,
    /// Random numbers for the long phrases of `cut_needles` (ANU-72 gate 4: 10 positions or more over one cut, and
    /// a phrase over two cuts): an `Rng` of their own, so the queries of the other kinds stay as they were.
    r5: Rng,
    /// The chats of `next_step` (ANU-140): an `Rng` of their own, so every other draw stays as it was.
    r6: Rng,
    chats: Vec<String>,
    /// The trace of the span whose texts are being made, and the long texts made before for each trace.
    trace_now: Option<usize>,
    own_longs: Vec<Vec<String>>,
    /// `model_seen`: long texts, and the history of their own trace again, more often. Only a text that repeats is cut there.
    often: bool,
}

/// What `model_cut` made and asked. A generator that can make a shape is not proof that it does: the test fails
/// under a floor.
static CUTS: [AtomicUsize; 32] = [const { AtomicUsize::new(0) }; 32];
const CUT_NAMES: [&str; 32] = [
    "long texts made",
    "of them cut into 2 pieces or more",
    "pieces of all of them",
    "of them with end bytes (no word after the last piece)",
    "of them that start with an earlier long text",
    "of them that end with a word too long to index",
    "a phrase over a cut: asked",
    "a phrase over a cut: found a span",
    "words over a cut (each part a phrase): asked",
    "words over a cut: found a span",
    "contains over a cut (inside a word at both ends): asked",
    "contains over a cut: found a span",
    "prefix over a cut: asked",
    "prefix over a cut: found a span",
    "prefix of one word of a cut text (the word without its last character): asked",
    "prefix of one word of a cut text: found a span",
    "contains of one word of a cut text (without its first and last character): asked",
    "contains of one word of a cut text: found a span",
    "long texts that start with an earlier long text of their own trace",
    "long texts that hold the same block twice",
    "spans whose input is the output of another span of the trace",
    "updates with the same input and a new output (the parent pattern)",
    "updates that move a span to the hour before or after",
    "a phrase of 10 positions or more over a cut: asked",
    "a phrase of 10 positions or more over a cut: found a span",
    "a phrase over two cuts (a whole piece and words on both sides): asked",
    "a phrase over two cuts: found a span",
    "a phrase of 9 positions over a cut (1 to 8 words before it): asked",
    "a phrase of 9 positions over a cut: found a span",
    "a query of a cut text from an input, next to each key of its span (trace, session, user): asked",
    "a query of a cut text from an output, next to each key of its span: asked",
    "a phrase from an output that the input of its span does not hold, both texts of the span with a pointer: asked",
];

impl Gen {
    fn new(seed: u64, cfg: Cfg, n_traces: usize) -> Gen {
        let mut r = Rng::new(seed);
        let tids = (0..n_traces)
            .map(|i| match r.below(4) {
                0 => format!("t{i}"),
                1 => format!("T-é{i}"),
                2 => format!("trace {i} 🙂"),
                _ => format!("{:x}", (r.next() >> 40) << 8 | i as u64),
            })
            .collect();
        let base = (0..n_traces).map(|_| *r.pick(BASE_TIMES)).collect();
        let cutter = magpiedb::internals::Cutter::new(magpiedb::internals::TARGET);
        Gen { r, cfg, tids, base, n: 0, orphan: "orphan".into(), score_sessions: String::new(), inside: [0; 18], longs: Vec::new(), needles: Vec::new(), cutter, r2: Rng::new(seed ^ 0x5CA9), r3: Rng::new(seed ^ 0xC0B1E5), r4: Rng::new(seed ^ 0x9013), r5: Rng::new(seed ^ 0x6A7E4), r6: Rng::new(seed ^ 0xC4A7), chats: Vec::new(), trace_now: None, own_longs: vec![Vec::new(); n_traces], often: MODEL_SEEN.contains(&seed) }
    }

    /// A text that a store with the switch on cuts into pieces: 300 bytes to about 14 KB. Words of every script,
    /// separators with JSON escapes, the needle, the phrase, words too long to index, and made-up words (the cutter
    /// is a hash of the last 32 bytes: with the 36 words alone a text has few places for a cut). One in four starts
    /// with an earlier long text, as an agent sends its history again. Some end with bytes that hold no word, some
    /// with a word too long to index.
    fn cut_text(&mut self) -> String {
        let longs = long_words();
        let history = !self.longs.is_empty() && self.r.chance(25);
        let mut s = if history { self.r.pick(&self.longs).clone() } else { String::new() };
        // A history of its own trace (an agent sends it again): pointers. The loop below adds the same number of
        // bytes after any start, so `r` is asked the same.
        let own = self.trace_now.map(|ti| &self.own_longs[ti]).filter(|o| !o.is_empty() && self.r4.chance(if self.often { 85 } else { 45 }));
        if let Some(own) = own {
            s = self.r4.pick(own).clone();
            CUTS[18].fetch_add(1, Ordering::Relaxed);
        }
        let target = s.len() + *self.r.pick(&[300usize, 700, 1500, 3000, 6000]);
        let mut word_end = s.len();
        while s.len() < target {
            match self.r.below(40) {
                0 => s.push_str(self.r.pick(&longs)),
                1 => s.push_str(NEEDLE),
                2 => s.push_str(&PHRASE.join(self.r.pick(SEPS))),
                3..=14 => s.push_str(self.r.pick(WORDS)),
                _ => s.push_str(&format!("w{}", self.r.below(3000))),
            }
            word_end = s.len();
            s.push_str(self.r.pick(SEPS));
        }
        let long_end = match self.r.below(6) {
            0 => {
                s.push_str(" ...\n");
                false
            }
            1 => {
                s.push_str(&"-".repeat(1 + self.r.below(400) as usize));
                false
            }
            2 => {
                s.push_str(&longs[1]); // 256 bytes: never indexed
                true
            }
            // the text ends with its last word: no end bytes
            3 | 4 => {
                s.truncate(word_end);
                false
            }
            _ => false,
        };
        // The same block twice in one text: pointers to the span itself.
        if self.trace_now.is_some() && self.r4.chance(10) {
            let block = s.clone();
            s.push_str(self.r4.pick(SEPS));
            s.push_str(&block);
            CUTS[19].fetch_add(1, Ordering::Relaxed);
        }
        let cut = self.cutter.cut(&s);
        for (i, n) in [1, (cut.pieces.len() >= 2) as usize, cut.pieces.len(), (cut.end < s.len()) as usize, history as usize, long_end as usize].into_iter().enumerate() {
            CUTS[i].fetch_add(n, Ordering::Relaxed);
        }
        if self.longs.len() < 8 {
            self.longs.push(s.clone());
        } else {
            let i = self.r.below(8) as usize;
            self.longs[i] = s.clone();
        }
        if let Some(ti) = self.trace_now {
            let own = &mut self.own_longs[ti];
            if own.len() < 4 {
                own.push(s.clone());
            } else {
                own[self.r4.below(4) as usize] = s.clone();
            }
        }
        s
    }

    /// Queries for the words on the two sides of a cut of a live text: 1 to 3 words before the cut and 1 to 3
    /// after it, as they are in the text. Kind 0: a phrase. 1: words (each part between spaces is a phrase of its
    /// own). 2: contains (the same text without its first and its last character: inside a word at both ends).
    /// 3: prefix (without its last character). The reference knows nothing of cuts: it says what must match.
    /// Then (build step 3, the scan search) one word of a cut text, 4 times. Kind 4: prefix, the word without its
    /// last character. 5: contains, without its first and its last character. Each is one piece of a word.
    fn cut_needles(&mut self, s: &State) {
        self.needles.clear();
        // Each text with its span and field (the picks are those of a list of the texts alone: the same cases).
        let texts: Vec<(usize, usize, &str)> =
            s.spans.iter().enumerate().flat_map(|(i, sp)| [(i, 0, sp.input.as_str()), (i, 1, sp.output.as_str())]).filter(|t| t.2.len() >= magpiedb::internals::CUT_FROM).collect();
        let mut toks = Vec::new();
        for _ in 0..if texts.is_empty() { 0 } else { 16 } {
            let (si, which, text) = *self.r.pick(&texts);
            let cut = self.cutter.cut(text);
            if cut.pieces.len() < 2 {
                continue;
            }
            self.cutter.words(text, &mut toks);
            let at = cut.pieces[self.r.below(cut.pieces.len() as u64 - 1) as usize].0;
            let next = toks.partition_point(|t| (t.from as usize) < at);
            let (before, after) = (1 + self.r.below(3) as usize, 1 + self.r.below(3) as usize);
            if next < before || next + after > toks.len() {
                continue;
            }
            let raw = &text[toks[next - before].from as usize..toks[next + after - 1].to as usize];
            let (first, last) = (raw.chars().next().unwrap().len_utf8(), raw.chars().next_back().unwrap().len_utf8());
            let kind = self.r.below(5) as usize;
            let (kind, t) = match kind {
                0 | 4 => (0, Text::phrase(raw)),
                1 => (1, Text::words(raw)),
                2 => (2, Text::contains(&raw[first..raw.len() - last])),
                _ => (3, Text::prefix(&raw[..raw.len() - last])),
            };
            self.needles.push((kind, t, si, which));
        }
        for _ in 0..if texts.is_empty() { 0 } else { 4 } {
            let (si, which, text) = *self.r2.pick(&texts);
            self.cutter.words(text, &mut toks);
            if toks.is_empty() {
                continue;
            }
            let t = toks[self.r2.below(toks.len() as u64) as usize];
            let raw = &text[t.from as usize..t.to as usize];
            // (a word too long to index is in no word list; a word of one or two characters leaves nothing)
            if raw.len() >= 256 || raw.chars().count() < 3 {
                continue;
            }
            let (first, last) = (raw.chars().next().unwrap().len_utf8(), raw.chars().next_back().unwrap().len_utf8());
            let (kind, t) = if self.r2.chance(50) { (4, Text::prefix(&raw[..raw.len() - last])) } else { (5, Text::contains(&raw[first..raw.len() - last])) };
            self.needles.push((kind, t, si, which));
        }
        // Gate 4: phrases that the stitches cannot answer (D of docs/DESIGN-PIECES.md 6.3): 10 positions or more over
        // one cut, and over two cuts (a whole piece with words on both sides). Then the longest phrases that a stitch
        // holds: 9 positions, with 1 to 8 of them before the cut (the stitch has 8 on each side).
        for _ in 0..if texts.is_empty() { 0 } else { 3 } {
            let (si, which, text) = *self.r5.pick(&texts);
            let cut = self.cutter.cut(text);
            if cut.pieces.len() < 2 {
                continue;
            }
            self.cutter.words(text, &mut toks);
            let at = cut.pieces[self.r5.below(cut.pieces.len() as u64 - 1) as usize].0;
            let next = toks.partition_point(|t| (t.from as usize) < at);
            let before = 1 + self.r5.below(8) as usize;
            if next < before || next - before + 9 > toks.len() {
                continue;
            }
            // 9 positions: the words from `next - before` while their positions stay within 9 of the first.
            let p0 = toks[next - before].pos;
            let last = (next - before..toks.len()).take_while(|i| toks[*i].pos < p0 + 9).last().expect("one word");
            if last < next || toks[last].pos != p0 + 8 {
                continue;
            }
            self.needles.push((8, Text::phrase(&text[toks[next - before].from as usize..toks[last].to as usize]), si, which));
        }
        for _ in 0..if texts.is_empty() { 0 } else { 6 } {
            let (si, which, text) = *self.r5.pick(&texts);
            let cut = self.cutter.cut(text);
            if cut.pieces.len() < 2 {
                continue;
            }
            self.cutter.words(text, &mut toks);
            let two = cut.pieces.len() >= 3 && self.r5.chance(50);
            let i = self.r5.below(cut.pieces.len() as u64 - 1 - two as u64) as usize;
            let (at, end) = (cut.pieces[i].0, cut.pieces[i + two as usize].0);
            let (next, then) = (toks.partition_point(|t| (t.from as usize) < at), toks.partition_point(|t| (t.from as usize) < end));
            let (before, after) = (1 + self.r5.below(12) as usize, 1 + self.r5.below(12) as usize);
            let after = if two { after } else { after.max(10 - before.min(9)) };
            if next < before || then + after > toks.len() || toks[then + after - 1].pos - toks[next - before].pos < 9 {
                continue;
            }
            let raw = &text[toks[next - before].from as usize..toks[then + after - 1].to as usize];
            self.needles.push((6 + two as usize, Text::phrase(raw), si, which));
        }
    }

    fn val(&mut self, vocab: &[&str]) -> String {
        if self.r.chance(8) {
            String::new()
        } else {
            self.r.pick(vocab).to_string()
        }
    }

    fn opt(&mut self, vocab: &[&str], pct: u64) -> Option<String> {
        self.r.chance(pct).then(|| self.val(vocab))
    }

    fn new_sid(&mut self) -> String {
        self.n += 1;
        let n = self.n;
        match self.r.below(4) {
            0 => format!("s{n}"),
            1 => format!("S{n}"),
            2 => format!("é{n}"),
            _ => format!("{:x}", n * 7919),
        }
    }

    fn time(&mut self, ti: usize) -> i64 {
        if self.cfg.big_numbers && self.r.chance(4) {
            *self.r.pick(EXTREME_TIMES)
        } else {
            self.base[ti] + self.r.range(-3, 10)
        }
    }

    fn query_time(&mut self, s: &State) -> i64 {
        match self.r.below(4) {
            0 | 1 if !s.spans.is_empty() => self.r.pick(&s.spans).started_at.saturating_add(self.r.range(-1, 1)),
            2 if self.cfg.big_numbers => *self.r.pick(EXTREME_TIMES),
            _ => *self.r.pick(BASE_TIMES) + self.r.range(-3, 10),
        }
    }

    /// A cutoff for `drop_before`: on and off the hour lines around the data, so that traces go whole, are cut,
    /// and stay.
    fn cutoff(&mut self, s: &State) -> i64 {
        const H: i64 = 3_600_000;
        match self.r.below(10) {
            0..=4 => *self.r.pick(&[-86_400_000, -7_200_000, -H, 0, H, 2 * H]) + self.r.range(0, H - 1), // rounds down to the line
            5 | 6 if !s.spans.is_empty() => self.r.pick(&s.spans).started_at.saturating_add(self.r.range(-1, H)),
            7 => *self.r.pick(&[i64::MIN, i64::MIN + 1, -1, i64::MAX]),
            8 => 1_700_000_000_000 + self.r.range(-H, 2 * H),
            _ => *self.r.pick(BASE_TIMES) + self.r.range(-3, 10),
        }
    }

    /// A text of about the length that a summary keeps of a preview (`KEPT_PREVIEW_CHARS`: one character less, that
    /// length, one or two more), or much longer. At the cut, most characters have 2, 3 or 4 bytes: a cut at a byte
    /// count, or in the middle of a character, gives another text.
    fn long_text(&mut self) -> String {
        if self.cfg.cut && self.r.chance(if self.often { 80 } else { 50 }) {
            return self.cut_text();
        }
        let chars = KEPT_PREVIEW_CHARS - 1 + *self.r.pick(&[0usize, 1, 2, 3, 60, 400]);
        let mut t: Vec<char> = Vec::new();
        while t.len() < chars {
            t.extend(self.r.pick(WORDS).chars());
            t.extend(self.r.pick(SEPS).chars());
        }
        t.truncate(chars);
        for (i, wide) in [(KEPT_PREVIEW_CHARS - 2, 'é'), (KEPT_PREVIEW_CHARS - 1, '🦜'), (KEPT_PREVIEW_CHARS, '漢'), (KEPT_PREVIEW_CHARS + 1, 'ü')] {
            if i < t.len() && self.r.chance(70) {
                t[i] = wide;
            }
        }
        t.into_iter().collect()
    }

    fn text(&mut self) -> String {
        if self.cfg.cut && self.r.chance(if self.often { 65 } else { 35 }) {
            return self.cut_text();
        }
        if self.r.chance(10) {
            return String::new();
        }
        if self.r.chance(12) {
            return self.long_text();
        }
        let longs = long_words();
        let mut parts: Vec<String> = Vec::new();
        for _ in 0..self.r.below(10) {
            parts.push(match self.r.below(20) {
                0 => self.r.pick(&longs).clone(),
                1 => NEEDLE.to_uppercase(),
                2 => NEEDLE.into(),
                3 => PHRASE.join(self.r.pick(SEPS)),
                4 => PHRASE.iter().rev().cloned().collect::<Vec<_>>().join(" "),
                5 => format!("{} {} {}", PHRASE[0], self.r.pick(&longs), PHRASE[1]),
                6 => format!("{} {} {}", PHRASE[0], self.r.pick(WORDS), PHRASE[1]),
                _ => self.r.pick(WORDS).to_string(),
            });
        }
        let mut s = String::new();
        if self.r.chance(20) {
            s.push_str(self.r.pick(SEPS));
        }
        for (i, p) in parts.iter().enumerate() {
            if i > 0 {
                s.push_str(self.r.pick(SEPS));
            }
            s.push_str(p);
        }
        s
    }

    /// The next step of one of four chats: the text of the step before it, whole or cut somewhere, and some more. The
    /// writer of a segment reads only the new part of such a text (the copy of Tantivy, `postings/repeats.rs`).
    fn next_step(&mut self) -> String {
        let i = self.r6.below(4) as usize;
        if self.chats.len() <= i || self.chats[i].len() > 2500 {
            let first = (0..40).map(|_| *self.r6.pick(WORDS)).collect::<Vec<_>>().join(" ");
            self.chats.insert(i.min(self.chats.len()), first);
            self.chats.truncate(4);
        }
        let i = i.min(self.chats.len() - 1);
        let mut t = self.chats[i].clone();
        if self.r6.chance(20) {
            let mut at = t.len() - self.r6.below(60) as usize;
            while !t.is_char_boundary(at) {
                at -= 1;
            }
            t.truncate(at);
        }
        for _ in 0..self.r6.below(12) {
            t.push_str(self.r6.pick(SEPS));
            t.push_str(self.r6.pick(WORDS));
        }
        self.chats[i] = t.clone();
        t
    }

    fn leaf(&mut self) -> Value {
        match self.r.below(20) {
            0 => json!("pro"),
            1 => json!("x"),
            2 => json!(""),
            3 => json!("日本語 🙂"),
            4 => json!("Pro"),
            5 => json!("1abc"),       // starts with a digit, not a date
            6 => json!("2024-01-01"), // not RFC 3339
            7 => json!(1),
            8 => json!(-3),
            9 => json!(u64::MAX),
            10 => json!(i64::MIN),
            11 => json!(1.5),
            12 => json!(1.0), // whole float: the index stores the integer 1
            13 => json!(-0.0),
            14 => json!(true),
            15 => json!(false),
            16 => Value::Null,
            17 => json!(0),
            18 => json!("2024-01-01T10:00:00+02:00"),
            _ => json!("2024-01-01T00:00:00.5Z"),
        }
    }

    fn object(&mut self, depth: u32) -> Value {
        let mut m = serde_json::Map::new();
        for _ in 0..self.r.below(4) {
            let k = self.r.pick(KEYS).to_string();
            let v = match self.r.below(10) {
                0 | 1 if depth < 2 => self.object(depth + 1),
                2 if depth < 2 => {
                    let n = self.r.below(4);
                    Value::Array((0..n).map(|_| if self.r.chance(25) { self.object(depth + 1) } else { self.leaf() }).collect())
                }
                _ => self.leaf(),
            };
            m.insert(k, v);
        }
        Value::Object(m)
    }

    fn tokens(&mut self) -> u64 {
        if self.cfg.big_numbers && self.r.chance(8) {
            return u64::MAX - self.r.below(3);
        }
        match self.r.below(6) {
            0 => 0,
            1 => 1,
            2 => self.r.below(5000),
            3 => 1 << 32,
            4 => (1 << 40) + self.r.below(1000),
            _ => self.r.below(100),
        }
    }

    /// A new span of trace `ti` (parent picked from the trace's live spans).
    fn span(&mut self, ti: usize, live: &[Span]) -> Span {
        let sid = self.new_sid();
        let at = self.time(ti);
        let mut s = Span::new(self.tids[ti].clone(), sid, *self.r.pick(KINDS), at);
        s.parent_span_id = match self.r.below(20) {
            0..=4 => None,
            5 | 6 => Some("ghost".into()),
            7 => Some(String::new()),
            _ if !live.is_empty() => Some(self.r.pick(live).span_id.clone()),
            _ => None,
        };
        s.name = self.r.pick(NAMES).to_string();
        s.model = self.opt(MODELS, 50);
        s.user_id = self.opt(USERS, 40);
        s.session_id = self.opt(SESSIONS, 30);
        s.service = self.opt(SERVICES, 40);
        s.environment = self.opt(ENVS, 40);
        s.tags = (0..self.r.below(4)).map(|_| self.r.pick(TAGS).to_string()).collect();
        self.end(&mut s);
        self.counts(&mut s);
        self.status(&mut s);
        self.trace_now = Some(ti);
        s.input = self.text();
        s.output = self.text();
        if !self.cfg.cut && self.r6.chance(15) {
            s.input = self.next_step();
        }
        self.trace_now = None;
        // The input of one span as the output of another of its trace (a reply that a later call sends again).
        if self.cfg.cut && !live.is_empty() && self.r4.chance(15) {
            let other = self.r4.pick(live);
            if other.output.len() >= magpiedb::internals::CUT_FROM {
                s.input = other.output.clone();
                CUTS[20].fetch_add(1, Ordering::Relaxed);
            }
        }
        s.attributes = match self.r.below(6) {
            0 | 1 => None,
            2 => Some(Value::Null),
            3 => Some(json!({})),
            _ => Some(self.object(0)),
        };
        self.events(&mut s);
        if self.cfg.json {
            self.reserved(&mut s);
        }
        s
    }

    /// `Cfg::json`. A key that `serde_json` reads in its own way when one of its features is on in the build:
    /// with `raw_value`, an object whose FIRST key is `$serde_json::private::RawValue` is read as the JSON that
    /// the string under the key holds (or is an error); `arbitrary_precision` has `$serde_json::private::Number`.
    /// The tests of this crate are built with `raw_value` on (Cargo.toml), as `magpie-server` is through axum.
    /// The store must give such a span back as it was written: from the index, from a replay of the write log
    /// (the crash copies), from an export that is loaded again. The reference never reads JSON, so it holds the
    /// span as written. Before, the generator made no such key (its keys are `KEYS`), and a store that read the
    /// key in the other way passed every test.
    fn reserved(&mut self, s: &mut Span) {
        const RESERVED: [&str; 2] = ["$serde_json::private::RawValue", "$serde_json::private::Number"];
        let under = |g: &mut Gen| -> (String, Value) {
            let v = match g.r.below(7) {
                0 => json!("1"),
                1 => json!("{\"a\":[1,2.5]}"),
                2 => json!("not JSON {"),
                3 => json!(5),
                4 => json!({"deep": [1.5, null, 0.30000000000000004]}),
                5 => json!("12.50"),
                _ => json!("null"),
            };
            (g.r.pick(&RESERVED).to_string(), v)
        };
        if self.r.chance(60) {
            let (key, v) = under(self);
            let mut attrs = match s.attributes.take() {
                Some(Value::Object(m)) => m,
                _ => serde_json::Map::new(),
            };
            match self.r.below(3) {
                // the key at the top (it sorts before every other key of the generator but "$x": the first key)
                0 => drop(attrs.insert(key, v)),
                // under a plain key, alone, and with a key after it
                1 => drop(attrs.insert("wrapped".into(), Value::Object([(key, v)].into_iter().collect()))),
                _ => drop(attrs.insert("wrapped".into(), Value::Object([(key, v), ("z after".to_string(), json!(true))].into_iter().collect()))),
            }
            s.attributes = Some(Value::Object(attrs));
            JSON_MADE[0].fetch_add(1, Ordering::Relaxed);
        }
        if self.r.chance(60) {
            let (key, v) = under(self);
            let mut events = match s.events.take() {
                Some(Value::Array(list)) => list,
                _ => Vec::new(),
            };
            let (key2, v2) = under(self);
            events.push(Value::Object([(key, v), ("name".to_string(), json!("log"))].into_iter().collect()));
            events.push(json!({"name": "nested", "attributes": Value::Object([(key2, v2)].into_iter().collect())}));
            s.events = Some(Value::Array(events));
            JSON_MADE[1].fetch_add(1, Ordering::Relaxed);
        }
    }

    fn end(&mut self, s: &mut Span) {
        s.ended_at = if self.r.chance(30) {
            None
        } else {
            let d = if self.cfg.big_numbers && self.r.chance(10) {
                i64::MAX
            } else if self.r.chance(30) {
                self.r.range(2, 5000) // many values for percentiles
            } else {
                *self.r.pick(&[0, 0, 1, 7, 999, 86_400_000])
            };
            Some(s.started_at.saturating_add(d))
        };
    }

    fn counts(&mut self, s: &mut Span) {
        s.input_tokens = self.tokens();
        s.output_tokens = self.tokens();
        if s.input_tokens.checked_add(s.output_tokens).is_none() {
            s.output_tokens = u64::MAX - s.input_tokens;
        }
        // Parts of the two counts: none, the whole, a half, any; never more than the whole.
        let part = |g: &mut Gen, whole: u64| match g.r.below(6) {
            0..=2 => 0,
            3 => whole,
            4 => whole / 2,
            _ => g.r.below(whole.saturating_add(1).max(1)),
        };
        s.cache_read_tokens = part(self, s.input_tokens);
        s.cache_write_tokens = part(self, s.input_tokens - s.cache_read_tokens);
        s.reasoning_tokens = part(self, s.output_tokens);
        s.time_to_first_token_ms = match self.r.below(9) {
            0..=2 => None,
            3 => Some(0),
            4 | 5 => Some(self.r.below(5000)), // many values for percentiles
            6 => Some(self.r.below(20)),
            7 if self.cfg.big_numbers => Some(u64::MAX - self.r.below(2)),
            _ => Some(*self.r.pick(&[1, 7, 250, 86_400_000])),
        };
        // Four spans in ten come with no cost at all: with a price table, the store computes it.
        let cost = |g: &mut Gen, big: bool| match g.r.below(8) {
            0 => 0.0,
            1 => 0.0012,
            2 => 1e-9,  // 1 nano
            3 => 4e-10, // rounds to 0 nanos
            4 => g.r.below(10_000_000) as f64 / 1e7,
            5 => 123.456789123,
            6 if big => 1.8e10,
            _ => 2.5e-6,
        };
        (s.cost, s.input_cost, s.output_cost) = (None, None, None);
        match self.r.below(10) {
            0..=3 => {}
            4..=6 => s.cost = Some(cost(self, self.cfg.big_numbers)),
            // The parts with a total (they need not add up to it), and with none: the total is then their sum.
            k => {
                let big = self.cfg.big_numbers && k == 7;
                if k == 7 {
                    s.cost = Some(cost(self, big));
                }
                match self.r.below(4) {
                    0 => s.input_cost = Some(cost(self, big)),
                    1 => s.output_cost = Some(cost(self, big)),
                    _ => (s.input_cost, s.output_cost) = (Some(cost(self, big)), Some(cost(self, big))),
                }
            }
        }
        // Said by the sender now and then; the store sets it when it computes a cost.
        s.cost_computed = self.r.chance(4);
    }

    fn status(&mut self, s: &mut Span) {
        s.status = match self.r.below(10) {
            0..=4 => Status::Unset,
            5..=7 => Status::Ok,
            _ => Status::Error, // often with no message
        };
        s.error = match self.r.below(12) {
            0 => Some(String::new()),
            1 | 2 => Some("Boom: TIMEOUT 内存不足".into()),
            3 | 4 => Some(self.text()), // the words of the inputs and outputs: `error_text` must not look there
            _ => None,
        };
    }

    fn events(&mut self, s: &mut Span) {
        s.events = match self.r.below(5) {
            0 | 1 => None,
            2 => Some(Value::Null),
            3 => Some(json!([])),
            _ => Some(json!([{"name": "exception", "attributes": {"msg": "boom 🙂", "n": 1.5, "big": u64::MAX}}, {"name": "log", "t": -1}])),
        };
    }

    /// A changed version of a live span (for `upsert`).
    fn mutate(&mut self, s: &mut Span, live: &[Span]) {
        for _ in 0..1 + self.r.below(4) {
            match self.r.below(14) {
                0 | 1 => self.end(s),
                2 => self.counts(s),
                3 => self.status(s),
                4 => s.name = self.r.pick(NAMES).to_string(),
                5 => s.user_id = self.opt(USERS, 50),
                6 => s.session_id = self.opt(SESSIONS, 50),
                7 => s.model = self.opt(MODELS, 50),
                8 => {
                    s.service = self.opt(SERVICES, 50);
                    s.environment = self.opt(ENVS, 50);
                }
                9 => s.tags = (0..self.r.below(3)).map(|_| self.r.pick(TAGS).to_string()).collect(),
                10 => {
                    self.trace_now = self.tids.iter().position(|t| *t == s.trace_id);
                    let (input, output) = (self.text(), self.text());
                    self.trace_now = None;
                    // The parent pattern: the same input and a new output.
                    if self.cfg.cut && self.r4.chance(30) {
                        CUTS[21].fetch_add(1, Ordering::Relaxed);
                    } else {
                        s.input = input;
                    }
                    s.output = output;
                }
                11 => s.attributes = if self.r.chance(80) { Some(self.object(0)) } else { None },
                12 => {
                    // a child becomes a root or the other way round
                    s.parent_span_id = match s.parent_span_id {
                        Some(_) => None,
                        None => Some(live.first().map_or("ghost".into(), |x| x.span_id.clone())),
                    };
                }
                _ => {
                    let ti = self.tids.iter().position(|t| *t == s.trace_id).unwrap();
                    s.started_at = self.time(ti);
                    // To the hour before or after (change 3b-2): an owner that moves loses its text in its OLD hour.
                    if self.cfg.cut && self.r4.chance(35) {
                        s.started_at = s.started_at.saturating_add(if self.r4.chance(50) { 3_600_000 } else { -3_600_000 });
                        CUTS[22].fetch_add(1, Ordering::Relaxed);
                    }
                    if s.ended_at.is_some_and(|e| e < s.started_at) {
                        s.ended_at = Some(s.started_at);
                    }
                }
            }
        }
        self.events(s);
    }

    /// A changed version of the span that holds a value of its trace's summary, so that the value goes with the old
    /// version: the root (it gets a parent, or a later start), the span with the earliest start (a later start), with
    /// the latest end (no end, or the earliest one), with the earliest first token (none, or a late one), the first
    /// with a user and with a session (none, or another).
    fn aim(&mut self, live: &[Span]) -> Span {
        let refs: Vec<&Span> = live.iter().collect();
        let sum = summarize(&live[0].trace_id, &refs);
        let first = |f: &dyn Fn(&Span) -> bool| live.iter().filter(|s| f(s)).min_by(|a, b| (a.started_at, &a.span_id).cmp(&(b.started_at, &b.span_id))).unwrap_or(&live[0]).clone();
        let first_token = |s: &Span| s.time_to_first_token_ms.map(|t| s.started_at as i128 + t as i128);
        match self.r.below(8) {
            6 | 7 => self.aim_text(live),
            0 => {
                let mut s = first(&|s| s.span_id == sum.root_span_id);
                if self.r.chance(50) {
                    s.parent_span_id = Some("ghost".into());
                } else {
                    s.started_at = s.started_at.saturating_add(self.r.range(1, 20));
                    s.ended_at = s.ended_at.map(|e| e.max(s.started_at));
                }
                s
            }
            1 => {
                let mut s = first(&|_| true);
                s.started_at = s.started_at.saturating_add(self.r.range(1, 20));
                s.ended_at = s.ended_at.map(|e| e.max(s.started_at));
                s
            }
            2 => {
                let mut s = first(&|s| s.ended_at.is_some() && s.ended_at == sum.ended_at);
                s.ended_at = if self.r.chance(50) { None } else { Some(s.started_at) };
                s
            }
            3 => {
                let earliest = live.iter().filter_map(first_token).min();
                let mut s = first(&|s| earliest.is_some() && first_token(s) == earliest);
                s.time_to_first_token_ms = if self.r.chance(50) { None } else { Some(90_000_000) };
                s
            }
            4 => {
                let mut s = first(&|s| s.user_id.is_some());
                s.user_id = self.opt(USERS, 50);
                s
            }
            _ => {
                let mut s = first(&|s| s.session_id.is_some());
                s.session_id = self.opt(SESSIONS, 50);
                s
            }
        }
    }

    /// A changed version of a span that gives its trace a preview, so that the preview must follow (ANU-71): the
    /// span of the input or of the output gets another text, or none (then another span gives the preview, or no
    /// span does); the span of the output has no end any more; the root gets other texts.
    fn aim_text(&mut self, live: &[Span]) -> Span {
        let refs: Vec<&Span> = live.iter().collect();
        let (input, output) = text_sources(&refs);
        let (mut i, mut o, mut root) = (input.unwrap_or(&live[0]).clone(), output.unwrap_or(&live[0]).clone(), root_of(&refs).clone());
        match self.r.below(7) {
            0 | 1 => {
                i.input = String::new();
                i
            }
            2 => {
                i.input = self.long_text();
                i
            }
            3 => {
                o.output = String::new();
                o
            }
            4 => {
                o.output = self.long_text();
                o
            }
            5 => {
                o.ended_at = None;
                o
            }
            _ => {
                (root.input, root.output) = (self.text(), self.text());
                root
            }
        }
    }

    fn score(&mut self, cur: &State) -> Score {
        let ti = self.r.below(self.tids.len() as u64) as usize;
        let tid = if self.r.chance(10) { self.orphan.clone() } else { self.tids[ti].clone() };
        let live = cur.live(&tid);
        let mut values = SCORE_VALUES.to_vec();
        // -1e300 cancels 1e300, and 0.1, 0.7, 0.3 are not exact in binary: a plain sum of these depends on the order
        values.extend([-0.0, -1e300, 0.1, 0.7, 0.3]);
        let mut s = Score::new(tid, *self.r.pick(SCORE_NAMES), *self.r.pick(&values), self.r.range(-5, 20));
        s.span_id = match self.r.below(11) {
            0..=4 => None,
            9 => Some(String::new()), // same as None
            5..=8 if !live.is_empty() => Some(self.r.pick(&live).span_id.clone()),
            _ => Some("ghost".into()),
        };
        s.label = self.r.chance(40).then(|| self.r.pick(&["pass", "fail", ""]).to_string());
        s.source = self.r.chance(60).then(|| self.r.pick(&["human", "eval:v2", ""]).to_string());
        s.comment = self.r.chance(30).then(|| self.r.pick(&["changed my mind 🙂", "", "a\u{1f}b"]).to_string());
        // Who gave it and which eval made it: both tell two scores with one name apart.
        s.author_id = self.r.chance(25).then(|| self.r.pick(&["ann", "bob", ""]).to_string());
        s.eval_id = self.r.chance(25).then(|| self.r.pick(&["run-1", "run-2", ""]).to_string());
        // Sometimes a time of a trace: far from the small times, and at the limits.
        if self.r.chance(25) {
            s.at = self.time(ti);
        }
        // Types. A category has a label; with no value at all a score with a label is a category.
        match self.r.below(12) {
            0..=2 => (s.score_type, s.value) = (Some(ScoreType::Boolean), *self.r.pick(&[0.0, 1.0, 1.0, -0.0])),
            3 | 4 => {
                (s.score_type, s.label) = (Some(ScoreType::Category), Some(self.r.pick(&["pass", "fail", "toxic"]).to_string()));
                if self.r.chance(50) {
                    s.value = f64::NAN;
                }
            }
            5 => (s.score_type, s.label, s.value) = (None, Some(self.r.pick(&["pass", "fail"]).to_string()), f64::NAN),
            6 => s.score_type = Some(ScoreType::Number),
            _ => {}
        }
        // On a session: one that has a trace (mostly), one of the names, or one that never gets a trace. More of them
        // in a run with many deletes: the deletes must often meet a session with scores.
        if self.r.chance(if self.cfg.delete_pct > 10 { 40 } else { 15 }) {
            let live: Vec<String> = cur.session_ids().into_iter().collect();
            let session = match self.r.below(10) {
                0 => "ghost-session".to_string(),
                1 | 2 => self.r.pick(SESSIONS).to_string(),
                _ if !live.is_empty() => self.r.pick(&live).clone(),
                _ => self.r.pick(SESSIONS).to_string(),
            };
            (s.trace_id, s.span_id, s.session_id) = (String::new(), self.r.chance(20).then(String::new), Some(format!("{}{session}", self.score_sessions)));
        }
        // A twin of a score that is there: the same target, name and source. With another author or another eval id
        // it is a score of its own next to the first; with the same ones it replaces the first.
        let there: Vec<&Score> = cur.scores.values().collect();
        if !there.is_empty() && self.r.chance(25) {
            let old = (*self.r.pick(&there)).clone();
            (s.trace_id, s.span_id, s.session_id, s.name, s.source, s.author_id, s.eval_id) = (old.trace_id, old.span_id, old.session_id, old.name, old.source, old.author_id, old.eval_id);
            let kind = self.r.below(3) as usize;
            match kind {
                0 => s.author_id = Some(self.r.pick(&["ann", "bob", "eve"]).to_string()),
                1 => s.eval_id = Some(self.r.pick(&["run-1", "run-2", "run-3"]).to_string()),
                _ => {}
            }
            TWINS[kind].fetch_add(1, Ordering::Relaxed);
        }
        s
    }

    fn invalid_span(&mut self) -> Span {
        let mut s = Span::new(self.tids[0].clone(), "bad-span", "tool_call", 10);
        match self.r.below(19) {
            0 => s.trace_id.clear(),
            1 => s.span_id.clear(),
            2 => s.kind.clear(),
            3 => s.ended_at = Some(9),
            4 => s.cost = Some(f64::NAN),
            5 => s.cost = Some(-0.01),
            6 => s.cost = Some(f64::INFINITY),
            7 => s.cost = Some(2e10),
            8 => s.attributes = Some(json!([1, 2])),
            9 => s.attributes = Some(json!("str")),
            10 => s.events = Some(json!({"name": "x"})),
            // a part above its whole
            12 => (s.input_tokens, s.cache_read_tokens) = (5, 6),
            13 => (s.input_tokens, s.cache_read_tokens, s.cache_write_tokens) = (5, 3, 3),
            14 => (s.input_tokens, s.cache_read_tokens, s.cache_write_tokens) = (u64::MAX, u64::MAX, 1),
            15 => (s.output_tokens, s.reasoning_tokens) = (5, 6),
            16 => s.input_cost = Some(*self.r.pick(&[f64::NAN, -1e-9, 2e10])),
            17 => s.output_cost = Some(*self.r.pick(&[f64::INFINITY, -0.5, 1.9e10])),
            // no total, and the sum of the parts is above the largest cost
            18 => (s.input_cost, s.output_cost) = (Some(1.8e10), Some(1.8e10)),
            _ => {
                s.input_tokens = u64::MAX;
                s.output_tokens = 1;
            }
        }
        s
    }

    fn invalid_score(&mut self) -> Score {
        let mut s = Score::new(self.tids[0].clone(), "helpful", 1.0, 0);
        match self.r.below(16) {
            // the rules of the types and of the targets
            9 => (s.score_type, s.value) = (Some(ScoreType::Boolean), *self.r.pick(&[0.5, 2.0, -1.0])),
            10 => s.score_type = Some(ScoreType::Category), // no label
            11 => s.session_id = Some("s1".into()),          // on a trace and on a session
            12 => (s.trace_id, s.session_id, s.span_id) = (String::new(), Some("s1".into()), Some("x".into())),
            13 => (s.value, s.label, s.score_type) = (f64::NAN, Some("pass".into()), Some(*self.r.pick(&[ScoreType::Number, ScoreType::Boolean]))),
            14 => s.author_id = Some("a\u{1f}".into()),
            15 => s.eval_id = Some("\u{1f}run".into()),
            0 => s.trace_id.clear(),
            1 => s.name.clear(),
            5 => s.trace_id.push('\u{1f}'), // the key separator is refused in every key part
            6 => s.name = "a\u{1f}b".into(),
            7 => s.span_id = Some("\u{1f}".into()),
            8 => s.source = Some("eval\u{1f}".into()),
            2 => s.value = f64::NAN,
            3 => s.value = f64::INFINITY,
            _ => s.value = f64::NEG_INFINITY,
        }
        s
    }

    // ------------------------------------------------ queries

    /// A contains or prefix query and its kind (the index in `INSIDE_KINDS`). The pieces are cut from the words
    /// that `text` writes, so most of them are in some text.
    fn inside_text(&mut self) -> (usize, Text) {
        let kind = self.r.below(INSIDE_KINDS.len() as u64) as usize;
        self.inside[kind] += 1;
        let longs = long_words();
        // characters `from..to` of a word
        let cut = |w: &str, from: usize, to: usize| w.chars().skip(from).take(to - from).collect::<String>();
        let len = |w: &str| w.chars().count();
        // a piece of 1 or more characters from any place of a word
        let any = |r: &mut Rng, w: &str| {
            let from = r.below(len(w) as u64) as usize;
            cut(w, from, from + 1 + r.below((len(w) - from) as u64) as usize)
        };
        let word = *self.r.pick(WORDS);
        let n = len(word); // 2 or more
        let text = match kind {
            0 => cut(word, 0, self.r.range(1, n as i64 - 1) as usize),
            1 => cut(word, self.r.range(1, n as i64 - 1) as usize, n),
            2 => {
                let w = *self.r.pick(&["refund", "policy", "denied", "naïve", "Straße", "İstanbul", "σίσυφος", "हिन्दी", "cafe\u{301}", "Ünïcödé", "zqxneedle"]);
                let from = self.r.range(1, len(w) as i64 - 2) as usize;
                cut(w, from, self.r.range(from as i64 + 1, len(w) as i64 - 1) as usize)
            }
            3 => word.to_string(),
            // the end of one word of the phrase, the start of a later one, the word between as a whole.
            // 14, 15, 16: the same with one piece cut wrong (1: the first, 2: the last, 3: the one between).
            // 17: a prefix query whose first word is only the end of its word (right for contains, not for prefix)
            4 | 5 | 14..=17 => {
                let miss = if kind == 17 { 0 } else { kind.saturating_sub(13) };
                let (i, j) = if miss == 3 || self.r.chance(40) { (0, 2) } else { *self.r.pick(&[(0, 1), (1, 2)]) };
                let sep = if kind == 4 || miss > 0 && self.r.chance(50) { " " } else { *self.r.pick(&["-", "/", ", ", "🙂", "\\n", "\\t", "_", "、", "\n", " - "]) };
                let (a, b) = (PHRASE[i], PHRASE[j]);
                let from = if kind == 17 { self.r.range(1, len(a) as i64 - 1) as usize } else { self.r.below(len(a) as u64) as usize };
                let to = self.r.range(1, len(b) as i64) as usize;
                let mut parts = vec![if miss == 1 { cut(a, from.min(len(a) - 2), len(a) - 1) } else { cut(a, from, len(a)) }];
                for w in &PHRASE[i + 1..j] {
                    // near miss 3: not its end, not its start, or neither
                    let (lo, hi) = if miss == 3 { *self.r.pick(&[(0, 1), (1, 0), (1, 1)]) } else { (0, 0) };
                    parts.push(cut(w, lo, len(w) - hi));
                }
                parts.push(if miss == 2 { cut(b, 1, to.max(2)) } else { cut(b, 0, to) });
                if kind == 17 {
                    return (kind, Text::prefix(parts.join(sep)));
                }
                if kind == 5 && self.r.chance(25) {
                    // a word of `WORDS` with a sign inside it
                    let signed = *self.r.pick(&["can't", "x_y", "3.14", "emoji🙂ok", "abc東京def"]);
                    any(&mut self.r, signed)
                } else {
                    parts.join(sep)
                }
            }
            6..=8 => {
                let from: &[&str] = match kind {
                    6 => &["错误", "内存不足", "内存", "東京タワー", "ひらがな", "abc東京def"],
                    7 => &["ภาษาไทย", "ที่นี่", "ខ្មែរ\u{200B}ភាសា"],
                    _ => &["한국어", "한국어를"],
                };
                let w = *self.r.pick(from);
                any(&mut self.r, w)
            }
            9 => any(&mut self.r, word).to_uppercase(),
            10 => {
                let at = self.r.below(n as u64) as usize;
                cut(word, at, at + 1)
            }
            11 => self.r.pick(&["zzqq", "xqz", "refundpolicy", "fundx", "olicyd", "qrefund", "ภษ", "국한", "京東", "ëï", "needlez"]).to_string(),
            12 => {
                let long = self.r.pick(&longs).clone();
                match self.r.below(6) {
                    0 => cut(&long, 0, 5),
                    1 => cut(&long, 3, 40),
                    2 => long, // 256 bytes or more: no searchable words
                    3 => format!("refund {long} pol"), // over a dropped (or kept) long word
                    4 => format!("{} ref", cut(&long, 1, len(&long))),
                    _ => format!("fund {}", cut(&long, 0, 9)),
                }
            }
            _ => {
                assert_eq!(kind, 13);
                let t = match self.r.below(10) {
                    0..=2 => cut(word, 0, self.r.range(1, n as i64) as usize),
                    3 => "refund pol".into(),
                    4 => "REFUND, Policy d".into(),
                    5 => "policy den".into(),
                    6 => self.r.pick(&["한국", "内存不", "ภาษ", "ท"]).to_string(),
                    7 => self.r.pick(&["refunx", "fund pol", "olicy"]).to_string(), // not the start of a word
                    8 => format!("refund {} pol", self.r.pick(&longs)),
                    _ => format!("{} {}", self.r.pick(WORDS), cut(word, 0, self.r.range(1, n as i64) as usize)),
                };
                return (kind, Text::prefix(t));
            }
        };
        (kind, Text::contains(text))
    }

    /// A text for `error_text`: the words of the error messages, or any query text (the words of inputs and
    /// outputs, which are in few error messages).
    fn error_query(&mut self) -> Text {
        match self.r.below(8) {
            0 => Text::words(*self.r.pick(&["timeout", "BOOM", "boom 内存不足", "timeout refund"])),
            1 => Text::phrase(*self.r.pick(&["Boom: TIMEOUT", "timeout boom", "内存不足", "timeout 内存"])),
            2 => Text::contains(*self.r.pick(&["imeou", "oom time", "存不"])),
            3 => Text::prefix(*self.r.pick(&["boo", "boom tim", "timeout 内"])),
            _ => self.query_text(),
        }
    }

    fn query_text(&mut self) -> Text {
        // One text query in five is for the words over a cut of a live text (`cut_needles`): they go into filter
        // trees, span conditions of trace queries and aggregates like any other text.
        if self.cfg.cut && !self.needles.is_empty() && self.r.chance(20) {
            return self.r.pick(&self.needles).1.clone();
        }
        let longs = long_words();
        match self.r.below(24) {
            0 => Text::words(*self.r.pick(WORDS)),
            1 => Text::words(format!("{} {}", self.r.pick(WORDS), self.r.pick(WORDS))),
            2 => Text::words(if self.r.chance(50) { NEEDLE.to_string() } else { "REFUND! Policy.".into() }),
            3 => Text::words(format!("{} {}", self.r.pick(&longs), self.r.pick(WORDS))),
            4 => Text::words("absentword"),
            5 | 6 => Text::phrase(*self.r.pick(&[
                "refund policy", "policy denied", "refund policy denied", "denied policy", "Refund, POLICY", "内存不足", "存不",
                "足不", "東京", "京タ", "abc東", "東京def", "错误 内存", "ษาไท", "ไทยภาษา", "ที่", "국어", "한국어를 한국어", "ខ្មែរភាសា", "ភាសាខ្មែរ",
                "हिन्दी cafe\u{301}", "strasse",
            ])),
            7 => Text::phrase(format!("{} {}", self.r.pick(WORDS), self.r.pick(WORDS))),
            8 => Text::phrase(format!("{} {} {}", self.r.pick(WORDS), self.r.pick(WORDS), self.r.pick(WORDS))),
            9 => Text::phrase(*self.r.pick(WORDS)),
            10 => Text::phrase(format!("refund {} policy", self.r.pick(&longs))), // across a dropped (or kept) long word
            11 => Text::phrase(format!("{} {}", self.r.pick(&longs), self.r.pick(WORDS))),
            12 => Text::words(self.r.pick(&longs).clone()), // a lone 256+ byte word has no searchable words
            13 => Text::words(*self.r.pick(&["", "!!!", "  --  ", "🙂", "、。"])), // no searchable words
            // parts of several words: each is a phrase of its own; their pieces are in the texts in other places too
            14 => Text::words(*self.r.pick(&[
                "policy-refund", "refund/denied", "refund_policy denied", "denied alpha,beta", "足不", "存内 错误", "京東", "東京 abc東",
                "ไทยภาษา", "ที่นี่ ไทย", "국어한", "한국어 ok", "can't", "t'can", "y_x 3.14", "emoji🙂ok",
            ])),
            15 => Text::words(format!("{}{}{}", self.r.pick(WORDS), self.r.pick(&["-", "/", "_", ",", "🙂", "、", "\\"]), self.r.pick(WORDS))),
            _ => self.inside_text().1, // 1 of 3 text queries: inside a word (contains, prefix)
        }
    }

    fn attr_filter(&mut self, s: &State) -> (String, Value) {
        let mut all = Vec::new();
        for sp in &s.spans {
            if let Some(a) = &sp.attributes {
                leaves(a, &mut Vec::new(), &mut all);
            }
        }
        let (path, mut v) = if !all.is_empty() && self.r.chance(75) {
            self.r.pick(&all).clone()
        } else {
            let path = match self.r.below(3) {
                0 => format!("{}.{}", self.r.pick(KEYS), self.r.pick(KEYS)),
                _ => self.r.pick(KEYS).to_string(),
            };
            (path, self.leaf())
        };
        if self.r.chance(4) {
            v = if self.r.chance(50) { json!([1]) } else { json!({"a": 1}) }; // not a leaf: an error
        }
        // Whole floats and integers are the same number (1.0 finds 1 and the other way round).
        if let Value::Number(n) = &v {
            if n.is_f64() && n.as_f64().unwrap().fract() == 0.0 && n.as_f64().unwrap().abs() < 1e15 && self.r.chance(50) {
                v = json!(n.as_f64().unwrap() as i64);
            } else if n.is_i64() && n.as_i64().unwrap().unsigned_abs() < 1 << 50 && self.r.chance(50) {
                v = json!(n.as_i64().unwrap() as f64);
            }
        }
        (path, v)
    }

    fn some_tid(&mut self) -> String {
        if self.r.chance(10) {
            "nope".into()
        } else {
            self.r.pick(&self.tids).clone()
        }
    }

    /// A span filter. `shape`: 0 = random fields, 1 = one of the combinations the summary answers, 2 = one that
    /// needs a join.
    fn filter(&mut self, s: &State, shape: u64) -> Filter {
        let mut f = Filter::default();
        match shape {
            1 => match self.r.below(11) {
                0 => {}
                1 => f.kind = Some(self.val(KINDS)),
                2 => f.model = Some(self.val(MODELS)),
                3 => f.name = Some(self.val(NAMES)),
                4 => f.has_error = Some(true),
                5 => f.tag = Some(self.val(TAGS)),
                6 => f.service = Some(self.val(SERVICES)),
                7 => f.environment = Some(self.val(ENVS)),
                8 => (f.kind, f.model) = (Some(self.val(KINDS)), Some(self.val(MODELS))),
                9 => (f.kind, f.name) = (Some(self.val(KINDS)), Some(self.val(NAMES))),
                _ => (f.kind, f.has_error) = (Some(self.val(KINDS)), Some(true)),
            },
            2 => match self.r.below(18) {
                16 | 17 => f.error_text = Some(self.error_query()),
                0 | 1 => f.text = Some(self.query_text()),
                2 => f.from = Some(self.query_time(s)),
                3 => f.to = Some(self.query_time(s)),
                4 | 5 => f.attributes = vec![self.attr_filter(s)],
                6 => f.user_id = Some(self.val(USERS)),
                7 => f.session_id = Some(self.val(SESSIONS)),
                8 => f.has_error = Some(false),
                9 => f.trace_id = Some(self.some_tid()),
                10 => f.root_only = true,
                11 => (f.kind, f.model, f.name) = (Some(self.val(KINDS)), Some(self.val(MODELS)), Some(self.val(NAMES))),
                12 => (f.model, f.name) = (Some(self.val(MODELS)), Some(self.val(NAMES))),
                13 => (f.kind, f.tag) = (Some(self.val(KINDS)), Some(self.val(TAGS))),
                14 => (f.service, f.environment, f.has_error) = (Some(self.val(SERVICES)), Some(self.val(ENVS)), Some(true)),
                _ => (f.kind, f.has_error) = (Some(self.val(KINDS)), Some(false)),
            },
            _ => {
                if self.r.chance(30) {
                    f.text = Some(self.query_text());
                }
                if self.r.chance(12) {
                    f.error_text = Some(self.error_query());
                }
                if self.r.chance(10) {
                    f.trace_id = Some(self.some_tid());
                }
                let o = |g: &mut Gen, pct, vocab: &[&str]| g.r.chance(pct).then(|| g.val(vocab));
                f.kind = o(self, 25, KINDS);
                f.model = o(self, 20, MODELS);
                f.user_id = o(self, 15, USERS);
                f.session_id = o(self, 10, SESSIONS);
                f.name = o(self, 15, NAMES);
                f.service = o(self, 12, SERVICES);
                f.environment = o(self, 12, ENVS);
                f.tag = o(self, 15, TAGS);
                if self.r.chance(20) {
                    f.has_error = Some(self.r.chance(50));
                }
                if self.r.chance(15) {
                    f.from = Some(self.query_time(s));
                }
                if self.r.chance(15) {
                    f.to = Some(self.query_time(s));
                }
                f.root_only = self.r.chance(10);
                if self.r.chance(15) {
                    f.attributes = (0..1 + self.r.below(2)).map(|_| self.attr_filter(s)).collect();
                }
            }
        }
        one_side(&mut f);
        f
    }

    /// A span filter that may be a tree: `and`, `or` (also empty) and `not` filters, up to `depth` levels below it.
    /// `shape` as in `filter`, and 3 = `kind` and `model` only in every node (the saved sums can answer it).
    fn filter_tree(&mut self, s: &State, shape: u64, depth: u32) -> Filter {
        let mut f = match shape {
            3 => Filter { kind: self.r.chance(40).then(|| self.val(KINDS)), model: self.r.chance(40).then(|| self.val(MODELS)), ..Default::default() },
            _ => self.filter(s, shape),
        };
        if depth == 0 || self.r.chance(55) {
            return f;
        }
        // Children of every shape: a branch of facts, a branch that needs a join, and (rarely) one that is not valid.
        let child = |g: &mut Gen| {
            let k = if shape == 3 { 3 } else { g.r.below(3) };
            let mut c = g.filter_tree(s, k, depth - 1);
            // A time range below the top: the saved sums cannot answer it (they split the hours of the top range only).
            if shape == 3 && g.r.chance(20) {
                match g.r.below(3) {
                    0 => c.from = Some(g.query_time(s)),
                    1 => c.to = Some(g.query_time(s)),
                    _ => (c.from, c.to) = (Some(g.query_time(s)), Some(g.query_time(s))),
                }
            }
            c
        };
        if self.r.chance(30) {
            f.and = (0..1 + self.r.below(2)).map(|_| child(self)).collect();
        }
        if self.r.chance(50) {
            f.or = Some((0..*self.r.pick(&[0, 1, 2, 2, 3])).map(|_| child(self)).collect());
        }
        if self.r.chance(40) {
            f.not = Some(Box::new(child(self)));
        }
        f
    }

    fn num_range(&mut self, values: &[u64]) -> NumRange {
        let v = |g: &mut Gen| match g.r.below(4) {
            0 if !values.is_empty() => g.r.pick(values).saturating_add_signed(g.r.range(-1, 1)),
            1 => *g.r.pick(&[0, 1, 2, 3, 100, 5000, 1 << 32, u64::MAX]),
            _ if !values.is_empty() => *g.r.pick(values),
            _ => 0,
        };
        match self.r.below(8) {
            0 => NumRange::default(), // any value: only "the trace has one"
            1 | 2 => NumRange { min: Some(v(self)), max: None },
            3 | 4 => NumRange { min: None, max: Some(v(self)) },
            5 => {
                let x = v(self);
                NumRange { min: Some(x), max: Some(x) }
            }
            _ => NumRange { min: Some(v(self)), max: Some(v(self)) }, // also min above max: no trace
        }
    }

    /// The conditions of one node of a trace filter, without `and`, `or`, `not`. `few`: at most a few (a node of
    /// a tree).
    fn trace_leaf(&mut self, s: &State, few: bool) -> TraceFilter {
        let pct = |p: u64| if few { p / 2 } else { p };
        let o = |g: &mut Gen, p, vocab: &[&str]| g.r.chance(p).then(|| g.val(vocab));
        let mut tf = TraceFilter {
            user_id: o(self, pct(15), USERS),
            session_id: o(self, pct(10), SESSIONS),
            name: o(self, pct(12), NAMES),
            tag: o(self, pct(12), TAGS),
            service: o(self, pct(10), SERVICES),
            environment: o(self, pct(10), ENVS),
            ..Default::default()
        };
        if self.r.chance(pct(10)) {
            tf.trace_id = Some(self.some_tid());
        }
        if self.r.chance(pct(15)) {
            tf.has_error = Some(self.r.chance(50));
        }
        if self.r.chance(pct(15)) {
            tf.from = Some(self.query_time(s));
        }
        if self.r.chance(pct(15)) {
            tf.to = Some(self.query_time(s));
        }
        // Ranges of totals, with ends on and next to the totals of the live traces.
        if self.r.chance(if few { 45 } else { 30 }) {
            let traces: Vec<TraceRef> = s.by_trace().iter().map(|(tid, spans)| summarize(tid, spans)).collect();
            let of = |f: &dyn Fn(&TraceRef) -> Option<u64>| traces.iter().filter_map(f).collect::<Vec<u64>>();
            for _ in 0..1 + self.r.below(2) {
                match self.r.below(8) {
                    0 => tf.span_count = Some(self.num_range(&of(&|t| Some(t.span_count)))),
                    1 => tf.error_count = Some(self.num_range(&of(&|t| Some(t.error_count)))),
                    2 => tf.input_tokens = Some(self.num_range(&of(&|t| Some(t.input_tokens)))),
                    3 => tf.output_tokens = Some(self.num_range(&of(&|t| Some(t.output_tokens)))),
                    4 => tf.total_tokens = Some(self.num_range(&of(&|t| Some(t.input_tokens.saturating_add(t.output_tokens))))),
                    5 => tf.cost_nanos = Some(self.num_range(&of(&|t| Some(t.cost_nanos)))),
                    _ => tf.duration_ms = Some(self.num_range(&of(&|t| t.ended_at.map(|e| (e as i128 - t.started_at as i128) as u64)))),
                }
            }
        }
        if self.r.chance(pct(20)) {
            tf.root = Some(self.root_filter(s));
        }
        if self.r.chance(pct(30)) {
            tf.any_span = (0..1 + self.r.below(2)).map(|_| self.span_cond(s)).collect();
        }
        if self.r.chance(pct(15)) {
            tf.any_score = vec![self.score_filter()];
        }
        tf
    }

    /// A trace filter tree, up to `depth` levels below this node.
    fn trace_filter(&mut self, s: &State, depth: u32) -> TraceFilter {
        let mut tf = self.trace_leaf(s, depth < 3);
        if depth == 0 || self.r.chance(50) {
            return tf;
        }
        if self.r.chance(30) {
            tf.and = (0..1 + self.r.below(2)).map(|_| self.trace_filter(s, depth - 1)).collect();
        }
        if self.r.chance(50) {
            tf.or = Some((0..*self.r.pick(&[0, 1, 2, 2, 3])).map(|_| self.trace_filter(s, depth - 1)).collect());
        }
        if self.r.chance(45) {
            tf.not = Some(Box::new(self.trace_filter(s, depth - 1)));
        }
        tf
    }

    /// A condition on the root span: often only a name (the summary has it), else any span filter or tree.
    fn root_filter(&mut self, s: &State) -> Filter {
        match self.r.below(10) {
            0 => Filter::default(),
            1 | 2 => Filter { name: Some(self.val(NAMES)), ..Default::default() },
            3 => Filter { root_only: true, ..Default::default() },
            _ => {
                let k = self.r.below(3);
                self.filter_tree(s, k, 2)
            }
        }
    }

    /// An `or` of conditions that the summary answers: alone (one answer per branch, also for an `or` in a
    /// branch), or next to another such condition (then both must hold on ONE span: a join).
    fn fact_or(&mut self, s: &State) -> Filter {
        let mut f = if self.r.chance(50) { Filter::default() } else { self.filter(s, 1) };
        f.or = Some((0..1 + self.r.below(3)).map(|_| if self.r.chance(25) { self.fact_or(s) } else { self.filter(s, 1) }).collect());
        f
    }

    /// One `any_span` entry: one of the combinations the summary answers, one that needs a join, random fields, or
    /// a tree of them.
    fn span_cond(&mut self, s: &State) -> Filter {
        if self.r.chance(12) {
            return self.fact_or(s);
        }
        let shape = match self.r.below(100) {
            0..=44 => 1,
            45..=79 => 2,
            _ => 0,
        };
        if self.r.chance(30) {
            self.filter_tree(s, shape, 3)
        } else {
            self.filter(s, shape)
        }
    }

    fn score_filter(&mut self) -> ScoreFilter {
        let mut bounds = SCORE_VALUES.to_vec();
        bounds.extend([-0.0, -0.0, 0.0]);
        ScoreFilter {
            name: self.r.pick(SCORE_NAMES).to_string(),
            min: self.r.chance(30).then(|| *self.r.pick(&bounds)),
            max: self.r.chance(30).then(|| *self.r.pick(&bounds)),
            label: self.r.chance(20).then(|| self.r.pick(&["pass", "fail", ""]).to_string()),
            source: self.r.chance(25).then(|| self.r.pick(&["human", "eval:v2"]).to_string()),
            author_id: self.r.chance(12).then(|| self.r.pick(&["ann", "bob", "nope"]).to_string()),
            eval_id: self.r.chance(12).then(|| self.r.pick(&["run-1", "run-2", "nope"]).to_string()),
            from: self.r.chance(12).then(|| self.r.range(-6, 21)),
            to: self.r.chance(12).then(|| self.r.range(-6, 21)),
        }
    }

    /// A score name and an attribute path of the root span of a trace that has a score with that name: a sum of
    /// those scores by that path has a group with a value. None: no scored trace has a root with attributes.
    fn root_pair(&mut self, s: &State) -> Option<(String, String)> {
        let by = s.by_trace();
        let mut all: Vec<(String, String)> = Vec::new();
        for sc in s.scores.values() {
            let Some(spans) = by.get(sc.trace_id.as_str()) else { continue };
            let root = summarize(&sc.trace_id, spans).root_span_id;
            let mut paths = Vec::new();
            if let Some(a) = spans.iter().find(|x| x.span_id == root).and_then(|x| x.attributes.as_ref()) {
                leaves(a, &mut Vec::new(), &mut paths);
            }
            all.extend(paths.into_iter().map(|(path, _)| (sc.name.clone(), path)));
        }
        (!all.is_empty()).then(|| self.r.pick(&all).clone())
    }

    /// A sum of scores: mostly with rows (a name alone, a wide trace filter), sometimes not valid.
    fn score_aggregate_query(&mut self, s: &State) -> ScoreAggregateQuery {
        const BUCKETS: &[i64] = &[1, 7, 1000, 3_600_000, 86_400_000, i64::MAX];
        let fields = [TraceField::Model, TraceField::UserId, TraceField::SessionId, TraceField::Name, TraceField::Tag, TraceField::Environment, TraceField::Service];
        let mut score = match self.r.below(20) {
            0 => ScoreFilter { name: String::new(), ..Default::default() }, // no name: an error
            1..=5 => self.score_filter(),
            _ => ScoreFilter { name: self.r.pick(SCORE_NAMES).to_string(), ..Default::default() },
        };
        // A root attribute: mostly a path that the root of a scored trace has, with the name of that score. Else a
        // path that some span has, or none has.
        let mut name = None;
        let mut trace_key = |g: &mut Gen| match g.r.below(10) {
            0..=5 => ScoreGroupBy::TraceField(*g.r.pick(&fields)),
            _ => match g.root_pair(s) {
                Some((of, path)) if g.r.chance(80) => {
                    name = Some(of);
                    ScoreGroupBy::RootAttribute(path)
                }
                _ => ScoreGroupBy::RootAttribute(g.attr_filter(s).0),
            },
        };
        let bucket = |g: &mut Gen| ScoreGroupBy::Time { bucket_ms: *g.r.pick(BUCKETS) };
        let (group_by, then_by) = match self.r.below(40) {
            0..=4 => (ScoreGroupBy::All, None),
            5..=11 => (bucket(self), None),
            12..=23 => (trace_key(self), None),
            24..=36 => (bucket(self), Some(trace_key(self))),
            // not valid: a bad bucket, no time bucket in front, or a second key that is not of the trace
            37 => (ScoreGroupBy::Time { bucket_ms: *self.r.pick(&[0, -5]) }, None),
            38 => (if self.r.chance(50) { ScoreGroupBy::All } else { trace_key(self) }, Some(trace_key(self))),
            _ => (ScoreGroupBy::Time { bucket_ms: *self.r.pick(&[1000, 0]) }, Some(if self.r.chance(50) { ScoreGroupBy::All } else { ScoreGroupBy::Time { bucket_ms: 1000 } })),
        };
        if let (Some(name), false) = (name, score.name.is_empty()) {
            score.name = name;
        }
        // The trace side: often one condition that many traces meet.
        let traces = match self.r.below(20) {
            0..=11 => None,
            12 | 13 => Some(TraceFilter { environment: Some(self.r.pick(ENVS).to_string()), ..Default::default() }),
            14 => Some(TraceFilter { root: Some(Filter { attributes: vec![self.attr_filter(s)], ..Default::default() }), ..Default::default() }),
            15 => Some(TraceFilter { not: Some(Box::new(self.trace_leaf(s, true))), ..Default::default() }),
            16 | 17 => Some(self.trace_leaf(s, true)),
            _ => Some(self.trace_filter(s, 2)),
        };
        const PS: &[f64] = &[0.0, 0.1, 25.0, 33.3333, 50.0, 90.0, 99.9, 100.0, -1.0, 100.5, 12.34567];
        let percentiles = if self.r.chance(50) { vec![] } else { (0..self.r.range(1, 3)).map(|_| *self.r.pick(PS)).collect() };
        let sort = self.r.chance(50).then(|| ScoreSort {
            by: if self.r.chance(50) { ScoreSortBy::Count } else { ScoreSortBy::Avg },
            order: if self.r.chance(50) { Order::Desc } else { Order::Asc },
        });
        let limit = self.r.chance(40).then(|| *self.r.pick(&[0, 1, 2, 3, 1000]));
        ScoreAggregateQuery { score, traces, group_by, then_by, percentiles, sort, limit }
    }

    fn trace_query(&mut self, s: &State) -> TraceQuery {
        let filter = self.trace_filter(s, 3);
        let root = if self.r.chance(15) { Some(self.root_filter(s)) } else { None };
        let any_span = (0..self.r.below(4)).map(|_| self.span_cond(s)).collect();
        let any_score = (0..if self.r.chance(30) { 1 + self.r.below(2) } else { 0 }).map(|_| self.score_filter()).collect();
        TraceQuery { filter, root, any_span, any_score, sort: self.sort(), limit: self.limit(), ..Default::default() }
    }

    /// A tree on `kind` and `model`, often with a time range at the top: the saved sums answer it (whole hours from
    /// the rows, the rest from the spans), but not when a filter below the top has a time range (`filter_tree`).
    fn sums_tree(&mut self, s: &State) -> Filter {
        let mut f = self.filter_tree(s, 3, 3);
        if self.r.chance(60) {
            f.from = self.r.chance(70).then(|| self.query_time(s));
            f.to = self.r.chance(70).then(|| self.query_time(s));
        }
        f
    }

    /// A span filter for search, count and sums: plain, a tree, or a tree that the saved sums can answer.
    fn span_filter(&mut self, s: &State) -> Filter {
        match self.r.below(10) {
            0..=3 => {
                let k = self.r.below(3);
                self.filter(s, k)
            }
            4 | 5 => self.sums_tree(s),
            _ => {
                let k = self.r.below(3);
                self.filter_tree(s, k, 3)
            }
        }
    }

    fn sort(&mut self) -> Sort {
        if self.r.chance(50) {
            Sort::Newest
        } else {
            Sort::Oldest
        }
    }

    fn limit(&mut self) -> usize {
        *self.r.pick(&[0, 1, 2, 3, 5, 10, 1000, usize::MAX])
    }

    fn preview_chars(&mut self) -> Option<usize> {
        // Also at the length that a summary keeps (no stored span is read up to it), and next to it.
        *self.r.pick(&[None, Some(0), Some(1), Some(3), Some(1000), Some(KEPT_PREVIEW_CHARS - 1), Some(KEPT_PREVIEW_CHARS), Some(KEPT_PREVIEW_CHARS + 1)])
    }

    fn session_query(&mut self, s: &State) -> SessionQuery {
        let filter = SessionFilter {
            user_id: self.r.chance(30).then(|| if self.r.chance(10) { "nope".to_string() } else { self.r.pick(USERS).to_string() }),
            from: self.r.chance(30).then(|| self.query_time(s)),
            to: self.r.chance(30).then(|| self.query_time(s)),
        };
        SessionQuery { filter, sort: self.sort(), limit: self.limit(), cursor: None }
    }

    fn queries(&mut self, s: &State, n: usize) -> Vec<Q> {
        (0..n)
            .map(|_| match self.r.below(16) {
                13..=15 => Q::ScoreAgg(self.score_aggregate_query(s)),
                12 => Q::Sessions(self.session_query(s)),
                0 => Q::Count(self.span_filter(s)),
                1 | 2 => Q::Search(self.span_filter(s), self.sort(), self.limit()),
                3..=7 => Q::Find(self.trace_query(s)),
                10 => {
                    let filter = self.span_filter(s);
                    let (sort, limit, preview_chars) = (self.sort(), 1 + self.r.below(4) as usize, self.preview_chars());
                    Q::SearchPages(SearchQuery { filter, sort, limit, cursor: None, preview_chars })
                }
                11 => {
                    let tq = self.trace_query(s);
                    Q::FindPages(TraceQuery { limit: 1 + self.r.below(4) as usize, preview_chars: self.preview_chars(), ..tq })
                }
                _ => Q::Agg(self.aggregate_query(s)),
            })
            .collect()
    }

    /// A key that is not time: a field (also the tags) or an attribute path.
    fn group_key(&mut self, s: &State) -> GroupBy {
        match self.r.below(10) {
            0..=3 => GroupBy::Field(*self.r.pick(&[
                StrField::TraceId,
                StrField::Kind,
                StrField::Model,
                StrField::UserId,
                StrField::SessionId,
                StrField::Name,
            ])),
            4..=6 => GroupBy::Field(StrField::Tag),
            // a path that some span has (mostly), with any value: the value is not used
            _ => GroupBy::Attribute(self.attr_filter(s).0),
        }
    }

    fn aggregate_query(&mut self, s: &State) -> AggregateQuery {
        const BUCKETS: &[i64] = &[1, 7, 100, 1000, 3_600_000, 7_200_000, 86_400_000, i64::MAX];
        let mut g = match self.r.below(10) {
            0 => GroupBy::All,
            1 => GroupBy::Time { bucket_ms: *self.r.pick(&[1, 7, 100, 1000, 3_600_000, 7_200_000, 86_400_000, 0, -5, i64::MAX]) },
            2 => GroupBy::Time { bucket_ms: *self.r.pick(&[3, 1000]) },
            _ => self.group_key(s),
        };
        // Two keys, about half of the queries: time buckets and a field, a tag or an attribute.
        let mut then_by = None;
        match self.r.below(20) {
            0..=8 => {
                g = GroupBy::Time { bucket_ms: *self.r.pick(BUCKETS) };
                then_by = Some(self.group_key(s));
            }
            // not valid: no time bucket in front, a bad bucket, or a second key that is not a field
            9 => then_by = Some(self.group_key(s)),
            10 => {
                g = GroupBy::Time { bucket_ms: *self.r.pick(&[1000, 0, -5]) };
                then_by = Some(self.r.pick(&[GroupBy::All, GroupBy::Time { bucket_ms: 1000 }, GroupBy::Field(StrField::Kind)]).clone());
            }
            _ => {}
        }
        let all = [Metric::InputTokens, Metric::OutputTokens, Metric::TotalTokens, Metric::CostNanos, Metric::DurationMs, Metric::ErrorCount];
        // Half of the sums are of the usage fields.
        let metrics: Vec<Metric> = (0..self.r.below(6)).map(|_| if self.r.chance(50) { *self.r.pick(USAGE) } else { *self.r.pick(&all) }).collect();
        // Invalid p too: below 0, above 100, 5 decimals.
        const PS: &[f64] = &[0.0, 0.1, 1.0, 12.5, 25.0, 33.3333, 50.0, 90.0, 95.0, 99.0, 99.9, 99.99, 100.0, -1.0, 100.5, 12.34567, 1e-5];
        // Of the duration (said or not), the cost, the tokens, the usage fields (the time to first token most);
        // rarely of the error count: an error.
        let of = |g: &mut Gen| match g.r.below(60) {
            40..=47 => Some(Metric::TimeToFirstTokenMs),
            48..=59 => Some(*g.r.pick(USAGE)),
            0..=9 => None,
            10..=13 => Some(Metric::DurationMs),
            14..=23 => Some(Metric::CostNanos),
            24..=31 => Some(Metric::TotalTokens),
            32..=35 => Some(Metric::InputTokens),
            36..=38 => Some(Metric::OutputTokens),
            _ => Some(Metric::ErrorCount),
        };
        let percentiles: Vec<Percentile> = match self.r.below(3) {
            0 => vec![],
            _ => (0..self.r.range(1, 3)).map(|_| Percentile { p: *self.r.pick(PS), approx: self.r.chance(50), of: of(self) }).collect(),
        };
        let sort = match self.r.below(5) {
            0 | 1 => None,
            k => Some(GroupSort {
                // sometimes one past the end: an error
                by: match k {
                    2 => GroupSortBy::Count,
                    3 => GroupSortBy::Sum(self.r.below(metrics.len() as u64 + 1) as usize),
                    _ => GroupSortBy::Percentile(self.r.below(percentiles.len() as u64 + 1) as usize),
                },
                order: if self.r.chance(50) { Order::Desc } else { Order::Asc },
            }),
        };
        let limit = self.r.chance(50).then(|| *self.r.pick(&[0, 1, 2, 3, 1000]));
        // Often no filter or a wide one: a query with no rows shows no fault in the groups.
        let filter = match self.r.below(10) {
            0 | 1 => Filter::default(),
            2 => Filter { not: Some(Box::new(self.span_filter(s))), ..Default::default() },
            3 => Filter { or: Some(vec![self.span_filter(s), Filter { has_error: Some(self.r.chance(50)), ..Default::default() }]), ..Default::default() },
            _ => self.span_filter(s),
        };
        let mut q = AggregateQuery { filter, group_by: g, then_by, metrics, percentiles, sort, limit };
        // Two keys: often the series in the order of a percentile, cut.
        if q.then_by.is_some() && !q.percentiles.is_empty() && self.r.chance(40) {
            // A percentile of the cost or of the tokens when the query has one, or else any: that shape must be made
            // often (`SHAPES`: at least 1% of the aggregates of `model_small`). It was 30 of 1,545 before ANU-71; the
            // new texts moved the random numbers, and it was 18 to 20 of about 1,590. The draw stays, so every
            // random number after it is the same as before this line changed.
            let drawn = self.r.below(q.percentiles.len() as u64) as usize;
            let of_cost_or_tokens = |p: &Percentile| matches!(p.of, Some(Metric::CostNanos | Metric::TotalTokens | Metric::InputTokens | Metric::OutputTokens));
            let by = GroupSortBy::Percentile(q.percentiles.iter().position(of_cost_or_tokens).unwrap_or(drawn));
            q.sort = Some(GroupSort { by, order: if self.r.chance(50) { Order::Desc } else { Order::Asc } });
            q.limit = Some(*self.r.pick(&[1, 2, 3]));
        }
        // Often a query for the saved sums: a tree on kind and model, no percentiles, groups that the rows have
        // (also buckets of whole hours with kind or model as the second key).
        if self.r.chance(35) {
            q.filter = self.sums_tree(s);
            q.percentiles.clear();
            q.sort = q.sort.filter(|x| !matches!(x.by, GroupSortBy::Percentile(_)));
            let hours = GroupBy::Time { bucket_ms: *self.r.pick(&[3_600_000, 7_200_000, 86_400_000]) };
            (q.group_by, q.then_by) = match self.r.below(7) {
                0 => (GroupBy::All, None),
                1 => (GroupBy::Field(StrField::Kind), None),
                2 => (GroupBy::Field(StrField::Model), None),
                3 => (hours, None),
                4 | 5 => (hours, Some(GroupBy::Field(*self.r.pick(&[StrField::Kind, StrField::Model])))),
                // the rows cannot answer this second key: the spans must
                _ => (hours, Some(GroupBy::Field(StrField::Tag))),
            };
        }
        q
    }
}

// ---------------------------------------------------------------- comparison

#[derive(Debug)]
enum Q {
    Count(Filter),
    Search(Filter, Sort, usize),
    Find(TraceQuery),
    Agg(AggregateQuery),
    /// Every page, each from the cursor of the page before; `limit` is the page size.
    SearchPages(SearchQuery),
    FindPages(TraceQuery),
    Sessions(SessionQuery),
    ScoreAgg(ScoreAggregateQuery),
}

impl Q {
    fn json(&self) -> Value {
        match self {
            Q::Count(f) | Q::Search(f, ..) => serde_json::to_value(f),
            Q::Find(q) | Q::FindPages(q) => serde_json::to_value(q),
            Q::Agg(q) => serde_json::to_value(q),
            Q::SearchPages(q) => serde_json::to_value(q),
            Q::Sessions(q) => serde_json::to_value(q),
            Q::ScoreAgg(q) => serde_json::to_value(q),
        }
        .unwrap()
    }
}

/// Does a query or a filter, as JSON, ask a condition on the input and the output of a span (`Filter::text`)? A
/// condition on the error text (`errorText`) is no such one: the error of a packed span stays in the index.
fn asks_text(v: &Value) -> bool {
    match v {
        Value::Object(m) => m.iter().any(|(k, v)| (["text", "inputText", "outputText"].contains(&k.as_str()) && !v.is_null()) || asks_text(v)),
        Value::Array(a) => a.iter().any(asks_text),
        _ => false,
    }
}

/// Packs published by the cases of `model_packs`, jobs cancelled, jobs with nothing to pack, packed documents seen.
static PACKS_MADE: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
/// Gate 8: packs made again by a round of the test, packs with no live row that it let go, rows emptied, purges of a
/// store with packs, packs that those purges made again.
static PACKS_AGAIN: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];
/// Queries with a text condition that a store with packs was asked, and deletes by such a filter.
static PACKS_TEXT: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// One pack job of the store of a case with packs (`Cfg::packs`), or none: a random cutoff and a random size of a
/// pack, no quiet time. A job never fails. Then rule I4.
fn pack_some(ctx: &str, st: &Store, r: &mut Rng) {
    use magpiedb::internals::pack::write::{Shape, SHAPE};
    if r.chance(60) {
        let shape = Shape { frame: 2 << 10, cut: 6 << 10, page: 1 << 10, level: 3, ..SHAPE };
        // The cutoff: none, or a time between the base times of the generator (`BASE_TIMES`).
        let cutoff = if r.chance(50) { i64::MAX } else { [0, 1000, 3_600_000, 3_600_021, 1_700_000_000_010][r.below(5) as usize] };
        let close_at = [1, 3_000, u64::MAX][r.below(3) as usize];
        let plan = testing::PackPlan { quiet: Duration::ZERO, min_new: 0, close_at, shape, ..testing::PackPlan::before(cutoff) };
        match testing::pack_now(st, &plan, None).unwrap_or_else(|e| panic!("{ctx}: {e}")) {
            testing::PackOutcome::Done(_) => PACKS_MADE[0].fetch_add(1, Ordering::Relaxed),
            testing::PackOutcome::Cancelled(_) => PACKS_MADE[1].fetch_add(1, Ordering::Relaxed),
            testing::PackOutcome::Nothing(..) => PACKS_MADE[2].fetch_add(1, Ordering::Relaxed),
            testing::PackOutcome::Failed(why) => panic!("{ctx}: A PACK JOB FAILED: {why}"),
        };
    }
    // Gate 8: a round of the packs that are made again, by the rule of the background or for every dead row (as a
    // purge). No answer changes by it: the checks after it say so. After "every dead row" no pack holds a dead row.
    if r.chance(35) {
        let shape = Shape { frame: 2 << 10, cut: 6 << 10, page: 1 << 10, level: 3, ..SHAPE };
        let which = if r.chance(50) { testing::PackWhich::Rule } else { testing::PackWhich::EveryDead };
        let done = testing::pack_again(st, which, Some(shape)).unwrap_or_else(|e| panic!("{ctx}: A PACK WAS NOT MADE AGAIN: {e}"));
        for (n, v) in PACKS_AGAIN.iter().zip([done.again.len(), done.let_go.len(), done.rows_emptied as usize]) {
            n.fetch_add(v, Ordering::Relaxed);
        }
        if which == testing::PackWhich::EveryDead {
            let status = testing::pack_status(st).unwrap_or_else(|e| panic!("{ctx}: {e}"));
            assert_eq!(status.rows_dead, 0, "{ctx}: A PACK HOLDS A DEAD ROW AFTER EVERY PACK WITH ONE WAS MADE AGAIN: {status:?}");
        }
    }
    let rule = testing::pack_rule(st).unwrap_or_else(|e| panic!("{ctx}: RULE I4 OF THE PACKS DOES NOT HOLD: {e}"));
    PACKS_MADE[3].fetch_add(rule.packed as usize, Ordering::Relaxed);
}

fn diff(what: &str, got: &dyn std::fmt::Debug, want: &dyn std::fmt::Debug) -> Result<(), String> {
    Err(format!("{what}\n  store: {got:?}\n  model: {want:?}"))
}

/// `find_trace_ids` gives the count, the cursor and the ids of `find_traces` (its answer is `full`), or its error.
fn check_ids(st: &Store, tq: &TraceQuery, full: &Result<TraceList, Error>) -> Result<(), String> {
    let got = st.find_trace_ids(tq).map(|l| (l.count, l.next_cursor, l.trace_ids)).map_err(|e| e.to_string());
    let want = full.as_ref().map(|l| (l.count, l.next_cursor.clone(), l.traces.iter().map(|t| t.trace_id.clone()).collect::<Vec<_>>())).map_err(|e| e.to_string());
    if got != want {
        return diff("find_trace_ids", &got, &want);
    }
    Ok(())
}

fn check_find(st: &Store, m: &State, tq: &TraceQuery) -> Result<(), String> {
    let got = st.find_traces(tq);
    check_ids(st, tq, &got)?;
    let Some(want) = m.find_traces(tq) else {
        return if got.is_err() { Ok(()) } else { diff("find_traces should fail", &got, &"Err") };
    };
    let got = got.map_err(|e| format!("find_traces failed: {e}"))?;
    if got.count != want.count {
        return diff("find_traces count", &got.count, &want.count);
    }
    if got.next_cursor.is_some() != (tq.limit > 0 && want.count > tq.limit as u64) {
        return diff("find_traces next_cursor", &got.next_cursor, &format!("a cursor iff count {} > limit {}", want.count, tq.limit));
    }
    if got.traces != want.traces {
        let i = got.traces.iter().zip(&want.traces).position(|(a, b)| a != b);
        return diff(
            &format!("find_traces traces (len {} vs {}, first diff at {i:?})", got.traces.len(), want.traces.len()),
            &i.map_or(&got.traces as &dyn std::fmt::Debug, |i| &got.traces[i]),
            &i.map_or(&want.traces as &dyn std::fmt::Debug, |i| &want.traces[i]),
        );
    }
    Ok(())
}

fn check(st: &Store, m: &State, q: &Q) -> Result<(), String> {
    match q {
        Q::Count(f) => {
            let got = st.count(f).ok();
            let want = m.search(f, Sort::Newest).map(|v| v.len() as u64);
            if got != want {
                return diff("count", &got, &want);
            }
            count_error_text(f, want.unwrap_or(0) as usize);
        }
        Q::Search(f, sort, limit) => {
            let got = st.search(f, *sort, *limit);
            let Some(all) = m.search(f, *sort) else {
                return if got.is_err() { Ok(()) } else { diff("search should fail", &got, &"Err") };
            };
            let got = got.map_err(|e| format!("search failed: {e}"))?;
            count_error_text(f, all.len());
            // Ties: span id, then trace id. Rows with equal keys are copies of one span, so the rows are exact.
            let want: Vec<SpanRef> = all.iter().take(*limit).map(|s| span_ref(s, None)).collect();
            if got != want {
                return diff("search", &got, &want);
            }
        }
        Q::Find(tq) => check_find(st, m, tq)?,
        Q::Agg(q) => check_agg(st, m, q)?,
        Q::SearchPages(q) => {
            let Some(all) = m.search(&q.filter, q.sort) else {
                let got = st.search_query(q);
                return if got.is_err() { Ok(()) } else { diff("search should fail", &got, &"Err") };
            };
            let want: Vec<SpanRef> = all.iter().map(|s| span_ref(s, q.preview_chars)).collect();
            let mut got: Vec<SpanRef> = Vec::new();
            let mut q = q.clone();
            for page in 1.. {
                let p = st.search_query(&q).map_err(|e| format!("search page {page} failed: {e}"))?;
                // A page with a cursor is full; the last page has none (no empty page after it).
                if p.spans.len() != q.limit && p.next_cursor.is_some() || p.spans.is_empty() && page > 1 {
                    return diff(&format!("search page {page} of {}", q.limit), &p, &"a full page, or the last");
                }
                got.extend(p.spans);
                match p.next_cursor {
                    Some(c) if page <= want.len() => q.cursor = Some(c),
                    Some(_) => return diff("search pages do not end", &got.len(), &want.len()),
                    None => break,
                }
            }
            if got != want {
                return diff("search pages", &got, &want);
            }
        }
        Q::FindPages(tq) => {
            let Some(want) = m.find_traces(&TraceQuery { limit: usize::MAX, ..tq.clone() }) else {
                let got = st.find_traces(tq);
                return if got.is_err() { Ok(()) } else { diff("find_traces should fail", &got, &"Err") };
            };
            let mut got: Vec<TraceRef> = Vec::new();
            let mut tq = tq.clone();
            for page in 1.. {
                let p = st.find_traces(&tq);
                check_ids(st, &tq, &p)?;
                let p = p.map_err(|e| format!("find_traces page {page} failed: {e}"))?;
                if p.count != want.count || p.traces.len() != tq.limit && p.next_cursor.is_some() || p.traces.is_empty() && page > 1 {
                    return diff(&format!("find_traces page {page} of {} (count {})", tq.limit, want.count), &p, &"a full page, or the last");
                }
                got.extend(p.traces);
                match p.next_cursor {
                    Some(c) if page <= want.traces.len() => tq.cursor = Some(c),
                    Some(_) => return diff("find_traces pages do not end", &got.len(), &want.traces.len()),
                    None => break,
                }
            }
            if got != want.traces {
                return diff("find_traces pages", &got, &want.traces);
            }
        }
        Q::Sessions(q) => check_sessions(st, m, q)?,
        Q::ScoreAgg(q) => check_score_agg(st, m, q, true)?,
    }
    Ok(())
}

/// The sum of scores of the store against the reference: every row, exactly, in the documented order. `count`: the
/// query is one of the generator's (`SCORE_SHAPES`).
fn check_score_agg(st: &Store, m: &State, q: &ScoreAggregateQuery, count: bool) -> Result<(), String> {
    let got = st.aggregate_scores(q);
    let Some(want) = m.aggregate_scores(q) else {
        return if got.is_err() { Ok(()) } else { diff("aggregate_scores should fail", &got, &"Err") };
    };
    let got = got.map_err(|e| format!("aggregate_scores failed: {e}"))?;
    if count {
        count_score_shape(q, &want, m);
    }
    if got != want {
        let i = got.iter().zip(&want).position(|(a, b)| a != b);
        return diff(
            &format!("aggregate_scores (rows {} vs {}, first diff at {i:?})", got.len(), want.len()),
            &i.map_or(&got as &dyn std::fmt::Debug, |i| &got[i]),
            &i.map_or(&want as &dyn std::fmt::Debug, |i| &want[i]),
        );
    }
    Ok(())
}

/// How often the checked sums of scores had each shape (valid queries of the generator), and how often the answer
/// had rows: `(name, queries, queries with rows)`. From "an answer with" on: what the answer held, so both numbers
/// are the answers that held it.
static SCORE_SHAPES: [(&str, AtomicUsize, AtomicUsize); 16] = [
    ("sums of scores", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("one key: time buckets", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("one key: a trace field", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("one key: a root attribute", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("two keys", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("two keys, sort and limit", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("a trace filter", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("percentiles", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("sort by the average", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("a score filter beyond the name", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("an answer with a value of a trace field", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("an answer with a value of a root attribute", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("an answer with a score that has no trace (the key is null)", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("an answer with counts per label", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("an answer with a group of categories only (no average)", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("an answer with a trace in two groups (two models, two tags)", AtomicUsize::new(0), AtomicUsize::new(0)),
];

fn count_score_shape(q: &ScoreAggregateQuery, want: &[ScoreRow], m: &State) {
    if !COUNTING.get() {
        return;
    }
    let key = q.then_by.as_ref().unwrap_or(&q.group_by);
    let (field, attr) = (matches!(key, ScoreGroupBy::TraceField(_)), matches!(key, ScoreGroupBy::RootAttribute(_)));
    let two = q.then_by.is_some();
    let rows = !want.is_empty();
    let name_only = serde_json::to_value(&q.score).unwrap() == serde_json::to_value(ScoreFilter { name: q.score.name.clone(), ..Default::default() }).unwrap();
    // the key that comes from the trace, in each row
    let of_trace = |r: &ScoreRow| if two { r.key2.clone() } else { Some(r.key.clone()) };
    let value = want.iter().any(|r| of_trace(r).is_some_and(|k| k != GroupKey::Missing));
    // More scores in the groups than scores that match: a trace was in two groups (seen in a query with no limit).
    let all: u64 = want.iter().map(|r| r.count).sum();
    let one = ScoreAggregateQuery { group_by: ScoreGroupBy::All, then_by: None, sort: None, limit: None, percentiles: vec![], ..q.clone() };
    let twice = (field || attr) && q.limit.is_none() && m.aggregate_scores(&one).is_some_and(|r| r.iter().map(|r| r.count).sum::<u64>() < all);
    let is = [
        (true, rows),
        (!two && matches!(q.group_by, ScoreGroupBy::Time { .. }), rows),
        (!two && field, rows),
        (!two && attr, rows),
        (two, rows),
        (two && q.sort.is_some() && q.limit.is_some(), rows),
        (q.traces.is_some(), rows),
        (!q.percentiles.is_empty(), rows),
        (matches!(q.sort, Some(ScoreSort { by: ScoreSortBy::Avg, .. })), rows),
        (!name_only, rows),
        (field && value, true),
        (attr && value, true),
        ((field || attr) && want.iter().any(|r| of_trace(r) == Some(GroupKey::Missing)), true),
        (want.iter().any(|r| !r.labels.is_empty()), true),
        (want.iter().any(|r| r.avg.is_none()), true),
        (twice, true),
    ];
    for ((_, n, with_rows), (yes, rows)) in SCORE_SHAPES.iter().zip(is) {
        if yes {
            n.fetch_add(1, Ordering::Relaxed);
            with_rows.fetch_add(usize::from(rows), Ordering::Relaxed);
        }
    }
}


/// Every page of `q`, each from the cursor of the page before (`q.limit` is the page size; 0: only the count).
fn check_sessions(st: &Store, m: &State, q: &SessionQuery) -> Result<(), String> {
    let want = m.find_sessions(q);
    let mut got: Vec<SessionRef> = Vec::new();
    let mut q = q.clone();
    for page in 1.. {
        let p = st.find_sessions(&q).map_err(|e| format!("find_sessions page {page} failed: {e}"))?;
        // A page with a cursor is full; the last page has none (no empty page after it).
        if p.count != want.count || p.sessions.len() != q.limit && p.next_cursor.is_some() || p.sessions.is_empty() && page > 1 {
            return diff(&format!("find_sessions page {page} of {} (count {})", q.limit, want.count), &p, &"a full page, or the last");
        }
        got.extend(p.sessions);
        match p.next_cursor {
            Some(c) if page <= want.sessions.len() => q.cursor = Some(c),
            Some(_) => return diff("find_sessions pages do not end", &got.len(), &want.sessions.len()),
            None => break,
        }
    }
    if q.limit > 0 && got != want.sessions {
        let i = got.iter().zip(&want.sessions).position(|(a, b)| a != b);
        return diff(
            &format!("find_sessions pages of {} (len {} vs {}, first diff at {i:?})", q.limit, got.len(), want.sessions.len()),
            &i.map_or(&got as &dyn std::fmt::Debug, |i| &got[i]),
            &i.map_or(&want.sessions as &dyn std::fmt::Debug, |i| &want.sessions[i]),
        );
    }
    Ok(())
}

/// Every session row equals the one computed from the live traces, and each session's trace list too.
fn check_all_sessions(st: &Store, m: &State) -> Result<(), String> {
    let want = m.sessions();
    for (id, w) in &want {
        match st.get_session(id) {
            Ok(Some(g)) if g == *w => {}
            got => return diff(&format!("get_session({id:?})"), &got, w),
        }
    }
    for id in ["nope", ""] {
        match st.get_session(id) {
            Ok(None) => {}
            got => return diff(&format!("get_session({id:?})"), &got, &"None"),
        }
    }
    check_sessions(st, m, &SessionQuery { sort: Sort::Oldest, limit: usize::MAX, ..Default::default() })?;
    check_sessions(st, m, &SessionQuery { sort: Sort::Newest, limit: 2, ..Default::default() })
}

/// Same keys, counts, sums and exact percentiles; approximate percentiles at most 1% off (`want` holds the exact).
fn rows_match(got: &[GroupRow], want: &[GroupRow], ps: &[Percentile]) -> bool {
    got.len() == want.len()
        && got.iter().zip(want).all(|(g, w)| {
            (&g.key, &g.key2, g.count, &g.sums) == (&w.key, &w.key2, w.count, &w.sums)
                && g.percentiles.len() == ps.len()
                && g.percentiles.iter().zip(&w.percentiles).zip(ps).all(|((g, w), p)| match (g, w) {
                    // the sketch knows the smallest and the largest value exactly
                    (Some(g), Some(w)) if p.approx && p.p != 0.0 && p.p != 100.0 => g.abs_diff(*w) as u128 * 100 <= *w as u128,
                    _ => g == w,
                })
        })
}

/// The documented order of rows with two keys: the rows of the series in `series`, by bucket and then by the place
/// of their series. `rows` come in by (key, key2).
fn series_rows(rows: Vec<GroupRow>, series: &[GroupKey]) -> Vec<GroupRow> {
    let place = |r: &GroupRow| series.iter().position(|k| Some(k) == r.key2.as_ref());
    let mut rows: Vec<GroupRow> = rows.into_iter().filter(|r| place(r).is_some()).collect();
    rows.sort_by(|a, b| a.key.cmp(&b.key).then(place(a).cmp(&place(b))));
    rows
}

fn check_agg(st: &Store, m: &State, q: &AggregateQuery) -> Result<(), String> {
    if let Some(rows) = agg_rows(st, m, q)? {
        let usage = q.metrics.iter().chain(q.percentiles.iter().filter_map(|p| p.of.as_ref())).any(|m| USAGE.contains(m));
        let got = if usage { st.aggregate_query(q).map_err(|e| format!("aggregate failed: {e}"))? } else { vec![] };
        count_shape(q, rows, &got);
    }
    Ok(())
}

/// Checks the answer of the store against the reference. The number of rows of the answer; None: the query is not
/// valid, and the store refused it.
fn agg_rows(st: &Store, m: &State, q: &AggregateQuery) -> Result<Option<usize>, String> {
    let got = st.aggregate_query(q);
    let Some(want) = m.aggregate(q) else {
        return if got.is_err() { Ok(None) } else { diff("aggregate should fail", &got, &"Err").map(|_| None) };
    };
    let got = got.map_err(|e| format!("aggregate failed: {e}"))?;
    let n = Some(got.len());
    if q.percentiles.iter().all(|p| !p.approx) {
        let want = match &q.then_by {
            None => sort_rows(want, q.sort, q.limit),
            Some(_) => series_rows(want, &m.series(q)),
        };
        return if got == want { Ok(n) } else { diff("aggregate", &got, &want).map(|_| n) };
    }
    // The order can depend on the estimates. Every row (no limit, back in key order) must match the reference, and
    // the documented order of those estimates, cut at `limit`, must be what the store returned.
    let mut all = st.aggregate_query(&AggregateQuery { limit: None, ..q.clone() }).map_err(|e| format!("aggregate failed: {e}"))?;
    all.sort_by(|a, b| (&a.key, &a.key2).cmp(&(&b.key, &b.key2)));
    if !rows_match(&all, &want, &q.percentiles) {
        return diff("aggregate rows (approximate percentiles)", &all, &want).map(|_| n);
    }
    let want = match (&q.then_by, q.sort) {
        (None, _) => sort_rows(all, q.sort, q.limit),
        // The series are ranked by an estimate over all their buckets, which no row holds. The store gives it in
        // the same query with that one key (checked here as a query of its own): a sketch does not depend on how
        // its values were split into buckets.
        (Some(then), Some(GroupSort { by: GroupSortBy::Percentile(i), order })) if q.percentiles[i].approx => {
            let one = AggregateQuery {
                group_by: then.clone(),
                then_by: None,
                metrics: vec![], // the sum of a whole series may not fit a row
                percentiles: vec![q.percentiles[i]],
                sort: Some(GroupSort { by: GroupSortBy::Percentile(0), order }),
                ..q.clone()
            };
            agg_rows(st, m, &one).map_err(|e| format!("the series of the query: {one:?}\n{e}"))?;
            let series: Vec<GroupKey> = st.aggregate_query(&one).map_err(|e| format!("aggregate failed: {e}"))?.into_iter().map(|r| r.key).collect();
            series_rows(all, &series)
        }
        (Some(_), _) => series_rows(all, &m.series(q)),
    };
    if got != want {
        return diff("aggregate order or limit", &got, &want).map(|_| n);
    }
    Ok(n)
}

/// How often the checked aggregates had each new shape (queries of the generator that are valid), and how often the
/// answer had rows: `(name, queries, queries with rows)`.
static SHAPES: [(&str, AtomicUsize, AtomicUsize); 14] = [
    ("aggregates", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("two keys", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("two keys, sort and limit", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("two keys that the saved sums can answer", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("by tag", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("by attribute", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("by tag or attribute, in a filter tree", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("percentile of cost", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("percentile of tokens", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("two keys, sort by a percentile of cost or tokens", AtomicUsize::new(0), AtomicUsize::new(0)),
    // For these four, "with rows" is: a row has such a sum above 0, or such a percentile with a value.
    ("sum of a usage field", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("sum of a usage field from the saved sums", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("percentile of time to first token", AtomicUsize::new(0), AtomicUsize::new(0)),
    ("percentile of another usage field", AtomicUsize::new(0), AtomicUsize::new(0)),
];

thread_local! {
    /// Off while a query is checked a second time, with the scan search (`check_scan`): the counts of the shapes
    /// that the generator made count each query once.
    static COUNTING: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// The text conditions that were checked two times, with today's search and with the scan search (ANU-72 build
/// step 3, gate 2), by mode: [asked, of them with a scan that read a stored span (the store had a cut text where
/// the query looked)]. A condition on the error text is one mode: the error text is never cut, so its scan reads
/// nothing by itself. `model_cut` fails when a mode is under its floor.
/// Gate 4c (T1 six ways): text queries that the direct path answered on Direct and were asked again from the key and
/// from the word.
static STARTS: AtomicUsize = AtomicUsize::new(0);
static SCANS: [[AtomicUsize; 2]; 16] = [const { [const { AtomicUsize::new(0) }; 2] }; 16];
const SCAN_NAMES: [&str; 16] = [
    "words",
    "phrase",
    "contains, one piece",
    "contains, several pieces",
    "prefix, one piece",
    "prefix, several pieces",
    "errorText",
    "over a cut: phrase",
    "over a cut: words",
    "over a cut: contains",
    "over a cut: prefix",
    "one word of a cut text: prefix",
    "one word of a cut text: contains",
    "over a cut: a phrase of 10 positions or more",
    "over two cuts: a phrase",
    "over a cut: a phrase of 9 positions",
];

/// The mode (`SCAN_NAMES`) of every text condition of a query, wherever it is: read from the JSON of the query,
/// so that no place of a filter tree, of a trace query or of a sum can be left out.
fn text_modes(q: &Q) -> Vec<usize> {
    fn walk(v: &Value, out: &mut Vec<usize>) {
        match v {
            Value::Object(m) => {
                for (key, v) in m {
                    match (key.as_str(), v.as_object().and_then(|t| t.iter().next())) {
                        ("errorText", Some(_)) => out.push(6),
                        ("text", Some((mode, Value::String(raw)))) => {
                            let several = tokens(raw).iter().map(|t| t.0).collect::<BTreeSet<_>>().len() > 1;
                            out.push(match mode.as_str() {
                                "words" => 0,
                                "phrase" => 1,
                                "contains" => 2 + several as usize,
                                _ => 4 + several as usize,
                            });
                        }
                        _ => walk(v, out),
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let json = match q {
        Q::Count(f) | Q::Search(f, ..) => serde_json::to_value(f),
        Q::Find(q) | Q::FindPages(q) => serde_json::to_value(q),
        Q::Agg(q) => serde_json::to_value(q),
        Q::SearchPages(q) => serde_json::to_value(q),
        Q::Sessions(q) => serde_json::to_value(q),
        Q::ScoreAgg(q) => serde_json::to_value(q),
    };
    let mut out = Vec::new();
    walk(&json.unwrap(), &mut out);
    out
}

/// A query with a text condition, checked again with the scan search on (`testing::SCAN_SEARCH`): every span with
/// a cut text is then answered by a scan of its whole text, and the answer must again be the reference's. Today's
/// search gave that answer just before (`check`), so one answer that differs is a difference between the two.
fn check_scan(st: &Store, m: &State, q: &Q) -> Result<(), String> {
    let modes = text_modes(q);
    if modes.is_empty() {
        return Ok(());
    }
    let (was, before) = (testing::scan_search(st, true), testing::scan_read(st)[0]);
    COUNTING.set(false);
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(st, m, q)));
    COUNTING.set(true);
    testing::scan_search(st, was);
    let read = testing::scan_read(st)[0] - before;
    match res {
        Ok(res) => res.map_err(|e| format!("THE SCAN SEARCH gives another answer than today's search\n{e}"))?,
        Err(p) => std::panic::resume_unwind(p),
    }
    // Gate 4b (T1): the same query with the direct path forced on every segment it can take, with NO fallback (a
    // stop is an error), and with the whole answer forced: both must be the reference's answer too.
    // T1 asks for ANSWERS: on Direct the direct path has room enough (64 MiB) not to stop for its budget, which has
    // tests of its own (tests/budget.rs). With the 4 MiB of the code some phrases over two cuts stop for room once
    // each text field keeps its own anchor index (review A1; F77), and Adaptive then gives the whole answer.
    // Gate 4c (T1 six ways): where the Direct pass did direct work (a level with a key and a text), the same query on
    // Direct again, from the key and from the rarest word, forced on every eligible segment (D300).
    // And fuel enough not to stop on Direct (the fuel has tests of its own: tests/fuel.rs, tests/narrow.rs): the seed
    // commits on a timer, so the layout of its store, and the fuel a query needs, change with the load of the machine
    // (the re-check of `a0d253e`: `model_rebuild` seed 7022 stopped for no fuel under load, its answers right on
    // Adaptive); a forced start may do more work than the choice, and gets that fuel too.
    let mut ways = vec![(testing::Narrow::Direct, testing::Start::Adaptive), (testing::Narrow::Whole, testing::Start::Adaptive)];
    let mut i = 0;
    while i < ways.len() {
        let (policy, start) = ways[i];
        let was = testing::narrow(st, policy);
        let was_start = testing::narrow_start(st, start);
        let budget = testing::direct_budget(st, if policy == testing::Narrow::Direct { 64 << 20 } else { 0 });
        let fuel = testing::narrow_fuel(st, if policy == testing::Narrow::Direct { 1 << 40 } else { 0 });
        let before = testing::fast_counts(st)[15];
        COUNTING.set(false);
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(st, m, q)));
        COUNTING.set(true);
        let direct = testing::fast_counts(st)[15] > before;
        testing::direct_budget(st, budget);
        testing::narrow_fuel(st, fuel);
        testing::narrow_start(st, was_start);
        testing::narrow(st, was);
        match res {
            Ok(res) => res.map_err(|e| format!("THE POLICY {policy:?} (start {start:?}) OF GATE 4B/4C gives another answer than the reference\n{e}"))?,
            Err(p) => std::panic::resume_unwind(p),
        }
        if i == 0 && direct {
            ways.extend([(testing::Narrow::Direct, testing::Start::Key), (testing::Narrow::Direct, testing::Start::Word)]);
            STARTS.fetch_add(1, Ordering::Relaxed);
        }
        i += 1;
    }
    for mode in modes {
        SCANS[mode][0].fetch_add(1, Ordering::Relaxed);
        SCANS[mode][1].fetch_add((read > 0) as usize, Ordering::Relaxed);
    }
    Ok(())
}

/// The floors of `model_cut` on the counts of the fast search (`testing::FAST_NAMES`) and on the long phrases.
/// Gate 4b (T1): segments answered by the direct path, candidates it tested, of them answers and no answers, and
/// candidates with a pointer that `holds` tested (2026-12-03, this test alone: 248, 396, 116, 270, 98).
/// Gate 4c (T1 six ways; 2026-12-04, this test alone: 3321, 2654, 4460, 1689): candidates refused by the word check,
/// segments started by the word, its candidates, fields skipped by its bits.
// Gate 4c, D302 (2026-12-04, `model_cut` alone: 43 kept columns of trace ids made, 1,459 found): 35 and 36.
const FAST_FLOORS: [(usize, u64); 17] = [(0, 240), (1, 1000), (2, 400), (11, 40), (12, 30), (13, 50), (15, 120), (19, 200), (20, 55), (21, 130), (22, 45), (31, 1600), (32, 1300), (33, 2200), (34, 800), (35, 20), (36, 700)];
const FLOOR_LONG: usize = 80;

fn print_fast(test: &str) -> [u64; testing::FAST_COUNT] {
    let n = testing::FAST_DONE.each_ref().map(|n| n.load(Ordering::Relaxed));
    for (name, n) in testing::FAST_NAMES.iter().zip(n) {
        eprintln!("{test}, the fast search: {name}: {n}");
    }
    n
}

fn print_scans(test: &str) -> Vec<[usize; 2]> {
    let n: Vec<[usize; 2]> = SCANS.iter().map(|n| [n[0].load(Ordering::Relaxed), n[1].load(Ordering::Relaxed)]).collect();
    for (name, n) in SCAN_NAMES.iter().zip(&n) {
        eprintln!("{test}, checked with today's search and with the scan search, {name}: {} ({} with a scan that read a stored span)", n[0], n[1]);
    }
    n
}

/// Span filters with an `error_text` somewhere that count and search checked, and those that matched a span.
static ERROR_TEXT: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

fn has_error_text(f: &Filter) -> bool {
    f.error_text.is_some() || f.and.iter().chain(f.or.iter().flatten()).chain(f.not.as_deref()).any(has_error_text)
}

fn count_error_text(f: &Filter, matched: usize) {
    if COUNTING.get() && has_error_text(f) {
        ERROR_TEXT[0].fetch_add(1, Ordering::Relaxed);
        ERROR_TEXT[1].fetch_add(usize::from(matched > 0), Ordering::Relaxed);
    }
    if COUNTING.get() && has_side_text(f) {
        SIDE_TEXT[0].fetch_add(1, Ordering::Relaxed);
        SIDE_TEXT[1].fetch_add(usize::from(matched > 0), Ordering::Relaxed);
    }
}

/// `kind` and `model` only, a time range at most at the top: the rule of the saved sums (query.rs `sums_answer`).
fn kind_model_only(f: &Filter, top: bool) -> bool {
    let rest = Filter { kind: None, model: None, and: vec![], or: None, not: None, ..f.clone() };
    let rest = if top { Filter { from: None, to: None, ..rest } } else { rest };
    serde_json::to_value(&rest).unwrap() == serde_json::to_value(Filter::default()).unwrap()
        && f.and.iter().chain(f.or.iter().flatten()).chain(f.not.as_deref()).all(|c| kind_model_only(c, false))
}

/// `got`: the rows of the store, for a query with a usage field (empty for the others).
fn count_shape(q: &AggregateQuery, rows: usize, got: &[GroupRow]) {
    if !COUNTING.get() {
        return;
    }
    let key = q.then_by.as_ref().unwrap_or(&q.group_by);
    let usage_sum = |r: &GroupRow| q.metrics.iter().zip(&r.sums).any(|(m, v)| USAGE.contains(m) && *v > 0);
    let pct = |ttft: bool| move |r: &GroupRow| q.percentiles.iter().zip(&r.percentiles).any(|(p, v)| p.of.is_some_and(|m| USAGE.contains(&m) && (m == Metric::TimeToFirstTokenMs) == ttft) && v.is_some());
    let of_usage = |ttft: bool| q.percentiles.iter().any(|p| p.of.is_some_and(|m| USAGE.contains(&m) && (m == Metric::TimeToFirstTokenMs) == ttft));
    // the groups that the saved rows can give (query.rs `rollup_plan`)
    let hours = |g: &GroupBy| matches!(g, GroupBy::Time { bucket_ms } if bucket_ms % 3_600_000 == 0);
    let from_rows = q.percentiles.is_empty()
        && kind_model_only(&q.filter, true)
        && match (&q.group_by, &q.then_by) {
            (GroupBy::All | GroupBy::Field(StrField::Kind | StrField::Model), None) => true,
            (g, None) => hours(g),
            (g, Some(GroupBy::Field(StrField::Kind | StrField::Model))) => hours(g),
            _ => false,
        };
    let has_usage_sum = q.metrics.iter().any(|m| USAGE.contains(m));
    let (tag, attr) = (*key == GroupBy::Field(StrField::Tag), matches!(key, GroupBy::Attribute(_)));
    let two = q.then_by.is_some();
    let of = |i: usize| match q.percentiles[i].of {
        Some(Metric::CostNanos) => 1,
        Some(Metric::TotalTokens | Metric::InputTokens | Metric::OutputTokens) => 2,
        _ => 0,
    };
    let any_of = |what: usize| (0..q.percentiles.len()).any(|i| of(i) == what);
    let tree = !q.filter.and.is_empty() || q.filter.or.is_some() || q.filter.not.is_some();
    let saved = two
        && q.percentiles.is_empty()
        && matches!(key, GroupBy::Field(StrField::Kind | StrField::Model))
        && matches!(q.group_by, GroupBy::Time { bucket_ms } if bucket_ms % 3_600_000 == 0)
        && kind_model_only(&q.filter, true);
    let is = [
        true,
        two,
        two && q.sort.is_some() && q.limit.is_some(),
        saved,
        tag,
        attr,
        (tag || attr) && tree,
        any_of(1),
        any_of(2),
        two && matches!(q.sort, Some(GroupSort { by: GroupSortBy::Percentile(i), .. }) if of(i) > 0),
        has_usage_sum,
        has_usage_sum && from_rows,
        of_usage(true),
        of_usage(false),
    ];
    let with_value = [got.iter().any(usage_sum), got.iter().any(usage_sum), got.iter().any(pct(true)), got.iter().any(pct(false))];
    for (i, ((_, n, with_rows), yes)) in SHAPES.iter().zip(is).enumerate() {
        if yes {
            n.fetch_add(1, Ordering::Relaxed);
            with_rows.fetch_add(usize::from(if i < 10 { rows > 0 } else { with_value[i - 10] }), Ordering::Relaxed);
        }
    }
}

/// Everything about the visible state: counts, every trace, every score list, every summary, then `qs`.
fn check_state(st: &Store, m: &State, tids: &[String], qs: &[Q]) -> Result<(), String> {
    for t in tids.iter().map(String::as_str).chain(["nope", "orphan"]) {
        let got = st.get_trace(t).map_err(|e| format!("get_trace({t:?}) failed: {e}"))?;
        let want = m.get_trace(t);
        if got != want {
            let i = got.iter().zip(&want).position(|(a, b)| a != b);
            let what = format!("get_trace({t:?}) (len {} vs {}, first diff at {i:?})", got.len(), want.len());
            return match i {
                Some(i) => diff(&what, &got[i], &want[i]),
                None => diff(&what, &ids(&got), &ids(&want)),
            };
        }
        let got = st.get_scores(t).map_err(|e| format!("get_scores({t:?}) failed: {e}"))?;
        if got != m.get_scores(t) {
            return diff(&format!("get_scores({t:?})"), &got, &m.get_scores(t));
        }
        check_light(st, t, &want)?;
        let one = TraceFilter { trace_id: Some(t.to_string()), ..Default::default() };
        check_find(st, m, &TraceQuery { filter: one, limit: 5, ..Default::default() })?;
    }
    // The scores on each session: of the sessions that have a trace, of the names, of one that never has a trace.
    let sessions = m.session_ids();
    for id in sessions.iter().map(String::as_str).chain(SESSIONS.iter().copied()).chain(["ghost-session", "nope", ""]) {
        let got = st.get_session_scores(id).map_err(|e| format!("get_session_scores({id:?}) failed: {e}"))?;
        if got != m.get_session_scores(id) {
            return diff(&format!("get_session_scores({id:?})"), &got, &m.get_session_scores(id));
        }
    }
    // Sums of every score name: all of them with the middle value, and per model in buckets of 7 ms.
    for name in SCORE_NAMES {
        let score = ScoreFilter { name: name.to_string(), ..Default::default() };
        let all = ScoreAggregateQuery { score: score.clone(), percentiles: vec![50.0], ..Default::default() };
        check_score_agg(st, m, &all, false).map_err(|e| format!("every score {name:?}\n{e}"))?;
        let per_model = ScoreAggregateQuery { score, group_by: ScoreGroupBy::Time { bucket_ms: 7 }, then_by: Some(ScoreGroupBy::TraceField(TraceField::Model)), ..Default::default() };
        check_score_agg(st, m, &per_model, false).map_err(|e| format!("score {name:?} per model in buckets of 7 ms\n{e}"))?;
    }
    // Counts last: the checks above say which trace is wrong.
    let by = m.by_trace();
    if (st.span_count(), st.trace_count()) != (m.spans.len() as u64, by.len() as u64) {
        return diff("(span_count, trace_count)", &(st.span_count(), st.trace_count()), &(m.spans.len(), by.len()));
    }
    // Every summary, in both orders.
    check_find(st, m, &TraceQuery { sort: Sort::Oldest, limit: usize::MAX, ..Default::default() })?;
    check_find(st, m, &TraceQuery { sort: Sort::Newest, limit: 3, ..Default::default() })?;
    // The previews of every trace as its summary keeps them, and of every session row (`check_all_sessions`): the
    // texts of the rule, worked out from the live spans (`trace_texts`). No stored span is read for them. Then with
    // one character more: those are read from the stored spans that the summaries name.
    let read = testing::PREVIEW_READS.get()[0];
    let every = |n: usize| TraceQuery { sort: Sort::Oldest, limit: usize::MAX, preview_chars: Some(n), ..Default::default() };
    check_find(st, m, &every(KEPT_PREVIEW_CHARS)).map_err(|e| format!("the previews that the summaries keep\n{e}"))?;
    check_all_sessions(st, m)?;
    if testing::PREVIEW_READS.get()[0] != read {
        return diff("stored spans read for the previews of the trace list and the session rows", &(testing::PREVIEW_READS.get()[0] - read), &0);
    }
    check_find(st, m, &every(KEPT_PREVIEW_CHARS + 1)).map_err(|e| format!("the previews with one character more than the summaries keep\n{e}"))?;
    // Saved sums: with no filter, every whole hour is read from its saved rows.
    let per_hour = AggregateQuery {
        filter: Filter::default(),
        group_by: GroupBy::Time { bucket_ms: 3_600_000 },
        metrics: vec![Metric::ErrorCount],
        ..Default::default()
    };
    check_agg(st, m, &per_hour).map_err(|e| format!("spans and errors per hour (saved sums)\n{e}"))?;
    // The sums that came with the usage fields, per hour and model, from the saved rows too.
    let per_model = AggregateQuery { then_by: Some(GroupBy::Field(StrField::Model)), metrics: USAGE.to_vec(), ..per_hour.clone() };
    // (`agg_rows`, not `check_agg`: this fixed query is not one of the generator's shapes)
    agg_rows(st, m, &per_model).map_err(|e| format!("cached and reasoning tokens, cost parts and time to first token per hour and model (saved sums)\n{e}"))?;
    exported(st, m)?;
    for q in qs {
        check(st, m, q).map_err(|e| format!("{q:?}\n{e}"))?;
        check_scan(st, m, q).map_err(|e| format!("{q:?}\n{e}"))?;
    }
    // Check 2 of docs/DESIGN-PIECES.md 12.1 (ANU-72 change 3b-2): I1, I2, I3 and the form of the fields, on what the
    // index says, in every store of a case that can hold pointers.
    if PIECES_CHECK.get() {
        let seen = invariants::check(st).map_err(|e| format!("THE INVARIANTS OF PIECES DO NOT HOLD: {e}"))?;
        for (a, n) in PIECES_SEEN.iter().zip(seen) {
            a.fetch_add(n, Ordering::Relaxed);
        }
    }
    Ok(())
}

/// The light list of a trace (`trace_spans`, every page from the cursor of the page before) is `get_trace` without
/// the text, in the same order, and `get_span` gives every span. `want`: the model's `get_trace`.
fn check_light(st: &Store, t: &str, want: &[Span]) -> Result<(), String> {
    let rows: Vec<TraceSpan> = want
        .iter()
        .map(|s| TraceSpan {
            span_id: s.span_id.clone(),
            parent_span_id: s.parent_span_id.clone(),
            name: s.name.clone(),
            kind: s.kind.clone(),
            model: s.model.clone(),
            started_at: s.started_at,
            ended_at: s.ended_at,
            has_error: failed(s),
            input_tokens: s.input_tokens,
            output_tokens: s.output_tokens,
            cost: s.cost,
            cache_read_tokens: s.cache_read_tokens,
            cache_write_tokens: s.cache_write_tokens,
            reasoning_tokens: s.reasoning_tokens,
            time_to_first_token_ms: s.time_to_first_token_ms,
            input_cost: s.input_cost,
            output_cost: s.output_cost,
        })
        .collect();
    let mut q = TraceSpansQuery { trace_id: t.to_string(), limit: 1 + want.len() % 4, cursor: None };
    let mut got: Vec<TraceSpan> = Vec::new();
    for page in 1.. {
        let p = st.trace_spans(&q).map_err(|e| format!("trace_spans({t:?}) page {page} failed: {e}"))?;
        if p.count != rows.len() as u64 || p.spans.len() != q.limit && p.next_cursor.is_some() || p.spans.is_empty() && page > 1 {
            return diff(&format!("trace_spans({t:?}) page {page} of {} (count {})", q.limit, rows.len()), &p, &"a full page, or the last");
        }
        got.extend(p.spans);
        match p.next_cursor {
            Some(c) if page <= rows.len() => q.cursor = Some(c),
            Some(_) => return diff(&format!("trace_spans({t:?}) pages do not end"), &got.len(), &rows.len()),
            None => break,
        }
    }
    // Copies with one start by the copy order (D143), as `get_trace`.
    if got != rows {
        return diff(&format!("trace_spans({t:?})"), &got, &rows);
    }
    // The copy with the latest start; of copies that start together, the least by the copy order: the first of them
    // in `want` (the model's `get_trace`).
    for s in want {
        let one = want.iter().filter(|x| x.span_id == s.span_id).fold(None::<&Span>, |b, x| if b.is_none_or(|b| x.started_at > b.started_at) { Some(x) } else { b });
        let got = st.get_span(t, &s.span_id).map_err(|e| format!("get_span({t:?}, {:?}) failed: {e}", s.span_id))?;
        if got.as_ref() != one {
            return diff(&format!("get_span({t:?}, {:?})", s.span_id), &got, &one);
        }
    }
    match st.get_span(t, "no such span") {
        Ok(None) => Ok(()),
        got => diff(&format!("get_span({t:?}, no such span)"), &got, &"None"),
    }
}

/// A span for comparing export lines: all fields but the costs as text, and the costs as the store keeps them. (An
/// exported cost above 2 million dollars may be the number next to the stored one, so that `write` gives the same
/// nano-dollars again.)
fn line_key(s: &Span) -> (String, [Option<u64>; 3]) {
    (format!("{:?}", Span { cost: None, input_cost: None, output_cost: None, ..s.clone() }), [s.cost, s.input_cost, s.output_cost].map(|c| c.map(nanos)))
}

/// The export of the store: one value per line, `\n` only at the end of a line.
fn export_lines<T: serde::de::DeserializeOwned>(what: &str, ex: magpiedb::Result<Export>) -> Result<Vec<T>, String> {
    let mut text = String::new();
    for chunk in ex.map_err(|e| format!("{what} failed: {e}"))? {
        text.push_str(&chunk.map_err(|e| format!("{what} failed: {e}"))?);
    }
    if !text.is_empty() && !text.ends_with('\n') {
        diff(&format!("{what}: the last line has no end"), &text.len(), &"\\n")?;
    }
    // One value per line for every line reader, also for one that ends a line at each of these (the widest rule in
    // use is Python's `str.splitlines`). The generator puts them into text.
    let lines: Vec<&str> = text.split_terminator('\n').collect();
    let strict = text.split(['\n', '\r', '\u{b}', '\u{c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}', '\u{2029}']).filter(|l| !l.is_empty()).count();
    if strict != lines.len() {
        diff(&format!("{what}: a line break inside a line"), &strict, &lines.len())?;
    }
    lines.into_iter().map(|l| serde_json::from_str(l).map_err(|e| format!("{what}: a line is not one value: {e}: {l:?}"))).collect()
}

/// `export` gives the live spans, each as often as it is live, oldest first; `export_scores` gives the scores.
/// Returns them.
fn exported(st: &Store, m: &State) -> Result<(Vec<Span>, Vec<Score>), String> {
    let spans: Vec<Span> = export_lines("export", st.export(&ExportQuery::default()))?;
    if let Some(w) = spans.windows(2).find(|w| w[0].started_at > w[1].started_at) {
        diff("export is not oldest first", &(w[0].started_at, w[1].started_at), &"ascending")?;
    }
    let (mut got, mut want): (Vec<_>, Vec<_>) = (spans.iter().map(line_key).collect(), m.spans.iter().map(|s| line_key(&stored(s))).collect());
    got.sort();
    want.sort();
    if got != want {
        let i = got.iter().zip(&want).position(|(a, b)| a != b);
        diff(&format!("export: {} lines, {} live spans, first difference", got.len(), want.len()), &i.map(|i| &got[i]), &i.map(|i| &want[i]))?;
    }
    let scores: Vec<Score> = export_lines("export_scores", st.export_scores(&ScoreExportQuery::default()))?;
    let mut got: Vec<&Score> = scores.iter().collect();
    got.sort_by_key(|s| score_key(s));
    let want: Vec<&Score> = m.scores.values().collect(); // in key order
    if got != want {
        diff("export_scores", &got, &want)?;
    }
    Ok((spans, scores))
}

/// The export, loaded into an empty store with `write` and `write_scores`, is the same store: it is checked
/// against the model like the first one (every trace, every score list, the summaries, the sessions, the queries).
fn round_trip(ctx: &str, st: &Store, m: &State, tids: &[String], qs: &[Q], opts: &Options) {
    let (spans, scores) = exported(st, m).unwrap_or_else(|e| panic!("{ctx}: {e}"));
    let dir = TempDir::new("loaded");
    // No write log: a flush per batch (Disk) would only make the test slow.
    // Other prices than the first store had: a cost is computed once, when the span is first written.
    let prices = opts.prices.as_ref().map(|_| serde_json::from_str(PRICE_TABLE_X3).unwrap());
    let st2 = Store::open(&dir.0, Options { durability: Durability::None, commit_interval: None, prices, ..opts.clone() }).unwrap();
    for batch in spans.chunks(7) {
        st2.write(batch.to_vec()).unwrap();
    }
    st2.write_scores(scores).unwrap();
    st2.commit().unwrap();
    verify(ctx, &st2, m, tids, qs);
    st2.close().unwrap();
}

/// Runs `check_state`; a panic inside the store is a finding too.
fn verify(ctx: &str, st: &Store, m: &State, tids: &[String], qs: &[Q]) {
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_state(st, m, tids, qs))).unwrap_or_else(|p| {
        Err(format!("PANIC: {:?}", p.downcast_ref::<String>().map(String::as_str).or(p.downcast_ref::<&str>().copied())))
    });
    if let Err(e) = res {
        panic!("{ctx}: {e}");
    }
}

// ---------------------------------------------------------------- one case

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> TempDir {
        // Unique per call: tests run in parallel in one process and may reuse a tag.
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("magpie-model-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        TempDir(p)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        if std::env::var_os("MODEL_KEEP").is_some() {
            return; // keep the folder to look at a failure
        }
        // A dropped store waits for its merges (F24), but a crash copy or another test may still hold files open.
        for _ in 0..50 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// The log sink of the stores of a case with a write log (`Options::log_sink`, ANU-122): it writes each `keep` call
/// as a log file `<first record as 20 digits>.log` into a second folder (a temporary file, then a rename), and checks
/// what it gets: the first record of each call follows the last one, each record has the number of its place and its
/// header says it, and each start of a reopen gives the number after the last record (a store of this test never
/// stops without giving the sink what it has). With a `linger` it has a rate limit (H7, ANU-128): `ready_at` says the
/// end of the last call plus the linger, so the store waits for that moment before it takes the records that wait.
struct CopySink {
    dir: TempDir,
    /// The number of the next record. 0: not started yet.
    next: std::sync::Mutex<u64>,
    wrong: std::sync::Mutex<Option<String>>,
    /// Zero: no rate limit (`ready_at` is the default, None).
    linger: Duration,
    /// The end of the last call (with a linger).
    last: std::sync::Mutex<Option<Instant>>,
    /// A backup of the store of the case right after its open (`wal_seq` 0), for a restore from it and this copy
    /// alone at each crash check (ANU-149). Only in the cases of `model_refused_deletes`.
    first: std::sync::Mutex<Option<TempDir>>,
}

impl CopySink {
    fn new(tag: &str, linger: Duration) -> std::sync::Arc<CopySink> {
        let dir = TempDir::new(tag);
        std::fs::create_dir_all(&dir.0).unwrap();
        std::sync::Arc::new(CopySink { dir, next: std::sync::Mutex::new(0), wrong: std::sync::Mutex::new(None), linger, last: std::sync::Mutex::new(None), first: std::sync::Mutex::new(None) })
    }

    fn check(&self, ctx: &str) {
        if let Some(w) = self.wrong.lock().unwrap().clone() {
            panic!("{ctx}: THE LOG SINK GOT A WRONG CALL: {w}");
        }
    }

    /// Every record of the sink's files: number -> bytes.
    fn records(&self) -> BTreeMap<u64, Vec<u8>> {
        sink_records_of(&self.dir.0).into_iter().collect()
    }

    /// Records that this sink holds already, as one file of its folder (a sink that stopped before the records after
    /// them).
    fn fill(&self, recs: &[(u64, Vec<u8>)]) {
        if let Some((first, _)) = recs.first() {
            let all: Vec<u8> = recs.iter().flat_map(|r| r.1.iter().copied()).collect();
            std::fs::write(self.dir.0.join(format!("{first:020}.log")), all).unwrap();
        }
    }

    /// The sink's files, written into the `wal/` of a store folder in place of what it has there.
    fn put_log(&self, store: &Path) {
        // The log of a store is in its live folder: the store folder, or the generation that its record names.
        let wal = testing::live(store).join("wal");
        for e in std::fs::read_dir(&wal).unwrap().flatten() {
            std::fs::remove_file(e.path()).unwrap();
        }
        for e in std::fs::read_dir(&self.dir.0).unwrap().flatten() {
            if e.path().extension().is_some_and(|x| x == "log") {
                std::fs::copy(e.path(), wal.join(e.file_name())).unwrap();
            }
        }
    }
}

impl LogSink for CopySink {
    /// What its folder holds: the run of records from its first one. A sink of this case that kept records before
    /// (a reopen) must hold exactly those.
    fn start(&self) -> std::io::Result<SinkHolds> {
        let mut last: Option<u64> = None;
        for (q, _) in sink_records_of(&self.dir.0) {
            if last.is_some_and(|l| q != l + 1) {
                self.wrong.lock().unwrap().get_or_insert(format!("its folder has record {q} after {last:?}"));
            }
            last = Some(q);
        }
        let mut next = self.next.lock().unwrap();
        if *next != 0 && *next != u64::MAX && last.is_none_or(|l| l + 1 != *next) {
            self.wrong.lock().unwrap().get_or_insert(format!("start: the folder holds the records up to {last:?}, and the sink kept the records before {}", *next));
        }
        *next = last.map_or(u64::MAX, |l| l + 1); // u64::MAX: a new copy takes the first record the store gives
        Ok(last.map_or(SinkHolds::Nothing, SinkHolds::UpTo))
    }

    fn keep(&self, first: u64, last: u64, records: &LogRecords<'_>) -> std::io::Result<()> {
        let mut next = self.next.lock().unwrap();
        let mut all = Vec::new();
        let mut wrong = ((*next != u64::MAX && first != *next) || last + 1 - first != records.len() as u64).then(|| format!("keep({first}, {last}) of {} records, the next record is {}", records.len(), *next));
        for (i, r) in records.iter().enumerate() {
            let at = all.len();
            r.blocks().for_each(|b| all.extend_from_slice(b));
            let header = u64::from_le_bytes(all[at + 8..at + 16].try_into().unwrap());
            if (r.seq() != first + i as u64 || header != r.seq() || all.len() - at != r.len()) && wrong.is_none() {
                wrong = Some(format!("record {i} of keep({first}, {last}): seq {}, header {header}", r.seq()));
            }
        }
        if let Some(w) = wrong {
            self.wrong.lock().unwrap().get_or_insert(w);
        }
        let tmp = self.dir.0.join(format!("{first:020}.tmp"));
        std::fs::write(&tmp, &all)?;
        std::fs::rename(&tmp, self.dir.0.join(format!("{first:020}.log")))?;
        *next = last + 1;
        SINK_COUNTS[1].fetch_add(records.len(), Ordering::Relaxed);
        if !self.linger.is_zero() {
            *self.last.lock().unwrap() = Some(Instant::now());
            SINK_COUNTS[4].fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }

    fn ready_at(&self) -> Option<Instant> {
        match self.linger.is_zero() {
            true => None,
            false => self.last.lock().unwrap().map(|l| l + self.linger),
        }
    }
}

/// The records of the log files of a folder (`<n>.log`, in name order): (number, bytes), whole records only.
fn sink_records_of(dir: &Path) -> Vec<(u64, Vec<u8>)> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
    files.sort();
    let mut out = Vec::new();
    for f in files {
        let bytes = std::fs::read(&f).unwrap();
        let mut at = 0;
        while at + 16 <= bytes.len() {
            let end = at + 16 + u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
            if end > bytes.len() {
                break;
            }
            out.push((u64::from_le_bytes(bytes[at + 8..at + 16].try_into().unwrap()), bytes[at..end].to_vec()));
            at = end;
        }
    }
    out
}

/// The log sink in the model runs: crash checks that opened the crash copy with the log of the sink, records given
/// to the sinks, records of a crash copy's log compared byte for byte with the sink's, restores after a normal open
/// with a sink that lacked the records of the local log, `keep` calls of sinks with a rate limit (`ready_at`, H7).
static SINK_COUNTS: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];
/// ANU-149: restores from the first backup of a case and the copy of its log sink alone (`CopySink::first`).
static FIRST_RESTORES: AtomicUsize = AtomicUsize::new(0);
/// ANU-149, the review: opens that decided a delete with no outcome in the log, then more writes and a restore
/// (`crash_checks`): all, and those whose delete would have removed a trace or a score if it had run.
static OPEN_DECIDES: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

fn opts_for(seed: u64) -> Options {
    let threads = if seed % 4 == 1 { 4 } else { 1 };
    Options {
        // Mostly Os: Disk does a full flush per write call on macOS, None loses the log on a crash.
        durability: match seed % 16 {
            0 | 8 | 12 => Durability::None,
            6 => Durability::Disk,
            _ => Durability::Os,
        },
        // None: only `commit()` commits, so crash copies are exact. A short timer: commits land anywhere.
        commit_interval: if seed % 5 == 2 { Some(Duration::from_millis(20)) } else { None },
        max_queued_bytes: [1, 1000, Options::default().max_queued_bytes][(seed / 3 % 3) as usize],
        // Tantivy wants at least 15 MB per indexing thread; the arena grows only as needed.
        writer_heap_bytes: 15_000_000 * threads + 1_000_000,
        indexing_threads: threads,
        compression: if seed % 5 == 0 { Compression::Lz4 } else { Compression::Zstd(1) },
        // Tantivy's default; tiny (a block per span or two, so merges copy whole blocks often); 1 MB.
        docstore_block_bytes: [16_384, 200, 1 << 20][(seed / 7 % 3) as usize],
        cluster_by_trace: seed % 3 != 0,
        // Cache off, tiny (evicts nearly every commit), small, default (never evicts here).
        trace_cache_spans: [0, 3, 50, Options::default().trace_cache_spans][(seed / 2 % 4) as usize],
        final_segment_bytes: if seed % 7 < 3 { 1 } else { Options::default().final_segment_bytes },
        // Half of the stores compute costs from a price table.
        prices: (seed % 2 == 0).then(|| serde_json::from_str(PRICE_TABLE).unwrap()),
        ..Default::default()
    }
}

/// A "crash": the files of an open store as they are now, without the lock files. Files are copied one by one;
/// a merge or commit can change meta.json meanwhile, so copy again until meta.json is the same before and after
/// (then every file it names existed during the whole copy). The copy gets meta.json last.
fn crash_copy(src: &Path, dst: &Path) {
    let (store, copy) = (src, dst);
    loop {
        let _ = std::fs::remove_dir_all(copy);
        // The files of the store are in its live folder (the store folder, or its generation): the copy has the
        // same layout.
        let (src, dst) = (&testing::live(store), &testing::copy_layout(store, copy).unwrap());
        std::fs::create_dir_all(dst.join("wal")).unwrap();
        std::fs::create_dir_all(dst.join("traces")).unwrap();
        // both indexes' lists of live segments
        let metas = || [magpiedb::testing::live(&src).join("meta.json"), magpiedb::testing::live(&src).join("traces/meta.json")].map(|p| std::fs::read(p).unwrap());
        let before = metas();
        // (`packs`: the pack files of a store with packs, ANU-157. A store with none has no such folder.)
        for sub in ["", "wal", "traces", "packs"] {
            let Ok(entries) = std::fs::read_dir(magpiedb::testing::live(&src).join(sub)) else { continue };
            std::fs::create_dir_all(dst.join(sub)).unwrap();
            // The newest log file first. A commit that is done can still delete the log files that it covers, the
            // oldest first: a copy in this order holds the end of the log with no hole, as the disk does at every
            // moment. In the order of the folder it could hold a file and not the next one, which no crash leaves
            // (2026-12-13: seed 7007 of `model_rebuild` on a busy machine).
            let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            files.sort_by(|a, b| b.cmp(a));
            for p in files {
                let name = p.file_name().unwrap().to_string_lossy().to_string();
                if !p.is_file() || name.contains("lock") || name.ends_with(".tmp") || name == "meta.json" {
                    continue;
                }
                if let Ok(bytes) = std::fs::read(&p) {
                    std::fs::write(dst.join(sub).join(&name), bytes).unwrap(); // a file deleted meanwhile is skipped
                }
            }
        }
        if metas() == before {
            // Every segment the two lists name must be in the copy. If one is missing but still in the source, the
            // folder listing missed it: copy again. If it is gone from the source too while its list did not change,
            // the store deleted a file it still uses: an engine bug (this check found F24).
            let missing: Vec<PathBuf> = [("", &before[0]), ("traces", &before[1])]
                .iter()
                .flat_map(|(sub, meta)| named_terms(meta).into_iter().map(move |f| Path::new(sub).join(f)))
                .filter(|f| !dst.join(f).exists())
                .collect();
            if missing.is_empty() {
                let [spans, traces] = before;
                std::fs::write(dst.join("traces/meta.json"), traces).unwrap();
                std::fs::write(dst.join("meta.json"), spans).unwrap();
                return;
            }
            let gone: Vec<&PathBuf> = missing.iter().filter(|f| !magpiedb::testing::live(&src).join(f).exists()).collect();
            assert!(gone.is_empty() || metas() != before, "engine bug: {gone:?} are named by the live meta.json but not on disk");
            CRASH_COPY_RETRIES.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// How often `crash_copy` copied again because the folder listing skipped a live file.
static CRASH_COPY_RETRIES: AtomicUsize = AtomicUsize::new(0);

/// The `.term` file of every segment a `meta.json` names (every segment has one).
fn named_terms(meta: &[u8]) -> Vec<String> {
    let v: Value = serde_json::from_slice(meta).unwrap();
    v["segments"].as_array().unwrap().iter().map(|s| format!("{}.term", s["segment_id"].as_str().unwrap().replace('-', ""))).collect()
}

/// A torn last write: the last non-empty log file is cut at a random byte, or one bit of its last record is
/// flipped: anywhere, or in the high bytes of the length (a huge length), or in the record number.
/// Returns false when there is no log record to damage.
fn tear_log(dir: &Path, r: &mut Rng) -> bool {
    let mut files: Vec<PathBuf> = std::fs::read_dir(testing::live(dir).join("wal")).unwrap().flatten().map(|e| e.path()).collect();
    files.sort();
    let Some(last) = files.into_iter().rev().find(|p| std::fs::metadata(p).is_ok_and(|m| m.len() > 0)) else { return false };
    let mut bytes = std::fs::read(&last).unwrap();
    // Start of the last record.
    let mut at = 0;
    let mut start = 0;
    while at + 16 <= bytes.len() {
        start = at;
        at += 16 + u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    }
    if r.chance(50) {
        bytes.truncate(r.below(bytes.len() as u64) as usize);
    } else {
        let i = match r.below(3) {
            0 => start + 2 + r.below(2) as usize,  // high bytes of the length
            1 => start + 8 + r.below(8) as usize,  // the record number
            _ => start + r.below((bytes.len() - start) as u64) as usize,
        };
        if i < bytes.len() {
            bytes[i] ^= 1 << r.below(8);
        }
    }
    std::fs::write(&last, bytes).unwrap();
    true
}

/// `st` must equal one of `states` (checked from the last). For copies that may hold any prefix of the writes.
/// The rebuilds of a whole store by `upgrade::rebuild_same` (the upgrade in place, docs/DESIGN-UPGRADE.md gate R)
/// that the cases made, each followed by every check of the model: 0 of a closed store; 1 of those, with an undo
/// and a second rebuild; 2 of a crash copy (a tail in the write log, sometimes a store between its two commits);
/// then all of them again by the kind of the case: 3 with cut texts (pieces), 4 with traces that grow, 5 with the
/// keys that `serde_json` reads in its own way, 6 with a small trace cache (0 or 3 spans).
static WHOLE_REBUILDS: [AtomicUsize; 7] = [const { AtomicUsize::new(0) }; 7];
const WHOLE_REBUILD_NAMES: [&str; 7] = ["of a closed store", "with an undo and a second rebuild", "of a crash copy", "in a case with cut texts", "in a case with traces that grow", "in a case with the reserved JSON keys", "in a store with a small trace cache"];
/// The model tests that have a floor for the rebuilds of a whole store ask for this many of their kind.
const WHOLE_REBUILD_FLOOR: usize = 12;
thread_local! {
    /// The kinds of the case that this thread runs (`WHOLE_REBUILDS` 3 to 6).
    static CASE_KINDS: std::cell::Cell<[bool; 4]> = const { std::cell::Cell::new([false; 4]) };
}

/// The rebuilds that carried a pack into the new generation (gate 9a of ANU-157): only `model_packs` has any.
static REBUILT_WITH_PACKS: AtomicUsize = AtomicUsize::new(0);

fn count_whole_rebuild(kind: usize) {
    WHOLE_REBUILDS[kind].fetch_add(1, Ordering::Relaxed);
    for (i, on) in CASE_KINDS.get().into_iter().enumerate() {
        WHOLE_REBUILDS[3 + i].fetch_add(on as usize, Ordering::Relaxed);
    }
}

fn print_whole_rebuilds(test: &str) -> [usize; 7] {
    let n = WHOLE_REBUILDS.each_ref().map(|n| n.load(Ordering::Relaxed));
    for (name, n) in WHOLE_REBUILD_NAMES.iter().zip(n) {
        eprintln!("{test}, rebuilds of a whole store {name}: {n}");
    }
    n
}

/// The rebuild of the whole store in `dir` (closed), as an upgrade in place makes it. An old copy of an earlier
/// rebuild goes first (in a run in the generation layout with a decoy: the decoy, which is an old copy).
fn whole_rebuild(ctx: &str, dir: &Path, opts: &Options) {
    upgrade::finalize(dir).unwrap_or_else(|e| panic!("{ctx}: the finalize before a rebuild of the whole store failed: {e}"));
    let report = upgrade::rebuild_same(dir, opts).unwrap_or_else(|e| panic!("{ctx}: THE REBUILD OF THE WHOLE STORE FAILED: {e}"));
    assert!(report.generation >= 2 && report.old_copy_bytes > 0, "{ctx}: {report:?}");
    if std::fs::read_dir(testing::live(dir).join("packs")).is_ok_and(|mut d| d.next().is_some()) {
        REBUILT_WITH_PACKS.fetch_add(1, Ordering::Relaxed);
    }
}

fn verify_prefix(ctx: &str, st: &Store, states: &[State], tids: &[String]) -> usize {
    for (i, m) in states.iter().enumerate().rev() {
        if check_state(st, m, tids, &[]).is_ok() {
            return i;
        }
    }
    let last = states.last().unwrap();
    verify(&format!("{ctx}: equals no prefix of the accepted writes; diff to all of them"), st, last, tids, &[]);
    unreachable!()
}

/// Crash checks at a quiet point of `run_case`: `hist[0]` is the last commit, `hist[i]` that plus the first i
/// accepted writes since. The writer may still be indexing, but nothing commits (no timer) or the copy is retried
/// until no commit ran during it.
fn crash_checks(ctx: &str, src: &Path, opts: &Options, hist: &[State], g: &mut Gen, sink: Option<&CopySink>) {
    let tids = g.tids.clone();
    let all = hist.last().unwrap();
    let manual = Options { commit_interval: None, ..opts.clone() };
    let copy = TempDir::new("crash");
    crash_copy(src, &copy.0);
    // The log sink (ANU-122). Every record of the log files of the crash copy is the sink's, byte for byte (at this
    // quiet point every write call returned, so the sink has every record). And the crash copy with the sink's files
    // as its log, opened with the strict log, holds every accepted write: the copy of the log replaces the log of
    // the machine that was lost.
    if let Some(sink) = sink {
        sink.check(ctx);
        let kept = sink.records();
        for (seq, bytes) in sink_records_of(&testing::live(&copy.0).join("wal")) {
            assert_eq!(kept.get(&seq), Some(&bytes), "{ctx}: record {seq} of the log file is not the bytes that the log sink got");
            SINK_COUNTS[2].fetch_add(1, Ordering::Relaxed);
        }
        let from_sink = TempDir::new("from-sink");
        copy_dir(&copy.0, &from_sink.0);
        sink.put_log(&from_sink.0);
        let c = Store::open(&from_sink.0, Options { strict_log: true, ..manual.clone() }).unwrap_or_else(|e| panic!("{ctx}: the crash copy with the log of the sink does not open: {e}"));
        verify(&format!("{ctx} crash copy with the log of the sink (every accepted write)"), &c, all, &tids, &[]);
        c.close().unwrap();
        SINK_COUNTS[0].fetch_add(1, Ordering::Relaxed);
        // The sink stopped with records that it does not have (the review of H1: a kill while `keep` waited, or an
        // error of `keep`): a sink over a copy that lacks every record of the crash copy's local log. The crash copy
        // opens the normal way with it; then a restore from the crash copy's commit and that copy alone (the disk of
        // the store lost) must hold every accepted write. Before the fix the open applied those records and the copy
        // never got them.
        let local = sink_records_of(&testing::live(&copy.0).join("wal"));
        if let Some(&(first_local, _)) = local.first() {
            let lag = CopySink::new("lag", Duration::ZERO);
            lag.fill(&kept.range(..first_local).map(|(q, b)| (*q, b.clone())).collect::<Vec<_>>());
            let (opened, base) = (TempDir::new("lag-open"), TempDir::new("lag-base"));
            copy_dir(&copy.0, &opened.0);
            copy_dir(&copy.0, &base.0);
            let c = Store::open(&opened.0, Options { log_sink: Some(lag.clone()), ..manual.clone() }).unwrap_or_else(|e| panic!("{ctx}: the crash copy with a sink that lacks the records of its log does not open: {e}"));
            c.close().unwrap();
            lag.check(ctx);
            lag.put_log(&base.0);
            let r = Store::open(&base.0, Options { strict_log: true, ..manual.clone() }).unwrap_or_else(|e| panic!("{ctx}: a restore from the crash copy's commit and the copy of a sink that had lacked the records of the local log does not open: {e}"));
            verify(&format!("{ctx} restore from the commit and the copy of a sink that had stopped with records it lacked (every accepted write)"), &r, all, &tids, &[]);
            r.close().unwrap();
            SINK_COUNTS[3].fetch_add(1, Ordering::Relaxed);
        }
        // ANU-149: a restore from the backup made right after the open of the case and the copy of the log alone. Its
        // replay runs the whole log on segments of its own, and with no test switch: a delete that the writer refused
        // at its turn (`testing::refuse_deletes`) would pass there and delete. It must give every accepted write and
        // the outcome of every delete: the log holds the outcome.
        if let Some(first) = sink.first.lock().unwrap().as_ref() {
            let r = TempDir::new("first-restore");
            copy_dir(&first.0, &r.0);
            sink.put_log(&r.0);
            let c = Store::open(&r.0, Options { strict_log: true, ..manual.clone() }).unwrap_or_else(|e| panic!("{ctx}: a restore from the first backup and the copy of the log sink does not open: {e}"));
            verify(&format!("{ctx} restore from the first backup and the copy of the log sink alone (every accepted write, the outcome of every delete)"), &c, all, &tids, &[]);
            c.close().unwrap();
            FIRST_RESTORES.fetch_add(1, Ordering::Relaxed);
        }
        // The review of ANU-149: an open that decides a delete puts its decision in the log. A delete with no outcome
        // (its search fails, `testing::fail_deletes`: as a process that stops before the outcome), an open that
        // decides it as refused (`testing::REFUSE_AT_OPEN`; a replay with no switch runs it), more writes, then a
        // restore from the first backup and the copy of the log alone. It must give the store.
        if let Some(first) = sink.first.lock().unwrap().as_ref() {
            let (restart, restore) = (TempDir::new("open-decides"), TempDir::new("open-decides-restore"));
            copy_dir(&copy.0, &restart.0);
            let again = CopySink::new("open-decides-sink", Duration::ZERO);
            again.fill(&kept.iter().map(|(q, b)| (*q, b.clone())).collect::<Vec<_>>());
            let with = Options { log_sink: Some(again.clone()), ..manual.clone() };
            let what = DeleteTraces::TraceIds(vec![g.r.pick(&tids).clone()]);
            let c = Store::open(&restart.0, with.clone()).unwrap_or_else(|e| panic!("{ctx}: the crash copy with a copy of its log sink does not open: {e}"));
            testing::fail_deletes(&c, 1);
            assert!(c.delete_traces(&what).is_err(), "{ctx}: testing::fail_deletes did not fail the delete");
            let _ = c.close(); // the store failed: its close gives that error
            testing::REFUSE_AT_OPEN.set(1);
            let c = Store::open(&restart.0, with).unwrap_or_else(|e| panic!("{ctx}: the store whose delete failed does not open: {e}"));
            assert_eq!(testing::REFUSE_AT_OPEN.replace(0), 0, "{ctx}: the open did not decide the delete");
            let mut m = all.clone();
            verify(&format!("{ctx} open that refused a delete with no outcome"), &c, &m, &tids, &[]);
            for _ in 0..1 + g.r.below(4) {
                apply_random_op(g, &c, None, &mut m);
            }
            c.close().unwrap();
            again.check(ctx);
            copy_dir(&first.0, &restore.0);
            again.put_log(&restore.0);
            let c = Store::open(&restore.0, Options { strict_log: true, ..manual.clone() }).unwrap_or_else(|e| panic!("{ctx}: a restore after an open that decided a delete does not open: {e}"));
            verify(&format!("{ctx} restore from the first backup and the copy of the log after an open that decided a delete (the decision of the open, every accepted write)"), &c, &m, &tids, &[]);
            c.close().unwrap();
            let would = all.clone().delete_traces(&what);
            OPEN_DECIDES[0].fetch_add(1, Ordering::Relaxed);
            OPEN_DECIDES[1].fetch_add(usize::from(would.0 > 0 || would.2 > 0), Ordering::Relaxed);
        }
    }
    let torn = TempDir::new("torn");
    copy_dir(&copy.0, &torn.0);
    {
        // The copy holds every accepted write (with a log), or exactly the committed ones (no log). The store may
        // have committed more than the last `commit()` returned: on the timer, or because `max_queued_bytes` of
        // writes were waiting (the memory bound). Then any prefix.
        let c = Store::open(&copy.0, manual.clone()).unwrap();
        let commits_on_its_own = opts.commit_interval.is_some() || opts.max_queued_bytes < 1 << 20;
        let mut m = match (opts.durability, commits_on_its_own) {
            (Durability::None, true) => hist[verify_prefix(&format!("{ctx} crash copy"), &c, hist, &tids)].clone(),
            (Durability::None, false) => {
                verify(&format!("{ctx} crash copy (no log: the last commit)"), &c, &hist[0], &tids, &[]);
                hist[0].clone()
            }
            _ => {
                verify(&format!("{ctx} crash copy (every accepted write)"), &c, all, &tids, &[]);
                all.clone()
            }
        };
        // Go on writing to the copy (record numbers go on), crash it again, open the second copy twice.
        for _ in 0..1 + g.r.below(4) {
            apply_random_op(g, &c, None, &mut m);
        }
        let (copy2, copy3) = (TempDir::new("crash2"), TempDir::new("crash3"));
        if opts.durability != Durability::None {
            crash_copy(&copy.0, &copy2.0);
            copy_dir(&copy2.0, &copy3.0);
        }
        c.commit().unwrap();
        verify(&format!("{ctx} copy, more writes, committed"), &c, &m, &tids, &[]);
        c.close().unwrap();
        if opts.durability != Durability::None {
            for i in 0..2 {
                let c2 = Store::open(&copy2.0, manual.clone()).unwrap();
                verify(&format!("{ctx} copy of the copy, open {i}"), &c2, &m, &tids, &[]);
                c2.close().unwrap();
            }
            // The upgrade in place (gate R): the rebuild of the folder of a crash, with its tail in the write log,
            // gives the store that its open gives.
            // With packs too: the upgrade carries them (gate 9a of ANU-157).
            whole_rebuild(&format!("{ctx} copy of the copy"), &copy3.0, &manual);
            count_whole_rebuild(2);
            let c3 = Store::open(&copy3.0, manual.clone()).unwrap();
            verify(&format!("{ctx} copy of the copy, after a rebuild of the whole store"), &c3, &m, &tids, &[]);
            c3.close().unwrap();
        }
    }
    // A torn last record: opens, equals a prefix, and stays correct after more writes and a reopen.
    if opts.durability != Durability::None && tear_log(&torn.0, &mut g.r) {
        let c = Store::open(&torn.0, manual.clone()).unwrap_or_else(|e| panic!("{ctx}: torn log, open failed: {e}"));
        let i = verify_prefix(&format!("{ctx} torn log"), &c, hist, &tids);
        let mut m = hist[i].clone();
        for _ in 0..1 + g.r.below(3) {
            apply_random_op(g, &c, None, &mut m);
        }
        let again = TempDir::new("torn2");
        crash_copy(&torn.0, &again.0);
        c.close().unwrap();
        let c = Store::open(&again.0, manual).unwrap();
        verify(&format!("{ctx} torn log, more writes, crash again"), &c, &m, &tids, &[]);
        c.close().unwrap();
    }
}

fn copy_dir(src: &Path, dst: &Path) {
    let (src, dst) = (&testing::live(src), &testing::copy_layout(src, dst).unwrap());
    // (`packs`: the pack files of a store with packs, ANU-157. A store with none has no such folder.)
    for sub in ["", "wal", "traces", "packs"] {
        let Ok(entries) = std::fs::read_dir(magpiedb::testing::live(&src).join(sub)) else { continue };
        std::fs::create_dir_all(dst.join(sub)).unwrap();
        for e in entries.flatten() {
            if e.path().is_file() {
                std::fs::copy(e.path(), dst.join(sub).join(e.file_name())).unwrap();
            }
        }
    }
}

/// One random history. `commits` commits over `n_traces` traces, `n_queries` random queries after each commit.
/// From how many spans on a trace is a big one for the stores of this seed (store.rs `Facts`): from its first span,
/// from 6 spans (so it starts small and turns big), or never here (256, the real value).
fn big_from(seed: u64) -> usize {
    [1, 6, 256][(seed / 4 % 3) as usize]
}

/// The size of the blocks of a log record for the stores of this seed (`testing::RECORD_BLOCK`). 0: the size of the
/// product. With MAGPIE_TESTING_RECORD_BLOCK set, that size for every seed. Only in a build with the test feature
/// `test-record-blocks` (`testing::RECORD_BLOCK_SWITCH`): an ordinary build makes every record in blocks of 1 MiB.
fn record_block(seed: u64) -> usize {
    if !testing::RECORD_BLOCK_SWITCH {
        return 0;
    }
    match std::env::var("MAGPIE_TESTING_RECORD_BLOCK").ok().and_then(|v| v.parse().ok()) {
        Some(n) => n,
        None => [0, 64, 0, 700, 0][(seed % 5) as usize],
    }
}

/// `Cfg::cut`: each query of `Gen::cut_needles` alone, as a count, against the reference. Then (gate 4b) the same
/// text next to each key of the span it came from (its trace id, its session, its user), a count and a list, each
/// with the policy `Adaptive`, with the scan, with `Direct` (no fallback) and with `Whole` (`check`, `check_scan`):
/// the direct path tests each live span of the key's list by itself, the input and then the output, each by its
/// own words or, with a pointer, by `holds` on its recipe. A phrase of an output that the input of its span does
/// not hold, in a span whose two texts both point, makes the input test fail and the output test run.
fn check_cut_needles(ctx: &str, st: &Store, m: &State, needles: &[(usize, Text, usize, usize)]) {
    // The live spans with a pointer in both texts (read from the index once, when a phrase of an output needs it).
    let mut both: Option<BTreeSet<(String, String, i64)>> = None;
    for (kind, t, si, which) in needles {
        // The two counts of the kind in `CUTS` (the phrases of gate 4 come after the shapes of pointers).
        let at = if *kind < 6 { 6 + 2 * kind } else { 23 + 2 * (kind - 6) };
        let f = Filter { text: Some(t.clone()), ..Default::default() };
        let (got, want) = (st.count(&f).ok(), m.search(&f, Sort::Newest).map(|v| v.len() as u64));
        if got != want {
            let shown: String = text_of(t).0.chars().take(300).collect();
            panic!("{ctx}: {} ({shown:?}): the store counts {got:?}, the reference {want:?}", CUT_NAMES[at]);
        }
        CUTS[at].fetch_add(1, Ordering::Relaxed);
        CUTS[at + 1].fetch_add((want.unwrap_or(0) > 0) as usize, Ordering::Relaxed);
        // The same query with the scan search: the words on the two sides of a cut are in two values of the stored
        // span, and the scan must put them together.
        let (was, before) = (testing::scan_search(st, true), testing::scan_read(st)[0]);
        let scan = st.count(&f).ok();
        testing::scan_search(st, was);
        if scan != want {
            let shown: String = text_of(t).0.chars().take(300).collect();
            panic!("{ctx}: {} ({shown:?}): THE SCAN SEARCH counts {scan:?}, today's search and the reference {want:?}", CUT_NAMES[at]);
        }
        // counted by its kind, and by the mode of its text as every other query
        let read = (testing::scan_read(st)[0] > before) as usize;
        for row in [7 + kind].into_iter().chain(text_modes(&Q::Count(f.clone()))) {
            SCANS[row][0].fetch_add(1, Ordering::Relaxed);
            SCANS[row][1].fetch_add(read, Ordering::Relaxed);
        }
        // Gate 4b: next to each key of its span.
        let sp = &m.spans[*si];
        let mut case = String::from(["from an input", "from an output"][*which]);
        if *which == 1 && matches!(t, Text::Phrase(_)) && !matches(&f, &Span { output: String::new(), ..sp.clone() }) {
            let both = both.get_or_insert_with(|| {
                let pointed = |x: &testing::TextPieces| x.has_recipe && x.recipe != x.own;
                let all = testing::pieces_of(st).unwrap();
                all.into_iter().filter(|p| p.texts.iter().all(pointed)).map(|p| (p.trace_id, p.span_id, p.started_at)).collect()
            });
            if both.contains(&(sp.trace_id.clone(), sp.span_id.clone(), sp.started_at)) {
                CUTS[31].fetch_add(1, Ordering::Relaxed);
                case.push_str(", not in the input of its span, both texts of the span with a pointer");
            }
        }
        CUTS[29 + which].fetch_add(1, Ordering::Relaxed);
        let keys = [
            Some(Filter { trace_id: Some(sp.trace_id.clone()), ..Default::default() }),
            sp.session_id.clone().map(|x| Filter { session_id: Some(x), ..Default::default() }),
            sp.user_id.clone().map(|x| Filter { user_id: Some(x), ..Default::default() }),
        ];
        for key in keys.into_iter().flatten() {
            // The reference on the spans of the key only: the same answer (a span that matches has the key), with no
            // read of the texts of the other spans.
            let sub = State { spans: m.spans.iter().filter(|s| matches(&key, s)).cloned().collect(), priced: m.priced, ..Default::default() };
            let f = Filter { text: Some(t.clone()), ..key };
            for q in [Q::Count(f.clone()), Q::Search(f, Sort::Newest, 100)] {
                testing::narrow(st, testing::Narrow::Adaptive);
                // Gate 4c: on half of the needles a small T (the key's list is then often longer than T, and the
                // rarest word's lists start the segment when they are shorter, D300), else the T of the code.
                let t = testing::narrow_threshold(st, if si % 2 == 1 { 6 } else { 0 });
                let res = check(st, &sub, &q).map_err(|e| format!("today's search (Adaptive, T {}) gives another answer than the reference\n{e}", if si % 2 == 1 { 6 } else { 1024 })).and_then(|()| check_scan(st, &sub, &q));
                testing::narrow_threshold(st, t);
                testing::narrow(st, testing::Narrow::Adaptive);
                if let Err(e) = res {
                    let shown: String = format!("{q:?}").chars().take(600).collect();
                    panic!("{ctx}: {} ({case}), next to a key of its span: {shown}\n{e}", CUT_NAMES[at]);
                }
            }
        }
    }
}

thread_local! {
    /// The case that this thread runs is a case of `model_two_builds`.
    static TWO_BUILDS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// `model_two_builds`: stores of the older build that were upgraded and checked; of those, with a tail in the write
/// log, stopped between the two commits of a commit, with pieces; and spans with the column of the test format.
static TWO_BUILD_COUNTS: [AtomicUsize; 6] = [const { AtomicUsize::new(0) }; 6];

/// One store of a case of `model_two_builds` (`what`: "crash", the folder as a kill leaves it, or "closed").
/// With MAGPIE_MODEL_KEEP=<folder> (the OLDER build): the store is kept there. With MAGPIE_MODEL_OLD=<folder> (the
/// NEWER build): the store that the older build kept for this seed is upgraded in place, and it must hold a state
/// of `states` (the reference of this run: the same case gives the same writes in both builds), the last one for a
/// closed store or a store with a write log.
fn two_builds(ctx: &str, seed: u64, what: &str, dir: &Path, opts: &Options, states: &[State], tids: &[String]) {
    let name = format!("{seed}-{what}");
    if let Some(keep) = std::env::var_os("MAGPIE_MODEL_KEEP") {
        let to = Path::new(&keep).join(&name);
        match what {
            "crash" => crash_copy(dir, &to),
            _ => copy_dir(dir, &to),
        }
    }
    if let Some(old) = std::env::var_os("MAGPIE_MODEL_OLD") {
        let from = Path::new(&old).join(&name);
        assert!(from.is_dir(), "{ctx}: the older build kept no store at {}", from.display());
        let copy = TempDir::new(&format!("two-{name}"));
        copy_dir(&from, &copy.0);
        let plain = Options { commit_interval: None, log_sink: None, ..opts.clone() };
        let e = Store::open(&copy.0, plain.clone()).err().unwrap_or_else(|| panic!("{ctx}: the store of the older build opened with no upgrade: the two builds have one format"));
        assert!(matches!(e, Error::NeedsUpgrade { .. }), "{ctx}: {e}");
        // A store that the older build left in a generation next to an old store (the test layout 1) has an old
        // copy: the upgrade is refused (one old copy at most) and changes nothing, and after a finalize it runs.
        let report = match upgrade::run(&copy.0, &plain) {
            Err(e) if e.to_string().contains("a store keeps one old copy at most") => {
                upgrade::finalize(&copy.0).unwrap_or_else(|e| panic!("{ctx}: the finalize of the old copy of a store of the older build failed: {e}"));
                TWO_BUILD_COUNTS[5].fetch_add(1, Ordering::Relaxed);
                upgrade::run(&copy.0, &plain)
            }
            r => r,
        }
        .unwrap_or_else(|e| panic!("{ctx}: THE UPGRADE OF THE STORE OF THE OLDER BUILD FAILED: {e}"));
        assert!(report.from < report.to && report.generation >= 2, "{ctx}: {report:?}"); // the older build left the store in its folder, or in a generation
        let st = Store::open(&copy.0, plain).unwrap();
        let i = verify_prefix(ctx, &st, states, tids);
        // A store with a write log holds every accepted write, also after a kill.
        assert!(opts.durability == Durability::None || i + 1 == states.len(), "{ctx}: the upgraded store holds the first {i} of {} writes after the last commit", states.len() - 1);
        for (n, add) in TWO_BUILD_COUNTS.iter().zip([1, (report.tail_records > 0) as usize, report.apart.is_some() as usize, opts.pieces as usize, testing::x_next_count(&st).unwrap() as usize]) {
            n.fetch_add(add, Ordering::Relaxed);
        }
        st.close().unwrap();
    }
}

/// The groups of a bulk load (bulk.rs, ANU-131) for the stores of this seed, in every second case: from the first
/// span of a commit on, or after some text, with one span per group, a few, or many; one worker of a few sleeps, so that
/// groups are ready out of order; a small heap, so that a group has several segments. A load commits by itself only in a
/// store that does so without it too (the reference asks `commits_on_its_own`). A store that makes pieces has them too
/// (`CUT_GROUPS`). A case with a control store and a small queue has none: the groups decide where a store commits, they go off
/// after a second with no write, and the two stores do not work at one speed, so their trace numbers would differ.
fn groups(seed: u64, cfg: Cfg, opts: &Options) -> Option<testing::BulkLimits> {
    let pick = |n: u64, of: u64| (seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (8 * n)) % of;
    let small_queue = opts.max_queued_bytes < 1 << 20;
    (pick(1, 2) == 0 && !(cfg.rebuild && small_queue)).then(|| testing::BulkLimits {
        workers: 1 + pick(2, 4) as usize,
        text_bytes: [1, 500, 5_000][pick(3, 3) as usize],
        held_bytes: [20_000, 1 << 30][pick(4, 2) as usize],
        heap_bytes: [1 << 20, 256 << 20][pick(5, 2) as usize],
        start_bytes: [0, 0, 2_000][pick(6, 3) as usize],
        commit_text: if small_queue && pick(7, 2) == 0 { 3_000 } else { 1 << 40 },
        commit_facts: 1 << 40,
        pieces_bytes: 0,
        commit_log: 1 << 40,
        max_wait_ms: 100,
        slow_ms: pick(2, 3),
        fail_group: 0,
    })
}

/// What the groups of all stores of this run did (`testing::bulk_counts`).
fn print_groups(test: &str) -> [u64; 5] {
    let n: [u64; 5] = std::array::from_fn(|i| testing::BULK_DONE[i].load(Ordering::Relaxed));
    eprintln!("{test}: {} groups of bulk loads, {} segments of them, {} documents taken out of a group by a delete, {} deletes that waited for a group, {} loads", n[0], n[1], n[2], n[3], n[4]);
    n
}

/// The commits of stores that make pieces, of a store that had made groups by then, and the groups of these stores.
static CUT_GROUPS: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// The seeds of `model_seen`, and what its stores did: texts cut, texts with a pointer, texts kept by an upsert, texts
/// written whole because the trace does not share or the hour is PLAIN, traces loaded from the index.
const MODEL_SEEN: std::ops::Range<u64> = 8000..8016;
static SEEN_DONE: [std::sync::atomic::AtomicU64; 5] = [const { std::sync::atomic::AtomicU64::new(0) }; 5];

/// The seeds of `model_rest`. RESTED: the traces that were in the store when it had a rest and that the next commit
/// changed, in stores with pieces and in stores without.
const MODEL_REST: std::ops::Range<u64> = 10_000..10_016;
static RESTED: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// Waits until the store has let go of all that it caches of its traces (`Writer::rest`). Every write is in a commit.
fn wait_for_a_rest(ctx: &str, st: &Store) {
    let start = Instant::now();
    while testing::cached(st) > 0 {
        assert!(start.elapsed() < Duration::from_secs(60), "{ctx}: a quiet store still caches {} traces and rows", testing::cached(st));
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// `least`: the least of the commits, when this test runs alone.
fn print_cut_groups(test: &str, least: u64) {
    let n = CUT_GROUPS.each_ref().map(|n| n.load(Ordering::Relaxed));
    eprintln!("{test}: {} commits of stores with pieces that had made groups, {} groups", n[0], n[1]);
    assert!(std::env::var_os("MODEL_SEED").is_some() || n[0] >= least, "{test}: too few groups of a store with pieces: {n:?}");
}

/// The least of each that `model_small` must make. This test alone (2026-12-12): see the line it prints.
const GROUPS_FLOOR: u64 = 20;

fn run_case(seed: u64, cfg: Cfg, n_traces: usize, commits: usize, n_queries: usize) {
    testing::BIG_TRACE_SPANS.set(big_from(seed)); // every store that this thread opens from here on
    // The read-back of pending spans (ANU-72 build step 3, change 3a-1): every store of the case, the crash copies
    // and the store that an export is loaded into too, keeps a reference for each pending span, and before each of
    // its commits (also the commit of a replay, in `Store::open`) reads every pending span back by its reference
    // and compares it with the span that the writer was given: every field, the costs bit for bit. A span that
    // differs fails the commit, and so the case. `print_read_back` has the counts.
    testing::READ_BACK.set(true);
    // The bytes of a record of the write log are in blocks (ANU-80, `wal::Bytes`): of 1 MiB in the product, which no
    // record of this test fills. In a build with the test feature `test-record-blocks`, for two seeds in five the
    // blocks are small, so that records have many blocks and spans lie over their edges: in the file, in the
    // references, in a crash copy (`cargo test -p magpiedb --features test-record-blocks`, docs/agents/commands.md).
    testing::RECORD_BLOCK.set(record_block(seed));
    // (With `cut` off the option is the default: on, so every case of this file makes pieces, or off in a build with
    // the test feature `pieces-off-default`.)
    // Check 5 (`Cfg::rebuild`): every store that this thread opens from here on marks hours dirty by itself, the
    // crash copies and the store that an export is loaded into too. Such a case says for itself if it cuts: half
    // of the seeds of `model_rebuild` do, whatever the switch of the whole run is.
    testing::DIRTY.set(if !cfg.rebuild { 0 } else if seed % 4 == 0 { 1 } else { seed });
    // The stores of `model_rest` have a "minute" of 1 ms, so a rest comes 15 ms after a write. Nothing else takes their
    // traces out of the cache.
    let rests = MODEL_REST.contains(&seed);
    testing::REST_MS.set(rests as u64);
    let opts = match cfg.cut || cfg.rebuild || rests {
        true => Options { pieces: cfg.cut, ..opts_for(seed) },
        false => opts_for(seed),
    };
    let opts = if rests { Options { trace_cache_spans: Options::default().trace_cache_spans, ..opts } } else { opts };
    let opts = Options { pack_after: (cfg.packs && seed % 3 == 0).then_some(Duration::from_millis(1)), ..opts };
    testing::BULK.set(groups(seed, cfg, &opts));
    // A case of `model_cut` and `model_rebuild` cuts every long text, also one that nothing repeats. `model_seen`, and
    // every other test of this file with the option on by default, cuts as the product does (`src/seen.rs`).
    testing::CUT_ALL.set(cfg.cut && !MODEL_SEEN.contains(&seed));
    // Half of these stores have no room for the tables of their traces (D677): they go after each batch, or after every
    // third one, and the facts stay. The next text that repeats loads them again, in the middle of a commit or not.
    testing::PUSH_OUT.set(if cfg.cut { [0, 1, 0, 3][seed as usize / 4 % 4] } else { 0 });
    PIECES_CHECK.set(cfg.cut || opts.pieces);
    CASE_KINDS.set([cfg.cut, cfg.big_traces, cfg.json, opts.trace_cache_spans <= 3]);
    let ctx = |c: usize, what: &str| format!("seed {seed} cfg {cfg:?} opts {opts:?} groups {:?} big traces from {} spans, commit {c} {what}", groups(seed, cfg, &opts), big_from(seed));
    let dir = TempDir::new(&format!("{seed}"));
    let mut g = Gen::new(seed, cfg, n_traces);
    let mut m = Model::default();
    (m.cur.priced, m.vis.priced) = (opts.prices.is_some(), opts.prices.is_some());
    // The store of the case (and no other store of it) gives a copy of its log to a sink, when it has a log
    // (ANU-122): every write waits for it, and the crash checks open a crash copy with the sink's files as its log.
    // For one seed in three the sink has a rate limit of 2 ms (`ready_at`, H7): the store waits for its moment
    // before it takes the records that wait.
    let linger = if seed % 3 == 1 { Duration::from_millis(2) } else { Duration::ZERO };
    let sink = (opts.durability != Durability::None).then(|| CopySink::new(&format!("{seed}-sink"), linger));
    let sinked = |o: Options| Options { log_sink: sink.clone().map(|s| s as std::sync::Arc<dyn LogSink>), ..o };
    let mut st = Store::open(&dir.0, sinked(opts.clone())).unwrap();
    let mut pack_rng = Rng::new(seed ^ 0x9ac4);
    // The cases of deletes refused at their turn: a backup of the new store, for a restore from it and the copy of the
    // log alone at each crash check (ANU-149).
    if let (Some(sink), true) = (&sink, cfg.refuse_pct > 0) {
        let first = TempDir::new(&format!("{seed}-first"));
        assert_eq!(st.backup(&first.0).unwrap().wal_seq, 0, "the first backup of a new store");
        std::fs::create_dir_all(testing::live(&first.0).join("wal")).unwrap(); // a backup has no log folder
        *sink.first.lock().unwrap() = Some(first);
    }
    // A reopen comes with other doc store settings: they hold for new files only, and no answer may change.
    let reopen = Options {
        compression: if seed % 5 == 0 { Compression::Zstd(9) } else { Compression::Lz4 },
        docstore_block_bytes: [200, 1 << 20, 16_384][(seed / 7 % 3) as usize],
        ..opts.clone()
    };
    // The control store of check 5: the same calls in the same order, the same commits and reopens, no rebuild
    // and no cut. (It keeps references too, as every store of this file: the two then commit at the same writes
    // when `max_queued_bytes` makes them commit.)
    let control_dir = TempDir::new(&format!("{seed}-control"));
    let open_control = |o: &Options| {
        let dirty = testing::DIRTY.replace(0);
        let c = Store::open(&control_dir.0, Options { pieces: false, ..o.clone() }).unwrap();
        testing::DIRTY.set(dirty);
        c
    };
    let mut control: Option<Store> = cfg.rebuild.then(|| open_control(&opts));
    let mut done_before = [0; 5];
    // After a commit of both: the same documents. The trace numbers too, but for two stores with a commit timer
    // (a trace that is deleted and written again keeps its number only when no commit came between the two).
    let same_documents = |c: usize, what: &str, st: &Store, control: &Option<Store>| {
        let Some(control) = control else { return };
        match documents::same_documents(st, control, opts.commit_interval.is_none()) {
            Ok(n) => {
                REBUILT_DOCS[0].fetch_add(n[0], Ordering::Relaxed);
                REBUILT_DOCS[1].fetch_add(n[1], Ordering::Relaxed);
            }
            Err(e) => panic!("{}: THE DOCUMENTS OF THE STORE WITH FORCED REBUILDS ARE NOT THOSE OF THE CONTROL STORE: {e}", ctx(c, what)),
        }
    };
    for c in 0..commits {
        // hist[i]: the last commit plus the first i writes since
        let mut hist = vec![m.vis.clone()];
        let mut rested = rests && g.r.chance(75);
        if rested {
            log!("REST");
            wait_for_a_rest(&ctx(c, "a rest"), &st);
        }
        for _ in 0..1 + g.r.below(8) {
            if rests && g.r.chance(10) {
                log!("PAUSE"); // with writes that no commit holds a rest takes only the tables
                std::thread::sleep(Duration::from_millis(20));
            }
            let op = apply_random_op(&mut g, &st, control.as_ref(), &mut m.cur);
            hist.extend(op.between);
            hist.push(m.cur.clone());
            if op.committed {
                // A drop or a delete commits what was written before it, and itself: the history starts again here.
                count_moves(&opts, &m.vis, &m.cur);
                count_previews(&m.vis, &m.cur);
                m.vis = m.cur.clone();
                hist = vec![m.vis.clone()];
                rested = false;
                verify(&ctx(c, "after a call that commits (drop_before, delete_traces)"), &st, &m.vis, &g.tids, &[]);
                same_documents(c, "after a call that commits (drop_before, delete_traces)", &st, &control);
            }
        }
        match g.r.below(8) {
            // Close or drop with uncommitted work: both commit it.
            0 => {
                if g.r.chance(50) {
                    log!("REOPEN after close");
                    st.close().unwrap();
                } else {
                    log!("REOPEN after drop");
                    drop(st);
                }
                // One reopen in four of a cut case writes whole texts from here on: the store then holds texts of both
                // kinds.
                let pieces = if cfg.cut { g.r.chance(75) } else { reopen.pieces };
                st = Store::open(&dir.0, sinked(Options { pieces, ..reopen.clone() })).unwrap();
                if let Some(old) = control.take() {
                    old.close().unwrap();
                    control = Some(open_control(&reopen));
                }
                count_moves(&opts, &m.vis, &m.cur);
                count_previews(&m.vis, &m.cur);
                m.vis = m.cur.clone();
                verify(&ctx(c, "reopened with uncommitted writes"), &st, &m.vis, &g.tids, &[]);
                same_documents(c, "reopened with uncommitted writes", &st, &control);
            }
            // (Two times as often in a case of `model_rebuild`: each is a replay with rebuilds.)
            // Not in `model_two_builds`: the crash checks take random numbers by what a kill left in the log (a
            // matter of timing), and the two builds must make the same writes from one seed. (Seen: the same seed
            // in one build gave another list of operations in 1 run of 5.)
            n if (n == 1 || (cfg.rebuild && n == 2)) && !TWO_BUILDS.get() => {
                JSON_MADE[2].fetch_add(cfg.json as usize, Ordering::Relaxed);
                crash_checks(&ctx(c, "crash"), &dir.0, &opts, &hist, &mut g, sink.as_deref())
            }
            _ => {}
        }
        log!("C");
        st.commit().unwrap();
        if let Some(control) = &control {
            control.commit().unwrap();
        }
        same_documents(c, "after commit", &st, &control);
        if cfg.packs {
            pack_some(&ctx(c, "the pack job after a commit"), &st, &mut pack_rng);
        }
        if opts.pieces && testing::bulk_counts(&st)[0] > 0 {
            CUT_GROUPS[0].fetch_add(1, Ordering::Relaxed);
            CUT_GROUPS[1].fetch_add(testing::bulk_counts(&st)[0], Ordering::Relaxed);
        }
        if MODEL_SEEN.contains(&seed) {
            // (The counts are those of the open store: after a reopen they start again.)
            let c = testing::piece_counts(&st);
            for (i, (n, was)) in [c[0], c[1], c[20], c[10] + c[12], c[24]].into_iter().zip(&mut done_before).enumerate() {
                SEEN_DONE[i].fetch_add(if n < *was { n } else { n - *was }, Ordering::Relaxed);
                *was = n;
            }
        }
        count_moves(&opts, &m.vis, &m.cur);
        count_previews(&m.vis, &m.cur);
        if rested {
            let (old, now) = (m.vis.by_trace(), m.cur.by_trace());
            let changed = old.iter().filter(|(t, spans)| now.get(*t).is_some_and(|n| n != *spans)).count();
            RESTED[!opts.pieces as usize].fetch_add(changed, Ordering::Relaxed);
        }
        m.vis = m.cur.clone();
        if cfg.cut {
            g.cut_needles(&m.vis);
            check_cut_needles(&ctx(c, "after commit"), &st, &m.vis, &g.needles);
        }
        let qs = g.queries(&m.vis, n_queries);
        if cfg.packs && !testing::packs(&st).is_empty() {
            PACKS_TEXT[0].fetch_add(qs.iter().filter(|q| asks_text(&q.json())).count(), Ordering::Relaxed);
        }
        verify(&ctx(c, "after commit"), &st, &m.vis, &g.tids, &qs);
        if (seed + c as u64) % 3 == 0 {
            round_trip(&ctx(c, "export loaded into an empty store"), &st, &m.vis, &g.tids, &qs, &opts);
        }
        match g.r.below(20) {
            0 => {
                log!("REOPEN");
                st.close().unwrap();
                let pieces = if cfg.cut { g.r.chance(75) } else { reopen.pieces };
                st = Store::open(&dir.0, sinked(Options { pieces, ..reopen.clone() })).unwrap();
                if let Some(old) = control.take() {
                    old.close().unwrap();
                    control = Some(open_control(&reopen));
                }
                verify(&ctx(c, "reopened"), &st, &m.vis, &g.tids, &qs);
                same_documents(c, "reopened", &st, &control);
            }
            // The upgrade in place (gate R, docs/DESIGN-UPGRADE.md B12): the whole store is rebuilt into a new
            // generation folder, and every check of the model holds after it. One time in two with an undo first
            // (the store is the source again, with every answer) and a second rebuild. Not in a case with a control
            // store (`Cfg::rebuild`): its documents are compared one by one, and a rebuilt store has new trace
            // numbers. (The numbers 2 and 3 did nothing before: the cases take the same random numbers as before.)
            n @ (2 | 3) if control.is_none() => {
                log!("REBUILD of the whole store");
                st.close().unwrap();
                // With the log sink of the case (ANU-122), as every open of this store: the rebuild gives the sink
                // the records that it lacks, and the opens after it find a copy with no gap.
                whole_rebuild(&ctx(c, "rebuild"), &dir.0, &sinked(reopen.clone()));
                if n == 3 {
                    let ro = Store::open(&dir.0, Options { read_only: true, ..opts.clone() }).unwrap();
                    verify(&ctx(c, "rebuilt (read-only, before the undo)"), &ro, &m.vis, &g.tids, &[]);
                    drop(ro);
                    let report = upgrade::undo(&dir.0, false).unwrap_or_else(|e| panic!("{}: {e}", ctx(c, "the undo of a rebuild failed")));
                    assert_eq!(report.writes_lost, 0, "{}", ctx(c, "undo"));
                    let back = Store::open(&dir.0, sinked(reopen.clone())).unwrap();
                    verify(&ctx(c, "after the undo of a rebuild"), &back, &m.vis, &g.tids, &qs);
                    back.close().unwrap();
                    whole_rebuild(&ctx(c, "rebuild after an undo"), &dir.0, &sinked(reopen.clone()));
                }
                count_whole_rebuild((n - 2) as usize);
                st = Store::open(&dir.0, sinked(Options { pieces: cfg.cut || reopen.pieces, ..reopen.clone() })).unwrap();
                verify(&ctx(c, "after a rebuild of the whole store"), &st, &m.vis, &g.tids, &qs);
            }
            1 => {
                // A second writer is refused; a read-only store sees the same data and refuses every write.
                assert!(Store::open(&dir.0, opts.clone()).is_err(), "{}", ctx(c, "second writer opened"));
                let ro = Store::open(&dir.0, Options { read_only: true, ..opts.clone() }).unwrap();
                verify(&ctx(c, "read-only"), &ro, &m.vis, &g.tids, &qs);
                let sp = Span::new("x", "y", "tool_call", 0);
                assert!(matches!(ro.write(vec![sp.clone()]), Err(Error::ReadOnly)));
                assert!(matches!(ro.upsert(vec![sp]), Err(Error::ReadOnly)));
                assert!(matches!(ro.write_scores(vec![Score::new("x", "n", 1.0, 0)]), Err(Error::ReadOnly)));
                assert!(matches!(ro.delete_trace("x"), Err(Error::ReadOnly)));
                assert!(matches!(ro.drop_before(0), Err(Error::ReadOnly)));
                assert!(matches!(ro.delete_user("u1"), Err(Error::ReadOnly)));
                assert!(matches!(ro.purge_deleted(), Err(Error::ReadOnly)));
                assert!(matches!(ro.commit(), Err(Error::ReadOnly)));
                ro.close().unwrap();
                // What an uploader gets (docs/S3.md): the current commit point, its files copied in the hook (a
                // merge may delete them right after), opens on two folders as exactly this commit. With packs: the
                // point names each pack file (gate 9a of ANU-157), and the copy reads every packed text.
                let up = TempDir::new("point");
                let (to, src) = (up.0.clone(), testing::live(&dir.0));
                let copied = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let once = copied.clone();
                st.on_commit(move |cp| {
                    if once.swap(true, Ordering::Relaxed) {
                        return; // only the point of now; later commits are not checked here
                    }
                    for f in cp.files().unwrap() {
                        std::fs::create_dir_all(to.join(&f).parent().unwrap()).unwrap();
                        std::fs::copy(magpiedb::testing::live(&src).join(&f), to.join(&f)).unwrap();
                    }
                    std::fs::write(to.join("traces/meta.json"), &cp.traces_meta).unwrap();
                    std::fs::write(to.join("meta.json"), &cp.spans_meta).unwrap();
                })
                .unwrap();
                assert!(copied.load(Ordering::Relaxed), "{}", ctx(c, "on_commit gave no point at once"));
                let folder = |p: PathBuf| tantivy::directory::MmapDirectory::open(p).unwrap();
                let on = Store::open_on(folder(magpiedb::testing::live(&up.0)), folder(magpiedb::testing::live(&up.0).join("traces"))).unwrap();
                verify(&ctx(c, "commit point on folders"), &on, &m.vis, &g.tids, &qs);
                assert!(matches!(on.write(vec![Span::new("x", "y", "tool_call", 0)]), Err(Error::ReadOnly)));
                on.refresh().unwrap();
                verify(&ctx(c, "commit point on folders, refreshed"), &on, &m.vis, &g.tids, &[]);
            }
            _ => {}
        }
    }
    // The test of two builds (`model_two_builds`): three more writes that no commit holds, and the folder as a
    // kill leaves it; then the closed store. The older build keeps both folders; the newer build upgrades them in
    // place and checks them against the reference of ITS run of the same case.
    let two = TWO_BUILDS.get();
    if two {
        let mut hist = vec![m.vis.clone()];
        for _ in 0..3 {
            let op = apply_random_op(&mut g, &st, control.as_ref(), &mut m.cur);
            hist.extend(op.between);
            hist.push(m.cur.clone());
            if op.committed {
                m.vis = m.cur.clone();
                hist = vec![m.vis.clone()];
            }
        }
        two_builds(&ctx(commits, "two builds, the folder of a kill"), seed, "crash", &dir.0, &opts, &hist, &g.tids);
        st.commit().unwrap();
        m.vis = m.cur.clone();
    }
    st.close().unwrap();
    if two {
        two_builds(&ctx(commits, "two builds, the closed store"), seed, "closed", &dir.0, &opts, std::slice::from_ref(&m.vis), &g.tids);
    }
    if let Some(sink) = &sink {
        sink.check(&ctx(commits, "the log sink at the end"));
    }
    if let Some(control) = control {
        control.close().unwrap();
    }
    for (total, n) in INSIDE_MADE.iter().zip(g.inside) {
        total.fetch_add(n, Ordering::Relaxed);
    }
}

/// What the commits of all cases did to traces that were in the store before the commit and kept all their span
/// ids: a span that the last commit held was replaced by `upsert`, and with it the summary moved in a way that a
/// summary kept from commit to commit (trace.rs `Running`) must follow. Counted only for stores that keep the trace
/// in the cache and have no commit timer, and for traces that are big ones there (`big_from`). The last three: a trace lost a span id and is still there (deleted and
/// written again, or cut by a drop); a trace went whole; a span was replaced twice in one `upsert` call.
static MOVES: [AtomicUsize; 13] = [const { AtomicUsize::new(0) }; 13];
const MOVE_NAMES: [&str; 13] = [
    "a committed span replaced",
    "the root span replaced",
    "another span is the root after",
    "the start of the trace moved later",
    "the end of the trace moved earlier or went",
    "the first token of the trace moved later or went",
    "the user of the trace changed",
    "the session of the trace changed",
    "the input tokens of the trace went down",
    "a replaced span had a twin (the same id written twice by write)",
    "a trace lost a span id and is still there",
    "a trace went whole",
    "a span replaced twice in one upsert call",
];
/// The most spans of one trace at a commit, all cases.
static LARGEST_TRACE: AtomicUsize = AtomicUsize::new(0);

fn count_moves(opts: &Options, vis: &State, cur: &State) {
    let big_from = testing::BIG_TRACE_SPANS.get();
    if opts.trace_cache_spans < 50 || opts.commit_interval.is_some() {
        return;
    }
    let (before, after) = (vis.by_trace(), cur.by_trace());
    for (tid, old) in &before {
        if old.len() < big_from {
            continue; // a small trace for this store: its summary is made from all its spans
        }
        LARGEST_TRACE.fetch_max(old.len(), Ordering::Relaxed);
        let Some(new) = after.get(tid) else {
            MOVES[11].fetch_add(1, Ordering::Relaxed);
            continue;
        };
        let of = |v: &[&Span], id: &str| -> Vec<Span> { v.iter().filter(|s| s.span_id == id).map(|s| (*s).clone()).collect() };
        let ids: BTreeSet<&str> = old.iter().map(|s| s.span_id.as_str()).collect();
        if ids.iter().any(|id| of(new, id).is_empty()) {
            MOVES[10].fetch_add(1, Ordering::Relaxed);
            continue;
        }
        // `write` of a span id that is there adds a twin behind the old ones; `upsert` leaves one new version.
        let replaced: Vec<&str> = ids.iter().copied().filter(|id| !of(new, id).starts_with(&of(old, id))).collect();
        if replaced.is_empty() {
            continue;
        }
        let (a, b) = (summarize(tid, old), summarize(tid, new));
        let first_token = |t: &TraceRef| t.time_to_first_token_ms.map(|ms| t.started_at as i128 + ms as i128);
        let hit = [
            true,
            replaced.contains(&a.root_span_id.as_str()),
            a.root_span_id != b.root_span_id,
            b.started_at > a.started_at,
            a.ended_at.is_some() && b.ended_at < a.ended_at,
            first_token(&a).is_some_and(|t| first_token(&b).is_none_or(|u| u > t)),
            a.user_id != b.user_id,
            a.session_id != b.session_id,
            b.input_tokens < a.input_tokens,
            replaced.iter().any(|id| of(old, id).len() > 1),
        ];
        for (n, h) in MOVES.iter().zip(hit) {
            n.fetch_add(usize::from(h), Ordering::Relaxed);
        }
    }
}

/// What the commits of all cases did to the previews of traces (ANU-71). The first three count traces after a
/// commit; the others count what a commit changed in a trace that was there before it. A generator that can make a
/// shape is not proof that it does: `model_small` fails when one of them is rare.
static PREVIEW_MOVES: [AtomicUsize; 12] = [const { AtomicUsize::new(0) }; 12];
const PREVIEW_MOVE_NAMES: [&str; 12] = [
    "a preview text longer than a summary keeps",
    "a preview text of the kept length, or one character more or less",
    "characters of several bytes on both sides of the cut",
    "a root came later (the trace had no span without a parent)",
    "the root was written again and is still the root",
    "the text of the root changed",
    "the root has no input, and another span gives it than before",
    "the root has no output, and another span gives it than before",
    "a span of an earlier commit, not written again, starts to give a preview",
    "a trace with a preview went whole",
    "a trace lost a span id, is still there, and a preview changed",
    "the first input or the last output of a session row changed",
];

fn count_previews(vis: &State, cur: &State) {
    const KEPT: usize = KEPT_PREVIEW_CHARS;
    let hit = |i: usize, yes: bool| {
        PREVIEW_MOVES[i].fetch_add(usize::from(yes), Ordering::Relaxed);
    };
    let (before, after) = (vis.by_trace(), cur.by_trace());
    let id = |s: Option<&Span>| s.map(|s| s.span_id.clone());
    for (tid, new) in &after {
        let (i, o) = text_sources(new);
        let texts: Vec<&String> = [i.map(|s| &s.input), o.map(|s| &s.output)].into_iter().flatten().collect();
        hit(0, texts.iter().any(|t| t.chars().count() > KEPT));
        hit(1, texts.iter().any(|t| t.chars().count().abs_diff(KEPT) <= 1));
        hit(2, texts.iter().any(|t| t.chars().skip(KEPT - 1).take(2).filter(|c| c.len_utf8() > 1).count() == 2));
        let Some(old) = before.get(tid) else { continue };
        let (r0, r1) = (root_of(old), root_of(new));
        let no_parent = |v: &[&Span]| v.iter().any(|s| s.parent_span_id.is_none());
        hit(3, !no_parent(old) && no_parent(new));
        hit(4, r0.span_id == r1.span_id && r0 != r1);
        hit(5, r0.span_id == r1.span_id && (r0.input != r1.input || r0.output != r1.output));
        let (i0, o0) = text_sources(old);
        hit(6, r1.input.is_empty() && i.is_some() && id(i) != id(i0));
        hit(7, r1.output.is_empty() && o.is_some() && id(o) != id(o0));
        let as_before = |s: &Span| old.iter().any(|x| *x == s);
        hit(8, i.is_some_and(|s| as_before(s) && id(i) != id(i0)) || o.is_some_and(|s| as_before(s) && id(o) != id(o0)));
        let lost = old.iter().any(|s| !new.iter().any(|x| x.span_id == s.span_id));
        hit(10, lost && trace_texts(old, KEPT) != trace_texts(new, KEPT));
    }
    for (tid, old) in &before {
        hit(9, !after.contains_key(tid) && trace_texts(old, 1) != (String::new(), String::new()));
    }
    let (s0, s1) = (vis.sessions(), cur.sessions());
    for (sid, new) in &s1 {
        hit(11, s0.get(sid).is_some_and(|old| (&old.session.first_input, &old.session.last_output) != (&new.session.first_input, &new.session.last_output)));
    }
}

fn print_previews(test: &str) -> [usize; 12] {
    let n: [usize; 12] = std::array::from_fn(|i| PREVIEW_MOVES[i].load(Ordering::Relaxed));
    let list: Vec<String> = PREVIEW_MOVE_NAMES.iter().zip(n).map(|(name, n)| format!("{name}: {n}")).collect();
    eprintln!("{test}: previews at the commits so far, all tests of this run: {}", list.join("; "));
    n
}

fn print_moves(test: &str) -> [usize; 13] {
    let n: [usize; 13] = std::array::from_fn(|i| MOVES[i].load(Ordering::Relaxed));
    let list: Vec<String> = MOVE_NAMES.iter().zip(n).map(|(name, n)| format!("{name}: {n}")).collect();
    eprintln!("{test}: commits that moved a kept summary so far, all tests of this run: {}; the largest trace at a commit had {} spans", list.join("; "), LARGEST_TRACE.load(Ordering::Relaxed));
    n
}

fn ids(v: &[Span]) -> Vec<(&str, &str, Option<&str>, i64)> {
    v.iter().map(|s| (s.trace_id.as_str(), s.span_id.as_str(), s.parent_span_id.as_deref(), s.started_at)).collect()
}

/// What the drops of all cases did: calls, spans dropped, traces dropped, traces cut, segments removed whole.
/// `Cfg::json`: spans made with a reserved key in their attributes, in their events; crash checks of such a case
/// (each opens a copy of the store, which applies the write log again).
static JSON_MADE: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

/// `Cfg::rebuild`: documents of a store with forced rebuilds that were compared with the control store's, as they
/// are (no pieces: every rebuilt one), and in their whole form (still with pieces).
static REBUILT_DOCS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

thread_local! {
    /// The case of this thread can hold pointers (`Cfg::cut`, or the option on by default):
    /// `check_state` checks the invariants of pieces (`invariants::check`) in every store it is given.
    static PIECES_CHECK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// What `invariants::check` saw in all the checks of this run (`invariants::Seen`).
static PIECES_SEEN: [AtomicUsize; 10] = [const { AtomicUsize::new(0) }; 10];
const SEEN_NAMES: [&str; 10] = [
    "spans checked",
    "texts with a pointer",
    "pointer pieces",
    "seams",
    "stitches",
    "glued pairs",
    "stored previews",
    "texts with a pointer and an empty W",
    "texts of pointers only",
    "two pointer pieces next to each other with two owners",
];

/// The counts of the pointer writer (`testing::PIECES_DONE`, all stores of this run) and of the invariant checks.
/// Each is printed.
fn print_pieces(test: &str) -> ([u64; 32], [usize; 10]) {
    let done = testing::PIECES_DONE.each_ref().map(|n| n.load(Ordering::Relaxed));
    for (name, n) in testing::PIECE_NAMES.iter().zip(done) {
        eprintln!("{test}, the pointer writer: {name}: {n}");
    }
    let seen = PIECES_SEEN.each_ref().map(|n| n.load(Ordering::Relaxed));
    for (name, n) in SEEN_NAMES.iter().zip(seen) {
        eprintln!("{test}, the invariant checks saw: {name}: {n}");
    }
    (done, seen)
}

/// The least number of spans read back and compared, for each of the first five names of `READ_BACK_NAMES`, in
/// `model_small` and in `model_cut`.
const READ_BACK_FLOOR: u64 = 30;

static DROPS: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];

/// What the read-back of pending spans did in every store of this process so far (`testing::READ_BACK`).
fn print_read_back(test: &str) -> [u64; 6] {
    let n = testing::READ_BACK_DONE.each_ref().map(|n| n.load(Ordering::Relaxed));
    for (name, n) in testing::READ_BACK_NAMES.iter().zip(n) {
        eprintln!("{test}, {name}: {n}");
    }
    n
}

fn print_drops(test: &str) {
    let [calls, spans, traces, cut, segments] = [0, 1, 2, 3, 4].map(|i| DROPS[i].load(Ordering::Relaxed));
    eprintln!("{test}: drop_before so far, all tests of this run: {calls} calls, {spans} spans dropped, {traces} traces dropped, {cut} traces cut, {segments} segments removed whole");
}

/// What the deletes of all cases did, by kind (user, session, id list, filter): calls, calls refused, calls that
/// removed a trace, traces, spans and scores removed, traces left after the call.
static DELETES: [[AtomicUsize; 7]; 4] = [const { [const { AtomicUsize::new(0) }; 7] }; 4];
/// The purges: calls, segments written again, deleted documents that left the files.
static PURGES: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
/// The deletes that the writer refused at its turn (`Cfg::refuse_pct`, D322), by kind: calls, and those of them that
/// would have removed a trace or a score if they had run.
static REFUSED_AT_TURN: [[AtomicUsize; 2]; 4] = [const { [const { AtomicUsize::new(0) }; 2] }; 4];

fn print_deletes(test: &str) {
    for (kind, row) in ["user", "session", "id list", "filter"].iter().zip(&DELETES) {
        let [calls, refused, hit, traces, spans, scores, left] = [0, 1, 2, 3, 4, 5, 6].map(|i| row[i].load(Ordering::Relaxed));
        eprintln!("{test}: delete_traces by {kind} so far, all tests of this run: {calls} calls, {refused} refused, {hit} removed a trace, {traces} traces, {spans} spans, {scores} scores removed, {left} traces left after them");
    }
    let [calls, segments, docs] = [0, 1, 2].map(|i| PURGES[i].load(Ordering::Relaxed));
    eprintln!("{test}: purge_deleted so far: {calls} calls, {segments} segments written again, {docs} deleted documents removed");
}

/// Scores made as a twin of a score that is there (the same target, name and source): with another author; with
/// another eval id; with the same key (a replace).
static TWINS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

/// Scores on a session, all cases: written; removed by a delete that names their session; removed by a delete that
/// took the last trace of their session and does not name it; removed by a drop; and, of the second number, those
/// whose session had no trace when the delete came (only its name says that they go).
static SESSION_SCORES: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];

fn on_sessions(m: &State) -> usize {
    m.scores.keys().filter(|k| !k[4].is_empty()).count()
}

fn print_session_scores(test: &str) -> [usize; 5] {
    let n = [0, 1, 2, 3, 4].map(|i| SESSION_SCORES[i].load(Ordering::Relaxed));
    eprintln!("{test}: scores on a session so far, all tests of this run: {} written, {} removed by a delete of their session ({} of them on a session with no trace), {} by a delete that took the last trace of their session, {} by a drop that did", n[0], n[1], n[4], n[2], n[3]);
    let t = [0, 1, 2].map(|i| TWINS[i].load(Ordering::Relaxed));
    eprintln!("{test}: twins of a score so far: {} with another author, {} with another eval id, {} with the same key (a replace)", t[0], t[1], t[2]);
    n
}

/// A `delete_traces` of a random kind, sometimes with a `purge_deleted` after it.
fn apply_delete(g: &mut Gen, st: &Store, ctl: Option<&Store>, cur: &mut State) -> Applied {
    let (kind, what) = match g.r.below(10) {
        0..=2 => (0, DeleteTraces::UserId(g.val(USERS))),
        3 | 4 => {
            // The session: one of the names, or one that has a score on it (it may have no trace: then only the
            // name of the session says that its scores go).
            let scored: Vec<String> = cur.scores.keys().filter(|k| !k[4].is_empty()).map(|k| k[4].clone()).collect();
            let id = if !scored.is_empty() && g.r.chance(50) { g.r.pick(&scored).clone() } else { g.val(SESSIONS) };
            (1, DeleteTraces::SessionId(id))
        }
        5 | 6 => (2, DeleteTraces::TraceIds((0..g.r.below(4)).map(|_| if g.r.chance(10) { g.orphan.clone() } else { g.some_tid() }).collect())),
        _ => {
            let mut tf = g.trace_filter(cur, 2);
            both_sides(&mut tf);
            // With packs most of these deletes have a condition on the text: packed rows say which traces go.
            if g.cfg.packs && g.r.chance(80) {
                tf.any_span.push(Filter { text: Some(g.query_text()), ..Default::default() });
            }
            (3, DeleteTraces::Filter(tf))
        }
    };
    if g.cfg.packs && !testing::packs(st).is_empty() && asks_text(&serde_json::to_value(&what).unwrap()) {
        PACKS_TEXT[1].fetch_add(1, Ordering::Relaxed);
    }
    log!("X {}", serde_json::to_string(&what).unwrap());
    let count = |i: usize, n: u64| DELETES[kind][i].fetch_add(n as usize, Ordering::Relaxed);
    count(0, 1);
    let refused = match &what {
        DeleteTraces::UserId(id) | DeleteTraces::SessionId(id) => id.is_empty(),
        DeleteTraces::TraceIds(_) => false,
        DeleteTraces::Filter(tf) => !valid_trace(tf) || serde_json::to_value(tf).unwrap() == serde_json::to_value(TraceFilter::default()).unwrap(),
    };
    // D322 (`Cfg::refuse_pct`): the writer refuses this delete at its turn. Only a delete that reaches the writer:
    // one that is refused at the call, or done at the call (an empty list of ids), leaves the switch set.
    let reaches = !refused && !matches!(&what, DeleteTraces::TraceIds(ids) if ids.is_empty());
    if g.cfg.refuse_pct > 0 && reaches && g.r.chance(g.cfg.refuse_pct) {
        log!("X refused at its turn");
        for s in [Some(st), ctl].into_iter().flatten() {
            assert_eq!(testing::refuse_deletes(s, 1), 0, "a switch was left set");
            let got = s.delete_traces(&what);
            assert!(matches!(got, Err(Error::InvalidQuery(_))), "delete_traces({what:?}), refused at its turn, must give the error of the query, got {got:?}");
            assert_eq!(testing::refuse_deletes(s, 0), 0, "delete_traces({what:?}) did not reach the writer");
        }
        // What the delete would take if a later open ran it: the reference keeps every trace.
        let would = cur.clone().delete_traces(&what);
        for (i, n) in [(0, 1), (1, usize::from(would.0 > 0 || would.2 > 0))] {
            REFUSED_AT_TURN[kind][i].fetch_add(n, Ordering::Relaxed);
        }
        // The writer committed the writes before the delete, and then past its record.
        return Applied { between: None, committed: true };
    }
    let got = st.delete_traces(&what);
    if let (false, Some(c)) = (refused, ctl) {
        c.delete_traces(&what).unwrap_or_else(|e| panic!("delete_traces({what:?}) failed in the control store: {e}"));
    }
    if refused {
        assert!(matches!(got, Err(Error::InvalidQuery(_))), "delete_traces({what:?}) must be refused, got {got:?}");
        count(1, 1);
        return Applied { between: None, committed: false };
    }
    let got = got.unwrap_or_else(|e| panic!("delete_traces({what:?}) failed: {e}"));
    let before = on_sessions(cur);
    let no_trace = matches!(&what, DeleteTraces::SessionId(id) if !cur.session_ids().contains(id));
    let want = cur.delete_traces(&what);
    SESSION_SCORES[if kind == 1 { 1 } else { 2 }].fetch_add(before - on_sessions(cur), Ordering::Relaxed);
    if no_trace {
        SESSION_SCORES[4].fetch_add(before - on_sessions(cur), Ordering::Relaxed);
    }
    assert_eq!((got.traces_deleted, got.spans_deleted, got.scores_deleted), want, "delete_traces({what:?}) reported {got:?}");
    for (i, n) in [(2, u64::from(want.0 > 0)), (3, want.0), (4, want.1), (5, want.2), (6, cur.by_trace().len() as u64)] {
        count(i, n);
    }
    // An empty list is done before it reaches the writer: no commit.
    let mut committed = !matches!(&what, DeleteTraces::TraceIds(ids) if ids.is_empty());
    if g.r.chance(30) {
        log!("P");
        let p = st.purge_deleted().unwrap_or_else(|e| panic!("purge_deleted failed: {e}"));
        if let Some(c) = ctl {
            c.purge_deleted().unwrap_or_else(|e| panic!("purge_deleted failed in the control store: {e}"));
        }
        let dead: Vec<SegmentInfo> = st.segments().unwrap().into_iter().filter(|s| s.deleted_docs > 0).collect();
        assert!(p.segments_with_deleted == 0 && dead.is_empty(), "purge_deleted left deleted documents: {p:?} {dead:?}");
        // Gate 8 of the packs: after a purge no pack holds a dead row, and rule I4 holds.
        if g.cfg.packs {
            let status = testing::pack_status(st).unwrap();
            assert_eq!(status.rows_dead, 0, "purge_deleted left a dead row in a pack: {status:?} {p:?}");
            testing::pack_rule(st).unwrap_or_else(|e| panic!("RULE I4 OF THE PACKS DOES NOT HOLD after a purge: {e}"));
            PACKS_AGAIN[3].fetch_add(1, Ordering::Relaxed);
            PACKS_AGAIN[4].fetch_add((p.packs_made_again + p.packs_removed) as usize, Ordering::Relaxed);
        }
        for (n, v) in PURGES.iter().zip([1, p.segments_rewritten, p.docs_removed]) {
            n.fetch_add(v as usize, Ordering::Relaxed);
        }
        committed = true;
    }
    Applied { between: None, committed }
}

/// What `apply_random_op` did.
struct Applied {
    /// The state between the two calls of a delete + write again.
    between: Option<State>,
    /// The call committed (`drop_before`, `delete_traces`, `purge_deleted`).
    committed: bool,
}

/// Copies with other content that `write` was given (gate T, D140), of each form of `Gen::other_copy`.
static OTHER_COPIES: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
const OTHER_COPY_NAMES: [&str; 3] = ["one start, another fact part", "one start, the same fact part, other texts", "another start"];
/// A copy with other content is made this many times or more in a run of `model_small`.
const OTHER_COPIES_FLOOR: usize = 12;

fn print_other_copies(test: &str) -> [usize; 3] {
    let n = OTHER_COPIES.each_ref().map(|c| c.load(Ordering::Relaxed));
    eprintln!("{test}: copies with other content written so far: {}", OTHER_COPY_NAMES.iter().zip(n).map(|(k, n)| format!("{k} {n}")).collect::<Vec<_>>().join(", "));
    let met = testing::COPY_TIES.each_ref().map(|c| c.load(Ordering::Relaxed));
    eprintln!("{test}: the store met copies: {} picks of a summary took the least of copies on their key, {} long previews looked at every copy", met[0], met[1]);
    n
}

impl Gen {
    /// Sometimes a copy of a live span with other content, for `write`, which then stores both: the copy
    /// order decides which one an answer takes (D140). Three forms: (0) one start and another fact part: a name of
    /// its own, and sometimes other texts, the other root flag or another end; (1) one start, the same fact part, other texts
    /// (and sometimes other tags);
    /// (2) another start, and sometimes another input. A new text starts with a tag of its own, so two copies never
    /// have texts that are equal in their first `KEPT_PREVIEW_CHARS` characters and differ after (the limit of
    /// D142), and copies equal in the fact part and the kept texts are exact copies (`copy_cmp`). Random numbers of
    /// its own (`r3`): `r` gives the other operations the numbers they had.
    fn other_copy(&mut self, cur: &State) -> Option<Span> {
        if !self.r3.chance(40) {
            return None;
        }
        let ti = self.r3.below(self.tids.len() as u64) as usize;
        let live = cur.live(&self.tids[ti]);
        if live.is_empty() {
            return None;
        }
        let mut s = live[self.r3.below(live.len() as u64) as usize].clone();
        let mut form = self.r3.below(3) as usize;
        if form == 1 && s.input.is_empty() && s.output.is_empty() {
            form = 0; // other texts would change the fact part (has input, has output)
        }
        let tag = |g: &mut Gen| format!("copy {} ", g.r3.next() % 1_000_000);
        // Most new texts are longer than a summary keeps: a list with long previews reads them, and meets the other
        // copy when it lies first in the index (about half of the times: `COPY_TIES[1]`).
        let longer = |g: &mut Gen, t: String| if g.r3.chance(85) { t + &" more words".repeat(KEPT_PREVIEW_CHARS / 10) } else { t };
        match form {
            0 => {
                let (was_root, name) = (s.parent_span_id.is_none(), s.name.clone());
                s.name = tag(self);
                // Sometimes other texts too: the read of a tied copy at a commit must hold it to the fact part.
                if self.r3.chance(40) {
                    for t in [&mut s.input, &mut s.output] {
                        if !t.is_empty() {
                            let new = tag(self) + t;
                            *t = longer(self, new);
                        }
                    }
                }
                if self.r3.chance(30) {
                    s.parent_span_id = match s.parent_span_id {
                        Some(_) => None,
                        None => Some("ghost".into()),
                    };
                }
                // Two roots with one start keep one name: a root filter that needs the spans takes any copy of the
                // root, not the least (D140): ANU-81, `tests/copies.rs` `a_root_filter_takes_the_least_copy_of_the_root`.
                // (Found when the texts of the cut cases changed, ANU-72 change 3b-2: seed 5013.)
                if was_root && s.parent_span_id.is_none() {
                    s.name = name;
                }
                if self.r3.chance(30) {
                    s.ended_at = self.r3.chance(50).then(|| s.started_at.saturating_add(self.r3.below(5000) as i64));
                }
            }
            1 => {
                for t in [&mut s.input, &mut s.output] {
                    if !t.is_empty() {
                        let new = tag(self) + t;
                        *t = longer(self, new);
                    }
                }
                // Tags are not in the fact part (the writer and the columns give them in other orders): other tags
                // must not change which copy is taken.
                if self.r3.chance(50) {
                    s.tags = (0..1 + self.r3.below(3)).map(|_| TAGS[self.r3.below(TAGS.len() as u64) as usize].to_string()).collect();
                }
            }
            _ => {
                let was = s.started_at;
                while s.started_at == was {
                    s.started_at = self.base[ti] + self.r3.range(-3, 10);
                }
                if s.ended_at.is_some_and(|e| e < s.started_at) {
                    s.ended_at = Some(s.started_at);
                }
                if !s.input.is_empty() && self.r3.chance(80) {
                    let new = tag(self) + &s.input;
                    s.input = longer(self, new);
                }
            }
        }
        OTHER_COPIES[form].fetch_add(1, Ordering::Relaxed);
        Some(s)
    }
}

/// One random write call (two for delete + write again), or a `drop_before`. `ctl`: the control store of
/// `Cfg::rebuild`, which gets every call that the store accepts.
fn apply_random_op(g: &mut Gen, st: &Store, ctl: Option<&Store>, cur: &mut State) -> Applied {
    if g.cfg.drop_pct > 0 && g.r.chance(g.cfg.drop_pct) {
        let c = g.cutoff(cur);
        log!("R {c}");
        let got = st.drop_before(c).unwrap_or_else(|e| panic!("drop_before({c}) failed: {e}"));
        if let Some(ctl) = ctl {
            let control = ctl.drop_before(c).unwrap_or_else(|e| panic!("drop_before({c}) failed in the control store: {e}"));
            assert_eq!(DropReport { segments_removed: 0, ..got.clone() }, DropReport { segments_removed: 0, ..control }, "drop_before({c}): the store and the control store");
        }
        let before = on_sessions(cur);
        let want = cur.drop_before(c);
        SESSION_SCORES[3].fetch_add(before - on_sessions(cur), Ordering::Relaxed);
        assert_eq!(DropReport { segments_removed: 0, ..got.clone() }, want, "drop_before({c}) reported {got:?}");
        for (n, v) in DROPS.iter().zip([1, got.spans_dropped, got.traces_dropped, got.traces_cut, got.segments_removed]) {
            n.fetch_add(v as usize, Ordering::Relaxed);
        }
        return Applied { between: None, committed: true };
    }
    if g.cfg.delete_pct > 0 && g.r.chance(g.cfg.delete_pct) {
        return apply_delete(g, st, ctl, cur);
    }
    let mut between = None;
    let ti = g.r.below(g.tids.len() as u64) as usize;
    let tid = g.tids[ti].clone();
    let mut op = g.r.below(100);
    if g.cfg.big_traces && (60..70).contains(&op) && g.r.chance(80) {
        op = 30; // an upsert in place of the delete: the traces grow
    }
    match op {
        // write: new spans, and exact duplicates of live spans (a retried write), which stay duplicates
        0..=29 => {
            let mut batch = Vec::new();
            for _ in 0..1 + g.r.below(4) {
                let ti = g.r.below(g.tids.len() as u64) as usize;
                let live = cur.live(&g.tids[ti]);
                if !live.is_empty() && g.r.chance(20) {
                    batch.push(g.r.pick(&live).clone());
                } else {
                    batch.push(g.span(ti, &live));
                }
            }
            batch.extend(g.other_copy(cur));
            log!("W {}", serde_json::to_string(&batch).unwrap());
            assert_eq!(st.write(batch.clone()).unwrap(), batch.len());
            ctl.map(|c| c.write(batch.clone()).unwrap());
            cur.write(&batch);
        }
        // upsert: changed versions of live spans (also of spans written with `write`, also twice in one batch)
        30..=59 => {
            let mut batch = Vec::new();
            for _ in 0..1 + g.r.below(4) {
                let ti = g.r.below(g.tids.len() as u64) as usize;
                let live = cur.live(&g.tids[ti]);
                if g.cfg.big_traces && !live.is_empty() && g.r.chance(40) {
                    batch.push(g.aim(&live));
                } else if !live.is_empty() && g.r.chance(12) {
                    batch.push(g.aim_text(&live));
                } else if !live.is_empty() && g.r.chance(70) {
                    let mut s = g.r.pick(&live).clone();
                    g.mutate(&mut s, &live);
                    batch.push(s.clone());
                    if g.r.chance(20) {
                        g.mutate(&mut s, &live);
                        batch.push(s);
                        MOVES[12].fetch_add(1, Ordering::Relaxed);
                    }
                } else {
                    batch.push(g.span(ti, &live));
                }
            }
            log!("U {}", serde_json::to_string(&batch).unwrap());
            assert_eq!(st.upsert(batch.clone()).unwrap(), batch.len());
            ctl.map(|c| c.upsert(batch.clone()).unwrap());
            cur.upsert(&batch);
        }
        // delete a trace; sometimes write it again (old span ids, changed) in the same commit
        60..=69 => {
            let t = if g.r.chance(10) { "nope".to_string() } else { tid.clone() };
            let old = cur.live(&t);
            log!("D {}", serde_json::to_string(&t).unwrap());
            st.delete_trace(&t).unwrap();
            ctl.map(|c| c.delete_trace(&t).unwrap());
            cur.delete(&t);
            between = Some(cur.clone());
            if t != "nope" && g.r.chance(50) {
                let mut again: Vec<Span> = Vec::new();
                for s in &old {
                    if !g.r.chance(60) {
                        continue;
                    }
                    if again.iter().any(|x| x.span_id == s.span_id) {
                        continue; // keep one version per span id
                    }
                    let mut s = s.clone();
                    if g.r.chance(50) {
                        g.mutate(&mut s, &old);
                    }
                    again.push(s);
                }
                for _ in 0..g.r.below(3) {
                    again.push(g.span(ti, &old));
                }
                if g.r.chance(50) {
                    log!("W {}", serde_json::to_string(&again).unwrap());
                    st.write(again.clone()).unwrap();
                    ctl.map(|c| c.write(again.clone()).unwrap());
                    cur.write(&again);
                } else {
                    log!("U {}", serde_json::to_string(&again).unwrap());
                    st.upsert(again.clone()).unwrap();
                    ctl.map(|c| c.upsert(again.clone()).unwrap());
                    cur.upsert(&again);
                }
            }
        }
        // scores, replaced by (target, name, source, author, eval id)
        70..=91 => {
            let batch: Vec<Score> = (0..1 + g.r.below(3)).map(|_| g.score(cur)).collect();
            SESSION_SCORES[0].fetch_add(batch.iter().filter(|s| s.session_id.is_some()).count(), Ordering::Relaxed);
            log!("S {}", serde_json::to_string(&batch).unwrap());
            assert_eq!(st.write_scores(batch.clone()).unwrap(), batch.len());
            ctl.map(|c| c.write_scores(batch.clone()).unwrap());
            cur.write_scores(&batch);
        }
        // a batch with one invalid span or score is refused whole
        _ => {
            let live = cur.live(&tid);
            let mut spans: Vec<Span> = (0..g.r.below(3)).map(|_| g.span(ti, &live)).collect();
            let at = g.r.below(spans.len() as u64 + 1) as usize;
            match g.r.below(3) {
                0 => {
                    spans.insert(at, g.invalid_span());
                    assert!(matches!(st.write(spans), Err(Error::InvalidSpan(_))), "invalid span accepted by write");
                }
                1 => {
                    // also: an upsert of a live span next to the invalid one must not delete it
                    spans.extend(live.first().cloned());
                    spans.insert(at, g.invalid_span());
                    assert!(matches!(st.upsert(spans), Err(Error::InvalidSpan(_))), "invalid span accepted by upsert");
                }
                _ => {
                    let mut scores: Vec<Score> = (0..g.r.below(3)).map(|_| g.score(cur)).collect();
                    let at = g.r.below(scores.len() as u64 + 1) as usize;
                    scores.insert(at, g.invalid_score());
                    assert!(matches!(st.write_scores(scores), Err(Error::InvalidSpan(_))), "invalid score accepted");
                }
            }
        }
    }
    Applied { between, committed: false }
}

fn seeds(default: std::ops::Range<u64>) -> Vec<u64> {
    match std::env::var("MODEL_SEED") {
        Ok(s) => vec![s.parse().unwrap()],
        Err(_) => default.collect(),
    }
}

/// Commits fsync, so cases are I/O bound: run them on a few threads.
fn par(seeds: Vec<u64>, f: impl Fn(u64) + Sync) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|sc| {
        for _ in 0..4 {
            sc.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(&seed) = seeds.get(i) else { break };
                f(seed);
            });
        }
    });
}

/// TWO BUILDS (docs/DESIGN-UPGRADE.md B12, gate N; B16: "the rebuilt store answers as a store that the new build
/// wrote from the same writes"). The same cases run in an older build and in a newer one, which has another store
/// format (today: the build with the test feature `test-next-format`):
///
/// 1. the older build, with MAGPIE_MODEL_KEEP=<a new folder>: each case keeps its store there, two times: as a
///    kill leaves it, with writes that no commit holds, and closed;
/// 2. the newer build, with MAGPIE_MODEL_OLD=<that folder>: each case upgrades the two stores of the older build
///    in place and checks them against its own reference, every check of the model.
///
/// Without one of the two variables the test does nothing and says so. The command: docs/agents/commands.md.
#[test]
fn model_two_builds() {
    let (keep, old) = (std::env::var_os("MAGPIE_MODEL_KEEP"), std::env::var_os("MAGPIE_MODEL_OLD"));
    if keep.is_none() && old.is_none() {
        eprintln!("model_two_builds: SKIPPED: it needs two builds (MAGPIE_MODEL_KEEP in the older one, MAGPIE_MODEL_OLD in the newer one)");
        return;
    }
    if let Some(keep) = &keep {
        std::fs::create_dir_all(keep).unwrap();
    }
    par(seeds(9000..9024), |seed| {
        TWO_BUILDS.set(true);
        let cfg = Cfg { big_numbers: seed % 4 == 3, drop_pct: [0, 6, 15][seed as usize % 3], delete_pct: [0, 8][seed as usize % 2], big_traces: seed % 4 == 0, cut: seed % 3 == 1, json: seed % 5 == 0, rebuild: false, refuse_pct: 0, packs: false };
        run_case(seed, cfg, 2 + seed as usize % 5, 5 + seed as usize % 4, 20);
        TWO_BUILDS.set(false);
    });
    if old.is_some() {
        let n = TWO_BUILD_COUNTS.each_ref().map(|n| n.load(Ordering::Relaxed));
        eprintln!("model_two_builds: {} stores of the older build upgraded and checked; {} with a tail in the write log, {} stopped between the two commits of a commit, {} with pieces; {} spans with the column of the new format; {} had an old copy and were finalized first", n[0], n[1], n[2], n[3], n[4], n[5]);
        assert!(std::env::var_os("MODEL_SEED").is_some() || (n[0] == 48 && n[1] >= 4 && n[3] >= 8), "too few stores of a kind: {n:?}"); // a tail: only a store with a write log whose last writes no commit of its own took (7 of 24 in the first whole run)
    }
}

#[test]
fn model_small() {
    par(seeds(0..32), |seed| {
        // Two seeds of three have drops, one of two has deletes.
        let cfg = Cfg { big_numbers: seed % 4 == 3, drop_pct: if seed % 3 == 0 { 0 } else { 6 }, delete_pct: if seed % 2 == 0 { 0 } else { 6 }, big_traces: false, cut: false, json: false, rebuild: false, refuse_pct: 0, packs: false };
        run_case(seed, cfg, 2 + seed as usize % 5, 5 + seed as usize % 5, 40)
    });
    eprintln!("crash_copy copied again {} times (the folder listing skipped a live file)", CRASH_COPY_RETRIES.load(Ordering::Relaxed));
    print_drops("model_small");
    print_moves("model_small");
    let previews = print_previews("model_small");
    assert!(std::env::var_os("MODEL_SEED").is_some() || previews.iter().all(|n| *n >= 10), "the generator makes too few of a shape of previews: {previews:?}");
    // A generator that can make a shape is not proof that it does: count them. (Other tests of this file that run at
    // the same time add to the counts; `--test model model_small` alone gives the numbers of this test.)
    let all = SHAPES[0].1.load(Ordering::Relaxed);
    for (name, n, with_rows) in &SHAPES {
        let (n, with_rows) = (n.load(Ordering::Relaxed), with_rows.load(Ordering::Relaxed));
        eprintln!("checked aggregates, {name}: {n} ({with_rows} with rows)");
        let every_seed = std::env::var_os("MODEL_SEED").is_none();
        assert!(!every_seed || with_rows * 100 >= all, "the generator makes too few aggregates of the shape {name:?}: {with_rows} with rows of {all}");
    }
    let all = SCORE_SHAPES[0].1.load(Ordering::Relaxed);
    for (name, n, with_rows) in &SCORE_SHAPES {
        let (n, with_rows) = (n.load(Ordering::Relaxed), with_rows.load(Ordering::Relaxed));
        eprintln!("checked sums of scores, {name}: {n} ({with_rows} with rows)");
        let every_seed = std::env::var_os("MODEL_SEED").is_none();
        assert!(!every_seed || with_rows * 100 >= all, "the generator makes too few sums of scores of the shape {name:?}: {with_rows} with rows of {all}");
    }
    print_deletes("model_small");
    print_session_scores("model_small");
    let back = print_read_back("model_small");
    // This test alone (2026-12-02): see the lines it prints. Each durability, a replay, a batch larger than
    // `max_queued_bytes`.
    assert!(std::env::var_os("MODEL_SEED").is_some() || back[..5].iter().all(|n| *n >= READ_BACK_FLOOR), "too few pending spans were read back by their references and compared, of a kind: {back:?}");
    let twins = [0, 1, 2].map(|i| TWINS[i].load(Ordering::Relaxed));
    assert!(std::env::var_os("MODEL_SEED").is_some() || twins.iter().all(|n| *n >= 20), "the generator makes too few twins of a score (other author, other eval id, a replace): {twins:?}");
    let copies = print_other_copies("model_small");
    assert!(std::env::var_os("MODEL_SEED").is_some() || copies.iter().all(|n| *n >= OTHER_COPIES_FLOOR), "the generator makes too few copies with other content: {copies:?}");
    // The store must meet them where the copy order decides: a pick of a summary, a long preview of another copy.
    let met = testing::COPY_TIES.each_ref().map(|c| c.load(Ordering::Relaxed) as usize);
    assert!(std::env::var_os("MODEL_SEED").is_some() || met.iter().all(|n| *n >= OTHER_COPIES_FLOOR), "the store met too few copies: {met:?}");
    let [priced, priced_big, errs, errs_hit] = [&PRICED[0], &PRICED[1], &ERROR_TEXT[0], &ERROR_TEXT[1]].map(|n| n.load(Ordering::Relaxed));
    eprintln!("costs computed from the price table by the reference: {priced} ({priced_big} above 2^51 nano-dollars)");
    eprintln!("count and search with an error_text: {errs} ({errs_hit} matched a span)");
    let [sides, sides_hit] = [&SIDE_TEXT[0], &SIDE_TEXT[1]].map(|n| n.load(Ordering::Relaxed));
    eprintln!("count and search with an input_text or an output_text: {sides} ({sides_hit} matched a span)");
    if std::env::var_os("MODEL_SEED").is_none() {
        assert!(sides_hit >= SIDE_TEXT_FLOOR, "the generator makes too few queries with a text on one side that match: {sides_hit} of {sides}");
        // This test alone (2026-11-30): 81 costs computed, 14 of them big; about 50 of 250 error_text queries matched.
        assert!(priced >= 40 && priced_big >= 5, "the generator makes too few spans that get a computed cost: {priced} ({priced_big} big)");
        assert!(errs_hit >= 25, "the generator makes too few error_text queries that match: {errs_hit} of {errs}");
    }
    let sunk = SINK_COUNTS.each_ref().map(|n| n.load(Ordering::Relaxed));
    eprintln!("the log sink (ANU-122): {} crash copies opened with the log of the sink, {} records given to sinks, {} records of a crash copy compared with the sink's bytes, {} restores after a normal open with a sink that lacked the records of the local log, {} keep calls of sinks with a rate limit (ready_at, H7)", sunk[0], sunk[1], sunk[2], sunk[3], sunk[4]);
    assert!(std::env::var_os("MODEL_SEED").is_some() || (sunk[0] >= SINK_FLOOR && sunk[2] >= SINK_FLOOR && sunk[3] >= SINK_FLOOR && sunk[4] >= SINK_FLOOR), "too few crash checks with the log sink: {sunk:?}");
    let whole = print_whole_rebuilds("model_small");
    // This test alone (2026-12-13): 9, 6, 14 and 16. (Beside the other tests of this file the counts are higher, so a
    // floor of 12 failed only when somebody ran this test by itself.)
    assert!(std::env::var_os("MODEL_SEED").is_some() || [0, 1, 2, 6].iter().all(|i| whole[*i] >= 5), "too few rebuilds of a whole store, of a kind: {whole:?}");
    let steps = testing::texts_from_earlier()[0];
    eprintln!("texts that took their first words from an earlier text of their segment (ANU-140): {steps}");
    assert!(std::env::var_os("MODEL_SEED").is_some() || steps >= STEPS_FLOOR, "the generator makes too few chats: {steps}");
    let made = print_groups("model_small");
    assert!(std::env::var_os("MODEL_SEED").is_some() || made.iter().all(|n| *n >= GROUPS_FLOOR), "too few groups of bulk loads, of a kind: {made:?}");
    eprintln!("model_small done; contains and prefix queries made by the model runs of this process so far: {}", inside_made());
}

/// The least texts that take their first words from an earlier text in `model_small`. This test alone (2026-12-13): 45.
const STEPS_FLOOR: u64 = 20;

/// The least crash checks with the log sink (and records of a crash copy compared with the sink's bytes) that
/// `model_small` must make. This test alone (2026-12-11): see the line it prints.
const SINK_FLOOR: usize = 5;

#[test]
fn model_long() {
    par(seeds(1000..1003), |seed| run_case(seed, Cfg { big_numbers: seed % 4 == 3, drop_pct: 4, delete_pct: 4, big_traces: false, cut: false, json: false, rebuild: false, refuse_pct: 0, packs: false }, 12, 20, 40));
    print_drops("model_long");
    print_moves("model_long");
    print_deletes("model_long");
    print_groups("model_long");
    eprintln!("model_long done; contains and prefix queries made by the model runs of this process so far: {}", inside_made());
}

/// Retention: one operation in five is a `drop_before`.
#[test]
fn model_retention() {
    par(seeds(2000..2016), |seed| run_case(seed, Cfg { big_numbers: seed % 4 == 3, drop_pct: 20, delete_pct: 3, big_traces: false, cut: false, json: false, rebuild: false, refuse_pct: 0, packs: false }, 3 + seed as usize % 6, 10, 20));
    print_drops("model_retention");
    print_moves("model_retention");
    let n = print_session_scores("model_retention");
    assert!(std::env::var_os("MODEL_SEED").is_some() || n[3] >= 3, "too few scores on a session went with a drop: {n:?}");
}

/// Traces that grow over many commits, in stores that keep them in the cache (no commit timer, so the commits are
/// where the reference thinks): the summary of such a trace is kept from commit to commit and moved by the spans
/// that went and came (trace.rs `Running`, ANU-64). The generator must make every move of `MOVE_NAMES` often.
#[test]
fn model_big_traces() {
    // Stores that keep the trace in the cache, with no commit timer, where a trace is a big one from 1 or 6 spans.
    let cached: Vec<u64> = seeds(4000..4060).into_iter().filter(|s| std::env::var_os("MODEL_SEED").is_some() || (s / 2 % 4 >= 2 && s % 5 != 2 && big_from(*s) < 256)).collect();
    par(cached, |seed| run_case(seed, Cfg { big_numbers: seed % 4 == 3, drop_pct: 2, delete_pct: 2, big_traces: true, cut: false, json: false, rebuild: false, refuse_pct: 0, packs: false }, 1 + seed as usize % 3, 20, 8));
    let n = print_moves("model_big_traces");
    let whole = print_whole_rebuilds("model_big_traces");
    assert!(std::env::var_os("MODEL_SEED").is_some() || whole[4] >= WHOLE_REBUILD_FLOOR, "too few rebuilds of a whole store with traces that grow: {whole:?}");
    let largest = LARGEST_TRACE.load(Ordering::Relaxed);
    // This test alone (2026-11-30): see the line it prints.
    assert!(std::env::var_os("MODEL_SEED").is_some() || (n.iter().all(|n| *n >= 12) && largest >= 30), "the generator makes too few moves of a kept summary, or its traces are too small: {n:?}, largest trace {largest}");
}

/// The cut, every piece own (ANU-72 build step 2): the stores cut long texts into pieces, and every answer and
/// every text must be what the reference says, which knows nothing of pieces. With drops, deletes, traces that
/// grow, reopens (one in four with the switch off), crashes with a replay of the write log, read-only stores and
/// exports loaded into a new store. The texts are long enough to be cut, and each commit asks for the words on
/// the two sides of cuts of live texts (`Gen::cut_needles`).
#[test]
fn model_cut() {
    par(seeds(5000..5024), |seed| {
        let cfg = Cfg { big_numbers: seed % 4 == 3, drop_pct: [0, 6, 15][seed as usize % 3], delete_pct: [0, 8][seed as usize % 2], big_traces: seed % 4 == 0, cut: true, json: false, rebuild: false, refuse_pct: 0, packs: false };
        run_case(seed, cfg, 2 + seed as usize % 5, 6 + seed as usize % 5, 30)
    });
    let n: Vec<usize> = CUTS.iter().map(|n| n.load(Ordering::Relaxed)).collect();
    for (name, n) in CUT_NAMES.iter().zip(&n) {
        eprintln!("model_cut, {name}: {n}");
    }
    print_drops("model_cut");
    print_deletes("model_cut");
    let whole = print_whole_rebuilds("model_cut");
    assert!(std::env::var_os("MODEL_SEED").is_some() || whole[3] >= WHOLE_REBUILD_FLOOR, "too few rebuilds of a whole store with cut texts: {whole:?}");
    let scans = print_scans("model_cut");
    let fast = print_fast("model_cut");
    let starts = STARTS.load(Ordering::Relaxed);
    eprintln!("model_cut, text queries asked again from the key and from the word (gate 4c): {starts}");
    let back = print_read_back("model_cut");
    let (done, seen) = print_pieces("model_cut");
    let pushed = testing::PUSHED_OUT.load(Ordering::Relaxed);
    eprintln!("model_cut, tables pushed out of the memory: {pushed}");
    assert!(std::env::var_os("MODEL_SEED").is_some() || pushed >= PUSHED_FLOOR, "too few tables pushed out of the memory: {pushed}");
    print_cut_groups("model_cut", 20);
    let rebuilt = testing::REBUILD_DONE.each_ref().map(|n| n.load(Ordering::Relaxed));
    eprintln!("model_cut, {}: {}", testing::REBUILD_NAMES[1], rebuilt[1]);
    assert!(std::env::var_os("MODEL_SEED").is_some() || back[..5].iter().all(|n| *n >= READ_BACK_FLOOR), "too few pending spans of stores with cut texts were read back by their references and compared, of a kind: {back:?}");
    if std::env::var_os("MODEL_SEED").is_none() {
        // Each mode of a text condition was answered by the scan search of a store with cut texts, and the answer
        // was the reference's. (Other tests of this file that run at the same time add to the counts; their stores
        // cut nothing, so they add to "asked" only.) This test alone (2026-12-01): see the lines it prints.
        assert!(scans.iter().all(|n| n[1] >= 12), "a mode of a text condition was checked with the scan search fewer than 12 times on a store with cut texts: {scans:?}");
        // This test alone (2026-12-01): see the lines it prints.
        assert!(n[0] >= 500 && n[1] * 2 >= n[0] && n[2] >= 2 * n[0] && n[3] >= 100 && n[0] - n[3] >= 100 && n[4] >= 100 && n[5] >= 80, "the generator makes too few long texts of a kind: {n:?}");
        assert!((6..18).step_by(2).all(|i| n[i] >= 100 && n[i + 1] * 2 >= n[i]), "too few queries over a cut of a kind, or too few of them find a span: {n:?}");
        // Check 4 of docs/DESIGN-PIECES.md 12.1 (ANU-72 change 3b-2): a store that makes no pointer passes checks 1 to
        // 3, so the seeds must make pointers, stitches, hard cases of each row of 3.7 and rebuilds, and texts written
        // whole because the trace does not share. This test alone (2026-12-02): see the lines it prints; a floor is
        // about half of it.
        assert!(n[18] >= 120 && n[19] >= 35 && n[20] >= 25 && n[21] >= 10 && n[22] >= 10, "the generator makes too few shapes of pointers: {:?}", &n[18..23]);
        // Gate 4: the long phrases (D of docs/DESIGN-PIECES.md 6.3), each against the reference and the scan.
        assert!(n[23] >= FLOOR_LONG && n[24] * 2 >= n[23] && n[25] >= FLOOR_LONG && n[26] * 2 >= n[25] && n[27] >= FLOOR_LONG && n[28] * 2 >= n[27], "too few phrases of gate 4 over a cut, or too few of them find a span: {:?}", &n[23..29]);
        // Gate 4b (review finding A4): the needles next to each key of their span, from inputs and from outputs, and
        // the phrases of an output that the input of its span does not hold, in a span whose two texts both point
        // (the input test fails, the output test runs). This test alone (2026-12-03, on a scratch copy with the
        // anchor index of review finding A1 made for each field): 1108, 1226, 28; a floor is about half of it.
        assert!(n[29] >= 500 && n[30] >= 500 && n[31] >= 12, "too few needles next to a key of their span, of a kind: {:?}", &n[29..]);
        // Check 3 of 12.1 (gate 4): the fast search answered each kind in segments with a pointer, D tested spans
        // against their recipes and found some, and C found answers that no own text has. This test alone
        // (2026-12-03): see the lines it prints; a floor is about half of it.
        for (i, floor) in FAST_FLOORS {
            assert!(fast[i] >= floor, "too few of {:?} in the stores of model_cut: {} (floor {floor})", testing::FAST_NAMES[i], fast[i]);
        }
        // Gate 4c (T1 six ways; 2026-12-04, this test alone: 2623): queries that the direct path answered, asked again
        // from the key and from the word.
        assert!(starts >= 1300, "too few text queries asked from both starts: {starts}");
        // Gate 4b (D190): no step of this crate's own loops in the direct path went over its charge.
        assert_eq!(fast[23], 0, "{:?}", testing::FAST_NAMES[23]);
        // Gate 3c (2026-12-03, this test alone): texts kept (109), and the texts with the hash of an old text that
        // are not kept because the span id has two or more copies (18). The other cases where a text does not keep
        // its part (3.6) are counted above: the trace does not share (10), the hour is PLAIN (12), the hour is dirty
        // (19); a move to another hour is a shape of the generator (`n[22]`).
        // Gate 3d (2026-12-03, this test alone): a trace that was not in the cache loads its table at its first write
        // after a reopen (144 loads; 185 refused over a limit: the small trace caches of the seeds; 283 stored documents
        // read); one reopen in four writes whole texts with pieces off, so mixed hours are loaded too. The load takes
        // cases from row 2 and from "the trace does not share": row 2 hard 14, row 2 proved 34, whole 450 (the floors
        // of those three are half of that now). 2026-12-28: row 2 hard was 6 in four runs of the same seeds and 11 in two, on
        // two builds; it depends on which thread is first. Its floor is half of the lowest. The texts written to a dirty
        // hour (19) too: 37 in the whole suite on a busy machine, 41 and 42 for this test alone, one build.
        for (i, floor) in [(1, 200), (3, 400), (6, 150), (7, 150), (8, 150), (10, 225), (12, 20), (15, 400), (16, 6), (17, 3), (18, 17), (19, 18), (20, 50), (23, 8), (24, 70), (25, 90), (27, 140)] {
            assert!(done[i] >= floor, "too few of {:?} in the stores of model_cut: {} (floor {floor})", testing::PIECE_NAMES[i], done[i]);
        }
        for (i, floor) in [(1, 350), (2, 850), (4, 250), (6, 300), (7, 45), (8, 200), (9, 14)] {
            assert!(seen[i] >= floor, "the invariant checks saw too few of {:?}: {} (floor {floor})", SEEN_NAMES[i], seen[i]);
        }
        assert!(rebuilt[1] >= 15, "too few trace hours rebuilt in the stores of model_cut: {}", rebuilt[1]);
    }
}

/// `model_cut` alone (2026-12-13) pushed 199 tables out, and 197 loads brought a table back: the floor is half of it.
const PUSHED_FLOOR: u64 = 100;

/// `model_cut` with the rule of the product that says which texts are cut (D651, `src/seen.rs`): only a text that
/// repeats. What was seen is lost at every reopen, so the same text is cut once and whole another time. No answer may
/// change.
#[test]
fn model_seen() {
    par(seeds(MODEL_SEEN), |seed| {
        let cfg = Cfg { big_numbers: seed % 4 == 3, drop_pct: [0, 6, 15][seed as usize % 3], delete_pct: [0, 8][seed as usize % 2], big_traces: seed % 4 == 0, cut: true, json: seed % 4 == 1, rebuild: seed % 4 == 2, refuse_pct: 0, packs: false };
        run_case(seed, cfg, 2 + seed as usize % 5, 6 + seed as usize % 5, 25)
    });
    let n = SEEN_DONE.each_ref().map(|n| n.load(Ordering::Relaxed));
    eprintln!("model_seen: {} texts cut, {} of them with a pointer, {} kept by an upsert, {} written whole by the writer, {} traces loaded from the index", n[0], n[1], n[2], n[3], n[4]);
    assert!(std::env::var_os("MODEL_SEED").is_some() || n.iter().zip(SEEN_FLOORS).all(|(n, least)| *n >= least), "too few of a kind in the stores of model_seen: {n:?} (floors {SEEN_FLOORS:?})");
}
/// This test alone: see the line it prints. A floor is about half of it.
const SEEN_FLOORS: [u64; 5] = [150, 100, 20, 60, 20];

/// Stores that get quiet between their commits and let go of all that they cache of their traces (`Writer::rest`,
/// D756), with pieces (even seeds) and without. The next commit plans with what the index says: every answer must
/// still be the reference's.
#[test]
fn model_rest() {
    par(seeds(MODEL_REST), |seed| {
        let i = seed as usize;
        let cfg = Cfg { big_numbers: seed % 8 >= 6, drop_pct: [0, 6, 12][i % 3], delete_pct: [0, 6][i / 2 % 2], big_traces: seed % 8 < 4, cut: seed % 2 == 0, json: false, rebuild: false, refuse_pct: 0, packs: false };
        run_case(seed, cfg, 2 + i % 5, 10, 15)
    });
    let n = RESTED.each_ref().map(|n| n.load(Ordering::Relaxed));
    eprintln!("model_rest: traces that the commit after a rest changed: {} in stores with pieces, {} without", n[0], n[1]);
    assert!(std::env::var_os("MODEL_SEED").is_some() || n.iter().all(|n| *n >= RESTED_FLOOR), "too few old traces were changed after a rest: {n:?}");
}
/// This test alone: see the line it prints. A floor is about half of it.
const RESTED_FLOOR: usize = 40;

/// Check 5 of docs/DESIGN-PIECES.md 12.1 (ANU-72 build step 3, change 3a-2): A FORCED REBUILD CHANGES NOTHING. In
/// seeds of their own the stores mark trace hours dirty by themselves (`Cfg::rebuild`), so commits delete hours and
/// write them again: committed documents as physical copies, pending spans read back from the write log or the
/// spool. The answers, the texts, the summaries, the saved sums and the session rows must be the reference's:
/// after every commit, after a reopen, from a crash copy (a replay with rebuilds), read-only, and from an export
/// loaded into a store that rebuilds too. And by document: a control store gets the same calls with no rebuild and
/// no cut, and after every commit every span has the same stored values in the same order, the same value in
/// every column and the same entries in every word list. With the cut on (even seeds) and off, with drops,
/// deletes, traces that grow, JSON with the reserved keys, big numbers and times at the ends of `i64`.
#[test]
fn model_rebuild() {
    par(seeds(7000..7024), |seed| {
        let i = seed as usize;
        let cfg = Cfg { big_numbers: seed % 4 == 3, drop_pct: [0, 6, 12][i % 3], delete_pct: [0, 8][i / 2 % 2], big_traces: seed % 8 == 1, cut: seed % 2 == 0, json: seed % 8 >= 6, rebuild: true, refuse_pct: 0, packs: false };
        run_case(seed, cfg, 2 + i % 5, 6 + i % 5, 25)
    });
    let n = testing::REBUILD_DONE.each_ref().map(|n| n.load(Ordering::Relaxed));
    for (name, n) in testing::REBUILD_NAMES.iter().zip(n) {
        eprintln!("model_rebuild, {name}: {n}");
    }
    let docs = [0, 1].map(|i| REBUILT_DOCS[i].load(Ordering::Relaxed));
    eprintln!("model_rebuild, documents compared with the control store's as they are (no pieces): {}; in their whole form (with pieces): {}", docs[0], docs[1]);
    print_read_back("model_rebuild");
    print_pieces("model_rebuild");
    print_cut_groups("model_rebuild", 10);
    print_drops("model_rebuild");
    print_deletes("model_rebuild");
    if std::env::var_os("MODEL_SEED").is_none() {
        // This test alone (2026-12-02): see the lines it prints. A floor for each count that a rebuild moves: marks,
        // trace hours rebuilt, copies of committed documents, pending spans read back, documents given to the index
        // before the mark, writes not given to the index, rebuilds in a replay.
        for (i, floor) in [(0, 300), (1, 300), (2, 300), (3, 300), (4, 30), (5, 300), (10, 20)] {
            assert!(n[i] >= floor, "too few of {:?} in the stores of model_rebuild: {} (floor {floor})", testing::REBUILD_NAMES[i], n[i]);
        }
        // (Change 3b-2, 2026-12-02: 59 documents with pieces in the whole run. Fewer than with the cut switch of
        // gate 3a: a rebuilt hour is PLAIN from then on, and a trace that the writer did not know from its first
        // span writes whole texts, docs/DESIGN-PIECES.md 3.4 and 3.7.)
        assert!(docs[0] >= 1_500 && docs[1] >= 30, "too few documents were compared with the control store's: {docs:?}");
    }
}

/// JSON that a build can read in two ways (finding 1 of the review of ANU-72 change 3a-1). The spans carry the
/// keys that `serde_json` reads in its own way with one of its features on, in their attributes and their events
/// (`Gen::reserved`); the tests of this crate are built with that feature on. Every span must come back as it was
/// written: after a commit, after a reopen, from a crash copy (a replay of the write log), read-only, and from an
/// export loaded into a new store. With and without cut texts (references).
#[test]
fn model_json() {
    par(seeds(6000..6016), |seed| {
        let cfg = Cfg { big_numbers: seed % 4 == 3, drop_pct: [0, 5][seed as usize % 2], delete_pct: [0, 5][seed as usize / 2 % 2], big_traces: false, cut: seed % 2 == 0, json: true, rebuild: false, refuse_pct: 0, packs: false };
        run_case(seed, cfg, 2 + seed as usize % 4, 8, 15)
    });
    let n = [0, 1, 2].map(|i| JSON_MADE[i].load(Ordering::Relaxed));
    let whole = print_whole_rebuilds("model_json");
    assert!(std::env::var_os("MODEL_SEED").is_some() || whole[5] >= WHOLE_REBUILD_FLOOR, "too few rebuilds of a whole store with the reserved JSON keys: {whole:?}");
    eprintln!("model_json: spans with a reserved key in their attributes: {}, in their events: {}; crash checks (a replay of the log): {}", n[0], n[1], n[2]);
    // This test alone (2026-12-02): see the line it prints.
    assert!(std::env::var_os("MODEL_SEED").is_some() || (n[0] >= 200 && n[1] >= 200 && n[2] >= 6), "the generator makes too few spans with a reserved key, or too few crash checks: {n:?}");
}

/// The tight pack (ANU-157, gate 5): the cases of the model with pack jobs between their commits, and for one seed in
/// three with the thread of the jobs too. Drops, deletes, replaced spans, traces that grow, crash copies, reopens,
/// with pieces and without: every answer is the reference's, and rule I4 holds after every job.
#[test]
fn model_packs() {
    // The thread of a store with `pack_after`: a job every 3 ms, no quiet time, a pack of any size, small frames.
    testing::PACK_PERIOD_MS.store(3, Ordering::Relaxed);
    for (i, n) in [0, 0, 8_000, 1].into_iter().enumerate() {
        testing::PACK_THREAD[i].store(n, Ordering::Relaxed);
    }
    par(seeds(9000..9036), |seed| {
        let cfg = Cfg { big_numbers: seed % 4 == 3, drop_pct: [0, 5, 12][seed as usize % 3], delete_pct: [0, 10][seed as usize / 3 % 2], big_traces: seed % 4 == 0, cut: seed % 2 == 0, json: false, rebuild: false, refuse_pct: 0, packs: true };
        run_case(seed, cfg, 2 + seed as usize % 5, 6 + seed as usize % 5, 30)
    });
    let n = PACKS_MADE.each_ref().map(|n| n.load(Ordering::Relaxed));
    eprintln!("model_packs: {} packs published by a job of the test, {} such jobs cancelled, {} with nothing to pack; {} packed documents seen by rule I4 (summed over its checks)", n[0], n[1], n[2], n[3]);
    print_drops("model_packs");
    print_deletes("model_packs");
    assert!(std::env::var_os("MODEL_SEED").is_some() || (n[0] >= 40 && n[3] >= 400), "too few packs in the cases with packs: {n:?}");
    let a = PACKS_AGAIN.each_ref().map(|n| n.load(Ordering::Relaxed));
    eprintln!("model_packs: {} packs made again by a round of the test, {} let go, {} rows emptied; {} purges of a store with packs, which made again or removed {} packs", a[0], a[1], a[2], a[3], a[4]);
    assert!(std::env::var_os("MODEL_SEED").is_some() || (a[0] >= 10 && a[1] >= 5 && a[3] >= 5), "too few packs made again in the cases with packs: {a:?}");
    let carried = REBUILT_WITH_PACKS.load(Ordering::Relaxed);
    eprintln!("model_packs: {carried} rebuilds of a whole store that carried a pack");
    assert!(std::env::var_os("MODEL_SEED").is_some() || carried >= 5, "too few rebuilds of a store with packs: {carried}");
    // The text conditions: asked of the store, and answered by rows of packs (by their lists, and by their texts).
    let t = PACKS_TEXT.each_ref().map(|n| n.load(Ordering::Relaxed));
    let s = testing::pack_search_counts();
    eprintln!("model_packs: {} queries with a text condition of a store with packs, {} deletes by one; {}", t[0], t[1], testing::PACK_SEARCH_NAMES.iter().zip(s).map(|(n, c)| format!("{n}: {c}")).collect::<Vec<_>>().join("; "));
    assert!(std::env::var_os("MODEL_SEED").is_some() || (t[0] >= 300 && t[1] >= 3 && s[1] >= 1_000 && s[6] >= 100 && s[7] >= 100), "too few text conditions in the cases with packs: {t:?} {s:?}");
}

/// Deletes for privacy: one operation in six is a `delete_traces`, by user, session, id list or filter.
#[test]
fn model_deletes() {
    par(seeds(3000..3016), |seed| run_case(seed, Cfg { big_numbers: seed % 4 == 3, drop_pct: if seed % 3 == 0 { 5 } else { 0 }, delete_pct: 16, big_traces: false, cut: false, json: false, rebuild: false, refuse_pct: 0, packs: false }, 4 + seed as usize % 9, 8, 20));
    print_deletes("model_deletes");
    print_moves("model_deletes");
    let n = print_session_scores("model_deletes");
    assert!(std::env::var_os("MODEL_SEED").is_some() || (n[1] >= 3 && n[2] >= 3 && n[4] >= 3), "too few scores on a session went with a delete: {n:?}");
}

/// D322: a delete whose query is refused at its turn. Three operations in ten are a `delete_traces`, and half of
/// those that reach the writer are refused there (`testing::refuse_deletes`: the word limit needs 16,385
/// different words in one segment, which no case of this file has). The store must give the error and keep every
/// trace, and so must every crash copy, torn log and reopen after it: a copy is opened with no switch, so a record
/// of a refused delete that an open applied again would delete there. Every kind must be refused often, and often
/// with something to delete.
#[test]
fn model_refused_deletes() {
    let cases = |from: u64, to: u64| {
        par(seeds(from..to), |seed| {
            let cfg = Cfg { big_numbers: seed % 4 == 3, drop_pct: if seed % 3 == 0 { 5 } else { 0 }, delete_pct: 30, big_traces: false, cut: seed % 4 == 1, json: false, rebuild: seed % 8 == 2, refuse_pct: 50, packs: false };
            run_case(seed, cfg, 4 + seed as usize % 9, 8, 20)
        })
    };
    // The floors: each kind 5 times, one of them with something to delete; all kinds together 20 with something to
    // delete (a refused delete that matches nothing shows no difference when an open runs it). A filter of the
    // generator seldom matches (3 of 20).
    let too_few = || {
        let (mut too_few, mut hits) = (Vec::new(), 0);
        for (kind, row) in ["user", "session", "id list", "filter"].iter().zip(&REFUSED_AT_TURN) {
            let [calls, hit] = [0, 1].map(|i| row[i].load(Ordering::Relaxed));
            eprintln!("model_refused_deletes: delete_traces by {kind} refused at its turn: {calls} calls, {hit} of them would have removed a trace or a score");
            hits += hit;
            if calls < 5 || hit < 1 {
                too_few.push(format!("{kind}: {calls} calls, {hit} with something to delete"));
            }
        }
        (!too_few.is_empty() || hits < 20).then(|| format!("{too_few:?}, {hits} with something to delete"))
    };
    cases(3100, 3116);
    print_deletes("model_refused_deletes");
    // The counts of two runs of the same seeds differ (stores with a commit timer): the id lists were refused 4, 5, 6
    // and 7 times in six runs on a busy machine (2026-12-12), so a run can end under a floor by chance. Then more
    // seeds run, with the same floors; a generator that stopped to make a kind still fails here.
    let mut few = too_few();
    if std::env::var_os("MODEL_SEED").is_none() {
        for more in [3116, 3124] {
            if few.is_none() {
                break;
            }
            eprintln!("model_refused_deletes: too few so far, 8 more seeds: {few:?}");
            cases(more, more + 8);
            few = too_few();
        }
        assert!(few.is_none(), "too few deletes were refused at their turn: {few:?}");
        // The cases with a log: 3 seeds in 4 (`opts_for`), at least 1 crash check each.
        let restores = FIRST_RESTORES.load(Ordering::Relaxed);
        eprintln!("model_refused_deletes: restores from the first backup and the copy of the log sink: {restores}");
        assert!(restores >= 8, "too few restores from the first backup and the copy of the log: {restores}");
        let [decided, hit] = [0, 1].map(|i| OPEN_DECIDES[i].load(Ordering::Relaxed));
        eprintln!("model_refused_deletes: opens that decided a delete with no outcome, then a restore: {decided}, {hit} of them with something to delete");
        assert!(decided >= 8 && hit >= 4, "too few opens that decided a delete: {decided}, {hit} with something to delete");
    }
}

/// The generator must make every kind of contains and prefix query often. The kinds that are cut from the texts
/// must often find a text; the near misses and "nowhere" must not. A kind that is made rarely tests nothing
/// (AGENTS.md: a generator that can make a shape is not proof that it does): a planted bug showed it here, when
/// the near misses were a few of the "across" queries and not kinds of their own.
#[test]
fn inside_text_kinds() {
    let mut g = Gen::new(7, SAFE, 4);
    let n = INSIDE_KINDS.len();
    let (mut made, mut runs, mut hits) = (vec![0usize; n], vec![0usize; n], vec![0usize; n]);
    let mut texts: Vec<Vec<(usize, String)>> = vec![];
    for i in 0..9000 {
        if i % 50 == 0 {
            // as many texts as a small store of a model run has (input and output of 8 spans)
            texts = (0..16).map(|_| tokens(&g.text())).collect();
        }
        let (kind, t) = g.inside_text();
        made[kind] += 1;
        let (raw, _, before, after) = text_of(&t);
        let q = tokens(raw);
        if !q.is_empty() {
            runs[kind] += 1;
            hits[kind] += usize::from(texts.iter().any(|d| phrase_in(d, &q, (before, after))));
        }
    }
    for (i, name) in INSIDE_KINDS.iter().enumerate() {
        eprintln!("inside_text_kinds: {name}: made {}, can run {}, finds a text {}, finds none {}", made[i], runs[i], hits[i], runs[i] - hits[i]);
        assert!(made[i] >= 400, "{name}: made only {} times", made[i]);
        if *name == "nowhere" {
            assert_eq!(hits[i], 0, "{name}: found a text");
        } else if name.starts_with("near miss") {
            // the cut piece is in the texts only by chance (another word that ends or starts like it)
            assert!(runs[i] == made[i] && hits[i] * 10 <= made[i], "{name}: {} of {} find a text", hits[i], made[i]);
        } else {
            // these must often find a text: the near misses are the kinds that must not
            assert!(hits[i] * 10 >= made[i], "{name}: {} of {} find a text", hits[i], made[i]);
        }
    }
    // of the text queries of a model run, 1 of 3 is one of these
    let inside = (0..3000).filter(|_| matches!(g.query_text(), Text::Contains(_) | Text::Prefix(_))).count();
    assert!((800..1200).contains(&inside), "{inside} of 3000 text queries are contains or prefix");
}

fn inside_made() -> String {
    INSIDE_KINDS.iter().zip(&INSIDE_MADE).map(|(k, n)| format!("{k} {}", n.load(Ordering::Relaxed))).collect::<Vec<_>>().join(", ")
}

// ---------------------------------------------------------------- targeted checks

/// The key of a list row (time, id, id2) and its order in the list.
type Key = (i64, String, String);

fn key_cmp(sort: Sort, a: &Key, b: &Key) -> std::cmp::Ordering {
    let t = match sort {
        Sort::Newest => b.0.cmp(&a.0),
        Sort::Oldest => a.0.cmp(&b.0),
    };
    t.then_with(|| (&a.1, &a.2).cmp(&(&b.1, &b.2)))
}

/// The documented page (`TraceQuery::cursor`) from the whole list as of now: the rows after the position `at`
/// (key, copies of it returned so far), the first `limit` of them. Returns the rows, whether more follow, and the
/// position after the page.
fn page_after<T: Clone>(all: &[(Key, T)], sort: Sort, at: &Option<(Key, usize)>, limit: usize) -> (Vec<T>, bool, Option<(Key, usize)>) {
    let mut rest: Vec<&(Key, T)> = match at {
        None => all.iter().collect(),
        Some((k, n)) => {
            let mut v: Vec<&(Key, T)> = all.iter().filter(|r| key_cmp(sort, &r.0, k) != std::cmp::Ordering::Less).collect();
            let copies = v.iter().take_while(|r| &r.0 == k).count().min(*n);
            v.drain(..copies);
            v
        }
    };
    let more = rest.len() > limit;
    rest.truncate(limit);
    let next = rest.last().map(|last| {
        let same = rest.iter().rev().take_while(|r| r.0 == last.0).count();
        let before = match at {
            Some((k, n)) if same == rest.len() && *k == last.0 => *n,
            _ => 0,
        };
        (last.0.clone(), before + same)
    });
    (rest.into_iter().map(|r| r.1.clone()).collect(), more, next)
}

/// Walks every page with a cursor while writes and commits happen between the pages, and checks each page
/// exactly against the rule of `TraceQuery::cursor` on the state of that moment (also with ties on time and
/// copies of one span). The walk ends when a page has no cursor.
#[test]
fn model_cursor_walk_with_writes() {
    par(seeds(0..12), |seed| {
        let dir = TempDir::new(&format!("walk{seed}"));
        let mut g = Gen::new(seed, SAFE, 3 + seed as usize % 5);
        let mut cur = State::default();
        let st = Store::open(&dir.0, Options { durability: Durability::None, commit_interval: None, ..small() }).unwrap();
        for _ in 0..25 {
            apply_random_op(&mut g, &st, None, &mut cur);
        }
        st.commit().unwrap();
        for walk in 0..12 {
            let traces = walk % 2 == 1;
            let (sort, limit, preview_chars) = (g.sort(), 1 + g.r.below(4) as usize, g.preview_chars());
            let ctx = format!("seed {seed} walk {walk} traces {traces} {sort:?} limit {limit} previews {preview_chars:?}");
            let k = g.r.below(3);
            let filter = if g.r.chance(50) { Filter::default() } else { g.filter(&cur, k) };
            let tq = if g.r.chance(50) { TraceQuery::default() } else { g.trace_query(&cur) };
            let (mut at, mut cursor, mut pages) = (None, None, 0);
            loop {
                pages += 1;
                assert!(pages < 500, "{ctx}: the walk does not end");
                let (got, next) = if traces {
                    let q = TraceQuery { sort, limit, cursor: cursor.clone(), preview_chars, ..tq.clone() };
                    let Some(want) = cur.find_traces(&TraceQuery { limit: usize::MAX, ..q.clone() }) else {
                        assert!(st.find_traces(&q).is_err(), "{ctx}: find_traces should fail");
                        break;
                    };
                    let all: Vec<(Key, TraceRef)> = want.traces.into_iter().map(|t| ((t.started_at, t.trace_id.clone(), String::new()), t)).collect();
                    let (rows, more, next) = page_after(&all, sort, &at, limit);
                    let p = st.find_traces(&q);
                    check_ids(&st, &q, &p).unwrap_or_else(|e| panic!("{ctx}: page {pages}: {e}"));
                    let p = p.unwrap_or_else(|e| panic!("{ctx}: page {pages}: {e}"));
                    assert_eq!(p.count, want.count, "{ctx}: page {pages}: count");
                    assert_eq!(p.traces, rows, "{ctx}: page {pages}");
                    assert_eq!(p.next_cursor.is_some(), more, "{ctx}: page {pages}: next_cursor");
                    (p.next_cursor, next)
                } else {
                    let q = SearchQuery { filter: filter.clone(), sort, limit, cursor: cursor.clone(), preview_chars };
                    let Some(want) = cur.search(&q.filter, sort) else {
                        assert!(st.search_query(&q).is_err(), "{ctx}: search should fail");
                        break;
                    };
                    let all: Vec<(Key, SpanRef)> =
                        want.iter().map(|s| ((s.started_at, s.span_id.clone(), s.trace_id.clone()), span_ref(s, preview_chars))).collect();
                    let (rows, more, next) = page_after(&all, sort, &at, limit);
                    let p = st.search_query(&q).unwrap_or_else(|e| panic!("{ctx}: page {pages}: {e}"));
                    assert_eq!(p.spans, rows, "{ctx}: page {pages}");
                    assert_eq!(p.next_cursor.is_some(), more, "{ctx}: page {pages}: next_cursor");
                    (p.next_cursor, next)
                };
                let Some(c) = got else { break };
                (cursor, at) = (Some(c), next);
                // Writes between the pages, for the first pages of the walk.
                if pages < 8 {
                    for _ in 0..g.r.below(4) {
                        apply_random_op(&mut g, &st, None, &mut cur);
                    }
                    st.commit().unwrap();
                }
            }
        }
        st.close().unwrap();
    });
}

/// Many ties on time across segments, ids that sort between the dictionary blocks, and copies of spans: walking
/// every page with a cursor gives every row exactly once, in order. Also the cursor errors.
#[test]
fn cursor_walk_many_ties() {
    let dir = TempDir::new("ties");
    let st = Store::open(&dir.0, Options { durability: Durability::None, commit_interval: None, ..small() }).unwrap();
    let mut all: Vec<Span> = Vec::new();
    for batch in 0..4 {
        let mut v = Vec::new();
        for i in 0..1500 {
            // 3 traces share every span id, 20 distinct times, every 50th span written twice
            let mut sp = Span::new(format!("t{}", (i + batch) % 3), format!("s{:05}", i * 7 % 1000), "tool_call", (i % 20) as i64);
            sp.input = format!("in {i} ü");
            v.push(sp.clone());
            if i % 50 == 0 {
                v.push(sp);
            }
        }
        st.write(v.clone()).unwrap();
        st.commit().unwrap(); // a segment per batch
        all.extend(v);
    }
    for sort in [Sort::Newest, Sort::Oldest] {
        let mut want: Vec<SpanRef> = all.iter().map(|s| span_ref(s, None)).collect();
        want.sort_by(|a, b| {
            let t = if sort == Sort::Newest { b.started_at.cmp(&a.started_at) } else { a.started_at.cmp(&b.started_at) };
            t.then_with(|| (&a.span_id, &a.trace_id).cmp(&(&b.span_id, &b.trace_id)))
        });
        for limit in [1, 7, 1000] {
            let mut q = SearchQuery { sort, limit, ..Default::default() };
            let mut got = Vec::new();
            loop {
                let p = st.search_query(&q).unwrap();
                got.extend(p.spans);
                assert!(got.len() <= want.len(), "{sort:?} limit {limit}: more rows than spans");
                match p.next_cursor {
                    Some(c) => q.cursor = Some(c),
                    None => break,
                }
            }
            assert_eq!(got.len(), want.len(), "{sort:?} limit {limit}");
            assert!(got == want, "{sort:?} limit {limit}: first difference at {:?}", got.iter().zip(&want).position(|(a, b)| a != b));
        }
        // traces: 3 of them, each page of 1
        let mut tq = TraceQuery { sort, limit: 1, ..Default::default() };
        let mut ids = Vec::new();
        loop {
            let l = st.find_traces(&tq).unwrap();
            assert_eq!(l.count, 3);
            ids.extend(l.traces.into_iter().map(|t| t.trace_id));
            assert!(ids.len() <= 3, "{sort:?}: more rows than traces");
            match l.next_cursor {
                Some(c) => tq.cursor = Some(c),
                None => break,
            }
        }
        assert_eq!(ids, ["t0", "t1", "t2"], "{sort:?}"); // all start at 0: by trace id
    }
    // Errors: not a cursor, a span cursor for traces, another sort.
    let c = st.search_query(&SearchQuery { limit: 1, ..Default::default() }).unwrap().next_cursor.unwrap();
    let err = |r: Result<SpanList>| r.unwrap_err().to_string();
    assert!(err(st.search_query(&SearchQuery { cursor: Some("nope!".into()), ..Default::default() })).contains("cursor is not valid"));
    assert!(err(st.search_query(&SearchQuery { cursor: Some(c.clone()), sort: Sort::Oldest, ..Default::default() })).contains("cursor is for sort newest"));
    let e = st.find_traces(&TraceQuery { cursor: Some(c), ..Default::default() }).unwrap_err().to_string();
    assert!(e.contains("cursor is from the list of spans, not of traces"), "{e}");
    st.close().unwrap();
}

fn store_with(tag: &str, opts: Options, spans: Vec<Span>) -> (TempDir, Store) {
    let dir = TempDir::new(tag);
    let st = Store::open(&dir.0, opts).unwrap();
    st.write(spans).unwrap();
    st.commit().unwrap();
    (dir, st)
}

fn small() -> Options {
    Options { writer_heap_bytes: 16_000_000, ..Default::default() }
}

fn text_span(sid: &str, input: &str) -> Span {
    let mut s = Span::new("t", sid, "tool_call", 0);
    s.input = input.into();
    s
}

/// The tokenizer rules the reference relies on, pinned; then the store against the reference on tricky texts.
#[test]
fn tokenizer_mirror() {
    let w = |t: &str| tokens(t).into_iter().map(|(_, w)| w).collect::<Vec<_>>();
    assert_eq!(w("Hello, WORLD! can't x_1"), ["hello", "world", "can", "t", "x", "1"]);
    assert_eq!(w("错误: 内存不足 OOM"), ["错", "误", "内", "存", "不", "足", "oom"]);
    assert_eq!(w("abc東京def"), ["abc", "東", "京", "def"]);
    assert_eq!(w("東京タワー・ひらがな"), ["東", "京", "タ", "ワ", "ー", "ひ", "ら", "が", "な"]);
    assert_eq!(w("한국어 텍스트"), ["한국", "국어", "텍스", "스트"]); // Hangul syllables: pairs
    assert_eq!(w("ภาษาไทย ที่ ณ ปี๒๕"), ["ภา", "าษ", "ษา", "าไ", "ไท", "ทย", "ที", "ี่", "ณ", "ปี", "๒๕"]);
    assert_eq!(w("ខ្មែរ\u{200B}ភាសា"), w("ខ្មែរភាសា"));
    assert_eq!(w("हिन्दी क़लम cafe\u{301} \u{301}x"), ["हिन्दी", "क़लम", "cafe\u{301}", "x"]);
    assert_eq!(w("Straße STRASSE ΣΊΣΥΦΟΣ σίσυφος İstanbul ıI"), ["strasse", "strasse", "σίσυφοσ", "σίσυφοσ", "istanbul", "ıi"]);
    assert_eq!(tokens(&format!("x {} y", "b".repeat(256))), [(0, "x".to_string()), (2, "y".to_string())]);
    assert_eq!(w(&"b".repeat(255)).len(), 1);
    assert_eq!(w(&"Ⱥ".repeat(127)), ["ⱥ".repeat(127)]); // 254 bytes before lowercasing: kept (381 after)
    assert_eq!(w(&"İ".repeat(128)), ["i".repeat(128)]); // 256 bytes as written, 128 after the case rules: kept
    assert_eq!(w(&"ß".repeat(128)).len(), 0); // 256 bytes as written and as `ss`: dropped

    let long255 = "l".repeat(255);
    let long256 = "m".repeat(256);
    let texts = [
        "错误: 内存不足, 请重试".to_string(),
        "東京タワーに行きました".to_string(),
        "abc東京def Straße naïve_x İstanbul".to_string(),
        format!("open {long255} file"),
        format!("open {long256} file"),
        "open the file".to_string(),
        format!("{}東{}", "a".repeat(255), "b".repeat(256)),
        format!("{} {}", "é".repeat(127), "é".repeat(128)),
        "ΣΊΣΥΦΟΣ σίσυφος 한국어".to_string(),
        "ภาษาไทยที่นี่ ខ្មែរ\u{200B}ភាសា 한국어를 배운다".to_string(),
        "हिन्दी cafe\u{301} GROẞ".to_string(),
    ];
    let spans: Vec<Span> = texts.iter().enumerate().map(|(i, t)| text_span(&format!("s{i}"), t)).collect();
    let (_d, st) = store_with("tok", small(), spans.clone());
    let m = State { spans: spans.iter().map(norm).collect(), ..Default::default() };
    let qs = [
        Text::phrase("内存不足"),
        Text::phrase("存不"),
        Text::phrase("足不存内"),
        Text::words("足不存内"),
        Text::phrase("東京タワー"),
        Text::phrase("abc東京def"),
        Text::words("STRASSE"),
        Text::words("straße naïve"),
        Text::words(long255.to_uppercase()),
        Text::phrase(format!("open {long255} file")),
        Text::phrase(format!("open {long256} file")), // matches across the dropped word (and "open the file")
        Text::phrase("open file"),
        Text::words(long256.clone()), // no searchable words
        Text::words(format!("{} {long256}", "a".repeat(255))),
        Text::phrase(format!("{}東", "a".repeat(255))),
        Text::words("é".repeat(127)),
        Text::words("é".repeat(128)),
        Text::words("σίσυφος"),
        Text::words("ςίσυφοσ"),
        Text::words("한국어"),
        Text::words("istanbul"),
        Text::words(lower("İstanbul")),
        Text::words("ภาษา"),
        Text::phrase("ไทยที่"),
        Text::phrase("ทยไ"),
        Text::words("ไทยภาษา"), // every pair but `ยภ` is in the text
        Text::words("ที่ไทย"),   // every pair is in the text, not in this order: no space, so it is a phrase: not found
        Text::words("ที่ ไทย"),  // with a space: two runs, in any order: found
        Text::words("足不"),    // both characters are in the text, not in this order: not found
        Text::words("不足 内存"), // two runs in the other order: found
        Text::phrase("ที่ไทย"),
        Text::phrase("ที่นี่"),  // the pair `ี่` is in this phrase two times
        Text::phrase("นี่ที่"),
        Text::words("ท"),       // one char of a run: not a word
        Text::phrase("ខ្មែរភាសា"),
        Text::words("한국어"),
        Text::words("국"),
        Text::phrase("한국어를 배운"),
        Text::words("हिन"),
        Text::words("हिन्दी CAFE\u{301}"),
        Text::words("cafe"),
        Text::words("gross"),
    ];
    let qs: Vec<Q> = qs.into_iter().map(|t| Q::Search(Filter { text: Some(t), ..Default::default() }, Sort::Oldest, 100)).collect();
    verify("tokenizer", &st, &m, &["t".into()], &qs);
}

/// Summary rules on hand-made traces (the random suite covers them too; these are readable examples).
#[test]
fn summary_rules() {
    let sp = |t: &str, s: &str, parent: Option<&str>, at: i64| {
        let mut x = Span::new(t, s, "tool_call", at);
        x.parent_span_id = parent.map(Into::into);
        x
    };
    // no root: the earliest span stands in (ties: smallest span id); user from the earliest span that has one
    let mut a = sp("noroot", "b", Some("ghost"), 5);
    a.user_id = Some("late".into());
    let mut b = sp("noroot", "a", Some("ghost"), 5);
    b.ended_at = Some(9);
    let mut c = sp("noroot", "c", Some("a"), 3);
    c.user_id = Some("early".into());
    c.ended_at = Some(4);
    // two roots: ONE trace, the earliest root (ties by span id); an empty user is no user
    let mut r1 = sp("tworoots", "r1", None, 4);
    r1.user_id = Some(String::new());
    r1.name = "first".into();
    let mut r0 = sp("tworoots", "r0", None, 4);
    r0.user_id = Some("u".into());
    let child = sp("tworoots", "x", Some("r1"), 1);
    // failures: status Error with no message counts, an empty message alone does not; nano-dollars; sums saturate
    let mut e1 = sp("sums", "e1", None, 0);
    e1.status = Status::Error;
    e1.input_tokens = u64::MAX;
    e1.cost = Some(4e-10);
    let mut e2 = sp("sums", "e2", Some("e1"), 0);
    e2.error = Some(String::new());
    e2.input_tokens = 2;
    e2.cost = Some(1.8e10);
    let mut ok = sp("sums", "ok", Some("e1"), 0);
    ok.status = Status::Ok;
    ok.cost = Some(1.8e10);
    ok.events = Some(json!([{"name": "exception", "attributes": {"type": "Timeout", "n": 1.5}}]));
    ok.attributes = Some(json!({"with space": {"ключ": [1, "x", {"deep": true}]}, "f": 1.0, "u": u64::MAX}));
    let spans = vec![a, b, c, r1, r0, child, e1, e2, ok];
    for cluster in [false, true] {
        let (_d, st) = store_with("rules", Options { cluster_by_trace: cluster, ..small() }, spans.clone());
        let m = State { spans: spans.iter().map(norm).collect(), ..Default::default() };
        let one = |t: &str| {
            st.find_traces(&TraceQuery { filter: TraceFilter { trace_id: Some(t.into()), ..Default::default() }, limit: 1, ..Default::default() })
                .unwrap()
                .traces
                .remove(0)
        };
        let t = one("noroot");
        assert_eq!((t.root_span_id.as_str(), t.started_at, t.ended_at, t.user_id.as_deref()), ("c", 3, Some(9), Some("early")));
        let t = one("tworoots");
        assert_eq!((t.root_span_id.as_str(), t.name.as_deref(), t.user_id.as_deref(), t.started_at), ("r0", None, Some("u"), 1));
        let t = one("sums");
        assert_eq!((t.error_count, t.input_tokens, t.cost_nanos), (1, u64::MAX, u64::MAX));
        assert!(st.aggregate(&Filter::default(), GroupBy::All, &[Metric::InputTokens]).is_err(), "aggregate must not wrap");
        assert!(st.aggregate(&Filter::default(), GroupBy::All, &[Metric::CostNanos]).is_err());
        let attr = |p: &str, v: Value| Filter { attributes: vec![(p.into(), v)], ..Default::default() };
        let qs = vec![
            Q::Count(attr("with space.ключ", json!(1))),
            Q::Count(attr("with space.ключ", json!("x"))),
            Q::Count(attr("with space.ключ.deep", json!(true))),
            Q::Count(attr("f", json!(1))), // the whole float 1.0 is found by the integer 1
            Q::Count(attr("u", json!(u64::MAX))),
            Q::Count(attr("u", Value::Null)), // not a leaf value: an error
            Q::Agg(AggregateQuery {
                group_by: GroupBy::Field(StrField::TraceId),
                metrics: vec![Metric::OutputTokens, Metric::DurationMs, Metric::ErrorCount],
                ..Default::default()
            }),
            Q::Find(TraceQuery { any_span: vec![Filter { has_error: Some(false), ..Default::default() }], limit: 10, ..Default::default() }),
        ];
        verify("rules", &st, &m, &["noroot".into(), "tworoots".into(), "sums".into()], &qs);
        st.close().unwrap();
    }
}

/// A second writer is refused, uncommitted work is dropped on close, a read-only store of no store fails.
#[test]
fn lifecycle() {
    let dir = TempDir::new("life");
    assert!(Store::open(&dir.0, Options { read_only: true, ..small() }).is_err());
    let st = Store::open(&dir.0, small()).unwrap();
    assert!(Store::open(&dir.0, small()).is_err(), "second writer");
    let ro = Store::open(&dir.0, Options { read_only: true, ..small() }).unwrap();
    st.write(vec![Span::new("t", "a", "agent_run", 1)]).unwrap();
    st.commit().unwrap();
    // close and drop commit uncommitted work
    st.write(vec![Span::new("t", "b", "agent_run", 2)]).unwrap();
    st.close().unwrap();
    let st = Store::open(&dir.0, small()).unwrap();
    assert_eq!((st.span_count(), st.trace_count()), (2, 1));
    st.delete_trace("t").unwrap();
    drop(st);
    let st = Store::open(&dir.0, small()).unwrap();
    assert_eq!((st.span_count(), st.trace_count()), (0, 0));
    ro.refresh().unwrap();
    assert_eq!(ro.span_count(), 0);
    st.close().unwrap();
}

// ---------------------------------------------------------------- regressions (bugs found by this test, fixed)

fn count_attr(st: &Store, path: &str, v: Value) -> u64 {
    st.count(&Filter { attributes: vec![(path.into(), v)], ..Default::default() }).unwrap()
}

/// Was a bug (query.rs `Store::build`): a whole float filter value (1.0) never matched, because the index stores
/// whole floats as integers.
#[test]
fn whole_float_attribute_filter() {
    let mut s = Span::new("t", "s", "tool_call", 0);
    s.attributes = Some(json!({"temperature": 1.0, "zero": 0.0}));
    let (_d, st) = store_with("float", small(), vec![s]);
    assert_eq!(count_attr(&st, "temperature", json!(1)), 1); // passes: the integer finds it
    assert_eq!(count_attr(&st, "temperature", json!(1.0)), 1, "1.0 does not find the 1.0 it was given");
    assert_eq!(count_attr(&st, "zero", json!(0.0)), 1);
}


/// Was a bug (span.rs `Fields::to_doc`): RFC 3339 strings in attributes became Tantivy dates: changed on read
/// (offset converted to UTC) and not found by a string filter.
#[test]
fn date_string_attribute() {
    let mut s = Span::new("t", "s", "tool_call", 0);
    s.attributes = Some(json!({"at": "2024-01-01T10:00:00+02:00"}));
    let (_d, st) = store_with("date", small(), vec![s.clone()]);
    let back = st.get_trace("t").unwrap().remove(0).attributes;
    let found = count_attr(&st, "at", json!("2024-01-01T10:00:00+02:00"));
    assert_eq!((back, found), (s.attributes, 1));
}


/// Was a bug (score.rs `score_to_doc`, query.rs score bounds): Tantivy orders f64 terms by bits, where -0.0 < 0.0,
/// so a score of -0.0 failed `min: 0.0`.
#[test]
fn negative_zero_score() {
    let dir = TempDir::new("negzero");
    let st = Store::open(&dir.0, small()).unwrap();
    st.write(vec![Span::new("t", "s", "tool_call", 0)]).unwrap();
    st.write_scores(vec![Score::new("t", "x", -0.0, 0)]).unwrap();
    st.commit().unwrap();
    let n = |min: Option<f64>, max: Option<f64>| {
        st.find_traces(&TraceQuery { any_score: vec![ScoreFilter { name: "x".into(), min, max, ..Default::default() }], limit: 1, ..Default::default() })
            .unwrap()
            .count
    };
    assert_eq!((n(Some(0.0), None), n(None, Some(0.0)), n(Some(-0.0), Some(-0.0))), (1, 1, 1));
    st.close().unwrap();
}

// ---------------------------------------------------------------- concurrency

/// Several threads write at once, each to its own traces (so the result does not depend on the order between
/// threads), while another thread commits now and then. Then everything must be there, also after a crash.
fn concurrent_case(seed: u64) {
    // The references of pending spans with several callers: the place of a record is given under the lock of the log.
    testing::READ_BACK.set(true);
    let opts = Options {
        durability: [Durability::Os, Durability::None, Durability::Os, Durability::Disk][(seed % 4) as usize],
        commit_interval: if seed % 2 == 0 { Some(Duration::from_millis(20)) } else { None },
        max_queued_bytes: [1, 1000, 1 << 20][(seed % 3) as usize],
        ..opts_for(seed)
    };
    let ctx = format!("concurrent seed {seed} opts {opts:?}");
    let dir = TempDir::new(&format!("conc{seed}"));
    let st = Store::open(&dir.0, opts.clone()).unwrap();
    let ops = if opts.durability == Durability::Disk { 6 } else { 15 };
    let priced = opts.prices.is_some();
    let done = std::sync::atomic::AtomicBool::new(false);
    let parts: Vec<(Vec<String>, State)> = std::thread::scope(|sc| {
        let committer = sc.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                st.commit().unwrap();
                std::thread::sleep(Duration::from_millis(3));
            }
        });
        let writers: Vec<_> = (0..3)
            .map(|w| {
                let st = &st;
                sc.spawn(move || {
                    let mut g = Gen::new(seed * 31 + w, SAFE, 3);
                    g.tids = g.tids.iter().map(|t| format!("w{w}-{t}")).collect();
                    g.orphan = format!("w{w}-orphan");
                    g.score_sessions = format!("w{w}-");
                    let mut m = State { priced, ..Default::default() };
                    for _ in 0..ops {
                        apply_random_op(&mut g, st, None, &mut m);
                    }
                    let mut tids = g.tids.clone();
                    tids.push(g.orphan.clone());
                    (tids, m)
                })
            })
            .collect();
        let parts = writers.into_iter().map(|h| h.join().unwrap()).collect();
        done.store(true, Ordering::Relaxed);
        committer.join().unwrap();
        parts
    });
    let mut m = State { priced, ..Default::default() };
    let mut tids = Vec::new();
    for (t, part) in parts {
        tids.extend(t);
        m.spans.extend(part.spans);
        m.scores.extend(part.scores);
    }
    if opts.durability != Durability::None {
        // every write returned: a crash copy holds them all
        let copy = TempDir::new("conc-crash");
        crash_copy(&dir.0, &copy.0);
        let c = Store::open(&copy.0, Options { commit_interval: None, ..opts.clone() }).unwrap();
        verify(&format!("{ctx} crash copy"), &c, &m, &tids, &[]);
        c.close().unwrap();
    }
    st.commit().unwrap();
    let mut g = Gen::new(seed, SAFE, 1);
    let qs = g.queries(&m, 30);
    verify(&format!("{ctx} after commit"), &st, &m, &tids, &qs);
    st.close().unwrap();
}

#[test]
fn concurrent_writers() {
    par(seeds(0..6), concurrent_case);
}

/// Writers blocked on a full queue (max_queued_bytes = 1) and a thread that commits in a loop must not deadlock.
/// The watchdog fails the test when no write returns for 30 s (commits are slow on a busy disk, so no total limit).
#[test]
fn no_deadlock_with_a_tiny_queue() {
    let progress = std::sync::Arc::new(AtomicUsize::new(0));
    let (tx, rx) = std::sync::mpsc::channel();
    let p = progress.clone();
    std::thread::spawn(move || {
        testing::READ_BACK.set(true);
        let dir = TempDir::new("deadlock");
        let opts = Options { durability: Durability::Os, commit_interval: Some(Duration::from_millis(2)), max_queued_bytes: 1, ..small() };
        let st = Store::open(&dir.0, opts).unwrap();
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|sc| {
            sc.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    st.commit().unwrap();
                }
            });
            let ws: Vec<_> = (0..4)
                .map(|w| {
                    let (st, p) = (&st, &p);
                    sc.spawn(move || {
                        for i in 0..30 {
                            let mut s = Span::new(format!("w{w}"), format!("s{i}"), "k", i);
                            s.input = "x ".repeat(i as usize % 50);
                            if i % 3 == 0 {
                                st.upsert(vec![s]).unwrap();
                            } else {
                                st.write(vec![s]).unwrap();
                            }
                            p.fetch_add(1, Ordering::SeqCst);
                        }
                    })
                })
                .collect();
            ws.into_iter().for_each(|h| h.join().unwrap());
            done.store(true, Ordering::Relaxed);
        });
        st.commit().unwrap();
        assert_eq!(st.span_count(), 120);
        st.close().unwrap();
        tx.send(()).unwrap();
    });
    let (mut last, mut since) = (0, std::time::Instant::now());
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(()) => return,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => panic!("the test thread failed"),
            Err(_) => {}
        }
        let now = progress.load(Ordering::SeqCst);
        if now != last {
            (last, since) = (now, std::time::Instant::now());
        }
        assert!(since.elapsed() < Duration::from_secs(30), "deadlock: no write returned for 30 s ({last} of 120 done)");
    }
}

// ---------------------------------------------------------------- write log regressions

fn os_manual() -> Options {
    Options { durability: Durability::Os, commit_interval: None, ..small() }
}

fn log_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(testing::live(dir).join("wal")).unwrap().flatten().map(|e| e.path()).collect();
    v.sort();
    v
}

/// Was a bug (wal.rs `Wal::open`): a cut record ended the replay of ALL log files, so writes made after a
/// torn-log recovery (in a new file) were lost by the next crash.
#[test]
fn torn_record_does_not_hide_later_log_files() {
    let dir = TempDir::new("torn-hides");
    // record 1 is committed; its log file is kept as a timer commit would keep it, with a cut record 2 after it
    let st = Store::open(&dir.0, os_manual()).unwrap();
    st.write(vec![Span::new("t", "x1", "k", 1)]).unwrap();
    let file = log_files(&dir.0).into_iter().find(|p| std::fs::metadata(p).unwrap().len() > 0).unwrap();
    let rec = std::fs::read(&file).unwrap();
    st.close().unwrap(); // commits record 1, deletes its file
    let mut torn = rec.clone();
    torn[8..16].copy_from_slice(&2u64.to_le_bytes());
    torn.pop();
    std::fs::write(&file, [rec, torn].concat()).unwrap();
    // recovery: record 2 is gone (correct); a new write gets number 2 in a new file
    let st = Store::open(&dir.0, os_manual()).unwrap();
    assert_eq!(st.span_count(), 1);
    st.write(vec![Span::new("t", "y", "k", 2)]).unwrap();
    // crash before any commit
    let copy = TempDir::new("torn-hides-copy");
    crash_copy(&dir.0, &copy.0);
    drop(st);
    let c = Store::open(&copy.0, os_manual()).unwrap();
    assert_eq!(c.span_count(), 2, "the write after recovery was lost; log files: {:?}", log_files(&copy.0));
    c.close().unwrap();
}

/// Was a bug (wal.rs `Wal::open` + `Wal::committed`): after a reopen, the empty log file left by the last commit
/// was both the new current file and in the list to delete, so the first timer commit could delete uncommitted
/// writes. Timing dependent: crash right after the first timer commit while writes go on.
#[test]
fn reopen_keeps_the_current_log_file() {
    let mut lost = Vec::new();
    for trial in 0..5 {
        let dir = TempDir::new("reuse");
        Store::open(&dir.0, os_manual()).unwrap().close().unwrap(); // leaves an empty log file for the next record
        let st = Store::open(&dir.0, Options { commit_interval: Some(Duration::from_millis(300)), ..os_manual() }).unwrap();
        let done = AtomicUsize::new(0);
        let stop = std::sync::atomic::AtomicBool::new(false);
        let copy = TempDir::new("reuse-copy");
        let acked = std::thread::scope(|sc| {
            sc.spawn(|| {
                let mut i = 0;
                while !stop.load(Ordering::Relaxed) {
                    st.write(vec![Span::new("t", format!("s{i}"), "k", i)]).unwrap();
                    i += 1;
                    done.store(i as usize, Ordering::SeqCst);
                }
            });
            // right after the first timer commit (writes go on during it), "crash"
            while st.span_count() == 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
            let acked = done.load(Ordering::SeqCst);
            crash_copy(&dir.0, &copy.0);
            stop.store(true, Ordering::Relaxed);
            acked
        });
        drop(st);
        let c = Store::open(&copy.0, os_manual()).unwrap();
        if c.span_count() < acked as u64 {
            lost.push(format!("trial {trial}: {} spans after the crash, {acked} writes had returned", c.span_count()));
        }
    }
    assert!(lost.is_empty(), "{lost:#?}");
}
