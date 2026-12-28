//! Trace summaries: one document per trace, kept up to date by the writer.
//!
//! A summary holds what trace questions need (start, user, sums, and "facts" such as "has a tool_call span that
//! failed"), so most trace queries read one document per trace and need no join over spans.
//!
//! At each commit the writer makes the summary of every trace it touched. For a trace it remembers, it moves the
//! running summary (`Running`) by the spans that went and came. For any other trace it starts from the facts of the
//! spans already in the index (read from columns).

use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeSet, HashMap};

use tantivy::columnar::{Column, StrColumn};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::{DocId, DocSet, Searcher, SegmentReader, TantivyDocument, TERMINATED};

use crate::load::table_bytes;
use crate::span::{f, nanos, Fields, DOC_TRACE};
use crate::{Result, Span};

/// Characters of the previews that a summary keeps: the first 200 of the input and of the output of its trace.
///
/// A character is a Unicode scalar value. A list that asks for at most this many (`TraceQuery::preview_chars`), and
/// every session row, reads no stored span. A list that asks for more reads the stored span of each longer text.
// 200: what session rows always give (about two lines of a list row), and the value in our own examples of a trace
// list; `preview_chars` has no default and no maximum to take a value from (ANU-71).
pub const KEPT_PREVIEW_CHARS: usize = 200;

/// The first `n` characters (Unicode scalar values) of `s`.
pub(crate) fn preview(s: &str, n: usize) -> &str {
    s.char_indices().nth(n).map_or(s, |(i, _)| &s[..i])
}

/// What a summary keeps of a text: its first `KEPT_PREVIEW_CHARS` characters.
fn kept(s: &str) -> Box<str> {
    preview(s, KEPT_PREVIEW_CHARS).into()
}

/// The input or the output of a span, as a summary needs it (`SpanFact::text`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum SpanText {
    /// The span has none (it is empty).
    #[default]
    None,
    /// The span has one, and only the index holds it: a span of an earlier commit.
    Stored,
    /// Its first `KEPT_PREVIEW_CHARS` characters: a span written since the last commit.
    Is(Box<str>),
}

impl SpanText {
    fn known(&self) -> Option<String> {
        match self {
            SpanText::Is(t) => Some(t.to_string()),
            _ => None,
        }
    }
}

/// The span that gives a trace one of its two previews.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Source {
    pub span_id: String,
    pub started_at: i64,
    /// Which copy (D140): its root flag and its end. A span id can have several copies with one start (`write`
    /// twice), and they need not be on the key of the pick: the root pick has the root flag in its key, the output
    /// pick the end, the input pick neither. With these, one copy of the span id has the key and the text.
    pub is_root: bool,
    pub ended_at: Option<i64>,
    /// The first `KEPT_PREVIEW_CHARS` characters of its text. None: not known here, the stored span has it (the writer
    /// then takes it from the summary of the last commit, or reads the stored span: `Writer::commit_inner`).
    pub text: Option<String>,
    /// Some: the pick counted more than one copy on its key, and `text` is not known here (`Tie`).
    pub tie: Option<Box<Tie>>,
}

impl Source {
    /// The same copy as `old`, which was in the index then and is now: its text did not change. Only for a pick that
    /// counted one span on its key: then one live copy of the span id has the key, and `old`, a live copy with the
    /// same start, root flag, end and text, has that key too.
    pub fn is(&self, old: &Source) -> bool {
        self.tie.is_none() && (self.span_id.as_str(), self.started_at, self.is_root, self.ended_at) == (old.span_id.as_str(), old.started_at, old.is_root, old.ended_at)
    }
}

/// A pick that counted more than one span on its key, and took a copy whose texts are not known here: copies of one
/// span id with one start (D140). The copy is the least by its kept texts among the copies equal to `fact` in the
/// fact part: the writer reads the stored ones (query.rs `stored_texts`, `Of::Tied`) and compares them with `best`.
#[derive(Clone, Debug)]
pub(crate) struct Tie {
    /// The fact part of the copy (`fact_cmp`). Its texts and its place are not set.
    pub fact: SpanFact,
    /// The least kept texts (input, output) of such copies written since the last commit: the index does not have
    /// them yet.
    pub best: Option<[String; 2]>,
}

impl PartialEq for Tie {
    fn eq(&self, o: &Tie) -> bool {
        fact_cmp(&self.fact, &o.fact).is_eq() && self.best == o.best
    }
}

/// The copy order (D140), part 1: the fact part. A span id can have several live copies in a store: `write` does not
/// look for an older version. Where an answer takes one copy, it takes the least by the copy order: this part, then
/// the kept texts (`copy_cmp`), then, where the stored spans are at hand, their line of `export` (export.rs
/// `least_copy`). So which copy an answer takes is a function of the live documents, never of the order in which
/// they came or lie in the index: a merge, a purge, a rewrite of documents and a reopen do not change it.
///
/// Both ways to make a fact give these fields with the same values: `SpanFact::of` (a span that comes, or a stored
/// span read back with its costs as the stored whole nano-dollars, `stored::Parts::exact_span`) and `FactColumns::fact`
/// (the columns of a committed span). `tags` are not in it (`of` keeps the caller's order, a column its own).
/// False before true; not set before a value; numbers by value; text by its bytes.
pub(crate) fn fact_cmp(a: &SpanFact, b: &SpanFact) -> Ordering {
    fact_key(a).cmp(&fact_key(b))
}

fn fact_key(x: &SpanFact) -> impl Ord + '_ {
    let SpanFact { is_root, kind, name, model, user_id, session_id, service, environment, has_error, ended_at, input_tokens, output_tokens, cost_nanos, more, first_token_ms, has_input, has_output, .. } = x;
    ((is_root, kind, name, model, user_id, session_id, service, environment, has_error, ended_at), (input_tokens, output_tokens, cost_nanos, more, first_token_ms, has_input, has_output))
}

/// The copy order, part 2: the kept texts (`kept`), input then output. None: this fact does not have them (a span of
/// an earlier commit: the index has them).
pub(crate) fn kept_texts(x: &SpanFact) -> Option<[&str; 2]> {
    match &x.texts {
        Some(t) => Some([&t[0], &t[1]]),
        None if !x.has_input && !x.has_output => Some(["", ""]),
        None => None,
    }
}

/// The copy order, parts 1 and 2. Both facts must have their kept texts (a stored span read back has them).
pub(crate) fn copy_cmp(a: &SpanFact, b: &SpanFact) -> Ordering {
    fact_cmp(a, b).then_with(|| kept_texts(a).cmp(&kept_texts(b)))
}

/// What a pick takes of the copies on its key (`Running::summary`).
struct Took<'a> {
    /// The copy: the least by the fact part, then by the kept texts.
    fact: &'a SpanFact,
    /// Its kept texts. None: a copy equal to it in the fact part is of an earlier commit, so which one is the least
    /// by the kept texts is known only from the stored spans (`Tie`).
    texts: Option<[&'a str; 2]>,
    /// With `texts` None: the least kept texts of those copies that have them here.
    best: Option<[&'a str; 2]>,
}

impl<'a> Took<'a> {
    fn of(on_key: Vec<&'a SpanFact>) -> Took<'a> {
        let least = *on_key.iter().min_by(|a, b| fact_cmp(a, b)).expect("a pick has a span");
        let same: Vec<&SpanFact> = on_key.into_iter().filter(|x| fact_cmp(x, least).is_eq()).collect();
        if same.iter().all(|x| kept_texts(x).is_some()) {
            let x = same.into_iter().min_by(|a, b| kept_texts(a).cmp(&kept_texts(b))).expect("the least is in it");
            Took { fact: x, texts: kept_texts(x), best: None }
        } else {
            Took { fact: least, texts: None, best: same.iter().filter_map(|x| kept_texts(x)).min() }
        }
    }

    /// The source of its input (`which` 0) or output (1). None: it has no such text.
    fn source(&self, which: usize) -> Option<Source> {
        let f = self.fact;
        [f.has_input, f.has_output][which].then(|| Source {
            span_id: f.span_id.clone(),
            started_at: f.started_at,
            is_root: f.is_root,
            ended_at: f.ended_at,
            text: self.texts.map(|t| t[which].to_string()),
            tie: self.texts.is_none().then(|| Box::new(Tie { fact: SpanFact { texts: None, at: None, pieces: None, ..f.clone() }, best: self.best.map(|b| b.map(str::to_string)) })),
        })
    }
}

/// Of the spans on the key of a pick that counted `n` of them: what it takes. None: one span, the one that `Least`
/// carries. `copies(id)` gives every span of the trace with that span id; `on_key` keeps those on the key.
fn tie<'a>(n: u64, copies: &impl Fn(&str) -> Vec<&'a SpanFact>, id: &str, on_key: impl Fn(&SpanFact) -> bool) -> Option<Took<'a>> {
    if n < 2 {
        return None;
    }
    crate::testing::copy_tie(0);
    let c: Vec<&SpanFact> = copies(id).into_iter().filter(|x| on_key(x)).collect();
    debug_assert_eq!(c.len() as u64, n, "a pick counts the copies on its key");
    Some(Took::of(c))
}

