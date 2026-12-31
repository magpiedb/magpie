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
//! Rules. All of them come from the trace summaries (trace.rs `Running`):
//! - The session of a trace: the session of its root span, or else of its earliest span that has one. A trace with
//!   no session is in no row (`""` is "not set", `Span::normalize`).
//! - The first trace: the earliest (start, then trace id ascending). The last trace: the latest (start descending,
//!   then trace id ascending), so the first trace of `Sort::Newest`.
//! - `started_at`: the start of the first trace. `ended_at`: the latest end of a trace (None while no span ended).
//! - `user_id`: the user of the earliest trace that has one.
//! - Sums over the traces, saturating at the 64-bit maximum like the trace sums.
//! - Previews: the first `SESSION_PREVIEW_CHARS` characters (Unicode scalar values) of the input of the first trace
//!   and of the output of the last trace, by the rule of trace lists (the root span's text, or else that of another
//!   span of the trace: trace.rs `Running`). Read from the summaries of those two traces when a session is returned,
//!   at the same commit as the row (`Store::trace_texts`): no stored span is read. The row itself keeps no text, so
//!   it cannot hold the text of a trace that left the session.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use tantivy::collector::DocSetCollector;
use tantivy::columnar::{Column, StrColumn};
use tantivy::query::BooleanQuery;
use tantivy::schema::IndexRecordOption;
use tantivy::{DocAddress, DocId, DocSet, Searcher, SegmentOrdinal, SegmentReader, TantivyDocument, TERMINATED};

use crate::query::{default_limit, is_zero, limit_or_default, term, time_range, Pos, TraceColumns, LIST_SESSIONS, LIST_TRACES};
use crate::span::{f, Fields, DOC_SESSION};
use crate::termfile::After;
use crate::trace::{Strings, Summary};
use crate::{Result, Sort, Store, TraceRef};

/// Characters of a preview of a session row: 200.
///
/// It is what a trace summary keeps (`KEPT_PREVIEW_CHARS`).
// 200: about two lines of a list row, enough to tell sessions apart; and at least the 100 that the benchmark checks
// (bench/SPEC.md Q13).
pub const SESSION_PREVIEW_CHARS: usize = crate::KEPT_PREVIEW_CHARS;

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
#[derive(Clone, Debug, Serialize, Deserialize)]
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
    /// The `next_cursor` of the page before: this page starts right after it. None: the first page. The rule while
    /// writes go on is that of `TraceQuery::cursor`; the sort key of a session is (its start, its id).
    pub cursor: Option<String>,
}

/// Every field empty, and `limit` `DEFAULT_LIMIT`, as the JSON `{}`.
impl Default for SessionQuery {
    fn default() -> SessionQuery {
        SessionQuery { filter: SessionFilter::default(), sort: Sort::default(), limit: crate::DEFAULT_LIMIT, cursor: None }
    }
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
    /// Parts of `input_tokens`, of `output_tokens` and of `cost_nanos` (`Span::cache_read_tokens` and the fields
    /// after it), summed over the traces. Left out of the JSON when 0.
    #[serde(skip_serializing_if = "is_zero")]
    pub cache_read_tokens: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub cache_write_tokens: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub reasoning_tokens: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub input_cost_nanos: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub output_cost_nanos: u64,
    pub first_trace_id: String,
    pub last_trace_id: String,
    /// The first `SESSION_PREVIEW_CHARS` characters of the input of the first trace (`TraceQuery::preview_chars`).
    pub first_input: String,
    /// The same of the output of the last trace.
    pub last_output: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionList {
    /// All matching sessions, not only the returned ones (and not only those after the cursor).
    pub count: u64,
    pub sessions: Vec<SessionRef>,
    /// Give it back as `cursor` for the next page. None: no session after this page (at the time of the query).
    pub next_cursor: Option<String>,
}

/// A session and all its traces, oldest first (start, then trace id).
///
/// For a session with very many traces, page through `find_traces` with `filter.session_id` instead.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SessionTraces {
    pub session: SessionRef,
    pub traces: Vec<TraceRef>,
}

/// What one trace gives its session row.
pub(crate) struct Part {
    trace_id: String,
    user: Option<String>,
    started_at: i64,
    ended_at: Option<i64>,
    /// Spans, failed spans, input tokens, output tokens, cost; cache read, cache write and reasoning tokens, input
    /// cost, output cost.
    sums: [u64; SUMS],
}

/// The sums of a session row.
const SUMS: usize = 10;

