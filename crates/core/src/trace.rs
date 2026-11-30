//! Trace summaries: one document per trace, kept up to date by the writer.
//!
//! A summary holds what trace questions need (start, user, sums, and "facts" such as "has a tool_call span that
//! failed"), so most trace queries read one document per trace and need no join over spans.
//!
//! At each commit the writer rebuilds the summary of every trace it touched: the facts of the spans already in the
//! index (read from columns) plus the spans written since the last commit.

use std::collections::{BTreeSet, HashMap};

use tantivy::columnar::{Column, StrColumn};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::{DocId, DocSet, Searcher, SegmentReader, TantivyDocument, TERMINATED};

use crate::span::{f, nanos, Fields, DOC_TRACE};
use crate::{Result, Span};

/// What the summary needs from one span. Small: no input, output or attributes.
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
}

/// The summary of a trace from the facts of all its spans. `spans` must not be empty.
///
/// - Root: the span with no parent. With several, the earliest (ties: smallest span id). With none (the parent
///   was not sent to this store), the earliest span stands in, so the trace is still found.
/// - started_at: the earliest span start. ended_at: the latest span end.
/// - user and session: from the root, or else from the earliest span that has one.
/// - Time to first token: from the start of the trace to the earliest first token of any of its spans (the start
///   of that span plus its own time to first token). It is what the user waited for; the time of the first model
///   call alone would leave out the steps before it. None when no span has one.
/// - Sums saturate at the 64-bit maximum.
pub(crate) fn summarize(spans: &[SpanFact]) -> Summary {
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
    }
}

fn earliest<'a>(spans: &'a [SpanFact], pred: &dyn Fn(&SpanFact) -> bool) -> Option<&'a SpanFact> {
    spans.iter().filter(|s| pred(s)).min_by_key(|s| (s.started_at, s.span_id.as_str()))
}

/// The root of a trace (`summarize`). None: no spans.
fn root_of(spans: &[SpanFact]) -> Option<&SpanFact> {
    earliest(spans, &|s| s.is_root).or_else(|| earliest(spans, &|_| true))
}

/// The session of a trace (`summarize`): of its root, or else of its earliest span that has one. None: no spans.
pub(crate) fn session_of(spans: &[SpanFact]) -> Option<String> {
    let root = root_of(spans)?;
    root.session_id.clone().or_else(|| earliest(spans, &|s| s.session_id.is_some()).and_then(|s| s.session_id.clone()))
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
    d
}

/// The span columns of one segment that facts are read from.
struct FactColumns {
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
}

/// The span columns of `SpanFact::more`, in its order.
pub(crate) const MORE: [&str; 5] = [f::CACHE_READ_TOKENS, f::CACHE_WRITE_TOKENS, f::REASONING_TOKENS, f::INPUT_COST_NANOS, f::OUTPUT_COST_NANOS];

impl FactColumns {
    fn open(seg: &SegmentReader) -> tantivy::Result<FactColumns> {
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
        })
    }

    fn fact(&self, doc: DocId) -> std::io::Result<SpanFact> {
        let strs = |col: &Option<StrColumn>| -> std::io::Result<Vec<String>> {
            let Some(col) = col else { return Ok(vec![]) };
            col.term_ords(doc)
                .map(|ord| {
                    let mut s = String::new();
                    col.ord_to_str(ord, &mut s)?;
                    Ok(s)
                })
                .collect()
        };
        let one = |col: &Option<StrColumn>| -> std::io::Result<Option<String>> { Ok(strs(col)?.pop()) };
        Ok(SpanFact {
            span_id: one(&self.span_id)?.unwrap_or_default(),
            is_root: self.is_root.first(doc).unwrap_or(false),
            kind: one(&self.kind)?.unwrap_or_default(),
            name: one(&self.name)?,
            model: one(&self.model)?,
            user_id: one(&self.user_id)?,
            session_id: one(&self.session_id)?,
            service: one(&self.service)?,
            environment: one(&self.environment)?,
            tags: strs(&self.tags)?,
            has_error: self.has_error.first(doc).unwrap_or(false),
            started_at: self.started_at.first(doc).unwrap_or(0),
            ended_at: self.ended_at.first(doc),
            input_tokens: self.input_tokens.first(doc).unwrap_or(0),
            output_tokens: self.output_tokens.first(doc).unwrap_or(0),
            cost_nanos: self.cost_nanos.first(doc).unwrap_or(0),
            more: std::array::from_fn(|i| self.more[i].first(doc).unwrap_or(0)),
            first_token_ms: self.first_token_ms.first(doc),
        })
    }
}

/// The facts of the spans in the index, for the given traces. Traces with no span in the index are absent.
/// `s` searches the span index (it holds spans only).
///
/// `sorted_ids` must be sorted: the term dictionary is then read front to back.
// ponytail: one dictionary lookup per trace per segment. For bulk loads of new traces, a Bloom filter of known
// trace ids in the writer would skip nearly all of them; add it if commit time shows up in profiles.
pub(crate) fn committed_facts(s: &Searcher, fs: &Fields, sorted_ids: &[&str]) -> Result<HashMap<String, Vec<SpanFact>>> {
    let mut out: HashMap<String, Vec<SpanFact>> = HashMap::new();
    for seg in s.segment_readers() {
        let inv = seg.inverted_index(fs.trace_id)?;
        let mut cols: Option<FactColumns> = None; // opened only if this segment has one of the traces
        for id in sorted_ids {
            let Some(info) = inv.terms().get(id.as_bytes())? else { continue };
            let mut postings = inv.read_postings_from_terminfo(&info, IndexRecordOption::Basic)?;
            let mut doc = postings.doc();
            while doc != TERMINATED {
                if !seg.is_deleted(doc) {
                    let c = match &cols {
                        Some(c) => c,
                        None => cols.insert(FactColumns::open(seg)?),
                    };
                    out.entry((*id).to_string()).or_default().push(c.fact(doc)?);
                }
                doc = postings.advance();
            }
        }
    }
    Ok(out)
}

/// The numbers of the given traces, from the documents that have `id_field` = the trace id: summaries (`tr_id`
/// in the traces index) or spans (`trace_id` in the span index). Traces with no such document are absent.
/// `sorted_ids` must be sorted.
// ponytail: one dictionary lookup per trace per segment, like `committed_facts` (which it saves for new traces).
pub(crate) fn trace_nums(s: &Searcher, id_field: Field, sorted_ids: &[&str]) -> Result<HashMap<String, u64>> {
    let mut out = HashMap::new();
    for seg in s.segment_readers() {
        let inv = seg.inverted_index(id_field)?;
        let mut col: Option<Column<u64>> = None;
        for id in sorted_ids {
            let Some(info) = inv.terms().get(id.as_bytes())? else { continue };
            let mut postings = inv.read_postings_from_terminfo(&info, IndexRecordOption::Basic)?;
            let mut doc = postings.doc();
            while doc != TERMINATED {
                if !seg.is_deleted(doc) {
                    let c = match &col {
                        Some(c) => c,
                        None => col.insert(seg.fast_fields().u64(f::TRACE_NUM)?),
                    };
                    if let Some(n) = c.first(doc) {
                        out.insert((*id).to_string(), n);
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
}
