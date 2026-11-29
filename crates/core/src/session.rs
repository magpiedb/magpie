//! Sessions: the traces of one `session_id` as one row, for a session list (FINDINGS F22: 10 of 11 products have
//! a sessions or threads view).
//!
//! The writer keeps one session row per session id in the traces index (`DOC_SESSION`), next to the trace
//! summaries. At each commit it rebuilds the row of every session that a touched trace was in before the commit or
//! is in after it: from the summaries of that session in the last commit, minus the traces the commit touched, plus
//! their new summaries. So a trace that moves to another session, a deleted trace and a replaced root leave every
//! row exact. The commit record names the rebuilt sessions, so `repair` rebuilds them again after a crash between
//! the two commits (store.rs).
//!
//! Rules. All of them come from the trace summaries (trace.rs `summarize`):
//! - The session of a trace: the session of its root span, or else of its earliest span that has one. A trace with
//!   no session is in no row (`""` is "not set", `Span::normalize`).
//! - The first trace: the earliest (start, then trace id ascending). The last trace: the latest (start descending,
//!   then trace id ascending), so the first trace of `Sort::Newest`.
//! - `started_at`: the start of the first trace. `ended_at`: the latest end of a trace (None while no span ended).
//! - `user_id`: the user of the earliest trace that has one.
//! - Sums over the traces, saturating at the 64-bit maximum like the trace sums.
//! - Previews: the first `SESSION_PREVIEW_CHARS` characters (Unicode scalar values) of the root span input of the
//!   first trace, and of the root span output of the last trace. The root span is the summary's: the span with no
//!   parent, or else the earliest span. Read from the span index when a session is returned, at the same commit as
//!   the row.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use tantivy::collector::DocSetCollector;
use tantivy::columnar::{Column, StrColumn};
use tantivy::query::{BooleanQuery, TermSetQuery};
use tantivy::schema::{IndexRecordOption, Value as _};
use tantivy::{DocAddress, DocId, DocSet, Searcher, SegmentOrdinal, SegmentReader, TantivyDocument, Term, TERMINATED};

use crate::query::{default_limit, limit_or_default, term, time_range, TraceColumns};
use crate::span::{f, Fields, DOC_SESSION};
use crate::trace::Summary;
use crate::{Result, Sort, Store, TraceRef};

/// Characters of a preview. 200: about two lines of a list row, enough to tell sessions apart; and at least the
/// 100 that the benchmark checks (bench/SPEC.md Q13).
pub const SESSION_PREVIEW_CHARS: usize = 200;

/// Conditions on a session. All set conditions must hold. The default matches every session.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct SessionFilter {
    /// The user of the session: the user of its earliest trace that has one.
    pub user_id: Option<String>,
    /// The session started at or after this time (ms). A session starts when its earliest trace starts.
    pub from: Option<i64>,
    /// The session started before this time (ms).
    pub to: Option<i64>,
}

/// The arguments of `Store::find_sessions`: the JSON shape of a session list call.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct SessionQuery {
    #[serde(deserialize_with = "crate::null_default")]
    pub filter: SessionFilter,
    /// By session start; ties by session id ascending.
    #[serde(deserialize_with = "crate::null_default")]
    pub sort: Sort,
    /// 0 = only the count. JSON: `DEFAULT_LIMIT` when left out or `null`.
    #[serde(default = "default_limit", deserialize_with = "limit_or_default")]
    pub limit: usize,
}

/// One session row (rules: session.rs).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRef {
    pub session_id: String,
    pub user_id: Option<String>,
    /// Start of the first trace.
    pub started_at: i64,
    /// The latest end of a trace. None while no span of the session has ended.
    pub ended_at: Option<i64>,
    pub trace_count: u64,
    pub span_count: u64,
    pub error_count: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_nanos: u64,
    pub first_trace_id: String,
    pub last_trace_id: String,
    /// The first `SESSION_PREVIEW_CHARS` characters of the root span input of the first trace.
    pub first_input: String,
    /// The same of the root span output of the last trace.
    pub last_output: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SessionList {
    /// All matching sessions, not only the returned ones.
    pub count: u64,
    pub sessions: Vec<SessionRef>,
}