/// The summary columns of the sums, in their order.
const TR_SUMS: [&str; SUMS] = [
    f::TR_SPAN_COUNT,
    f::TR_ERROR_COUNT,
    f::TR_INPUT_TOKENS,
    f::TR_OUTPUT_TOKENS,
    f::TR_COST_NANOS,
    f::TR_CACHE_READ_TOKENS,
    f::TR_CACHE_WRITE_TOKENS,
    f::TR_REASONING_TOKENS,
    f::TR_INPUT_COST_NANOS,
    f::TR_OUTPUT_COST_NANOS,
];

impl Part {
    pub fn of(trace_id: &str, s: &Summary) -> Part {
        Part {
            trace_id: trace_id.to_string(),
            user: s.user.clone(),
            started_at: s.started_at,
            ended_at: s.ended_at,
            sums: {
                let [read, write, reasoning, input_cost, output_cost] = s.more;
                [s.span_count, s.error_count, s.input_tokens, s.output_tokens, s.cost_nanos, read, write, reasoning, input_cost, output_cost]
            },
        }
    }
}

/// A session row being built. `(start, trace id)` of the first trace and of the last trace; `(start, trace id, user)`
/// of the earliest trace with a user.
#[derive(Default)]
struct Row {
    traces: u64,
    sums: [u64; SUMS],
    ended_at: Option<i64>,
    first: Option<(i64, String)>,
    last: Option<(i64, String)>,
    user: Option<(i64, String, String)>,
}

