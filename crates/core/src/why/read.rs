//! Reads the runs of both groups (ANU-135) and nothing else of the store: the spans by their trace number, each
//! stored document once. Nothing of a text is kept but the hashes of its words, so the memory does not follow the
//! bytes that were read.
//!
//! Agents send one text again and again (each model call has the whole conversation). So a text is cut into short
//! parts at places that its own bytes choose (`cut`), and each part that was seen before is only noted, not split
//! into words again. Every part also looks at the two words after it (`reach`), so no phrase of three words is lost
//! at a cut: the phrases of a text are exactly those that the index has.
//!
//! Every thing that a run has (a word, a value, a step) is a hash of 64 bits here. The words of the few that are
//! shown are read again from a run that has them (`Reader::texts_of`).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use tantivy::schema::{OwnedValue, Value as _};
use tantivy::store::StoreReader;
use tantivy::tokenizer::TextAnalyzer;
use tantivy::{DocId, Searcher, TantivyDocument};

use crate::owners::{Counts, Texts, CALL_CACHE};
use crate::query::NumSet;
use crate::span::{f, Fields};
use crate::{Error, Result};

/// A value longer than this is a text: its words are compared, not the value.
pub(super) const VALUE_CHARS: usize = 100;
/// Most texts with a name of their own (the result of one tool, one long attribute).
const MAX_CLASSES: usize = 4_096;

/// The hash of a text: 8 bytes at a time, each folded by a multiplication of 128 bits. The keys are fixed: the same
/// question gives the same answer. Never 0, and bit 0 is free (`ALT`).
pub(super) fn hash(b: &[u8]) -> u64 {
    let mut h = 0x9E37_79B9_7F4A_7C15 ^ (b.len() as u64);
    let mut parts = b.chunks_exact(8);
    for p in &mut parts {
        h = fold(h ^ u64::from_le_bytes(p.try_into().expect("8 bytes")), 0xA076_1D64_78BD_642F);
    }
    let rest = parts.remainder();
    let mut last = [0u8; 8];
    last[..rest.len()].copy_from_slice(rest);
    let h = fold(h ^ u64::from_le_bytes(last), 0xE703_7ED1_A0B4_28DB);
    (fold(h, 0x8EBC_6AF0_9C88_C6E3) & !1).max(2)
}

pub(super) fn fold(a: u64, b: u64) -> u64 {
    let r = u128::from(a) * u128::from(b);
    (r as u64) ^ ((r >> 64) as u64)
}

/// The hash of two hashes, in this order.
pub(super) fn join(a: u64, b: u64) -> u64 {
    (fold(a ^ 0x5895_11B2_7C61_E4A3, b ^ 0xEB44_ACCA_B455_D165) & !1).max(2)
}

/// Bit 0 of a word: the second form of the word before it, at the same position (`\nRefund` in JSON text is
/// `nrefund` and `refund`). The form as a person reads it comes first; this mark is on the raw form.
pub(super) const ALT: u64 = 1;

/// When a call must stop: at a moment, or when nobody waits for its answer.
pub(super) struct Stop {
    pub until: Instant,
    pub off: Arc<AtomicBool>,
}

impl Stop {
    pub(super) fn now(&self) -> bool {
        self.off.load(Relaxed) || Instant::now() >= self.until
    }
}

/// Does tasks 0 to `n` on at most `threads` threads of this call (never on the search threads that the other queries
/// of the process share). Gives the state of each thread. After an error no new task starts.
pub(super) fn spread<S: Send>(threads: usize, n: usize, make: impl Fn() -> S + Sync, work: impl Fn(&mut S, usize) -> Result<()> + Sync) -> Result<Vec<S>> {
    let (next, failed) = (AtomicUsize::new(0), AtomicBool::new(false));
    let one = || -> Result<S> {
        let mut s = make();
        loop {
            let i = next.fetch_add(1, Relaxed);
            if i >= n || failed.load(Relaxed) {
                return Ok(s);
            }
            work(&mut s, i).inspect_err(|_| failed.store(true, Relaxed))?;
        }
    };
    let threads = threads.min(n).max(1);
    if threads == 1 {
        return Ok(vec![one()?]);
    }
    std::thread::scope(|sc| {
        let mut all = Vec::with_capacity(threads);
        for _ in 0..threads {
            // A process with no thread to spare: the threads that did start do the work.
            match std::thread::Builder::new().name("magpie-why".into()).spawn_scoped(sc, one) {
                Ok(t) => all.push(t),
                Err(_) if !all.is_empty() => break,
                Err(e) => return Err(Error::Io(e)),
            }
        }
        all.into_iter().map(|t| t.join().unwrap_or_else(|p| std::panic::resume_unwind(p))).collect()
    })
}

/// One stored span of a run that is read.
#[derive(Clone, Copy, Debug)]
pub(super) struct Row {
    pub seg: u32,
    pub doc: DocId,
    pub run: u16,
    pub start: i64,
    pub end: Option<i64>,
    pub err: bool,
}

impl Row {
    /// The moment a failed step was over: the order of the failed steps of a run. A step fails before the steps
    /// around it (its parents) end, so the first one by its end is the step where the trouble began.
    fn over(&self) -> (i64, i64) {
        (self.end.unwrap_or(self.start), self.start)
    }
}