/// A session and all its traces, oldest first (start, then trace id).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SessionTraces {
    pub session: SessionRef,
    pub traces: Vec<TraceRef>,
}

/// What one trace gives its session row.
pub(crate) struct Part {
    trace_id: String,
    root_span_id: String,
    user: Option<String>,
    started_at: i64,
    ended_at: Option<i64>,
    /// Spans, failed spans, input tokens, output tokens, cost.
    sums: [u64; 5],
}

impl Part {
    pub fn of(trace_id: &str, s: &Summary) -> Part {
        Part {
            trace_id: trace_id.to_string(),
            root_span_id: s.root_span_id.clone(),
            user: s.user.clone(),
            started_at: s.started_at,
            ended_at: s.ended_at,
            sums: [s.span_count, s.error_count, s.input_tokens, s.output_tokens, s.cost_nanos],
        }
    }
}

/// A session row being built. `(start, trace id, value)` of the first trace, the last trace and the earliest trace
/// with a user.
#[derive(Default)]
struct Row {
    traces: u64,
    sums: [u64; 5],
    ended_at: Option<i64>,
    first: Option<(i64, String, String)>,
    last: Option<(i64, String, String)>,
    user: Option<(i64, String, String)>,
}

impl Row {
    fn count(&mut self, sums: [u64; 5], ended_at: Option<i64>) {
        self.traces += 1;
        for (a, b) in self.sums.iter_mut().zip(sums) {
            *a = a.saturating_add(b);
        }
        self.ended_at = self.ended_at.max(ended_at);
    }
    fn first(&mut self, c: (i64, String, String)) {
        if self.first.as_ref().is_none_or(|f| (c.0, &c.1) < (f.0, &f.1)) {
            self.first = Some(c);
        }
    }
    fn last(&mut self, c: (i64, String, String)) {
        if self.last.as_ref().is_none_or(|l| (Reverse(c.0), &c.1) < (Reverse(l.0), &l.1)) {
            self.last = Some(c);
        }
    }
    fn user(&mut self, c: (i64, String, String)) {
        if self.user.as_ref().is_none_or(|u| (c.0, &c.1) < (u.0, &u.1)) {
            self.user = Some(c);
        }
    }
    fn add(&mut self, p: Part) {
        self.count(p.sums, p.ended_at);
        if let Some(u) = p.user {
            self.user((p.started_at, p.trace_id.clone(), u));
        }
        self.first((p.started_at, p.trace_id.clone(), p.root_span_id.clone()));
        self.last((p.started_at, p.trace_id, p.root_span_id));
    }

    fn doc(self, fs: &Fields, session: &str) -> Option<TantivyDocument> {
        let (first, last) = (self.first?, self.last?);
        let mut d = TantivyDocument::default();
        d.add_u64(fs.doc_type, DOC_SESSION);
        d.add_text(fs.ss_id, session);
        if let Some((_, _, u)) = &self.user {
            d.add_text(fs.ss_user, u);
        }
        d.add_i64(fs.ss_started_at, first.0);
        if let Some(e) = self.ended_at {
            d.add_i64(fs.ss_ended_at, e);
        }
        for (field, v) in fs.ss_counts.iter().zip([self.traces].into_iter().chain(self.sums)) {
            d.add_u64(*field, v);
        }
        for (field, v) in fs.ss_ends.iter().zip([first.1, first.2, last.1, last.2]) {
            d.add_text(*field, v);
        }
        Some(d)
    }
}

fn text(col: Option<&StrColumn>, doc: DocId) -> std::io::Result<Option<String>> {
    let Some(col) = col else { return Ok(None) };
    let Some(ord) = col.term_ords(doc).next() else { return Ok(None) };
    let mut out = String::new();
    col.ord_to_str(ord, &mut out)?;
    Ok(Some(out))
}

/// The summary columns of one segment that session rows are built from.
struct SummaryColumns {
    num: Column<u64>,
    start: Column<i64>,
    end: Column<i64>,
    /// Spans, failed spans, input tokens, output tokens, cost.
    sums: Vec<Column<u64>>,
    ids: StrColumn,
    roots: Option<StrColumn>,
    users: Option<StrColumn>,
}