/// What the summary needs from one span. Small: no attributes, and of the input and output at most a preview.
#[derive(Clone, Debug)]
pub(crate) struct SpanFact {
    pub span_id: String,
    pub is_root: bool,
    pub kind: String,
    pub name: Option<String>,
    pub model: Option<String>,
    pub user_id: Option<String>,
    pub session_id: Option<String>,
    pub service: Option<String>,
    pub environment: Option<String>,
    pub tags: Vec<String>,
    pub has_error: bool,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_nanos: u64,
    /// Cache read, cache write and reasoning tokens, input cost, output cost (0: none).
    pub more: [u64; 5],
    /// Time to first token, ms after `started_at`.
    pub first_token_ms: Option<u64>,
    /// The span has an input / an output (not empty).
    pub has_input: bool,
    pub has_output: bool,
    /// What a summary keeps of its input and of its output (`kept`). Only on a span written since the last commit:
    /// the summary of its trace may need them, and the index cannot give them back before the commit. None: a span
    /// of an earlier commit (the index has its texts), or a span with no text. One pointer: the cache holds the
    /// facts of many spans (two texts in the struct made it 48 bytes larger).
    pub texts: Option<Box<[Box<str>; 2]>>,
    /// Where the JSON of the span is in the write log or the spool (wal.rs `Ref`), for a store that keeps
    /// references (ANU-72, docs/DESIGN-PIECES.md 3.8). Only on a span written since the last commit: `apply` sets
    /// it, the commit takes it away. One pointer, as `texts`: the cache holds facts with none.
    pub at: Option<Box<crate::wal::Ref>>,
    /// The piece part (ANU-72 change 3b-2, docs/DESIGN-PIECES.md 3.4): for the input and the output, the first own
    /// piece number and the count of own pieces ((0, 0): none). KNOWN when `apply` planned the span (also "no
    /// piece"); NOT KNOWN (None) when the fact was read back from the index, or the span went to a dirty hour.
    pub pieces: Option<Box<[(u64, u32); 2]>>,
}

impl SpanFact {
    /// Bytes of its strings on the heap, by capacity (for `testing::CACHE_HELD`).
    pub fn heap_bytes(&self) -> usize {
        let opt = |s: &Option<String>| s.as_ref().map_or(0, String::capacity);
        self.span_id.capacity()
            + self.kind.capacity()
            + [&self.name, &self.model, &self.user_id, &self.session_id, &self.service, &self.environment].into_iter().map(opt).sum::<usize>()
            + self.tags.capacity() * size_of::<String>()
            + self.tags.iter().map(String::capacity).sum::<usize>()
            + self.texts.as_ref().map_or(0, |t| size_of::<[Box<str>; 2]>() + t[0].len() + t[1].len())
            + self.at.as_ref().map_or(0, |_| size_of::<crate::wal::Ref>())
            + self.pieces.as_ref().map_or(0, |_| size_of::<[(u64, u32); 2]>())
    }
    /// Bytes of the two previews that came with the span (0 for a span of an earlier commit).
    pub fn text_bytes(&self) -> usize {
        self.texts.as_ref().map_or(0, |t| t[0].len() + t[1].len())
    }
    /// Its input (`which` 0) or its output (1), as a summary needs it.
    pub fn text(&self, which: usize) -> SpanText {
        match ([self.has_input, self.has_output][which], &self.texts) {
            (false, _) => SpanText::None,
            (true, None) => SpanText::Stored,
            (true, Some(t)) => SpanText::Is(t[which].clone()),
        }
    }
    pub fn of(s: &Span) -> SpanFact {
        SpanFact {
            span_id: s.span_id.clone(),
            is_root: s.parent_span_id.is_none(),
            kind: s.kind.clone(),
            name: (!s.name.is_empty()).then(|| s.name.clone()),
            model: s.model.clone(),
            user_id: s.user_id.clone(),
            session_id: s.session_id.clone(),
            service: s.service.clone(),
            environment: s.environment.clone(),
            tags: s.tags.clone(),
            has_error: s.has_error(),
            started_at: s.started_at,
            ended_at: s.ended_at,
            input_tokens: s.input_tokens,
            output_tokens: s.output_tokens,
            cost_nanos: s.cost_nanos().unwrap_or(0),
            more: [s.cache_read_tokens, s.cache_write_tokens, s.reasoning_tokens, s.input_cost.map_or(0, nanos), s.output_cost.map_or(0, nanos)],
            first_token_ms: s.time_to_first_token_ms,
            has_input: !s.input.is_empty(),
            has_output: !s.output.is_empty(),
            texts: (!s.input.is_empty() || !s.output.is_empty()).then(|| Box::new([kept(&s.input), kept(&s.output)])),
            at: None,
            pieces: None,
        }
    }
}

