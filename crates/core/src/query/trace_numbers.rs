//! The numbers of many matching traces with no string of a row (`internals::TraceReader`): for a sum over up to 100,000
//! traces, as `POST /v1/traces/stats` of `magpie-server` makes. `find_traces` gives the same traces, but it reads five
//! strings a row, each from a dictionary: over 80% of the time of that route (F194).

use super::*;

/// The numbers of one trace: the fields of `TraceRef` with the same names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraceNumbers {
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub error_count: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_nanos: u64,
}

/// The number columns of one segment.
struct Columns {
    ended_at: Column<i64>,
    /// Error count, input tokens, output tokens, cost.
    more: [Column<u64>; 4],
}

impl Columns {
    fn open(seg: &SegmentReader) -> Result<Columns> {
        let ff = seg.fast_fields();
        testing::list_work(OPENED, 5);
        let n = |name: &str| ff.u64(name);
        Ok(Columns { ended_at: ff.i64(f::TR_ENDED_AT)?, more: [n(f::TR_ERROR_COUNT)?, n(f::TR_INPUT_TOKENS)?, n(f::TR_OUTPUT_TOKENS)?, n(f::TR_COST_NANOS)?] })
    }
}

/// Reads the numbers of the traces of several queries at ONE commit, the one of `new`: a write or a merge between two
/// calls changes nothing. Each column of a segment is opened once.
pub struct TraceReader<'a> {
    store: &'a Store,
    spans: Searcher,
    /// The span index with the packs of its commit: what a filter is built for.
    at: crate::packs::At,
    s: Searcher,
    /// The time and the ids of each segment (`TopByTime::open`).
    lists: Arc<Vec<ListColumns>>,
    columns: HashMap<SegmentOrdinal, Columns>,
}

impl<'a> TraceReader<'a> {
    pub fn new(store: &'a Store) -> Result<TraceReader<'a>> {
        store.still_live()?;
        let (spans, s, packs) = store.all();
        let at = crate::packs::At::new(&spans, &packs);
        let lists = Arc::new(s.segment_readers().iter().map(|_| ListColumns::default()).collect());
        Ok(TraceReader { store, spans, at, s, lists, columns: HashMap::new() })
    }

    /// The start of the oldest and of the newest trace of the store. None: the store has no trace.
    pub fn ends(&self) -> Result<Option<(i64, i64)>> {
        let all = self.store.of_type(DOC_TRACE);
        let end = |sort| -> Result<Option<i64>> {
            let (_, cands) = self.list(&*all, sort, 1, false)?;
            Ok(cands.iter().map(|c| c.0).max().map(|rank| if sort == Sort::Newest { rank } else { !rank }))
        };
        Ok(end(Sort::Oldest)?.zip(end(Sort::Newest)?))
    }

    /// Of the time windows of `width`, 2 * `width`, 4 * `width` ... ms that end just before `end`: the width of the first
    /// one that holds `n` traces or more that start at or after `from`, whatever they match. None: no window does.
    /// Reads the start times only, newest segments first, and stops when no segment left can change the answer. It
    /// keeps one number per window.
    pub fn window_of(&self, from: i64, end: i64, width: i64, n: usize) -> Result<Option<i64>> {
        // held[k]: the traces of window k that are in no smaller one.
        let mut held = [0usize; 65];
        let wide = |k: usize| (width as i128) << k;
        let first = |held: &[usize; 65]| {
            let mut sum = 0;
            held.iter().position(|h| {
                sum += h;
                sum >= n
            })
        };
        let mut segs = Vec::with_capacity(self.lists.len());
        for (list, seg) in self.lists.iter().zip(self.s.segment_readers()) {
            let time = once(&list.time, || seg.fast_fields().i64(f::TR_STARTED_AT))?;
            if time.values.num_vals() > 0 {
                segs.push((time.max_value(), time, seg));
            }
        }
        segs.sort_unstable_by_key(|s| Reverse(s.0));
        for (max, time, seg) in segs {
            if max < from || first(&held).is_some_and(|k| (max as i128) < end as i128 - wide(k)) {
                break;
            }
            for at in seg.doc_ids_alive().filter_map(|doc| time.first(doc)).filter(|&at| at >= from && at < end) {
                // The whole widths between the trace and the end: 0 is window 0, 1 is window 1, 2 and 3 are window 2.
                let widths = end.wrapping_sub(at).wrapping_sub(1) as u64 / width as u64;
                held[(u64::BITS - widths.leading_zeros()) as usize] += 1;
            }
        }
        Ok(first(&held).map(|k| wide(k).min(i64::MAX as i128) as i64))
    }

    /// Adds the numbers of the newest `limit` traces that match to `out`, in no order, and says how many match in all.
    /// They are the traces that `find_traces` gives for this query and this limit, sorted `Newest`: at the cut, of the
    /// traces that start together, the ones with the smallest ids. Not used: the `limit`, `sort`, `cursor` and
    /// `preview_chars` of the query. A query that is wrong is an error, also with `limit` 0.
    ///
    /// Each call has a search budget and a fuel of its own (`ask_scope`), as each call of `find_traces` has.
    pub fn newest(&mut self, tq: &TraceQuery, limit: usize, out: &mut Vec<TraceNumbers>) -> Result<u64> {
        let (_scope, _) = crate::fast::ask_scope(&self.store.scan.reader);
        self.store.still_live()?;
        let tq = TraceQuery { cursor: None, ..tq.clone() };
        let Some((q, _, _)) = self.store.trace_match(&tq, &self.at, &self.spans, &self.s)? else { return Ok(0) };
        let (count, cands) = self.list(&*q, Sort::Newest, limit, true)?;
        let mut rows: Vec<(DocAddress, i64)> = self.cut(cands, limit)?.into_iter().map(|c| (c.3, c.0)).collect();
        // Segment by segment, in the order of the columns.
        rows.sort_unstable();
        out.reserve(rows.len());
        for part in rows.chunk_by(|a, b| a.0.segment_ord == b.0.segment_ord) {
            let ord = part[0].0.segment_ord;
            let c = match self.columns.entry(ord) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => e.insert(Columns::open(self.s.segment_reader(ord))?),
            };
            out.extend(part.iter().map(|&(DocAddress { doc_id, .. }, started_at)| {
                let [error_count, input_tokens, output_tokens, cost_nanos] = c.more.each_ref().map(|col| col.first(doc_id).unwrap_or(0));
                TraceNumbers { started_at, ended_at: c.ended_at.first(doc_id), error_count, input_tokens, output_tokens, cost_nanos }
            }));
        }
        Ok(count)
    }