impl SummaryColumns {
    fn open(seg: &SegmentReader) -> Result<SummaryColumns> {
        let ff = seg.fast_fields();
        let sums = [f::TR_SPAN_COUNT, f::TR_ERROR_COUNT, f::TR_INPUT_TOKENS, f::TR_OUTPUT_TOKENS, f::TR_COST_NANOS];
        Ok(SummaryColumns {
            num: ff.u64(f::TRACE_NUM)?,
            start: ff.i64(f::TR_STARTED_AT)?,
            end: ff.i64(f::TR_ENDED_AT)?,
            sums: sums.iter().map(|n| ff.u64(n)).collect::<tantivy::Result<_>>()?,
            ids: ff.str(f::TRACE_ID)?.expect("the schema has a trace id column"),
            roots: ff.str(f::TR_ROOT_SPAN_ID)?,
            users: ff.str(f::TR_USER)?,
        })
    }

    /// Adds these summaries of one segment to `row`, except those whose trace number is in `skip`. Reads numbers per
    /// summary; the trace id, root and user strings only of the segment's first trace, last trace and first with a user.
    fn add(&self, seg: &SegmentReader, mut postings: tantivy::postings::SegmentPostings, skip: &HashSet<u64>, row: &mut Row) -> Result<()> {
        // Ordinals are in string order inside a segment: (start, ordinal) decides as (start, trace id) would.
        let (mut first, mut last, mut user): (Option<(i64, u64, DocId)>, Option<(i64, u64, DocId)>, Option<(i64, u64, DocId)>) = (None, None, None);
        let mut doc = postings.doc();
        while doc != TERMINATED {
            if !seg.is_deleted(doc) && self.num.first(doc).is_none_or(|n| !skip.contains(&n)) {
                let mut s = [0u64; 5];
                for (v, c) in s.iter_mut().zip(&self.sums) {
                    *v = c.first(doc).unwrap_or(0);
                }
                row.count(s, self.end.first(doc));
                let (t, ord) = (self.start.first(doc).unwrap_or(0), self.ids.term_ords(doc).next().unwrap_or(0));
                if first.is_none_or(|x| (t, ord) < (x.0, x.1)) {
                    first = Some((t, ord, doc));
                }
                if last.is_none_or(|x| (Reverse(t), ord) < (Reverse(x.0), x.1)) {
                    last = Some((t, ord, doc));
                }
                if self.users.as_ref().is_some_and(|u| u.term_ords(doc).next().is_some()) && user.is_none_or(|x| (t, ord) < (x.0, x.1)) {
                    user = Some((t, ord, doc));
                }
            }
            doc = postings.advance();
        }
        let str_at = |col: Option<&StrColumn>, d: DocId| -> Result<String> { Ok(text(col, d)?.unwrap_or_default()) };
        if let Some((t, _, d)) = first {
            row.first((t, str_at(Some(&self.ids), d)?, str_at(self.roots.as_ref(), d)?));
        }
        if let Some((t, _, d)) = last {
            row.last((t, str_at(Some(&self.ids), d)?, str_at(self.roots.as_ref(), d)?));
        }
        if let Some((t, _, d)) = user {
            row.user((t, str_at(Some(&self.ids), d)?, str_at(self.users.as_ref(), d)?));
        }
        Ok(())
    }
}