/// Facts are terms on the trace document. A span condition that maps to one fact needs no join (query.rs).
pub(crate) mod fact {
    const SEP: char = '\u{1f}';
    pub fn kind(k: &str) -> String {
        format!("k={k}")
    }
    pub fn model(m: &str) -> String {
        format!("m={m}")
    }
    pub fn name(n: &str) -> String {
        format!("n={n}")
    }
    /// A span of this kind failed.
    pub fn error_kind(k: &str) -> String {
        format!("e={k}")
    }
    pub fn kind_model(k: &str, m: &str) -> String {
        format!("km={k}{SEP}{m}")
    }
    pub fn kind_name(k: &str, n: &str) -> String {
        format!("kn={k}{SEP}{n}")
    }
    pub fn tag(t: &str) -> String {
        format!("tag={t}")
    }
    pub fn service(s: &str) -> String {
        format!("svc={s}")
    }
    pub fn environment(e: &str) -> String {
        format!("env={e}")
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct Summary {
    pub root_span_id: String,
    pub name: Option<String>,
    pub user: Option<String>,
    pub session: Option<String>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub span_count: u64,
    pub error_count: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_nanos: u64,
    /// Sums of `SpanFact::more`: cache read, cache write and reasoning tokens, input cost, output cost.
    pub more: [u64; 5],
    /// Ms from the start of the trace to its first token.
    pub first_token_ms: Option<u64>,
    pub facts: BTreeSet<String>,
    /// The span that gives the trace its input preview, and the one that gives its output preview. None: no span
    /// has such a text.
    pub input: Option<Source>,
    pub output: Option<Source>,
}

/// The smallest key among the spans of a trace that have one, kept while spans come and go.
#[derive(Debug, Default)]
enum Least<K, V> {
    /// No span has a key.
    #[default]
    None,
    /// The smallest key, what the first span that came with it carries, and how many spans have this key. Several:
    /// copies of one span id with one start; which of them counts is not the first that came but the least by the
    /// copy order (`fact_cmp`, D140), worked out when the summary is made (`Running::summary`, `tie`).
    Is(K, V, u64),
    /// Every span with the smallest key went. Each span that is left has a key above this one. Which key is now
    /// the smallest, only a pass over all the spans can say, unless a span comes with a key at or below this one:
    /// that span is then the smallest.
    Above(K),
}

impl<K, V> Least<K, V> {
    /// A span comes. `to` compares its key with a kept key; `make` gives its key and what it carries.
    fn add(&mut self, to: impl Fn(&K) -> Ordering, make: impl FnOnce() -> (K, V)) {
        let take = match self {
            Least::None => true,
            Least::Is(top, _, n) => match to(top) {
                Ordering::Less => true,
                Ordering::Equal => {
                    *n += 1;
                    false
                }
                Ordering::Greater => false,
            },
            Least::Above(bound) => to(bound) != Ordering::Greater,
        };
        if take {
            let (k, v) = make();
            *self = Least::Is(k, v, 1);
        }
    }

    /// A span goes. `to` compares its key with a kept key.
    fn remove(&mut self, to: impl Fn(&K) -> Ordering) {
        if let Least::Is(top, _, n) = self {
            if to(top) == Ordering::Equal {
                *n -= 1;
                if *n == 0 {
                    let Least::Is(top, ..) = std::mem::replace(self, Least::None) else { unreachable!() };
                    *self = Least::Above(top);
                }
            }
        }
    }

    /// How many spans have the smallest key: more than one only for copies of one span id (`tie`).
    fn n(&self) -> u64 {
        match self {
            Least::Is(.., n) => *n,
            _ => 0,
        }
    }

    fn get(&self) -> Option<(&K, &V)> {
        match self {
            Least::Is(k, v, _) => Some((k, v)),
            _ => None,
        }
    }

    fn known(&self) -> bool {
        !matches!(self, Least::Above(_))
    }
}

/// The summary of a trace, kept up to date while spans come and go (`add`, `remove`), so that a commit does not
/// pass over every span of a trace it touched: a trace of 100,000 spans written in batches of 100 took a pass over
/// all its spans per batch (ANU-64).
///
/// The rules of the summary (here and nowhere else; `tests/model.rs` has a copy that starts from the spans):
/// - Root: the span with no parent. With several, the earliest (ties: smallest span id). With none (the parent
///   was not sent to this store), the earliest span stands in, so the trace is still found.
/// - started_at: the earliest span start. ended_at: the latest span end.
/// - user and session: from the root, or else from the earliest span that has one.
/// - Time to first token: from the start of the trace to the earliest first token of any of its spans (the start
///   of that span plus its own time to first token). It is what the user waited for; the time of the first model
///   call alone would leave out the steps before it. None when no span has one.
/// - Previews (D33): the input and the output of the root. If the root has no input: that of the earliest span that
///   has one (start, then span id). If it has no output: that of the span that ended last among those that have
///   one (ties: the earlier start, then the smaller span id). The summary names the two spans (`Source`); it has
///   their texts only for spans written since the last commit (`SpanText`).
/// - Sums saturate at the 64-bit maximum.
/// - Copies (D140): spans with one span id and one start, which `write` gives when it gets a span twice, are on one
///   key. Of them a pick takes the least by the copy order (`fact_cmp`, then the kept texts), not the one that came
///   first: so the summary is a function of the live spans, whatever their order in memory or in the index.
///
/// What a span that goes can break: a smallest or largest value that only it had (`Least::Above`). The summary is
/// then not known (`exact` is false) until `Running::of` makes it again from all the spans. Sums and counts are
/// always exact: the sums are kept in 128 bits, because a sum cut at the 64-bit maximum cannot give a span back.
#[derive(Debug, Default)]
pub(crate) struct Running {
    spans: u64,
    errors: u64,
    /// Input tokens, output tokens, cost, then `SpanFact::more`.
    sums: [u128; 8],
    /// Each fact term (`fact`) with the number of times the spans give it.
    facts: HashMap<String, u64>,
    /// The bytes of the keys of `facts`, by capacity (`heap_bytes` in O(1)).
    keys: usize,
    start: Least<i64, ()>,
    /// The latest end, of the spans that have one.
    end: Least<Reverse<i64>, ()>,
    /// The earliest first token (span start plus its time to first token), of the spans that have one.
    first_token: Least<i128, ()>,
    /// The root: the smallest (has a parent, start, span id). With it: its name, user, session, input, output and
    /// end. (A text that came with the span stays here after the commit, when the span fact lets go of its copy: at
    /// most four texts per big trace, and it is still the text of that span.)
    root: Least<(bool, i64, String), (Option<String>, Option<String>, Option<String>, SpanText, SpanText, Option<i64>)>,
    /// The earliest span with a user, and with a session: (start, span id), and the value.
    user: Least<(i64, String), String>,
    session: Least<(i64, String), String>,
    /// The earliest span with an input: (start, span id), and the input, root flag and end (`Source`).
    input: Least<(i64, String), (SpanText, bool, Option<i64>)>,
    /// The span that ended last among those with an output: (end, latest first; start; span id), and the output and
    /// root flag.
    output: Least<(Reverse<i64>, i64, String), (SpanText, bool)>,
}

/// The fact terms that one span gives its trace, each as often as it gives it.
fn fact_terms(s: &SpanFact, mut f: impl FnMut(String)) {
    f(fact::kind(&s.kind));
    if let Some(m) = &s.model {
        f(fact::model(m));
        f(fact::kind_model(&s.kind, m));
    }
    if let Some(n) = &s.name {
        f(fact::name(n));
        f(fact::kind_name(&s.kind, n));
    }
    if s.has_error {
        f(fact::error_kind(&s.kind));
    }
    s.tags.iter().for_each(|t| f(fact::tag(t)));
    s.service.iter().for_each(|x| f(fact::service(x)));
    s.environment.iter().for_each(|x| f(fact::environment(x)));
}

/// The length of each fact term of `fact_terms`, at most (a prefix of at most 4 bytes and the separator).
fn fact_terms_len(s: &SpanFact, mut f: impl FnMut(usize)) {
    let k = s.kind.len() + 8;
    f(k);
    for x in [&s.model, &s.name].into_iter().flatten() {
        f(x.len() + 8);
        f(k + x.len());
    }
    if s.has_error {
        f(k + 8);
    }
    s.tags.iter().chain(&s.service).chain(&s.environment).for_each(|x| f(x.len() + 8));
}

fn sums_of(s: &SpanFact) -> [u64; 8] {
    [s.input_tokens, s.output_tokens, s.cost_nanos, s.more[0], s.more[1], s.more[2], s.more[3], s.more[4]]
}

fn first_token_of(s: &SpanFact) -> Option<i128> {
    // In 128 bits: a start plus a time can be above the largest time.
    Some(s.started_at as i128 + s.first_token_ms? as i128)
}

impl Running {
    pub fn of<'a>(spans: impl IntoIterator<Item = &'a SpanFact>) -> Running {
        let mut r = Running::default();
        spans.into_iter().for_each(|s| r.add(s));
        r
    }

    /// A span comes. Two spans with the same key (the same span id and start, written twice by `write`) are both
    /// counted on it; the summary takes the least of them by the copy order (`summary`).
    pub fn add(&mut self, s: &SpanFact) {
        self.spans += 1;
        self.errors += u64::from(s.has_error);
        for (a, b) in self.sums.iter_mut().zip(sums_of(s)) {
            *a += b as u128;
        }
        fact_terms(s, |t| match self.facts.entry(t) {
            std::collections::hash_map::Entry::Occupied(mut o) => *o.get_mut() += 1,
            std::collections::hash_map::Entry::Vacant(v) => {
                self.keys += v.key().capacity();
                v.insert(1);
            }
        });
        self.start.add(|k| s.started_at.cmp(k), || (s.started_at, ()));
        if let Some(e) = s.ended_at {
            self.end.add(|k| Reverse(e).cmp(k), || (Reverse(e), ()));
        }
        if let Some(t) = first_token_of(s) {
            self.first_token.add(|k| t.cmp(k), || (t, ()));
        }
        let at = (s.started_at, s.span_id.as_str());
        self.root.add(
            |k| (!s.is_root, at).cmp(&(k.0, (k.1, k.2.as_str()))),
            || ((!s.is_root, s.started_at, s.span_id.clone()), (s.name.clone(), s.user_id.clone(), s.session_id.clone(), s.text(0), s.text(1), s.ended_at)),
        );
        if let Some(u) = &s.user_id {
            self.user.add(|k| at.cmp(&(k.0, k.1.as_str())), || ((s.started_at, s.span_id.clone()), u.clone()));
        }
        if let Some(x) = &s.session_id {
            self.session.add(|k| at.cmp(&(k.0, k.1.as_str())), || ((s.started_at, s.span_id.clone()), x.clone()));
        }
        if s.has_input {
            self.input.add(|k| at.cmp(&(k.0, k.1.as_str())), || ((s.started_at, s.span_id.clone()), (s.text(0), s.is_root, s.ended_at)));
        }
        if let (Some(e), true) = (s.ended_at, s.has_output) {
            let key = (Reverse(e), s.started_at, s.span_id.as_str());
            self.output.add(|k| key.cmp(&(k.0, k.1, k.2.as_str())), || ((Reverse(e), s.started_at, s.span_id.clone()), (s.text(1), s.is_root)));
        }
    }

    /// A span goes: one that came with `add`, as it was then. Spans go by span id, all spans of an id at once
    /// (an `upsert`): a key that holds the span id goes whole, so what `root`, `user` and `session` carry is never
    /// that of a span that went while a twin stayed.
    pub fn remove(&mut self, s: &SpanFact) {
        self.spans -= 1;
        self.errors -= u64::from(s.has_error);
        for (a, b) in self.sums.iter_mut().zip(sums_of(s)) {
            *a -= b as u128;
        }
        fact_terms(s, |t| {
            if let Some(n) = self.facts.get_mut(&t) {
                *n -= 1;
                if *n == 0 {
                    let (k, _) = self.facts.remove_entry(&t).expect("found above");
                    self.keys -= k.capacity();
                }
            }
        });
        self.start.remove(|k| s.started_at.cmp(k));
        if let Some(e) = s.ended_at {
            self.end.remove(|k| Reverse(e).cmp(k));
        }
        if let Some(t) = first_token_of(s) {
            self.first_token.remove(|k| t.cmp(k));
        }
        let at = (s.started_at, s.span_id.as_str());
        self.root.remove(|k| (!s.is_root, at).cmp(&(k.0, (k.1, k.2.as_str()))));
        if s.user_id.is_some() {
            self.user.remove(|k| at.cmp(&(k.0, k.1.as_str())));
        }
        if s.session_id.is_some() {
            self.session.remove(|k| at.cmp(&(k.0, k.1.as_str())));
        }
        if s.has_input {
            self.input.remove(|k| at.cmp(&(k.0, k.1.as_str())));
        }
        if let (Some(e), true) = (s.ended_at, s.has_output) {
            let key = (Reverse(e), s.started_at, s.span_id.as_str());
            self.output.remove(|k| key.cmp(&(k.0, k.1, k.2.as_str())));
        }
    }

    /// False: a span that went held a smallest or largest value alone, and no span that came after took its place.
    /// The summary must be made again from all the spans (`Running::of`).
    pub fn exact(&self) -> bool {
        let texts = self.input.known() && self.output.known();
        self.spans == 0 || (self.start.known() && self.end.known() && self.first_token.known() && self.root.known() && self.user.known() && self.session.known() && texts)
    }

    /// The summary. None: no spans. Must be `exact`.
    ///
    /// `copies(id)`: every span of the trace with this span id. It is asked only for a pick that counted more than
    /// one span on its key (copies of one span id with one start, D140): a trace with no such copies never asks, and
    /// the summary costs what it cost before.
    pub fn summary<'a>(&self, copies: impl Fn(&str) -> Vec<&'a SpanFact>) -> Option<Summary> {
        debug_assert!(self.exact());
        let (rk, rv) = self.root.get().filter(|_| self.spans > 0)?;
        let started_at = *self.start.get()?.0;
        let untied = |span_id: &String, at: i64, is_root: bool, ended_at: Option<i64>, t: &SpanText| {
            (*t != SpanText::None).then(|| Source { span_id: span_id.clone(), started_at: at, is_root, ended_at, text: t.known(), tie: None })
        };
        let root = &rk.2;
        let (name, user, session, root_input, root_output) = match tie(self.root.n(), &copies, root, |x| (!x.is_root, x.started_at) == (rk.0, rk.1)) {
            Some(t) => (t.fact.name.clone(), t.fact.user_id.clone(), t.fact.session_id.clone(), t.source(0), t.source(1)),
            None => {
                let (name, user, session, input, output, end) = rv;
                (name.clone(), user.clone(), session.clone(), untied(root, rk.1, !rk.0, *end, input), untied(root, rk.1, !rk.0, *end, output))
            }
        };
        let value = |l: &Least<(i64, String), String>, of: fn(&SpanFact) -> &Option<String>| {
            let (k, v) = l.get()?;
            Some(match tie(l.n(), &copies, &k.1, |x| x.started_at == k.0 && of(x).is_some()) {
                Some(t) => of(t.fact).clone().expect("on the key"),
                None => v.clone(),
            })
        };
        let input = root_input.or_else(|| {
            let (k, (t, is_root, end)) = self.input.get()?;
            match tie(self.input.n(), &copies, &k.1, |x| x.started_at == k.0 && x.has_input) {
                Some(t) => t.source(0),
                None => untied(&k.1, k.0, *is_root, *end, t),
            }
        });
        let output = root_output.or_else(|| {
            let (k, (t, is_root)) = self.output.get()?;
            match tie(self.output.n(), &copies, &k.2, |x| (x.ended_at, x.started_at, x.has_output) == (Some(k.0 .0), k.1, true)) {
                Some(t) => t.source(1),
                None => untied(&k.2, k.1, *is_root, Some(k.0 .0), t),
            }
        });
        let sum = |i: usize| u64::try_from(self.sums[i]).unwrap_or(u64::MAX);
        Some(Summary {
            root_span_id: root.clone(),
            name,
            user: user.or_else(|| value(&self.user, |x| &x.user_id)),
            session: session.or_else(|| value(&self.session, |x| &x.session_id)),
            started_at,
            ended_at: self.end.get().map(|(e, _)| e.0),
            span_count: self.spans,
            error_count: self.errors,
            input_tokens: sum(0),
            output_tokens: sum(1),
            cost_nanos: sum(2),
            more: std::array::from_fn(|i| sum(3 + i)),
            first_token_ms: self.first_token.get().map(|(t, _)| u64::try_from(t - started_at as i128).unwrap_or(u64::MAX)),
            facts: self.facts.keys().cloned().collect(),
            input,
            output,
        })
    }