/// The text fields by number. A bigger number is a field with a name: `Class`.
pub(super) const INPUT: u16 = 0;
pub(super) const OUTPUT: u16 = 1;
pub(super) const ERROR: u16 = 2;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Class {
    /// The output of a step of this tool. Such a text counts as `OUTPUT` too.
    Tool(String),
    /// A whole input that a user wrote (`by_user`). Such a text counts as `INPUT` too.
    User,
    /// One message of a user, out of an input with the messages of others: that input is an `INPUT` of its own.
    Message,
    /// A long attribute, by its path.
    Attribute(String),
}

#[derive(Default)]
pub(super) struct Classes {
    by: HashMap<Class, u16>,
    pub list: Vec<Class>,
    /// A name came when the list was full.
    pub full: bool,
}

/// A part of a text, as words: `len` hashes from `at` in the words of its thread. The first `own` of them start in
/// the part; the rest are the two words after it.
#[derive(Clone, Copy, Default)]
pub(super) struct Chunk {
    pub thread: u16,
    pub at: u32,
    pub own: u32,
    pub len: u32,
}

/// What one thread read.
#[derive(Default)]
pub(super) struct Found {
    pub words: Vec<u64>,
    chunks: Vec<(u32, Chunk)>,
    /// chunk << 32 | field << 16 | run
    pub places: Vec<u64>,
    /// (a value as a hash, the run)
    pub values: Vec<(u64, u16)>,
    /// (the name of the first step that failed as a hash, the run)
    pub failed: Vec<(u64, u16)>,
    /// (the run, the start, the label, the span id)
    pub steps: Vec<(u16, i64, u64, u64)>,
    /// (the run, tokens, first start, last moment)
    pub sums: Vec<(u16, u64, i64, i64)>,
    pub bytes: u64,
    pub spans: u64,
    pub new_bytes: u64,
}

/// What a step calls itself in an order of steps: its tool, else its name, else its kind.
pub(super) struct Step<'a> {
    pub tool: Option<Cow<'a, str>>,
    pub label: Cow<'a, str>,
}

/// Field names of the values.
pub(super) const VALUES: [&str; 8] = ["name", "kind", "model", "userId", "service", "environment", "tag", "tool"];

/// The hash of a value of a field.
pub(super) fn value_key(field: &str, value: &str) -> u64 {
    join(hash(field.as_bytes()), hash(value.as_bytes()))
}

const SHARDS: usize = 64;

pub(super) struct Reader<'a> {
    pub fs: Fields,
    pub spans: &'a Searcher,
    /// The packs of the commit of `spans` (packs.rs): a packed span gives its texts from there.
    pub packs: std::sync::Arc<crate::packs::Set>,
    pub counts: Counts,
    /// For each run: nothing after this moment is compared (the start of its first failed step), or None.
    pub cuts: Vec<Option<i64>>,
    /// For each run: its first failed step, as an index of `rows`.
    pub first_failed: Vec<Option<u32>>,
    /// Every span of the runs, by segment and document.
    pub rows: Vec<Row>,
    seen: Vec<Mutex<HashMap<u64, u32>>>,
    chunks: AtomicU32,
    pub classes: Mutex<Classes>,
    /// About the bytes that the call holds.
    pub held: AtomicUsize,
}