/// The rows of `sessions` after a commit: the summaries of each in `ts` (the traces index at the last commit), minus
/// those of the traces the commit touched (their numbers: `skip`), plus their new summaries (`parts`, by session).
/// None: the session has no trace left, its row goes.
// ponytail: reads every summary of each touched session at each commit, so a session with very many traces costs that
// many column reads per commit that touches it. A cache of recent sessions' rows (as `FactCache` for traces) if it shows.
pub(crate) fn rebuild(
    ts: &Searcher,
    fs: &Fields,
    sessions: &BTreeSet<String>,
    skip: &HashSet<u64>,
    mut parts: HashMap<String, Vec<Part>>,
) -> Result<Vec<(String, Option<TantivyDocument>)>> {
    let mut rows: Vec<(&String, Row)> = sessions.iter().map(|s| (s, Row::default())).collect();
    for seg in ts.segment_readers() {
        let inv = seg.inverted_index(fs.tr_session)?;
        let mut cols: Option<SummaryColumns> = None; // opened once per segment, only if it has one of the sessions
        for (s, row) in &mut rows {
            // sorted: the term dictionary is read front to back
            let Some(info) = inv.terms().get(s.as_bytes())? else { continue };
            let postings = inv.read_postings_from_terminfo(&info, IndexRecordOption::Basic)?;
            let c = match &cols {
                Some(c) => c,
                None => cols.insert(SummaryColumns::open(seg)?),
            };
            c.add(seg, postings, skip, row)?;
        }
    }
    Ok(rows
        .into_iter()
        .map(|(s, mut row)| {
            for p in parts.remove(s).unwrap_or_default() {
                row.add(p);
            }
            (s.clone(), row.doc(fs, s))
        })
        .collect())
}

/// The columns of the session rows of one segment.
struct RowColumns {
    user: Option<StrColumn>,
    started_at: Column<i64>,
    ended_at: Column<i64>,
    counts: Vec<Column<u64>>,
    ends: Vec<Option<StrColumn>>,
}

impl RowColumns {
    fn open(seg: &SegmentReader) -> Result<RowColumns> {
        let ff = seg.fast_fields();
        let counts = [f::SS_TRACE_COUNT, f::SS_SPAN_COUNT, f::SS_ERROR_COUNT, f::SS_INPUT_TOKENS, f::SS_OUTPUT_TOKENS, f::SS_COST_NANOS];
        Ok(RowColumns {
            user: ff.str(f::SS_USER)?,
            started_at: ff.i64(f::SS_STARTED_AT)?,
            ended_at: ff.i64(f::SS_ENDED_AT)?,
            counts: counts.iter().map(|n| ff.u64(n)).collect::<tantivy::Result<_>>()?,
            ends: [f::SS_FIRST_TRACE, f::SS_FIRST_SPAN, f::SS_LAST_TRACE, f::SS_LAST_SPAN].iter().map(|n| ff.str(n)).collect::<tantivy::Result<_>>()?,
        })
    }
}

fn preview(s: &str) -> String {
    s.chars().take(SESSION_PREVIEW_CHARS).collect()
}

impl Store {
    /// Sessions, newest first by default, with their sums and previews. Reads one session row per matching session,
    /// and the root spans of the returned ones for the previews.
    pub fn find_sessions(&self, q: &SessionQuery) -> Result<SessionList> {
        let fs = &self.fields;
        let (spans, ts) = self.both(); // rows and previews at one commit
        let mut must = vec![self.of_type(DOC_SESSION)];
        must.extend(q.filter.user_id.as_deref().map(|u| term(fs.ss_user, u)));
        must.extend(time_range(fs.ss_started_at, q.filter.from, q.filter.to));
        let (count, top) = self.count_and_top(&ts, &BooleanQuery::intersection(must), f::SS_STARTED_AT, f::SS_ID, q.sort, q.limit)?;
        let sessions = self.session_refs(&spans, &ts, top.into_iter().map(|h| (h.id, h.addr)).collect())?;
        Ok(SessionList { count, sessions })
    }

    /// One session and its traces (oldest first: start, then trace id), all at one commit. None: no trace has this
    /// session id.
    pub fn get_session(&self, session_id: &str) -> Result<Option<SessionTraces>> {
        let fs = &self.fields;
        let (spans, ts) = self.both();
        let q = BooleanQuery::intersection(vec![self.of_type(DOC_SESSION), term(fs.ss_id, session_id)]);
        let Some(addr) = ts.search(&q, &DocSetCollector)?.into_iter().min() else { return Ok(None) };
        let session = self.session_refs(&spans, &ts, vec![(session_id.to_string(), addr)])?.pop().expect("one row asked for");
        let (_, hits) = self.count_and_top(&ts, &*term(fs.tr_session, session_id), f::TR_STARTED_AT, f::TRACE_ID, Sort::Oldest, usize::MAX)?;
        let mut cols: HashMap<SegmentOrdinal, TraceColumns> = HashMap::new();
        let traces = hits
            .into_iter()
            .map(|h| {
                let c = match cols.entry(h.addr.segment_ord) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => e.insert(TraceColumns::open(ts.segment_reader(h.addr.segment_ord))?),
                };
                c.trace_ref(h.id, h.time, h.addr.doc_id)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Some(SessionTraces { session, traces }))
    }