    /// Bytes it holds on the heap, an upper bound by capacity (`testing::CACHE_HELD`, the charge of a load: D249): the
    /// table of fact terms with its keys, and the strings of the picks.
    pub fn heap_bytes(&self) -> usize {
        table_bytes(self.facts.capacity(), size_of::<(String, u64)>()) + self.keys + self.picks()
    }

    /// The strings that the picks hold (root, user, session, input, output), by capacity.
    fn picks(&self) -> usize {
        let o = |s: &Option<String>| s.as_ref().map_or(0, String::capacity);
        let t = |t: &SpanText| if let SpanText::Is(b) = t { b.len() } else { 0 };
        let root = match &self.root {
            Least::Is(k, v, _) => k.2.capacity() + o(&v.0) + o(&v.1) + o(&v.2) + t(&v.3) + t(&v.4),
            Least::Above(k) => k.2.capacity(),
            Least::None => 0,
        };
        let pair = |l: &Least<(i64, String), String>| match l {
            Least::Is(k, v, _) => k.1.capacity() + v.capacity(),
            Least::Above(k) => k.1.capacity(),
            Least::None => 0,
        };
        let input = match &self.input {
            Least::Is(k, v, _) => k.1.capacity() + t(&v.0),
            Least::Above(k) => k.1.capacity(),
            Least::None => 0,
        };
        let output = match &self.output {
            Least::Is(k, v, _) => k.2.capacity() + t(&v.0),
            Least::Above(k) => k.2.capacity(),
            Least::None => 0,
        };
        root + pair(&self.user) + pair(&self.session) + input + output
    }

    /// At most what `add(s)` adds to `heap_bytes`, and holds for a moment (gate 3d: the load checks it before each
    /// span, D249): each fact term of the span as a new key (a `format!` string holds at most twice its length and
    /// 16), a growth of the table of terms (the old table is freed after), and the picks it may take (twice the
    /// strings of the span: the old pick is freed after).
    pub fn add_bound(&self, s: &SpanFact) -> usize {
        let (mut n, mut bytes) = (0, 0);
        fact_terms_len(s, |len| {
            n += 1;
            bytes += 2 * len + 16;
        });
        let grow = if self.facts.len() + n > self.facts.capacity() { table_bytes(2 * (self.facts.capacity() + n), size_of::<(String, u64)>()) } else { 0 };
        bytes + grow + 2 * (s.heap_bytes() + s.text_bytes())
    }

    /// A pick is held by copies of one span (one span id and one start, a `write` twice: D140). Its summary then
    /// resolves the tie with whole copies of the span (`Tie`), which `summary_bound` does not count: a load refuses
    /// such a trace before it makes the summary (gate 3d, the re-review of F79), and the commit makes it as before.
    pub fn tied(&self) -> bool {
        [self.root.n(), self.user.n(), self.session.n(), self.input.n(), self.output.n()].into_iter().any(|n| n > 1)
    }

    /// At most what `summary` holds while it runs, besides `heap_bytes`, for a summary with no tie (`tied`): a copy
    /// of every key in `Summary::facts`, and of the picks. A `BTreeSet` is built from a list (std collects the keys
    /// into a `Vec`, sorts it with a scratch of up to as many, then fills nodes of at most 11 keys, at least 5 but at
    /// the right edge): two lists of the keys, and at most 70 bytes a key and 2 KiB of nodes (a leaf of `String`
    /// keys is 280 bytes, an inner node 376). The re-review of F79: publication measured alone held the list and the
    /// scratch above a count of one list.
    pub fn summary_bound(&self) -> usize {
        self.keys + self.facts.len() * (2 * size_of::<String>() + 70) + 2048 + 2 * self.picks() + size_of::<Summary>()
    }
}