impl Row {
    fn count(&mut self, sums: [u64; SUMS], ended_at: Option<i64>) {
        self.traces += 1;
        for (a, b) in self.sums.iter_mut().zip(sums) {
            *a = a.saturating_add(b);
        }
        self.ended_at = self.ended_at.max(ended_at);
    }
    fn first(&mut self, c: (i64, String)) {
        if self.first.as_ref().is_none_or(|f| (c.0, &c.1) < (f.0, &f.1)) {
            self.first = Some(c);
        }
    }
    fn last(&mut self, c: (i64, String)) {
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
        self.first((p.started_at, p.trace_id.clone()));
        self.last((p.started_at, p.trace_id));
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
        // The sums after the first five: only those above 0.
        for (field, v) in fs.ss_more.iter().zip(&self.sums[5..]) {
            if *v > 0 {
                d.add_u64(*field, *v);
            }
        }
        for (field, v) in fs.ss_ends.iter().zip([first.1, last.1]) {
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
    /// `TR_SUMS`.
    sums: Vec<Column<u64>>,
    ids: StrColumn,
    users: Option<StrColumn>,
}

impl SummaryColumns {
    fn open(seg: &SegmentReader) -> Result<SummaryColumns> {
        let ff = seg.fast_fields();
        let sums = TR_SUMS;
        Ok(SummaryColumns {
            num: ff.u64(f::TRACE_NUM)?,
            start: ff.i64(f::TR_STARTED_AT)?,
            end: ff.i64(f::TR_ENDED_AT)?,
            sums: sums.iter().map(|n| ff.u64(n)).collect::<tantivy::Result<_>>()?,
            ids: ff.str(f::TRACE_ID)?.expect("the schema has a trace id column"),
            users: ff.str(f::TR_USER)?,
        })
    }

    /// Adds the numbers of these summaries of one segment to `row`, except those whose trace number is in `skip`. Gives
    /// the segment's first trace, last trace and first trace with a user: `name` adds them, with their strings.
    fn add(&self, seg: &SegmentReader, mut postings: tantivy::postings::SegmentPostings, skip: &dyn Fn(u64) -> bool, row: &mut Row) -> Ends {
        // Ordinals are in string order inside a segment: (start, ordinal) decides as (start, trace id) would.
        let mut ends = Ends::default();
        let mut doc = postings.doc();
        while doc != TERMINATED {
            if !seg.is_deleted(doc) && self.num.first(doc).is_none_or(|n| !skip(n)) {
                crate::store::testing::work(4, 1);
                let mut s = [0u64; SUMS];
                for (v, c) in s.iter_mut().zip(&self.sums) {
                    *v = c.first(doc).unwrap_or(0);
                }
                row.count(s, self.end.first(doc));
                let (t, ord) = (self.start.first(doc).unwrap_or(0), self.ids.term_ords(doc).next().unwrap_or(0));
                if ends.first.is_none_or(|x| (t, ord) < x) {
                    ends.first = Some((t, ord));
                }
                if ends.last.is_none_or(|x| (Reverse(t), ord) < (Reverse(x.0), x.1)) {
                    ends.last = Some((t, ord));
                }
                if let Some(u) = self.users.as_ref().and_then(|u| u.term_ords(doc).next()) {
                    if ends.user.is_none_or(|x| (t, ord) < (x.0, x.1)) {
                        ends.user = Some((t, ord, u));
                    }
                }
            }
            doc = postings.advance();
        }
        ends
    }

    /// Adds the first and last traces that `add` found in this segment to their rows. The strings of all the sessions
    /// are read together (`Strings`).
    fn name(&self, found: &[(usize, Ends)], rows: &mut [(&String, Row)]) -> Result<()> {
        let ids = Strings::read(&self.ids, found.iter().flat_map(|(_, e)| [e.first.map(|x| x.1), e.last.map(|x| x.1), e.user.map(|x| x.1)]).flatten().collect())?;
        let users = match &self.users {
            Some(col) => Strings::read(col, found.iter().filter_map(|(_, e)| e.user.map(|x| x.2)).collect())?,
            None => Strings::default(),
        };
        for (at, e) in found {
            let row = &mut rows[*at].1;
            if let Some((t, id)) = e.first {
                row.first((t, ids.of(id).to_owned()));
            }
            if let Some((t, id)) = e.last {
                row.last((t, ids.of(id).to_owned()));
            }
            if let Some((t, id, user)) = e.user {
                row.user((t, ids.of(id).to_owned(), users.of(user).to_owned()));
            }
        }
        Ok(())
    }
}

/// What one segment has of a session, as (start, ordinal of the trace id): its first trace, its last trace, and its
/// first trace with a user (and the ordinal of the user).
#[derive(Default)]
struct Ends {
    first: Option<(i64, u64)>,
    last: Option<(i64, u64)>,
    user: Option<(i64, u64, u64)>,
}

/// The rows of `sessions` after a commit: the summaries of each in `ts` (the traces index at the last commit), minus
/// those of the traces the commit touched (`skip` says so of a trace number), plus their new summaries (`parts`, by
/// session).
/// None: the session has no trace left, its row goes.
// ponytail: reads every summary of each touched session at each commit, so a session with very many traces costs that
// many column reads per commit that touches it. A cache of recent sessions' rows (as `FactCache` for traces) if it shows.
pub(crate) fn rebuild(
    ts: &Searcher,
    fs: &Fields,
    sessions: &BTreeSet<String>,
    skip: &dyn Fn(u64) -> bool,
    mut parts: HashMap<String, Vec<Part>>,
) -> Result<Vec<(String, Option<TantivyDocument>)>> {
    let mut rows: Vec<(&String, Row)> = sessions.iter().map(|s| (s, Row::default())).collect();
    for seg in ts.segment_readers() {
        let inv = seg.inverted_index(fs.tr_session)?;
        let mut cols: Option<SummaryColumns> = None; // opened once per segment, only if it has one of the sessions
        let mut found: Vec<(usize, Ends)> = Vec::new(); // the place in `rows`, and what the segment has of it
        for (at, (s, row)) in rows.iter_mut().enumerate() {
            // sorted: the term dictionary is read front to back
            let Some(info) = inv.terms().get(s.as_bytes())? else { continue };
            let postings = inv.read_postings_from_terminfo(&info, IndexRecordOption::Basic)?;
            let c = match &cols {
                Some(c) => c,
                None => cols.insert(SummaryColumns::open(seg)?),
            };
            found.push((at, c.add(seg, postings, skip, row)));
        }
        if let Some(c) = &cols {
            c.name(&found, &mut rows)?;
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
    /// First trace, last trace.
    ends: Vec<Option<StrColumn>>,
}

impl RowColumns {
    fn open(seg: &SegmentReader) -> Result<RowColumns> {
        let ff = seg.fast_fields();
        let counts = [f::SS_TRACE_COUNT, f::SS_SPAN_COUNT, f::SS_ERROR_COUNT, f::SS_INPUT_TOKENS, f::SS_OUTPUT_TOKENS, f::SS_COST_NANOS].into_iter().chain(f::SS_MORE);
        Ok(RowColumns {
            user: ff.str(f::SS_USER)?,
            started_at: ff.i64(f::SS_STARTED_AT)?,
            ended_at: ff.i64(f::SS_ENDED_AT)?,
            counts: counts.map(|n| ff.u64(n)).collect::<tantivy::Result<_>>()?,
            ends: [f::SS_FIRST_TRACE, f::SS_LAST_TRACE].iter().map(|n| ff.str(n)).collect::<tantivy::Result<_>>()?,
        })
    }
}

impl Store {
    /// One page of sessions, newest first by default, with their sums and previews. Reads one session row per
    /// matching session, and for the previews the summaries of the first and the last trace of the returned ones.
    pub fn find_sessions(&self, q: &SessionQuery) -> Result<SessionList> {
        self.still_live()?;
        let fs = &self.fields;
        let after = q.cursor.as_deref().map(|c| Pos::decode(c, LIST_SESSIONS, q.sort)).transpose()?;
        let _after = After(self.terms());
        let (spans, ts, packs) = self.all(); // rows and previews at one commit
        let mut must = vec![self.of_type(DOC_SESSION)];
        must.extend(q.filter.user_id.as_deref().map(|u| term(fs.ss_user, u)));
        must.extend(time_range(fs.ss_started_at, q.filter.from, q.filter.to));
        let (count, top, next_cursor) =
            self.count_and_page(&ts, &BooleanQuery::intersection(must), f::SS_STARTED_AT, f::SS_ID, LIST_SESSIONS, q.sort, q.limit, after, &crate::packs::Set::none())?;
        let sessions = self.session_refs(&spans, &packs, &ts, top.into_iter().map(|h| (h.id, h.addr)).collect())?;
        Ok(SessionList { count, sessions, next_cursor })
    }

    /// One session and its traces (oldest first: start, then trace id), all at one commit. None: no trace has this
    /// session id.
    pub fn get_session(&self, session_id: &str) -> Result<Option<SessionTraces>> {
        self.still_live()?;
        let fs = &self.fields;
        let terms = self.terms();
        let _after = After(terms.clone());
        let (spans, ts, packs) = self.all();
        let q = BooleanQuery::intersection(vec![self.of_type(DOC_SESSION), term(fs.ss_id, session_id)]);
        let Some(addr) = ts.search(&q, &DocSetCollector)?.into_iter().min() else { return Ok(None) };
        let session = self.session_refs(&spans, &packs, &ts, vec![(session_id.to_string(), addr)])?.pop().expect("one row asked for");
        let (_, hits, _) = self.count_and_page(&ts, &*term(fs.tr_session, session_id), f::TR_STARTED_AT, f::TRACE_ID, LIST_TRACES, Sort::Oldest, usize::MAX, None, &crate::packs::Set::none())?;
        let mut cols: HashMap<SegmentOrdinal, TraceColumns> = HashMap::new();
        let traces = hits
            .into_iter()
            .map(|h| {
                let c = match cols.entry(h.addr.segment_ord) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => e.insert(TraceColumns::open(ts.segment_reader(h.addr.segment_ord), terms.as_ref())?),
                };
                c.trace_ref(h.id, h.time, h.addr.doc_id)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Some(SessionTraces { session, traces }))
    }

    /// Session rows (id, address in `ts`) -> `SessionRef`s with previews from `spans`, in the same order.
    fn session_refs(&self, spans: &Searcher, packs: &std::sync::Arc<crate::packs::Set>, ts: &Searcher, rows: Vec<(String, DocAddress)>) -> Result<Vec<SessionRef>> {
        let mut cols: HashMap<SegmentOrdinal, RowColumns> = HashMap::new();
        let mut out = Vec::with_capacity(rows.len());
        for (session_id, addr) in rows {
            let c = match cols.entry(addr.segment_ord) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => e.insert(RowColumns::open(ts.segment_reader(addr.segment_ord))?),
            };
            let d = addr.doc_id;
            let n = |i: usize| c.counts[i].first(d).unwrap_or(0);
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
                cache_read_tokens: n(6),
                cache_write_tokens: n(7),
                reasoning_tokens: n(8),
                input_cost_nanos: n(9),
                output_cost_nanos: n(10),
                first_trace_id: text(c.ends[0].as_ref(), d)?.unwrap_or_default(),
                last_trace_id: text(c.ends[1].as_ref(), d)?.unwrap_or_default(),
                first_input: String::new(),
                last_output: String::new(),
            });
        }
        // The summaries of the first and the last trace of each row hold the texts. Never absent: rows and summaries
        // are of one commit.
        let ids: Vec<&str> = out.iter().flat_map(|r| [r.first_trace_id.as_str(), r.last_trace_id.as_str()]).collect();
        let addrs = self.summary_addrs(ts, &ids)?;
        let rows: Vec<(&str, DocAddress)> = addrs.iter().map(|(id, addr)| (id.as_str(), *addr)).collect();
        let texts: HashMap<&str, (String, String)> = rows.iter().map(|r| r.0).zip(self.trace_texts(spans, packs, ts, &rows, SESSION_PREVIEW_CHARS)?).collect();
        for r in &mut out {
            r.first_input = texts.get(r.first_trace_id.as_str()).map_or_else(String::new, |t| t.0.clone());
            r.last_output = texts.get(r.last_trace_id.as_str()).map_or_else(String::new, |t| t.1.clone());
        }
        Ok(out)
    }
}