impl<'a> Reader<'a> {
    pub(super) fn new(fs: Fields, spans: &'a Searcher, packs: std::sync::Arc<crate::packs::Set>, counts: Counts) -> Reader<'a> {
        Reader {
            fs,
            spans,
            packs,
            counts,
            cuts: Vec::new(),
            first_failed: Vec::new(),
            rows: Vec::new(),
            seen: (0..SHARDS).map(|_| Mutex::new(HashMap::new())).collect(),
            chunks: AtomicU32::new(0),
            classes: Mutex::new(Classes::default()),
            held: AtomicUsize::new(0),
        }
    }

    pub(super) fn chunk_count(&self) -> usize {
        self.chunks.load(Relaxed) as usize
    }

    /// Finds every live span of the runs: the trace number of each span, from its column. `runs`: trace number ->
    /// the index of the run. `from`: the earliest start of a run.
    ///
    // ponytail: reads the trace number of every span of each segment that is not wholly before the runs (about 1 ns
    // each): 100 million spans are about 0.1 s on this path. Look the trace ids up in the word list of each segment
    // when a store is bigger.
    pub(super) fn find(&mut self, runs: &HashMap<u64, u16>, from: i64, threads: usize) -> Result<u64> {
        const STEP: u32 = 1 << 20;
        let mut set = NumSet::default();
        let (mut lo, mut hi) = (u64::MAX, 0);
        for &n in runs.keys() {
            set.insert(n);
            (lo, hi) = (lo.min(n), hi.max(n));
        }
        let mut tasks: Vec<(u32, u32, u32)> = Vec::new();
        for (i, seg) in self.spans.segment_readers().iter().enumerate() {
            let ff = seg.fast_fields();
            let (start, num) = (ff.i64(f::STARTED_AT)?, ff.u64(f::TRACE_NUM)?);
            if seg.num_docs() == 0 || start.max_value() < from || num.max_value() < lo || num.min_value() > hi {
                continue;
            }
            tasks.extend((0..seg.max_doc()).step_by(STEP as usize).map(|a| (i as u32, a, (a + STEP).min(seg.max_doc()))));
        }
        let looked: u64 = tasks.iter().map(|t| u64::from(t.2 - t.1)).sum();
        let parts = spread(threads, tasks.len(), Vec::new, |out: &mut Vec<Row>, t| {
            let (i, a, b) = tasks[t];
            let seg = self.spans.segment_reader(i);
            let ff = seg.fast_fields();
            let (num, start, end, err) = (ff.u64(f::TRACE_NUM)?, ff.i64(f::STARTED_AT)?, ff.i64(f::ENDED_AT)?, ff.bool(f::HAS_ERROR)?);
            let alive = seg.alive_bitset();
            for doc in a..b {
                let Some(n) = num.first(doc).filter(|n| set.contains(*n)) else { continue };
                if alive.is_some_and(|x| !x.is_alive(doc)) {
                    continue;
                }
                out.push(Row { seg: i, doc, run: runs[&n], start: start.first(doc).unwrap_or(0), end: end.first(doc), err: err.first(doc).unwrap_or(false) });
            }
            Ok(())
        })?;
        self.rows = parts.into_iter().flatten().collect();
        self.rows.sort_unstable_by_key(|r| (r.seg, r.doc));
        Ok(looked)
    }

    /// The first failed step of each of the `n` runs, and with `cut[run]` the moment where its comparison ends.
    pub(super) fn cut_at_failures(&mut self, n: usize, cut: impl Fn(usize) -> bool) {
        let mut first: Vec<Option<u32>> = vec![None; n];
        for (i, r) in self.rows.iter().enumerate().filter(|(_, r)| r.err) {
            let at = &mut first[r.run as usize];
            if at.is_none_or(|b| r.over() < self.rows[b as usize].over()) {
                *at = Some(i as u32);
            }
        }
        self.cuts = first.iter().enumerate().map(|(run, at)| at.filter(|_| cut(run)).map(|i| self.rows[i as usize].start)).collect();
        self.first_failed = first;
    }

    /// Reads the texts of these rows (a list of indexes of `rows`, in their order). False: it stopped early, and
    /// some of them were not read.
    pub(super) fn read(&self, rows: &[u32], threads: usize, stop: &Stop, hold_at_most: usize, found: &mut Vec<Found>) -> Result<usize> {
        const STEP: usize = 64;
        let n = rows.len().div_ceil(STEP);
        let first_left = AtomicUsize::new(usize::MAX); // the first part that was not read
        let parts = spread(
            threads,
            n,
            || Worker::new(self),
            |w, t| {
                if first_left.load(Relaxed) < t || stop.now() || self.held.load(Relaxed) > hold_at_most {
                    first_left.fetch_min(t, Relaxed);
                    return Ok(());
                }
                for &i in &rows[t * STEP..rows.len().min((t + 1) * STEP)] {
                    w.one(i)?;
                }
                w.account();
                Ok(())
            },
        )?;
        found.extend(parts.into_iter().map(|w| w.out));
        Ok(first_left.into_inner().saturating_mul(STEP).min(rows.len()))
    }

    /// Every chunk by its number; `Chunk::thread` is the index in `found`.
    pub(super) fn chunk_table(&self, found: &mut [Found]) -> Vec<Chunk> {
        let mut all = vec![Chunk::default(); self.chunk_count()];
        for (t, x) in found.iter_mut().enumerate() {
            for (id, c) in std::mem::take(&mut x.chunks) {
                all[id as usize] = Chunk { thread: t as u16, ..c };
            }
        }
        all
    }

    /// What is compared of a span: (the step and its input, its output).
    pub(super) fn kept(&self, r: &Row) -> (bool, bool) {
        match self.cuts[r.run as usize] {
            None => (true, true),
            Some(at) => (r.start <= at, r.start <= at && !r.err && r.end.is_some_and(|e| e <= at)),
        }
    }

    /// The stored document of a row, its texts whole.
    fn doc(&self, r: &Row, stores: &mut HashMap<u32, StoreReader>, texts: &mut Texts<'a>) -> Result<TantivyDocument> {
        let seg = self.spans.segment_reader(r.seg);
        let store = match stores.entry(r.seg) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => e.insert(seg.get_store_reader(2)?),
        };
        texts.whole(seg, r.doc, store.get(r.doc)?)
    }