pub(crate) fn trace_doc(fs: &Fields, trace_id: &str, num: u64, s: &Summary) -> TantivyDocument {
    let mut d = TantivyDocument::default();
    d.add_u64(fs.doc_type, DOC_TRACE);
    d.add_text(fs.trace_id, trace_id);
    d.add_u64(fs.trace_num, num);
    d.add_text(fs.tr_id, trace_id);
    d.add_i64(fs.tr_started_at, s.started_at);
    if let Some(e) = s.ended_at {
        d.add_i64(fs.tr_ended_at, e);
        d.add_u64(fs.tr_duration_ms, e.abs_diff(s.started_at));
    }
    d.add_text(fs.tr_root_span_id, &s.root_span_id);
    for (field, v) in [(fs.tr_name, &s.name), (fs.tr_user, &s.user), (fs.tr_session, &s.session)] {
        if let Some(v) = v {
            d.add_text(field, v);
        }
    }
    d.add_u64(fs.tr_span_count, s.span_count);
    d.add_u64(fs.tr_error_count, s.error_count);
    d.add_u64(fs.tr_input_tokens, s.input_tokens);
    d.add_u64(fs.tr_output_tokens, s.output_tokens);
    d.add_u64(fs.tr_total_tokens, s.input_tokens.saturating_add(s.output_tokens));
    d.add_u64(fs.tr_cost_nanos, s.cost_nanos);
    // Only what the trace has: a trace with none of them costs nothing.
    for (field, n) in fs.tr_more.iter().zip(s.more) {
        if n > 0 {
            d.add_u64(*field, n);
        }
    }
    if let Some(t) = s.first_token_ms {
        d.add_u64(fs.tr_first_token_ms, t);
    }
    d.add_bool(fs.tr_has_error, s.error_count > 0);
    for fct in &s.facts {
        d.add_text(fs.tr_facts, fct);
    }
    // The previews. An empty one is absent; the span it comes from is named only when it is not the root.
    for (i, src) in [&s.input, &s.output].into_iter().enumerate() {
        let Some(src) = src else { continue };
        debug_assert!(src.text.is_some(), "the writer gives a summary its texts before it writes it");
        d.add_text(fs.tr_texts[i], src.text.as_deref().unwrap_or_default());
        if src.span_id != s.root_span_id {
            d.add_text(fs.tr_from[i], &src.span_id);
        }
    }
    d
}

/// The span columns of one segment that facts are read from.
pub(crate) struct FactColumns {
    span_id: Option<StrColumn>,
    is_root: Column<bool>,
    kind: Option<StrColumn>,
    name: Option<StrColumn>,
    model: Option<StrColumn>,
    user_id: Option<StrColumn>,
    session_id: Option<StrColumn>,
    service: Option<StrColumn>,
    environment: Option<StrColumn>,
    tags: Option<StrColumn>,
    has_error: Column<bool>,
    started_at: Column<i64>,
    ended_at: Column<i64>,
    input_tokens: Column<u64>,
    output_tokens: Column<u64>,
    cost_nanos: Column<u64>,
    more: [Column<u64>; 5],
    first_token_ms: Column<u64>,
    has_input: Column<bool>,
    has_output: Column<bool>,
}

/// The span columns of `SpanFact::more`, in its order.
pub(crate) const MORE: [&str; 5] = [f::CACHE_READ_TOKENS, f::CACHE_WRITE_TOKENS, f::REASONING_TOKENS, f::INPUT_COST_NANOS, f::OUTPUT_COST_NANOS];

impl FactColumns {
    pub(crate) fn open(seg: &SegmentReader) -> tantivy::Result<FactColumns> {
        let ff = seg.fast_fields();
        Ok(FactColumns {
            span_id: ff.str(f::SPAN_ID)?,
            is_root: ff.bool(f::IS_ROOT)?,
            kind: ff.str(f::KIND)?,
            name: ff.str(f::NAME)?,
            model: ff.str(f::MODEL)?,
            user_id: ff.str(f::USER_ID)?,
            session_id: ff.str(f::SESSION_ID)?,
            service: ff.str(f::SERVICE)?,
            environment: ff.str(f::ENVIRONMENT)?,
            tags: ff.str(f::TAGS)?,
            has_error: ff.bool(f::HAS_ERROR)?,
            started_at: ff.i64(f::STARTED_AT)?,
            ended_at: ff.i64(f::ENDED_AT)?,
            input_tokens: ff.u64(f::INPUT_TOKENS)?,
            output_tokens: ff.u64(f::OUTPUT_TOKENS)?,
            cost_nanos: ff.u64(f::COST_NANOS)?,
            more: [ff.u64(MORE[0])?, ff.u64(MORE[1])?, ff.u64(MORE[2])?, ff.u64(MORE[3])?, ff.u64(MORE[4])?],
            first_token_ms: ff.u64(f::FIRST_TOKEN_MS)?,
            has_input: ff.bool(f::HAS_INPUT)?,
            has_output: ff.bool(f::HAS_OUTPUT)?,
        })
    }

    /// The facts of a span. Each string and the list of tags have no room to spare (capacity = length), so
    /// `fact_bytes` counts what this allocates before it does (gate 3d, D249).
    pub(crate) fn fact(&self, doc: DocId) -> std::io::Result<SpanFact> {
        let mut buf = String::new();
        let mut one = |col: &Option<StrColumn>| -> std::io::Result<Option<String>> {
            let Some(col) = col else { return Ok(None) };
            let Some(ord) = col.term_ords(doc).last() else { return Ok(None) };
            col.ord_to_str(ord, &mut buf)?;
            Ok(Some(buf.as_str().to_owned()))
        };
        let mut texts: [Option<String>; 8] = Default::default();
        for (text, col) in texts.iter_mut().zip(self.texts()) {
            *text = one(col)?;
        }
        let mut tags = Vec::new();
        if let Some(col) = &self.tags {
            tags.reserve_exact(col.term_ords(doc).count());
            for ord in col.term_ords(doc) {
                col.ord_to_str(ord, &mut buf)?;
                tags.push(buf.as_str().to_owned());
            }
        }
        Ok(self.with_texts(doc, texts, tags))
    }

    /// The columns of the strings of a fact that a span has at most once, in the order of `with_texts`.
    fn texts(&self) -> [&Option<StrColumn>; 8] {
        [&self.span_id, &self.kind, &self.name, &self.model, &self.user_id, &self.session_id, &self.service, &self.environment]
    }

    /// The fact of a span with these strings (`texts`, in that order) and its numbers from the columns.
    fn with_texts(&self, doc: DocId, texts: [Option<String>; 8], tags: Vec<String>) -> SpanFact {
        let [span_id, kind, name, model, user_id, session_id, service, environment] = texts;
        SpanFact {
            span_id: span_id.unwrap_or_default(),
            is_root: self.is_root.first(doc).unwrap_or(false),
            kind: kind.unwrap_or_default(),
            name,
            model,
            user_id,
            session_id,
            service,
            environment,
            tags,
            has_error: self.has_error.first(doc).unwrap_or(false),
            started_at: self.started_at.first(doc).unwrap_or(0),
            ended_at: self.ended_at.first(doc),
            input_tokens: self.input_tokens.first(doc).unwrap_or(0),
            output_tokens: self.output_tokens.first(doc).unwrap_or(0),
            cost_nanos: self.cost_nanos.first(doc).unwrap_or(0),
            more: std::array::from_fn(|i| self.more[i].first(doc).unwrap_or(0)),
            first_token_ms: self.first_token_ms.first(doc),
            has_input: self.has_input.first(doc).unwrap_or(false),
            has_output: self.has_output.first(doc).unwrap_or(false),
            texts: None,
            at: None,
            pieces: None,
        }
    }