    /// Session rows (id, address in `ts`) -> `SessionRef`s with previews from `spans`, in the same order.
    fn session_refs(&self, spans: &Searcher, ts: &Searcher, rows: Vec<(String, DocAddress)>) -> Result<Vec<SessionRef>> {
        let mut cols: HashMap<SegmentOrdinal, RowColumns> = HashMap::new();
        let mut out = Vec::with_capacity(rows.len());
        let mut ends: Vec<[String; 4]> = Vec::with_capacity(rows.len());
        for (session_id, addr) in rows {
            let c = match cols.entry(addr.segment_ord) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => e.insert(RowColumns::open(ts.segment_reader(addr.segment_ord))?),
            };
            let d = addr.doc_id;
            let n = |i: usize| c.counts[i].first(d).unwrap_or(0);
            let mut e: [String; 4] = Default::default();
            for (v, col) in e.iter_mut().zip(&c.ends) {
                *v = text(col.as_ref(), d)?.unwrap_or_default();
            }
            out.push(SessionRef {
                session_id,
                user_id: text(c.user.as_ref(), d)?,
                started_at: c.started_at.first(d).unwrap_or(0),
                ended_at: c.ended_at.first(d),
                trace_count: n(0),
                span_count: n(1),
                error_count: n(2),
                input_tokens: n(3),
                output_tokens: n(4),
                cost_nanos: n(5),
                first_trace_id: e[0].clone(),
                last_trace_id: e[2].clone(),
                first_input: String::new(),
                last_output: String::new(),
            });
            ends.push(e);
        }
        let wanted: HashSet<(&str, &str)> = ends.iter().flat_map(|e| [(e[0].as_str(), e[1].as_str()), (e[2].as_str(), e[3].as_str())]).collect();
        let texts = self.root_texts(spans, &wanted)?;
        for (r, e) in out.iter_mut().zip(&ends) {
            r.first_input = texts.get(&(e[0].clone(), e[1].clone())).map_or_else(String::new, |t| t.0.clone());
            r.last_output = texts.get(&(e[2].clone(), e[3].clone())).map_or_else(String::new, |t| t.1.clone());
        }
        Ok(out)
    }

    /// (trace id, span id) -> previews of that span's (input, output). One query for all of them.
    fn root_texts(&self, s: &Searcher, wanted: &HashSet<(&str, &str)>) -> Result<HashMap<(String, String), (String, String)>> {
        let fs = &self.fields;
        let mut out = HashMap::new();
        if wanted.is_empty() {
            return Ok(out);
        }
        let q = BooleanQuery::intersection(vec![
            Box::new(TermSetQuery::new(wanted.iter().map(|(t, _)| Term::from_field_text(fs.trace_id, t)))),
            Box::new(TermSetQuery::new(wanted.iter().map(|(_, sp)| Term::from_field_text(fs.span_id, sp)))),
        ]);
        let mut addrs: Vec<DocAddress> = s.search(&q, &DocSetCollector)?.into_iter().collect();
        addrs.sort(); // doc store order: neighbours share a compressed block
        for a in addrs {
            let d: TantivyDocument = s.doc(a)?;
            let get = |field| d.get_first(field).and_then(|v| v.as_str()).unwrap_or_default();
            let key = (get(fs.trace_id), get(fs.span_id));
            // Two stored versions of one span (written twice with `write`) are the same span: the first one found.
            if wanted.contains(&key) && !out.contains_key(&(key.0.to_string(), key.1.to_string())) {
                out.insert((key.0.to_string(), key.1.to_string()), (preview(get(fs.input)), preview(get(fs.output))));
            }
        }
        Ok(out)
    }
}