    /// The spans of these runs, each run in the order of time, with every text that is compared: to say what a hash is,
    /// and where. With each span what `and` makes of it. In parallel: the spans of one run are often far from each
    /// other, and then each of them unpacks a block of 1 MiB.
    pub(super) fn texts_of<T: Send>(&self, runs: &[u16], threads: usize, and: impl Fn(&mut TextAnalyzer, &SpanTexts) -> T + Sync) -> Result<Vec<Vec<(SpanTexts, T)>>> {
        const STEP: usize = 4;
        let rows: Vec<(usize, &Row)> = self.rows.iter().enumerate().filter(|(_, r)| runs.contains(&r.run)).collect();
        let parts = spread(
            threads,
            rows.len().div_ceil(STEP),
            || (HashMap::new(), Texts::new(self.fs, Cow::Borrowed(self.spans.segment_readers()), CALL_CACHE, self.counts.clone(), self.packs.clone()), crate::tokenizer::analyzer(), Vec::new()),
            |(stores, owners, analyzer, out), t| {
                for &(i, r) in &rows[t * STEP..rows.len().min((t + 1) * STEP)] {
                    let d = self.doc(r, stores, owners)?;
                    let mut s = SpanTexts { span_id: text(&d, self.fs.span_id).unwrap_or_default().to_owned(), ..Default::default() };
                    let first_failed = self.first_failed[r.run as usize] == Some(i as u32);
                    self.visit(r, first_failed, &d, &mut |x| match x {
                        Seen::Text(field, t) => s.texts.push((field, t.to_owned())),
                        Seen::Value(field, v) => s.values.push((field.to_owned(), v.to_owned())),
                        Seen::Step(l) => s.label = Some(l.to_owned()),
                        Seen::Failed(l) => s.failed = Some(l.to_owned()),
                    });
                    let x = and(analyzer, &s);
                    out.push((r, (s, x)));
                }
                Ok(())
            },
        )?;
        let mut all: Vec<(&Row, (SpanTexts, T))> = parts.into_iter().flat_map(|p| p.3).collect();
        all.sort_by_key(|(r, _)| (r.start, r.seg, r.doc));
        let mut out: Vec<Vec<(SpanTexts, T)>> = runs.iter().map(|_| Vec::new()).collect();
        for (r, x) in all {
            out[runs.iter().position(|n| *n == r.run).expect("a run that was asked for")].push(x);
        }
        Ok(out)
    }

    /// Everything of one span that is compared, in one place: the mining and the words of the answer read the same.
    fn visit(&self, r: &Row, first_failed: bool, d: &TantivyDocument, see: &mut dyn FnMut(Seen)) {
        let fs = &self.fs;
        let error = text(d, fs.error).filter(|t| !t.is_empty());
        if let Some(t) = error {
            see(Seen::Text(ERROR, t));
        }
        let (before, after) = self.kept(r);
        if !before && !first_failed {
            return;
        }
        let attributes = d.get_first(fs.attributes).map(OwnedValue::from);
        let step = step_of(text(d, fs.name).unwrap_or_default(), text(d, fs.kind).unwrap_or_default(), attributes.as_ref());
        if first_failed {
            see(Seen::Failed(&step.label));
        }
        if !before {
            return;
        }
        see(Seen::Step(&step.label));
        for (i, field) in [fs.name, fs.kind, fs.model, fs.user_id, fs.service, fs.environment].into_iter().enumerate() {
            if let Some(v) = text(d, field).filter(|v| !v.is_empty()) {
                see(Seen::Value(VALUES[i], v));
            }
        }
        for t in d.get_all(fs.tags).filter_map(|v| v.as_str()) {
            see(Seen::Value(VALUES[6], t));
        }
        if let Some(t) = &step.tool {
            see(Seen::Value(VALUES[7], t));
        }
        let input = fs.text(d, 0);
        match by_user(&input, d.get_first(fs.parent_span_id).is_none() && step.tool.is_none(), text(d, fs.kind).unwrap_or_default(), text(d, fs.model).is_some()) {
            Wrote::All => see(Seen::Text(self.class(Class::User).unwrap_or(INPUT), &input)),
            Wrote::Some(messages) => {
                see(Seen::Text(INPUT, &input));
                if let Some(c) = self.class(Class::Message) {
                    messages.iter().for_each(|m| see(Seen::Text(c, m)));
                }
            }
            Wrote::Unknown => see(Seen::Text(INPUT, &input)),
        }
        if after {
            let field = match &step.tool {
                Some(t) => self.class(Class::Tool(t.to_string())).unwrap_or(OUTPUT),
                None => OUTPUT,
            };
            see(Seen::Text(field, &fs.text(d, 1)));
        }
        if let Some(OwnedValue::Object(o)) = &attributes {
            let mut path = String::new();
            for (k, v) in o {
                self.attribute(&mut path, k, v, see);
            }
        }
    }

    fn attribute(&self, path: &mut String, key: &str, v: &OwnedValue, see: &mut dyn FnMut(Seen)) {
        let was = path.len();
        if was > 0 {
            path.push('.');
        }
        path.push_str(key);
        if path.as_str() != "gen_ai.tool.name" {
            let field = |path: &str| format!("attributes.{path}");
            match v {
                OwnedValue::Object(o) => {
                    for (k, v) in o {
                        self.attribute(path, k, v, see);
                    }
                }
                OwnedValue::Str(t) if t.chars().nth(VALUE_CHARS).is_some() => {
                    if let Some(c) = self.class(Class::Attribute(path.clone())) {
                        see(Seen::Text(c, t));
                    }
                }
                OwnedValue::Str(t) if !t.is_empty() => see(Seen::Value(&field(path), t)),
                OwnedValue::Bool(b) => see(Seen::Value(&field(path), if *b { "true" } else { "false" })),
                OwnedValue::I64(n) => see(Seen::Value(&field(path), &n.to_string())),
                OwnedValue::U64(n) => see(Seen::Value(&field(path), &n.to_string())),
                OwnedValue::F64(n) => see(Seen::Value(&field(path), &n.to_string())),
                _ => {}
            }
        }
        path.truncate(was);
    }