    /// `fact` of each of these documents, in their order. The spans of a commit share most of their strings (kind,
    /// name, model), so each column is read once for all of them (`Strings`).
    pub(crate) fn facts(&self, docs: &[DocId]) -> std::io::Result<Vec<SpanFact>> {
        let read = |col: &Option<StrColumn>, ords_of: &dyn Fn(&StrColumn, DocId, &mut Vec<u64>)| -> std::io::Result<Strings> {
            let Some(col) = col else { return Ok(Strings::default()) };
            let mut ords = Vec::with_capacity(docs.len());
            for &doc in docs {
                ords_of(col, doc, &mut ords);
            }
            Strings::read(col, ords)
        };
        let cols = self.texts();
        let mut texts: [Strings; 8] = Default::default();
        for (t, col) in texts.iter_mut().zip(cols) {
            *t = read(col, &|c, doc, ords| ords.extend(c.term_ords(doc).last()))?;
        }
        let tags = read(&self.tags, &|c, doc, ords| ords.extend(c.term_ords(doc)))?;
        let of = |doc: DocId| {
            let one = |i: usize| cols[i].as_ref()?.term_ords(doc).last().map(|ord| texts[i].of(ord).to_owned());
            // `collect` of a list whose length is not known leaves room to spare: a fact has none.
            let mut all: Vec<String> = self.tags.iter().flat_map(|c| c.term_ords(doc)).map(|ord| tags.of(ord).to_owned()).collect();
            all.shrink_to_fit();
            self.with_texts(doc, std::array::from_fn(one), all)
        };
        Ok(docs.iter().map(|&doc| of(doc)).collect())
    }

    /// `SpanFact::heap_bytes` of `fact(doc)` (with no piece part), from the columns: each string is read into `buf`
    /// and counted, and nothing is kept (gate 3d, the admission of a load).
    pub(crate) fn fact_bytes(&self, doc: DocId, buf: &mut String) -> std::io::Result<usize> {
        let mut n = 0;
        for col in [&self.span_id, &self.kind, &self.name, &self.model, &self.user_id, &self.session_id, &self.service, &self.environment].into_iter().flatten() {
            if let Some(ord) = col.term_ords(doc).last() {
                col.ord_to_str(ord, buf)?;
                n += buf.len();
            }
        }
        if let Some(col) = &self.tags {
            for ord in col.term_ords(doc) {
                col.ord_to_str(ord, buf)?;
                n += size_of::<String>() + buf.len();
            }
        }
        Ok(n)
    }

    pub(crate) fn started_at(&self, doc: DocId) -> i64 {
        self.started_at.first(doc).unwrap_or(0)
    }
}

/// The strings of some ordinals of one column, each read once. A look-up of one string (`StrColumn::ord_to_str`)
/// unpacks a block of the column's dictionary, with a new zstd context each time: code that needs the strings of many
/// documents asks for all of them here. The dictionary is then read front to back, each block at most once.
#[derive(Default)]
pub(crate) struct Strings {
    /// Sorted, with no repeats.
    ords: Vec<u64>,
    /// The string of each, with no room to spare.
    strings: Vec<String>,
}

impl Strings {
    pub(crate) fn read(col: &StrColumn, mut ords: Vec<u64>) -> std::io::Result<Strings> {
        ords.sort_unstable();
        ords.dedup();
        let (mut strings, mut bad) = (Vec::with_capacity(ords.len()), false);
        let all = col.dictionary().sorted_ords_to_term_cb(&ords, |b| match std::str::from_utf8(b) {
            Ok(text) => strings.push(text.to_owned()),
            Err(_) => bad = true,
        })?;
        if bad || !all {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "a column names a string that its dictionary does not have"));
        }
        Ok(Strings { ords, strings })
    }

    /// The string of an ordinal that `read` was given.
    pub(crate) fn of(&self, ord: u64) -> &str {
        &self.strings[self.ords.binary_search(&ord).expect("an ordinal that was read")]
    }
}

/// The facts of the spans in the index, for the given traces. Traces with no span in the index are absent.
/// `s` searches the span index (it holds spans only).
///
/// `sorted_ids` must be sorted: the term dictionary is then read front to back.
// Writer::number already excludes new traces here. Repair may still need spans with no summary.
pub(crate) fn committed_facts(s: &Searcher, fs: &Fields, sorted_ids: &[&str]) -> Result<HashMap<String, Vec<SpanFact>>> {
    let mut out: HashMap<String, Vec<SpanFact>> = HashMap::new();
    for seg in s.segment_readers() {
        let inv = seg.inverted_index(fs.trace_id)?;
        // The live spans of the traces in this segment: the place of the trace in `sorted_ids`, and the document.
        let (mut of, mut docs): (Vec<usize>, Vec<DocId>) = (Vec::new(), Vec::new());
        for (i, id) in sorted_ids.iter().enumerate() {
            let Some(info) = inv.terms().get(id.as_bytes())? else { continue };
            let mut postings = inv.read_postings_from_terminfo(&info, IndexRecordOption::Basic)?;
            let mut doc = postings.doc();
            while doc != TERMINATED {
                if !seg.is_deleted(doc) {
                    of.push(i);
                    docs.push(doc);
                }
                doc = postings.advance();
            }
        }
        if docs.is_empty() {
            continue; // the columns are opened only if this segment has one of the traces
        }
        for (i, fact) in of.into_iter().zip(FactColumns::open(seg)?.facts(&docs)?) {
            match out.get_mut(sorted_ids[i]) {
                Some(facts) => facts.push(fact),
                None => drop(out.insert(sorted_ids[i].to_string(), vec![fact])),
            }
        }
    }
    Ok(out)
}

/// The numbers of the given traces, from the documents that have `id_field` = the trace id: summaries (`tr_id`
/// in the traces index) or spans (`trace_id` in the span index). Traces with no such document are absent.
/// `sorted_ids` must be sorted.
pub(crate) fn trace_nums(s: &Searcher, id_field: Field, sorted_ids: &[&str]) -> Result<HashMap<String, u64>> {
    Ok(trace_nums_counted(s, id_field, sorted_ids, &mut 0, &mut 0)?.into_iter().map(|(id, (num, _))| (id, num)).collect())
}

/// `trace_nums` with the spans that the summary of each trace counts (0 from a span), counting actual dictionary
/// probes and the subset that hit, deleted documents or not (`testing::COMMIT_TIMES`, ANU-89 step 3).
pub(crate) fn trace_nums_counted(s: &Searcher, id_field: Field, sorted_ids: &[&str], probes: &mut u64, hits: &mut u64) -> Result<HashMap<String, (u64, u64)>> {
    let mut out = HashMap::new();
    if sorted_ids.is_empty() {
        return Ok(out);
    }
    for seg in s.segment_readers() {
        let inv = seg.inverted_index(id_field)?;
        let mut col: Option<[Column<u64>; 2]> = None;
        for id in sorted_ids {
            *probes += 1;
            let Some(info) = inv.terms().get(id.as_bytes())? else { continue };
            *hits += 1;
            let mut postings = inv.read_postings_from_terminfo(&info, IndexRecordOption::Basic)?;
            let mut doc = postings.doc();
            while doc != TERMINATED {
                if !seg.is_deleted(doc) {
                    let [num, spans] = match &col {
                        Some(c) => c,
                        None => col.insert([seg.fast_fields().u64(f::TRACE_NUM)?, seg.fast_fields().u64(f::TR_SPAN_COUNT)?]),
                    };
                    if let Some(n) = num.first(doc) {
                        out.insert((*id).to_string(), (n, spans.first(doc).unwrap_or(0)));
                    }
                }
                doc = postings.advance();
            }
        }
    }
    Ok(out)
}