    /// The count and the candidates of a list of traces: the collector and the order of segments of `find_traces`.
    fn list(&self, q: &dyn Query, sort: Sort, limit: usize, count: bool) -> Result<(u64, Vec<Cand>)> {
        let mut c = TopByTime::new(&self.s, f::TR_STARTED_AT, f::TRACE_ID, None, sort, limit, None, None);
        c.open = self.lists.clone();
        let found = self.store.top_by_time(&self.s, q, &c, count)?;
        c.work.tell();
        Ok(found)
    }

    /// The best `limit` candidates, in no order. The ordinal of an id gives the order in one segment; id strings are
    /// read only for the traces that start at the time of the cut, and only when those are in several segments.
    fn cut(&self, mut cands: Vec<Cand>, limit: usize) -> Result<Vec<Cand>> {
        if cands.len() <= limit || limit == 0 {
            cands.truncate(limit);
            return Ok(cands);
        }
        let at = cands.select_nth_unstable_by(limit - 1, |a, b| b.0.cmp(&a.0)).1 .0;
        let mut ties: Vec<Cand> = cands.iter().filter(|c| c.0 == at).copied().collect();
        cands.retain(|c| c.0 > at);
        let need = limit - cands.len();
        // `c.1` is the inverted ordinal: the ids go up in each segment. Then by place, as `TopByTime::finish`: a trace whose
        // id is too long for a term (over 65,530 bytes) can have two summaries.
        ties.sort_unstable_by_key(|c| (c.3.segment_ord, Reverse(c.1), c.3.doc_id));
        if ties.len() > need && ties[0].3.segment_ord != ties[ties.len() - 1].3.segment_ord {
            let mut best: Vec<(String, Cand)> = Vec::new();
            for part in ties.chunk_by(|a, b| a.3.segment_ord == b.3.segment_ord) {
                let part = &part[..part.len().min(need)];
                let ord = part[0].3.segment_ord;
                let (ids, _) = once(&self.lists[ord as usize].ids, || unreachable!("the collector opened the ids"))?;
                let ords: Vec<u64> = part.iter().map(|c| !c.1).collect();
                testing::list_work(COLUMN_STRINGS, ords.len() as u64);
                best.extend(ords_to_strings(ids, &ords).into_iter().zip(part.iter().copied()));
                // No more than `need` strings are kept, whatever the count of segments.
                if best.len() > need {
                    best.select_nth_unstable_by(need - 1, |a, b| (&a.0, a.1 .3).cmp(&(&b.0, b.1 .3)));
                    best.truncate(need);
                }
            }
            ties = best.into_iter().map(|b| b.1).collect();
        }
        cands.extend(ties.into_iter().take(need));
        Ok(cands)
    }
}