    /// The number of a text field with a name. None: the list is full.
    fn class(&self, c: Class) -> Option<u16> {
        let mut cs = self.classes.lock().unwrap();
        if let Some(n) = cs.by.get(&c) {
            return Some(*n);
        }
        if cs.list.len() >= MAX_CLASSES {
            cs.full = true;
            return None;
        }
        let n = ERROR + 1 + cs.list.len() as u16;
        cs.list.push(c.clone());
        cs.by.insert(c, n);
        Some(n)
    }

    /// The chunk of these bytes: its number, and if it is new.
    fn chunk(&self, key: Option<u64>) -> (u32, bool) {
        let new = || self.chunks.fetch_add(1, Relaxed);
        let Some(key) = key else { return (new(), true) };
        let mut shard = self.seen[(key >> 58) as usize % SHARDS].lock().unwrap();
        match shard.entry(key) {
            std::collections::hash_map::Entry::Occupied(e) => (*e.get(), false),
            std::collections::hash_map::Entry::Vacant(e) => (*e.insert(new()), true),
        }
    }
}

/// One thing of a span.
pub(super) enum Seen<'x> {
    Text(u16, &'x str),
    Value(&'x str, &'x str),
    Step(&'x str),
    /// The first step that failed, by its name.
    Failed(&'x str),
}

/// The texts of one span of an example run.
#[derive(Default)]
pub(super) struct SpanTexts {
    pub span_id: String,
    pub label: Option<String>,
    pub failed: Option<String>,
    pub texts: Vec<(u16, String)>,
    pub values: Vec<(String, String)>,
}

fn text(d: &TantivyDocument, field: tantivy::schema::Field) -> Option<&str> {
    d.get_first(field).and_then(|v| v.as_str())
}

/// The tool of a step: the attribute `gen_ai.tool.name`; else, of a step with the kind `tool_call`, `tool` or
/// `execute_tool`, its name.
fn step_of<'x>(name: &'x str, kind: &'x str, attributes: Option<&OwnedValue>) -> Step<'x> {
    fn walk<'v>(v: &'v OwnedValue, parts: &[&str]) -> Option<&'v str> {
        match v {
            OwnedValue::Str(t) if parts.is_empty() => Some(t),
            OwnedValue::Object(o) => (1..=parts.len()).find_map(|k| {
                let key = parts[..k].join(".");
                o.iter().find(|(x, _)| *x == key).and_then(|(_, x)| walk(x, &parts[k..]))
            }),
            _ => None,
        }
    }
    let named = attributes.and_then(|a| walk(a, &["gen_ai", "tool", "name"])).filter(|t| !t.is_empty()).map(|t| Cow::Owned(t.to_owned()));
    let tool = named.or_else(|| (matches!(kind, "tool_call" | "tool" | "execute_tool") && !name.is_empty()).then_some(Cow::Borrowed(name)));
    let label = tool.clone().unwrap_or(Cow::Borrowed(if name.is_empty() { kind } else { name }));
    Step { tool, label }
}

/// What of an input a user surely wrote.
enum Wrote {
    All,
    Some(Vec<String>),
    Unknown,
}

/// What of an input a user wrote, when that is sure:
/// - an input with the messages as JSON (`[{"role": "user", "content": ...}, ...]`, also under `messages`): the texts of
///   the messages with the role `user`, and not a result of a tool inside such a message;
/// - the plain input of the first step (`first`: no parent, no tool): what the run was asked. Not when a program can
///   have written it: a model call (its prompt can hold instructions), JSON, or a text with the lines of other roles
///   (`system: ...`, as the server writes messages).
fn by_user(t: &str, first: bool, kind: &str, model: bool) -> Wrote {
    let start = t.trim_start();
    if start.starts_with(['[', '{']) {
        if !t.contains("\"role\"") || !t.contains("\"user\"") {
            return Wrote::Unknown;
        }
        let Ok(v) = crate::json::from_str(t) else { return Wrote::Unknown };
        let list = v.as_array().or_else(|| v.get("messages").and_then(|m| m.as_array()));
        let mut out = Vec::new();
        for m in list.into_iter().flatten().filter(|m| m.get("role").and_then(|r| r.as_str()) == Some("user")) {
            for body in ["content", "parts"].iter().filter_map(|k| m.get(k)) {
                if let Some(t) = body.as_str() {
                    out.push(t.to_owned());
                }
                for part in body.as_array().into_iter().flatten() {
                    let plain = part.as_str().or_else(|| {
                        let is_text = part.get("type").is_none_or(|t| t.as_str() == Some("text"));
                        ["text", "content"].iter().filter(|_| is_text).find_map(|k| part.get(k).and_then(|t| t.as_str()))
                    });
                    out.extend(plain.map(str::to_owned));
                }
            }
        }
        return if out.is_empty() { Wrote::Unknown } else { Wrote::Some(out) };
    }
    const ROLES: [&str; 8] = ["system: ", "developer: ", "assistant: ", "tool: ", "function: ", "model: ", "ai: ", "user: "];
    let user = start.starts_with("user: ");
    let others = t.split('\n').skip(usize::from(user)).any(|l| ROLES.iter().any(|r| l.starts_with(r)));
    let call = model || matches!(kind, "model_generation" | "chat" | "text_completion" | "generate_content" | "llm");
    if first && !start.is_empty() && !others && (user || !call) {
        Wrote::All
    } else {
        Wrote::Unknown
    }
}