/// The next free trace number: above every number in the traces index.
pub(crate) fn next_trace_num(s: &Searcher) -> Result<u64> {
    let mut next = 1;
    for seg in s.segment_readers() {
        next = next.max(seg.fast_fields().u64(f::TRACE_NUM)?.max_value() + 1); // an empty column says 0
    }
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `facts` gives what `fact` gives for each document: strings that many spans have and strings that one has, more
    /// strings than one block of a dictionary holds, no value, several tags, any order of the documents, a document
    /// asked for twice, a segment with none of the optional columns, and no document at all.
    #[test]
    fn the_facts_of_many_spans_are_the_fact_of_each() {
        let d = std::env::temp_dir().join(format!("magpie-facts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let opts = crate::Options { commit_interval: None, durability: crate::Durability::None, ..Default::default() };
        let st = crate::Store::open(&d, opts).unwrap();
        for plain in [true, false] {
            let span = |i: usize| {
                let mut s = crate::Span::new(format!("t{}", i % 40), format!("span-é-{:x}", (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)), ["tool", "model"][i % 2], 1_000 + i as i64);
                if !plain {
                    s.name = format!("step {}", i % 11);
                    s.model = (i % 3 == 0).then(|| "m".to_string());
                    s.user_id = (i % 5 == 0).then(|| format!("user {i} {}", "x".repeat(i % 90)));
                    s.session_id = Some(format!("s{}", i % 40));
                    s.service = (i % 7 == 0).then(|| "日本".to_string());
                    s.environment = (i % 2 == 0).then(|| "prod".to_string());
                    s.tags = (0..i % 4).map(|t| format!("tag {}", (i + t * 5) % 13)).collect();
                }
                s
            };
            st.write((0..3_000).map(span).collect::<Vec<_>>()).unwrap();
            st.commit().unwrap();
        }
        let (searcher, mut tags) = (st.both().0, 0);
        for seg in searcher.segment_readers() {
            let cols = FactColumns::open(seg).unwrap();
            // Steps of 7 through the documents, so not in their order; then the first one again.
            let n = seg.max_doc();
            let docs: Vec<DocId> = (0..n).map(|i| (i as u64 * 7 % n as u64) as DocId).chain([0]).collect();
            let many = cols.facts(&docs).unwrap();
            assert_eq!(many.len(), docs.len());
            for (doc, got) in docs.iter().zip(&many) {
                let one = cols.fact(*doc).unwrap();
                assert_eq!(format!("{got:?}"), format!("{one:?}"));
                assert_eq!((got.heap_bytes(), got.tags.capacity()), (one.heap_bytes(), one.tags.capacity()), "no room to spare");
                tags += got.tags.len();
            }
            assert!(cols.facts(&[]).unwrap().is_empty());
        }
        assert!(tags > 3_000, "spans with tags were read: {tags}");
        st.close().unwrap();
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The summary as it was made before `Running`: from all the spans, with a pass per rule. The reference here.
    fn from_scratch(spans: &[SpanFact]) -> Summary {
        let first = |pred: &dyn Fn(&SpanFact) -> bool| earliest(spans, pred);
        let root = root_of(spans).expect("a trace summary needs at least one span");
        let mut facts = BTreeSet::new();
        let (mut errors, mut input, mut output, mut cost) = (0u64, 0u64, 0u64, 0u64);
        let mut more = [0u64; 5];
        for s in spans {
            facts.insert(fact::kind(&s.kind));
            if let Some(m) = &s.model {
                facts.insert(fact::model(m));
                facts.insert(fact::kind_model(&s.kind, m));
            }
            if let Some(n) = &s.name {
                facts.insert(fact::name(n));
                facts.insert(fact::kind_name(&s.kind, n));
            }
            if s.has_error {
                errors += 1;
                facts.insert(fact::error_kind(&s.kind));
            }
            facts.extend(s.tags.iter().map(|t| fact::tag(t)));
            facts.extend(s.service.as_deref().map(fact::service));
            facts.extend(s.environment.as_deref().map(fact::environment));
            input = input.saturating_add(s.input_tokens);
            output = output.saturating_add(s.output_tokens);
            cost = cost.saturating_add(s.cost_nanos);
            for (a, b) in more.iter_mut().zip(s.more) {
                *a = a.saturating_add(b);
            }
        }
        let started_at = spans.iter().map(|s| s.started_at).min().unwrap();
        // In 128 bits: a start plus a time can be above the largest time.
        let first_token = spans.iter().filter_map(|s| Some(s.started_at as i128 + s.first_token_ms? as i128)).min();
        Summary {
            root_span_id: root.span_id.clone(),
            name: root.name.clone(),
            user: root.user_id.clone().or_else(|| first(&|s| s.user_id.is_some()).and_then(|s| s.user_id.clone())),
            session: session_of(spans),
            started_at,
            ended_at: spans.iter().filter_map(|s| s.ended_at).max(),
            span_count: spans.len() as u64,
            error_count: errors,
            input_tokens: input,
            output_tokens: output,
            cost_nanos: cost,
            more,
            first_token_ms: first_token.map(|t| u64::try_from(t - started_at as i128).unwrap_or(u64::MAX)),
            facts,
            input: input_of(spans),
            output: output_of(spans),
        }
    }

    /// Of the spans that `pred` keeps: the one with the least `key`; with copies on that key (D140), what the
    /// summary takes of them (`Took`, the copy order).
    fn pick<'a, K: Ord>(spans: &'a [SpanFact], pred: &dyn Fn(&SpanFact) -> bool, key: &dyn Fn(&SpanFact) -> K) -> Option<(&'a SpanFact, Option<Took<'a>>)> {
        let kept: Vec<&SpanFact> = spans.iter().filter(|s| pred(s)).collect();
        let least = kept.iter().map(|s| key(s)).min()?;
        let on: Vec<&SpanFact> = kept.into_iter().filter(|s| key(s) == least).collect();
        Some(match on.len() {
            1 => (on[0], None),
            _ => {
                let t = Took::of(on);
                (t.fact, Some(t))
            }
        })
    }

    fn source(p: &(&SpanFact, Option<Took>), which: usize) -> Option<Source> {
        match &p.1 {
            Some(t) => t.source(which),
            None => {
                let s = p.0;
                [s.has_input, s.has_output][which].then(|| Source { span_id: s.span_id.clone(), started_at: s.started_at, is_root: s.is_root, ended_at: s.ended_at, text: s.text(which).known(), tie: None })
            }
        }
    }

    /// The span that gives the input preview: the root, or else the earliest span with an input.
    fn input_of(spans: &[SpanFact]) -> Option<Source> {
        let root = root_pick(spans)?;
        if root.0.has_input { source(&root, 0) } else { pick(spans, &|s| s.has_input, &|s| (s.started_at, s.span_id.clone())).and_then(|p| source(&p, 0)) }
    }

    /// The span that gives the output preview: the root, or else the span with an output that ended last (ties: the
    /// earlier start, then the smaller span id; of copies equal in all that, the least by the copy order).
    fn output_of(spans: &[SpanFact]) -> Option<Source> {
        let root = root_pick(spans)?;
        if root.0.has_output {
            return source(&root, 1);
        }
        pick(spans, &|s| s.ended_at.is_some() && s.has_output, &|s| (Reverse(s.ended_at), s.started_at, s.span_id.clone())).and_then(|p| source(&p, 1))
    }

    fn earliest<'a>(spans: &'a [SpanFact], pred: &dyn Fn(&SpanFact) -> bool) -> Option<&'a SpanFact> {
        pick(spans, pred, &|s| (s.started_at, s.span_id.clone())).map(|p| p.0)
    }

    fn root_pick(spans: &[SpanFact]) -> Option<(&SpanFact, Option<Took<'_>>)> {
        let key = |s: &SpanFact| (s.started_at, s.span_id.clone());
        pick(spans, &|s| s.is_root, &key).or_else(|| pick(spans, &|_| true, &key))
    }

    fn root_of(spans: &[SpanFact]) -> Option<&SpanFact> {
        root_pick(spans).map(|p| p.0)
    }

    fn session_of(spans: &[SpanFact]) -> Option<String> {
        let root = root_of(spans)?;
        root.session_id.clone().or_else(|| earliest(spans, &|s| s.session_id.is_some()).and_then(|s| s.session_id.clone()))
    }

    /// Every span with this span id (`Running::summary`).
    fn copies<'a>(spans: &'a [SpanFact]) -> impl Fn(&str) -> Vec<&'a SpanFact> + 'a {
        move |id: &str| spans.iter().filter(|x| x.span_id == id).collect()
    }

    /// The summary of these spans: the running one, which must be the one made from scratch.
    fn summarize(spans: &[SpanFact]) -> Summary {
        let s = Running::of(spans).summary(copies(spans)).expect("a trace summary needs at least one span");
        assert_eq!(s, from_scratch(spans));
        assert_eq!(s.session, session_of(spans));
        s
    }

    fn fact(span_id: &str, root: bool, at: i64) -> SpanFact {
        let mut s = Span::new("t", span_id, "tool_call", at);
        s.parent_span_id = (!root).then(|| "p".into());
        SpanFact::of(&s)
    }

    #[test]
    fn summary_picks_root_and_stands_in_when_there_is_none() {
        let mut a = fact("a", false, 5);
        a.user_id = Some("late".into());
        a.has_error = true;
        a.model = Some("m1".into());
        a.ended_at = Some(9);
        a.input_tokens = u64::MAX;
        let mut b = fact("b", false, 3);
        b.user_id = Some("early".into());
        b.input_tokens = 7;
        // no root: the earliest span stands in
        let s = summarize(&[a.clone(), b.clone()]);
        assert_eq!((s.root_span_id.as_str(), s.started_at, s.ended_at, s.user.as_deref()), ("b", 3, Some(9), Some("early")));
        assert_eq!((s.span_count, s.error_count, s.input_tokens), (2, 1, u64::MAX)); // saturated
        for want in ["k=tool_call", "e=tool_call", "m=m1", "km=tool_call\u{1f}m1"] {
            assert!(s.facts.contains(want), "{want} missing from {:?}", s.facts);
        }
        // two roots: the earliest wins, ties by span id; the root's own user wins even when it is later
        let mut r1 = fact("r1", true, 4);
        r1.user_id = Some("root-user".into());
        let r0 = fact("r0", true, 4);
        let s = summarize(&[a, b, r1.clone(), r0]);
        assert_eq!((s.root_span_id.as_str(), s.started_at, s.user.as_deref()), ("r0", 3, Some("early")));
        assert_eq!(summarize(&[r1]).user.as_deref(), Some("root-user"));
    }

    #[test]
    fn summary_sums_the_parts_and_takes_the_earliest_first_token() {
        let mut a = fact("a", true, 100);
        (a.more, a.first_token_ms) = ([1, 2, 3, 4, 5], None);
        let mut b = fact("b", false, 150);
        (b.more, b.first_token_ms) = ([10, 20, 30, 40, u64::MAX], Some(500)); // first token at 650
        let mut c = fact("c", false, 400);
        c.first_token_ms = Some(20); // first token at 420: the earliest, in a span that started later
        let s = summarize(&[a.clone(), b.clone(), c]);
        assert_eq!((s.more, s.first_token_ms), ([11, 22, 33, 44, u64::MAX], Some(320)));
        assert_eq!(summarize(&[a.clone()]).first_token_ms, None);
        // A time that does not fit: the largest.
        let mut far = fact("far", false, i64::MAX);
        far.first_token_ms = Some(u64::MAX);
        a.started_at = i64::MIN;
        assert_eq!(summarize(&[a, far]).first_token_ms, Some(u64::MAX));
    }
    /// A small random number generator (xorshift): the same spans on every run.
    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }
        fn opt(&mut self, of: &[&str]) -> Option<String> {
            let i = self.below(of.len() as u64 + 1) as usize;
            of.get(i).map(|x| x.to_string())
        }
    }

    fn random_fact(r: &mut Rng, span_id: &str) -> SpanFact {
        let big = |r: &mut Rng| if r.below(8) == 0 { u64::MAX - r.below(3) } else { r.below(50) };
        SpanFact {
            span_id: span_id.to_string(),
            is_root: r.below(4) == 0,
            kind: ["tool_call", "model_generation"][r.below(2) as usize].to_string(),
            name: r.opt(&["plan", "search"]),
            model: r.opt(&["m1", "m2"]),
            user_id: r.opt(&["u1", "u2"]),
            session_id: r.opt(&["s1", "s2"]),
            service: r.opt(&["api"]),
            environment: r.opt(&["prod"]),
            tags: (0..r.below(3)).map(|_| ["a", "b", "a"][r.below(3) as usize].to_string()).collect(),
            has_error: r.below(5) == 0,
            started_at: if r.below(30) == 0 { [i64::MIN, i64::MAX][r.below(2) as usize] } else { r.below(6) as i64 },
            ended_at: (r.below(3) > 0).then(|| 3 + r.below(6) as i64),
            input_tokens: big(r),
            output_tokens: big(r),
            cost_nanos: big(r),
            more: std::array::from_fn(|_| big(r)),
            first_token_ms: (r.below(3) == 0).then(|| if r.below(10) == 0 { u64::MAX } else { r.below(5) }),
            has_input: r.below(2) == 0,
            has_output: r.below(2) == 0,
            // A span of an earlier commit (only the index has its texts), or a new one with its texts at hand
            // (each says which span and which random draw).
            texts: (r.below(3) > 0).then(|| Box::new([format!("in of {span_id} {}", r.below(1000)).into(), format!("out of {span_id} {}", r.below(1000)).into()])),
            at: None, pieces: None,
        }
    }

    /// Spans come and go at random, as the writer makes them: `write` adds a span (also a second one with an id
    /// that is there), `upsert` takes out every span of an id and adds one. After each step the running summary,
    /// when it says it is exact, must be the summary made from scratch from the spans that are there, in the order
    /// they came. It must be exact often after an `upsert`, or this test would prove nothing about `remove`.
    #[test]
    fn running_summary_is_the_summary_from_scratch() {
        let (mut exact_after_upsert, mut not_exact, mut upserts) = (0, 0, 0);
        // [the root went, the earliest start went, the latest end went, the earliest first token went, the first
        // user went, the first session went, the span of the input preview went, the span of the output preview
        // went]: an upsert took the span that held it, and the summary stayed exact.
        let mut held = [0usize; 8];
        let ties = crate::testing::COPY_TIES[0].load(std::sync::atomic::Ordering::Relaxed);
        for seed in 1..=300u64 {
            let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let mut spans: Vec<SpanFact> = Vec::new();
            let mut run = Running::default();
            for step in 0..60 {
                let id = format!("s{}", r.below(12));
                let upsert = r.below(2) == 0;
                let mut holds = [false; 8];
                if upsert {
                    if !spans.is_empty() {
                        let was = from_scratch(&spans);
                        let first = |f: &dyn Fn(&SpanFact) -> bool| earliest(&spans, f).is_some_and(|x| x.span_id == id);
                        let of_id = |f: &dyn Fn(&SpanFact) -> bool| spans.iter().any(|x| x.span_id == id && f(x));
                        holds = [
                            was.root_span_id == id,
                            of_id(&|x| x.started_at == was.started_at),
                            of_id(&|x| x.ended_at.is_some() && x.ended_at == was.ended_at),
                            of_id(&|x| x.first_token_ms.is_some() && (x.started_at as i128 + x.first_token_ms.unwrap() as i128 - was.started_at as i128) as u128 == was.first_token_ms.unwrap() as u128),
                            first(&|x| x.user_id.is_some()),
                            first(&|x| x.session_id.is_some()),
                            was.input.is_some_and(|x| x.span_id == id),
                            was.output.is_some_and(|x| x.span_id == id),
                        ];
                    }
                }
                let (gone, stay): (Vec<SpanFact>, Vec<SpanFact>) = std::mem::take(&mut spans).into_iter().partition(|x| upsert && x.span_id == id);
                spans = stay;
                gone.iter().for_each(|x| run.remove(x));
                // Half of the new versions are the old one with a later end and other tokens: a span that ends.
                let x = match gone.first() {
                    Some(old) if r.below(2) == 0 => SpanFact { ended_at: Some(9 + r.below(3) as i64), input_tokens: r.below(50), ..old.clone() },
                    _ => random_fact(&mut r, &id),
                };
                run.add(&x);
                spans.push(x);
                let ctx = format!("seed {seed} step {step} spans {spans:?}");
                if upsert {
                    upserts += 1;
                }
                if !run.exact() {
                    not_exact += 1;
                    run = Running::of(&spans);
                    assert!(run.exact(), "{ctx}");
                } else if upsert {
                    exact_after_upsert += 1;
                    for (n, h) in held.iter_mut().zip(holds) {
                        *n += usize::from(h);
                    }
                }
                assert_eq!(run.summary(copies(&spans)), Some(from_scratch(&spans)), "{ctx}");
            }
            // Every span goes: nothing is left of the trace.
            let mut ids: Vec<String> = spans.iter().map(|x| x.span_id.clone()).collect();
            ids.sort();
            ids.dedup();
            for id in ids {
                spans.iter().filter(|x| x.span_id == id).for_each(|x| run.remove(x));
                spans.retain(|x| x.span_id != id);
                if !run.exact() {
                    run = Running::of(&spans);
                }
                assert_eq!(run.summary(copies(&spans)), (!spans.is_empty()).then(|| from_scratch(&spans)), "seed {seed}, taking {id} out");
            }
            assert!(run.exact() && run.summary(copies(&spans)).is_none() && run.facts.is_empty() && run.sums == [0; 8]);
        }
        eprintln!("running summary: {upserts} upserts, {exact_after_upsert} left it exact, {not_exact} did not; exact after the span went that held [root, start, end, first token, user, session, input, output]: {held:?}");
        assert!(exact_after_upsert * 2 > upserts, "too few upserts left the running summary exact: {exact_after_upsert} of {upserts}");
        assert!(not_exact * 20 > upserts, "too few upserts made a pass over all spans necessary: {not_exact} of {upserts}");
        assert!(held.iter().all(|n| *n >= 100), "too few upserts took the span that held a value and left the summary exact: {held:?}");
        // Copies on one key (a `write` of an id that is there, with one start): the copy order decides (D140).
        let ties = crate::testing::COPY_TIES[0].load(std::sync::atomic::Ordering::Relaxed) - ties;
        eprintln!("running summary: {ties} picks took the least of copies on their key");
        assert!(ties >= 1000, "too few picks with copies on their key: {ties}");
    }
}