struct Worker<'r, 'a> {
    r: &'r Reader<'a>,
    out: Found,
    stores: HashMap<u32, StoreReader>,
    owners: Texts<'a>,
    analyzer: TextAnalyzer,
    /// The run of the row before, and what is noted for it already.
    run: Option<u16>,
    noted: HashSet<u64>,
    accounted: usize,
}

impl<'r, 'a> Worker<'r, 'a> {
    fn new(r: &'r Reader<'a>) -> Worker<'r, 'a> {
        Worker {
            r,
            out: Found::default(),
            stores: HashMap::new(),
            owners: Texts::new(r.fs, Cow::Borrowed(r.spans.segment_readers()), CALL_CACHE, r.counts.clone(), r.packs.clone()),
            analyzer: crate::tokenizer::analyzer(),
            run: None,
            noted: HashSet::new(),
            accounted: 0,
        }
    }

    fn account(&mut self) {
        let o = &self.out;
        // The words, the places, the values, the steps, and the table of the chunks.
        let held = o.words.capacity() * 8 + o.places.capacity() * 8 + o.values.capacity() * 16 + o.steps.capacity() * 32 + o.chunks.capacity() * 48;
        self.r.held.fetch_add(held - self.accounted, Relaxed);
        self.accounted = held;
    }

    fn one(&mut self, i: u32) -> Result<()> {
        let r = &self.r.rows[i as usize];
        let d = self.r.doc(r, &mut self.stores, &mut self.owners)?;
        if self.run.replace(r.run) != Some(r.run) {
            self.noted.clear();
        }
        self.out.spans += 1;
        let first_failed = self.r.first_failed[r.run as usize] == Some(i);
        let (out, noted, analyzer, reader) = (&mut self.out, &mut self.noted, &mut self.analyzer, self.r);
        let span = hash(text(&d, reader.fs.span_id).unwrap_or_default().as_bytes());
        reader.visit(r, first_failed, &d, &mut |x| match x {
            Seen::Text(field, t) => words_of(reader, out, noted, analyzer, r.run, field, t),
            Seen::Value(field, v) => {
                let key = value_key(field, v);
                if noted.insert(key | ALT) {
                    out.values.push((key, r.run));
                }
            }
            Seen::Failed(label) => out.failed.push((hash(label.as_bytes()), r.run)),
            Seen::Step(label) => out.steps.push((r.run, r.start, hash(label.as_bytes()), span)),
        });
        let (before, after) = reader.kept(r);
        if before {
            let n = |field| d.get_first(field).and_then(|v| v.as_u64()).unwrap_or(0);
            let tokens = n(reader.fs.input_tokens).saturating_add(if after { n(reader.fs.output_tokens) } else { 0 });
            out.sums.push((r.run, tokens, r.start, if after { r.end.unwrap_or(r.start).max(r.start) } else { r.start }));
        }
        Ok(())
    }
}

/// Notes the parts of one text, and reads the words of the parts that are new.
#[allow(clippy::too_many_arguments)]
fn words_of(r: &Reader, out: &mut Found, noted: &mut HashSet<u64>, analyzer: &mut TextAnalyzer, run: u16, field: u16, t: &str) {
    out.bytes += t.len() as u64;
    cut(t, |from, to| {
        let end = reach(t, to);
        let key = end.map(|e| join(hash(&t.as_bytes()[from..e]), (to - from) as u64));
        let (id, new) = r.chunk(key);
        if new {
            out.new_bytes += (to - from) as u64;
            let at = out.words.len();
            let own = split(analyzer, &t[from..], to - from, &mut out.words);
            out.chunks.push((id, Chunk { thread: 0, at: at as u32, own: own as u32, len: (out.words.len() - at) as u32 }));
        }
        let place = u64::from(id) << 32 | u64::from(field) << 16 | u64::from(run);
        // Bit 63 is never set by a chunk number: it keeps the places apart from the values in `noted`.
        if noted.insert((place | 1 << 63) & !0xFFFF) {
            out.places.push(place);
        }
    });
}

/// The words of `t` as hashes: those that start before `own`, and those of the next two positions. A word too long to
/// index leaves a 0 (no phrase goes over it). Gives the number of hashes of the own part.
pub(super) fn split(analyzer: &mut TextAnalyzer, t: &str, own: usize, out: &mut Vec<u64>) -> usize {
    let from = out.len();
    let mut ts = analyzer.token_stream(t);
    let (mut last, mut mine, mut after) = (usize::MAX, None, 0);
    while ts.advance() {
        let tok = ts.token();
        let h = hash(tok.text.as_bytes());
        if tok.position == last {
            // The word without its escape letter: it takes the place, and the raw form is the other one.
            let raw = out.pop().expect("the word before");
            out.extend([h, raw | ALT]);
            continue;
        }
        if tok.offset_from >= own {
            mine.get_or_insert(out.len() - from);
            after += 1;
            if after > 2 {
                break;
            }
        }
        if tok.position != last.wrapping_add(1) {
            if mine.is_some() {
                break; // no phrase of the part goes over it
            }
            out.push(0);
        }
        out.push(h);
        last = tok.position;
    }
    mine.unwrap_or(out.len() - from)
}

/// `split` of a whole text, with the place of each position in `words` and its bytes in the text.
pub(super) fn split_at(analyzer: &mut TextAnalyzer, t: &str, words: &mut Vec<u64>, at: &mut Vec<(usize, usize, usize)>) {
    let mut ts = analyzer.token_stream(t);
    let mut last = usize::MAX;
    while ts.advance() {
        let tok = ts.token();
        let h = hash(tok.text.as_bytes());
        if tok.position == last {
            let raw = words.pop().expect("the word before");
            words.extend([h, raw | ALT]);
            at.last_mut().expect("the word before").1 = tok.offset_from;
            continue;
        }
        if tok.position != last.wrapping_add(1) {
            at.push((words.len(), tok.offset_from, tok.offset_from));
            words.push(0);
        }
        at.push((words.len(), tok.offset_from, tok.offset_to));
        words.push(h);
        last = tok.position;
    }
}

/// Cuts a text into parts of about 64 to 400 bytes: at the end of a line of 64 bytes or more (also the two characters
/// `\n` of JSON text), at the end of a shorter line when the 8 bytes before it choose so, and in a long line at a space
/// that the 8 bytes before it choose. So the same text gives the same parts, but for the first few, wherever it stands
/// in a longer one. A cut is never inside a word, and the words of a part are the words of the whole text.
pub(super) fn cut(t: &str, mut part: impl FnMut(usize, usize)) {
    const LEAST: usize = 64;
    const LONG: usize = 192;
    let b = t.as_bytes();
    // One of `n` places, by the 8 bytes before it.
    let one_of = |n: u64, i: usize| fold(u64::from_le_bytes(b[i - 8..i].try_into().expect("8 bytes")), 0xA076_1D64_78BD_642F) >> 7 & (n - 1) == 0;
    let mut from = 0;
    let mut i = LEAST;
    while i < b.len() {
        let at = match b[i] {
            // After a line of 64 bytes or more always: else the cuts of two texts with the same short lines, one line
            // apart, would never meet.
            b'\n' => !b[i - LEAST..i].contains(&b'\n') || one_of(4, i),
            b'\\' if b.get(i + 1) == Some(&b'n') && b[i - 1] != b'\\' => !b[i - LEAST..i].windows(2).any(|w| w == b"\\n") || one_of(4, i),
            b' ' => i - from >= LONG && one_of(8, i),
            _ => false,
        };
        if at {
            part(from, i);
            from = i;
            i += LEAST;
        } else {
            i += 1;
        }
    }
    if from < b.len() {
        part(from, b.len());
    }
}

/// The end of the two words after `end` (a cut): two parts between white space that each have an ASCII letter or
/// digit, so each has a word. None: they are far away, and the part is a part of its own.
fn reach(t: &str, end: usize) -> Option<usize> {
    const FAR: usize = 4_096;
    let b = t.as_bytes();
    let (mut words, mut has) = (0, false);
    for (i, c) in b.iter().enumerate().skip(end).take(FAR) {
        if c.is_ascii_whitespace() {
            words += usize::from(std::mem::take(&mut has));
            if words == 2 {
                return Some(i);
            }
        } else {
            has |= c.is_ascii_alphanumeric();
        }
    }
    (end + FAR >= b.len()).then_some(b.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every phrase of one to three words of a text, by the positions of the analyzer (the rule of the index).
    fn phrases(t: &str) -> HashSet<Vec<String>> {
        let mut at: std::collections::BTreeMap<usize, Vec<String>> = Default::default();
        for (p, w) in crate::query::tokenize(t) {
            at.entry(p).or_default().push(w);
        }
        let mut out = HashSet::new();
        for (p, ws) in &at {
            for a in ws {
                out.insert(vec![a.clone()]);
                for b in at.get(&(p + 1)).into_iter().flatten() {
                    out.insert(vec![a.clone(), b.clone()]);
                    for c in at.get(&(p + 2)).into_iter().flatten() {
                        out.insert(vec![a.clone(), b.clone(), c.clone()]);
                    }
                }
            }
        }
        out
    }

    fn key(words: &[String]) -> Vec<u64> {
        words.iter().map(|w| hash(w.as_bytes())).collect()
    }

    /// The phrases of the parts of a text are the phrases of the text: none is lost at a cut, none is made.
    #[test]
    fn the_parts_of_a_text_have_its_phrases() {
        let mut x = 7u64;
        let mut next = move |n: u64| {
            x = fold(x ^ 0x1234_5678_9ABC_DEF1, 0xA076_1D64_78BD_642F);
            x % n
        };
        let pieces = ["refund ", "the ", "a", "\\n", "\n", " ", "\\\\n", "\\", "{\"key\": ", "\"", "東京", "ไทย", "한국어 ", "é", "\\u00e9t", "x", "\t", "42 ", ", ", "long-word_with.parts", "ids/7f3a"];
        for round in 0..400 {
            let n = 1 + next(120);
            let mut t: String = (0..n).map(|_| pieces[next(pieces.len() as u64) as usize]).collect();
            if round % 10 == 0 {
                t.push_str(&"b".repeat(300)); // too long to index
                t.push_str(" after that");
            }
            let mut analyzer = crate::tokenizer::analyzer();
            let (mut got, mut to_last) = (HashSet::new(), 0);
            cut(&t, |from, to| {
                assert_eq!(from, to_last, "the parts follow each other");
                to_last = to;
                // The bytes of the key decide the words: the same words come from those bytes alone.
                let end = reach(&t, to);
                let (mut whole, mut alone) = (Vec::new(), Vec::new());
                let own = split(&mut analyzer, &t[from..], to - from, &mut whole);
                if let Some(e) = end {
                    assert_eq!(split(&mut analyzer, &t[from..e], to - from, &mut alone), own);
                    assert_eq!(whole, alone, "{t:?} {from}..{to} {e}");
                }
                super::super::mine::grams(&whole, own, &mut |len, g, _, _| {
                    got.insert((len, g));
                });
            });
            assert_eq!(to_last, t.len());
            let want: HashSet<(u8, u64)> = phrases(&t).iter().map(|p| (p.len() as u8, super::super::mine::gram(&key(p)))).collect();
            assert_eq!(got, want, "{t:?}");
        }
    }

    /// The same text in two places gives the same parts, so it is read once.
    #[test]
    fn a_text_that_is_sent_again_has_the_same_parts() {
        let body: String = (0..400).map(|i| format!("line {i} of the log says {}\n", hash(&[i as u8, (i / 256) as u8]) % 1000)).collect();
        let parts = |t: &str| {
            let mut v = Vec::new();
            cut(t, |a, b| v.push(t[a..b].to_owned()));
            v
        };
        let (a, b) = (parts(&body), parts(&format!("{{\"role\": \"user\", \"content\": \"again\"}} {body} and more")));
        let same = a.iter().filter(|x| b.contains(x)).count();
        assert!(same + 3 >= a.len() && a.len() > 50, "{same} of {}", a.len());
        let long: String = (0..4000).map(|i| format!("w{} ", hash(&[i as u8, (i / 256) as u8]) % 5000)).collect();
        let (a, b) = (parts(&long), parts(&format!("x{long}")));
        let same = a.iter().filter(|x| b.contains(x)).count();
        assert!(same + 3 >= a.len() && a.len() > 30, "{same} of {}", a.len());
    }

    /// Only what is sure to be of a user.
    #[test]
    fn what_a_user_wrote() {
        let said = |t: &str, first: bool, kind: &str| match by_user(t, first, kind, false) {
            Wrote::All => vec!["all".to_string()],
            Wrote::Some(v) => v,
            Wrote::Unknown => Vec::new(),
        };
        assert_eq!(said("refund my gift card", true, "agent_run"), ["all"]);
        assert_eq!(said("user: refund my gift card\nnow", true, "model_generation"), ["all"]);
        for (t, first, kind) in [
            ("refund my gift card", false, "agent_run"),            // a later step: an agent can have written it
            ("You help. The customer says: hi", true, "chat"),      // a prompt
            ("system: you help\nuser: hi", true, "agent_run"),      // two authors in one text
            ("user: hi\nassistant: hello", true, "agent_run"),
            (r#"{"ticket": "gift card"}"#, true, "agent_run"),      // a program made it
            (r#"[{"role": "system", "content": "the word \"user\""}]"#, true, "agent_run"),
            (r#"[{"role": "user", "content": "cut off"#, true, "agent_run"),
            ("", true, "agent_run"),
        ] {
            assert!(said(t, first, kind).is_empty(), "{t}");
        }
        let messages = r#"[{"role": "system", "content": "be nice"}, {"role": "user", "content": "one"}, {"role": "assistant", "content": "two"},
            {"role": "user", "content": [{"type": "text", "text": "three"}, {"type": "tool_result", "content": "four"}]},
            {"role": "user", "parts": [{"type": "text", "content": "five"}, {"type": "tool_call_response", "content": "six"}]}]"#;
        assert_eq!(said(messages, false, "chat"), ["one", "three", "five"]);
        assert_eq!(said(&format!(r#"{{"messages": {messages}}}"#), false, "chat"), ["one", "three", "five"]);
    }

    #[test]
    fn the_tool_and_the_label_of_a_step() {
        let label = |name: &'static str, kind: &'static str, a: Option<serde_json::Value>| {
            let a = a.map(OwnedValue::from);
            let s = step_of(name, kind, a.as_ref());
            (s.tool.map(|t| t.to_string()), s.label.to_string())
        };
        assert_eq!(label("execute_tool pay", "execute_tool", Some(serde_json::json!({"gen_ai.tool.name": "pay"}))), (Some("pay".into()), "pay".into()));
        assert_eq!(label("x", "span", Some(serde_json::json!({"gen_ai": {"tool": {"name": "pay"}}}))), (Some("pay".into()), "pay".into()));
        assert_eq!(label("pay", "tool_call", None), (Some("pay".into()), "pay".into()));
        assert_eq!(label("chat", "model_generation", None), (None, "chat".into()));
        assert_eq!(label("", "model_generation", None), (None, "model_generation".into()));
    }
}
