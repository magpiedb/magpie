//! The lists as they were before ANU-132: `find_traces`, `search_query`, `count_and_page`, `top_by_time`, `TopByTime`
//! and `TraceColumns` of commit 32da972b, word for word (the names of the four methods of `Store` have `old_` before
//! them; a comment says where a line is not the old one). Only for the tests of `list_tests.rs`: the reference that the
//! new lists must equal in every answer, count, order and cursor. Never in a release. Never change it with the code:
//! when the RULE of a list changes (a decision in docs/PLAN.md), change it here by hand too.

use super::*;

/// The summary columns of one segment.
pub(crate) struct TraceColumns {
    root_span_id: Option<StrColumn>,
    name: Option<StrColumn>,
    user: Option<StrColumn>,
    session: Option<StrColumn>,
    ended_at: Column<i64>,
    span_count: Column<u64>,
    error_count: Column<u64>,
    input_tokens: Column<u64>,
    output_tokens: Column<u64>,
    cost_nanos: Column<u64>,
    /// Cache read, cache write and reasoning tokens, input cost, output cost.
    more: Vec<Column<u64>>,
    first_token_ms: Column<u64>,
}

impl TraceColumns {
    pub(crate) fn open(seg: &SegmentReader) -> Result<TraceColumns> {
        let ff = seg.fast_fields();
        Ok(TraceColumns {
            root_span_id: ff.str(f::TR_ROOT_SPAN_ID)?,
            name: ff.str(f::TR_NAME)?,
            user: ff.str(f::TR_USER)?,
            session: ff.str(f::TR_SESSION)?,
            ended_at: ff.i64(f::TR_ENDED_AT)?,
            span_count: ff.u64(f::TR_SPAN_COUNT)?,
            error_count: ff.u64(f::TR_ERROR_COUNT)?,
            input_tokens: ff.u64(f::TR_INPUT_TOKENS)?,
            output_tokens: ff.u64(f::TR_OUTPUT_TOKENS)?,
            cost_nanos: ff.u64(f::TR_COST_NANOS)?,
            more: [f::TR_CACHE_READ_TOKENS, f::TR_CACHE_WRITE_TOKENS, f::TR_REASONING_TOKENS, f::TR_INPUT_COST_NANOS, f::TR_OUTPUT_COST_NANOS]
                .iter()
                .map(|name| ff.u64(name))
                .collect::<tantivy::Result<_>>()?,
            first_token_ms: ff.u64(f::TR_FIRST_TOKEN_MS)?,
        })
    }

    pub(crate) fn trace_ref(&self, trace_id: String, started_at: i64, doc: DocId) -> Result<TraceRef> {
        let text = |col: &Option<StrColumn>| -> Result<Option<String>> {
            let Some(col) = col else { return Ok(None) };
            let Some(ord) = col.term_ords(doc).next() else { return Ok(None) };
            let mut out = String::new();
            col.ord_to_str(ord, &mut out)?;
            Ok(Some(out))
        };
        Ok(TraceRef {
            trace_id,
            root_span_id: text(&self.root_span_id)?.unwrap_or_default(),
            started_at,
            ended_at: self.ended_at.first(doc),
            name: text(&self.name)?,
            user_id: text(&self.user)?,
            session_id: text(&self.session)?,
            span_count: self.span_count.first(doc).unwrap_or(0),
            error_count: self.error_count.first(doc).unwrap_or(0),
            input_tokens: self.input_tokens.first(doc).unwrap_or(0),
            output_tokens: self.output_tokens.first(doc).unwrap_or(0),
            cost_nanos: self.cost_nanos.first(doc).unwrap_or(0),
            cache_read_tokens: self.more[0].first(doc).unwrap_or(0),
            cache_write_tokens: self.more[1].first(doc).unwrap_or(0),
            reasoning_tokens: self.more[2].first(doc).unwrap_or(0),
            input_cost_nanos: self.more[3].first(doc).unwrap_or(0),
            output_cost_nanos: self.more[4].first(doc).unwrap_or(0),
            time_to_first_token_ms: self.first_token_ms.first(doc),
            input_preview: None,
            output_preview: None,
            step_spans: None,
            step_branch: None,
        })
    }
}

impl Store {
    pub(crate) fn old_search_query(&self, q: &SearchQuery) -> Result<SpanList> {
        q.filter.check_depth()?;
        let after = q.cursor.as_deref().map(|c| Pos::decode(c, LIST_SPANS, q.sort)).transpose()?;
        let s = self.searcher();
        let query = self.build_live(&q.filter)?; // the reference: a store with no pack
        let c = TopByTime::new(&s, f::STARTED_AT, f::SPAN_ID, Some(f::TRACE_ID), q.sort, q.limit, after);
        let hits = c.finish(&s, &self.fields, &self.owner_counts, self.old_top_by_time(&s, &*query, &c, false)?.1)?;
        let (hits, next_cursor) = c.page(hits, LIST_SPANS, q.limit);
        // The stored spans of the page are read in the order of the doc store, not of the page: the rows of one
        // block one after the other, so each block is unpacked once. (A reader keeps few big blocks,
        // `UNPACKED_BYTES`: in page order, rows that take turns between blocks would unpack them again and again.)
        let mut by_addr: Vec<(DocAddress, usize)> = hits.iter().enumerate().map(|(i, h)| (h.addr, i)).collect();
        by_addr.sort_unstable();
        let mut spans: Vec<SpanRef> =
            hits.into_iter().map(|h| SpanRef { trace_id: h.id2, span_id: h.id, started_at: h.time, input_preview: None, output_preview: None }).collect();
        if let Some(n) = q.preview_chars {
            // Up to 200 characters: one stored document for each row, as before (a text with a pointer inside them
            // has its stored preview, 5.3). More: the owners of the pieces that hold them (owners.rs).
            let mut texts = Texts::new(self.fields, Owners::Commit(&s), CALL_CACHE, self.owner_counts.clone(), crate::packs::Set::none());
            for (addr, i) in by_addr {
                // (Not the old line: `start` takes the parts of the document. The document is read as before.)
                let d: TantivyDocument = s.doc(addr)?;
                let d = Parts::of(&self.fields, &d)?;
                testing::preview_read(0, 1);
                testing::doc_read(addr.segment_ord, addr.doc_id);
                let seg = s.segment_reader(addr.segment_ord);
                spans[i].input_preview = Some(texts.start(seg, addr.doc_id, &d, 0, n)?);
                spans[i].output_preview = Some(texts.start(seg, addr.doc_id, &d, 1, n)?);
            }
        }
        Ok(SpanList { spans, next_cursor })
    }

    pub(crate) fn old_find_traces(&self, tq: &TraceQuery) -> Result<TraceList> {
        // The depth rule: the filter, and the span conditions of the query itself (each is one level).
        let branch_steps = tq.any_of.iter().flatten().flatten();
        let conds = tq.root.iter().chain(&tq.any_span).chain(crate::steps::filters(&tq.steps)).chain(branch_steps.map(|s| &s.span));
        check_levels([(Levels::Trace(&tq.filter), 0)].into_iter().chain(conds.map(|c| (Levels::Span(c), 1))), "")?;
        if tq.any_of.is_some() && !tq.steps.is_empty() {
            return Err(crate::Error::InvalidQuery("steps: give `steps` or `anyOf`, not both".into()));
        }
        let steps = (!tq.steps.is_empty()).then(|| crate::steps::Pattern::new(&tq.steps)).transpose()?;
        let branches = tq.any_of.as_deref().map(crate::steps::branches).transpose()?;
        // One call: every span join it builds shares one search budget, direct budget and fuel (gate 4b, D191).
        let (_scope, _) = crate::fast::ask_scope(&self.scan.reader);
        let after = tq.cursor.as_deref().map(|c| Pos::decode(c, LIST_TRACES, tq.sort)).transpose()?;
        let none = || TraceList { count: 0, traces: vec![], next_cursor: None };
        // Summaries and scores are in the traces index, spans in the span index; both at one commit.
        let (spans, s) = self.both();
        let at = &crate::packs::At::alone(&spans); // the reference: a store with no pack
        // Build every query before running any: an invalid filter is an error even when another matches nothing.
        let mut all = Vec::new();
        self.plan_filter(at, &tq.filter, &mut all)?;
        if let Some(root) = &tq.root {
            self.plan_root(at, root, &mut all)?;
        }
        self.plan_spans(at, &tq.any_span, &mut all)?;
        self.plan_scores(&tq.any_score, &mut all);
        if let Some(p) = &steps {
            self.plan_steps(at, p, &mut all)?;
        }
        if let Some(ps) = &branches {
            self.plan_branches(at, ps, &mut all)?;
        }
        let Some(mut q) = self.resolve(&spans, &s, Plan::All(all))? else { return Ok(none()) };
        // Steps: the traces that are left are checked one by one (steps.rs).
        let found = match (&steps, &branches) {
            (Some(p), _) => Some(self.check_steps(at, &spans, &s, &*q, p)?),
            (None, Some(ps)) => Some(self.check_branches(at, &spans, &s, &*q, ps)?),
            (None, None) => None,
        };
        if let Some(found) = &found {
            if found.is_empty() {
                return Ok(none());
            }
            q = Box::new(BooleanQuery::intersection(vec![q, found.query()]));
        }
        let (count, top, next_cursor) = self.old_count_and_page(&s, &*q, f::TR_STARTED_AT, f::TRACE_ID, LIST_TRACES, tq.sort, tq.limit, after)?;
        let mut cols: HashMap<SegmentOrdinal, TraceColumns> = HashMap::new(); // opened once per segment
        let addrs: Vec<DocAddress> = top.iter().map(|h| h.addr).collect();
        let mut traces = top
            .into_iter()
            .map(|h| {
                let c = match cols.entry(h.addr.segment_ord) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => e.insert(TraceColumns::open(s.segment_reader(h.addr.segment_ord))?),
                };
                c.trace_ref(h.id, h.time, h.addr.doc_id)
            })
            .collect::<Result<Vec<_>>>()?;
        if let Some(n) = tq.preview_chars {
            let rows: Vec<(&str, DocAddress)> = traces.iter().map(|t| t.trace_id.as_str()).zip(addrs.iter().copied()).collect();
            let texts = self.trace_texts(&spans, &crate::packs::Set::none(), &s, &rows, n)?;
            for (t, (input, output)) in traces.iter_mut().zip(texts) {
                (t.input_preview, t.output_preview) = (Some(input), Some(output));
            }
        }
        if let Some(found) = &found {
            found.attach(&s, &addrs, &mut traces)?;
        }
        Ok(TraceList { count, traces, next_cursor })
    }

    /// Count of all matches and one page of them by (time, id ascending), in one pass over the matches: the rows
    /// right after `after` (the decoded cursor; None: the first page) and the cursor of the next page of `list`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn old_count_and_page(
        &self,
        s: &Searcher,
        q: &dyn Query,
        time_field: &'static str,
        id_field: &'static str,
        list: &'static str,
        sort: Sort,
        limit: usize,
        after: Option<Pos>,
    ) -> Result<(u64, Vec<Hit>, Option<String>)> {
        let c = TopByTime::new(s, time_field, id_field, None, sort, limit, after);
        let (count, top) = self.old_top_by_time(s, q, &c, true)?;
        let (top, next) = c.page(c.finish(s, &self.fields, &self.owner_counts, top)?, list, limit);
        Ok((count, top, next))
    }

    /// The candidates of a list sorted by time, and the count of all matches when `count` is set.
    ///
    /// The segments are visited from the one that can hold the best time for this sort (newest first: the segment
    /// with the newest document). The visit stops when `c.limit` candidates are kept and the worst of them is
    /// better than every time a segment left can hold; a segment's time range is in the header of its time column.
    /// With segments in time order (merge.rs) a list of the newest rows reads the newest segments only, however
    /// big the store is. A segment that lies wholly before the cursor is not visited either. For the count, the
    /// matches of the segments that were not visited are counted without their columns.
    ///
    /// Rounds: first the best segment with every segment that overlaps it in time (none of them can rule out
    /// another), then twice as many each time. When all segments overlap (data written in no time order), the
    /// first round is all of them, on all threads, as a plain search does.
    fn old_top_by_time(&self, s: &Searcher, q: &dyn Query, c: &TopByTime, count: bool) -> Result<(u64, Vec<Cand>)> {
        let weight = q.weight(EnableScoring::disabled_from_searcher(s))?;
        // (best rank, worst rank, segment): the ranks that a document of the segment can have (bigger is better).
        // A segment with no value in the time column has no document of this list (every span, summary and
        // session row has its time): it is only counted. In the traces index that is a commit of late scores.
        let mut order: Vec<(i64, i64, SegmentOrdinal)> = Vec::with_capacity(s.segment_readers().len());
        let mut no_rows: Vec<(i64, i64, SegmentOrdinal)> = vec![];
        for (ord, seg) in s.segment_readers().iter().enumerate() {
            let col = seg.fast_fields().i64(c.time_field)?;
            if col.values.num_vals() == 0 {
                no_rows.push((0, 0, ord as SegmentOrdinal));
            } else {
                let (lo, hi) = (col.min_value(), col.max_value());
                order.push(if c.newest { (hi, lo, ord as SegmentOrdinal) } else { (!lo, !hi, ord as SegmentOrdinal) });
            }
        }
        order.sort_unstable_by_key(|x| Reverse((x.0, x.2)));
        let cursor = c.after.as_ref().map(|p| if c.newest { p.time } else { !p.time });
        let parallel = spread(s); // was written out here: 2 segments or more and 50,000 documents
        let each = |part: &[(i64, i64, SegmentOrdinal)], f: &(dyn Fn(&(i64, i64, SegmentOrdinal)) -> tantivy::Result<(u64, Vec<Cand>)> + Sync)| {
            if parallel && part.len() > 1 {
                self.executor.map(f, part.iter())
            } else {
                part.iter().map(f).collect()
            }
        };
        let visit = |&(_, worst, ord): &(i64, i64, SegmentOrdinal)| -> tantivy::Result<(u64, Vec<Cand>)> {
            let seg = s.segment_reader(ord);
            if cursor.is_some_and(|at| worst > at) {
                // every document of it is before the cursor
                return Ok((if count { weight.count(seg)? as u64 } else { 0 }, vec![]));
            }
            if count {
                let (n, cands) = (Count, c.clone()).collect_segment(weight.as_ref(), ord, seg)?;
                Ok((n as u64, cands))
            } else {
                Ok((0, c.collect_segment(weight.as_ref(), ord, seg)?))
            }
        };
        let (mut n, mut cands, mut kept): (u64, Vec<Cand>, Vec<i64>) = (0, vec![], vec![]);
        let (mut i, mut step) = (0, order.iter().take_while(|x| x.0 >= order[0].1).count().max(1));
        while c.limit > 0 && i < order.len() {
            // Strictly better: documents with the time of the worst one kept are ordered by their ids.
            if kept.len() >= c.limit && order[i].0 < kept[c.limit - 1] {
                break;
            }
            let part = &order[i..(i + step).min(order.len())];
            for (k, v) in each(part, &visit)? {
                n += k;
                kept.extend(v.iter().map(|x| x.0));
                cands.extend(v);
            }
            kept.sort_unstable_by(|a, b| b.cmp(a));
            kept.truncate(c.limit);
            (i, step) = (i + part.len(), step * 2);
        }
        if count {
            let only_count = |&(_, _, ord): &(i64, i64, SegmentOrdinal)| -> tantivy::Result<(u64, Vec<Cand>)> { Ok((weight.count(s.segment_reader(ord))? as u64, vec![])) };
            n += each(&order[i..], &only_count)?.iter().map(|x| x.0).sum::<u64>();
            n += each(&no_rows, &only_count)?.iter().map(|x| x.0).sum::<u64>();
        }
        Ok((n, cands))
    }
}

/// The best `limit` documents by time, ties by id ascending, then by id2 ascending; with `after`, only the
/// documents at or after that position.
///
/// Inside a segment, ids are compared by their ordinal in the id column (ordinals are in id order), so no id
/// string is read while collecting. Strings are read at the end, only for the documents that are returned and
/// for ties at the cut. Reading an id string costs a dictionary lookup; doing it per segment made a query cost
/// 0.2 ms for every segment in the store. The cursor is found in each segment's id dictionaries once.
#[derive(Clone)]
struct TopByTime {
    time_field: &'static str,
    id_field: &'static str,
    id2_field: Option<&'static str>,
    newest: bool,
    /// Rows to collect: the page, the rows with the cursor's key that were returned already, and one more (is
    /// there a next page?). At most the number of documents. 0: collect nothing.
    limit: usize,
    after: Option<Arc<Pos>>,
}

/// (rank key, !id ordinal, !id2 ordinal, doc): bigger is better. The rank key is the time, or !time for oldest-first.
type Cand = (i64, u64, u64, DocAddress);

/// A cursor in one segment: its rank key and where its ids sort among the segment's ids.
struct SegPos {
    rank: i64,
    id: (u64, bool),
    id2: (u64, bool),
}

/// Where `id` sorts among the terms of a column: (the ordinal of the first term >= id, whether that term is id).
fn position(col: &StrColumn, id: &str) -> std::io::Result<(u64, bool)> {
    Ok(match col.dictionary().term_ord_or_next(id)? {
        TermOrdHit::Exact(o) => (o, true),
        TermOrdHit::Next(o) => (o, false),
    })
}

/// A document's id ordinal against a cursor's id `(first ord >= id, exact)`.
fn cmp_pos(ord: u64, (lo, exact): (u64, bool)) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    if ord < lo {
        Less
    } else if ord == lo && exact {
        Equal
    } else {
        Greater
    }
}

impl SegPos {
    /// The document is at the cursor's key or after it in the order.
    fn keeps(&self, rank: i64, o1: u64, o2: u64) -> bool {
        use std::cmp::Ordering::*;
        match rank.cmp(&self.rank) {
            Greater => false,
            Less => true,
            Equal => match cmp_pos(o1, self.id) {
                Less => false,
                Greater => true,
                Equal => cmp_pos(o2, self.id2) != Less,
            },
        }
    }
}

struct TopByTimeSeg {
    seg: SegmentOrdinal,
    time: Column<i64>,
    ids: Column<u64>,
    ids2: Option<Column<u64>>,
    newest: bool,
    limit: usize,
    after: Option<SegPos>,
    heap: BinaryHeap<Reverse<(i64, u64, u64, DocId)>>,
    /// Documents with the same (rank, id, id2) as the worst one in the full heap: copies of one span (`write`
    /// twice). They stay candidates, all of them, so that `finish` orders the copies of a key by the copy order and
    /// never by their places in the index (D143). Empty in a store with no copies.
    ties: Vec<(i64, u64, u64, DocId)>,
}

impl Collector for TopByTime {
    type Fruit = Vec<Cand>;
    type Child = TopByTimeSeg;
    fn for_segment(&self, seg_ord: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<TopByTimeSeg> {
        let ff = seg.fast_fields();
        let col = |name: &str| ff.str(name).map(|c| c.unwrap_or_else(|| panic!("{name} has no fast column")));
        let ids = col(self.id_field)?;
        let ids2 = self.id2_field.map(col).transpose()?;
        let after = match &self.after {
            None => None,
            Some(p) => Some(SegPos {
                rank: if self.newest { p.time } else { !p.time },
                id: position(&ids, &p.id)?,
                id2: ids2.as_ref().map_or(Ok((0, true)), |c| position(c, &p.id2))?,
            }),
        };
        Ok(TopByTimeSeg {
            seg: seg_ord,
            time: ff.i64(self.time_field)?,
            ids: ids.ords().clone(),
            ids2: ids2.map(|c| c.ords().clone()),
            newest: self.newest,
            limit: self.limit,
            after,
            heap: BinaryHeap::new(),
            ties: Vec::new(),
        })
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<Vec<Cand>>) -> tantivy::Result<Vec<Cand>> {
        Ok(fruits.into_iter().flatten().collect())
    }
}

impl SegmentCollector for TopByTimeSeg {
    type Fruit = Vec<Cand>;
    fn collect(&mut self, doc: DocId, _: Relevance) {
        let t = self.time.first(doc).unwrap_or(0);
        let rank = if self.newest { t } else { !t };
        // Most documents lose on the time alone: once the heap is full, a time worse than its worst is out, and so
        // is a time before the cursor. Their id ordinals are not read. (Reading them for every match cost 20% of
        // the newest-spans list and 23% of the newest-traces list at 10 M spans, F27.)
        let full = self.heap.len() >= self.limit;
        if full && self.heap.peek().is_some_and(|worst| rank < worst.0 .0) || self.after.as_ref().is_some_and(|p| rank > p.rank) {
            return;
        }
        let o1 = self.ids.first(doc).unwrap_or(0);
        let o2 = self.ids2.as_ref().map_or(0, |c| c.first(doc).unwrap_or(0));
        if self.after.as_ref().is_some_and(|p| !p.keeps(rank, o1, o2)) {
            return;
        }
        let key = (rank, !o1, !o2, doc);
        if !full {
            self.heap.push(Reverse(key));
            return;
        }
        let worst = self.heap.peek().unwrap().0;
        match (key.0, key.1, key.2).cmp(&(worst.0, worst.1, worst.2)) {
            std::cmp::Ordering::Less => {}
            std::cmp::Ordering::Equal => self.ties.push(key), // a copy of the worst row
            std::cmp::Ordering::Greater => {
                let Reverse(out) = self.heap.pop().unwrap();
                self.heap.push(Reverse(key));
                let now = self.heap.peek().unwrap().0;
                if (out.0, out.1, out.2) == (now.0, now.1, now.2) {
                    self.ties.push(out); // still a copy of the worst row
                }
            }
        }
    }
    fn harvest(self) -> Vec<Cand> {
        // The copies of the worst row kept; the ties of a worse row are out.
        let worst = self.heap.peek().map(|Reverse(w)| (w.0, w.1, w.2));
        let ties = self.ties.into_iter().filter(|t| Some((t.0, t.1, t.2)) == worst);
        self.heap.into_iter().map(|Reverse(k)| k).chain(ties).map(|(k, o1, o2, doc)| (k, o1, o2, DocAddress::new(self.seg, doc))).collect()
    }
}

impl TopByTime {
    fn new(
        s: &Searcher,
        time_field: &'static str,
        id_field: &'static str,
        id2_field: Option<&'static str>,
        sort: Sort,
        page: usize,
        after: Option<Pos>,
    ) -> TopByTime {
        let skip = after.as_ref().map_or(0, |p| usize::try_from(p.n).unwrap_or(usize::MAX));
        let limit = if page == 0 { 0 } else { page.saturating_add(skip).saturating_add(1).min(s.num_docs() as usize) };
        TopByTime { time_field, id_field, id2_field, newest: sort == Sort::Newest, limit, after: after.map(Arc::new) }
    }

    /// Candidates of all segments -> the best `limit` hits, in order. Rows with one key are copies of one span
    /// (`write` twice): of a list of spans, they come by the copy order of their stored values (export.rs
    /// `order_copies`, D143), so that the `n` of a cursor skips the same copies on every page of one commit, also
    /// when a merge moved the documents between two pages. A key with one row does no such work.
    fn finish(&self, s: &Searcher, fs: &Fields, counts: &Counts, mut cands: Vec<Cand>) -> Result<Vec<Hit>> {
        // Everything strictly better than the time at the cut is in. Ties at the cut are decided by the ids.
        cands.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        if cands.len() > self.limit {
            let cut = cands[self.limit - 1].0;
            cands.retain(|c| c.0 >= cut);
        }
        let mut cols: HashMap<SegmentOrdinal, (StrColumn, Option<StrColumn>)> = HashMap::new();
        let mut hits = cands
            .into_iter()
            .map(|(k, inv1, inv2, addr)| {
                let (c1, c2) = match cols.entry(addr.segment_ord) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        let ff = s.segment_reader(addr.segment_ord).fast_fields();
                        let c1 = ff.str(self.id_field)?.expect("id column was open while collecting");
                        let c2 = self.id2_field.map(|f| ff.str(f)).transpose()?.flatten();
                        e.insert((c1, c2))
                    }
                };
                let (mut id, mut id2) = (String::new(), String::new());
                c1.ord_to_str(!inv1, &mut id)?;
                if let Some(c2) = c2 {
                    c2.ord_to_str(!inv2, &mut id2)?;
                }
                Ok(Hit { time: if self.newest { k } else { !k }, id, id2, addr })
            })
            .collect::<Result<Vec<Hit>>>()?;
        let newest = self.newest;
        // Copies are seen by the sort itself: a list with no copies does no other compare.
        let copies = std::cell::Cell::new(false);
        hits.sort_unstable_by(|a, b| {
            (if newest { b.time.cmp(&a.time) } else { a.time.cmp(&b.time) }).then_with(|| (&a.id, &a.id2).cmp(&(&b.id, &b.id2))).then_with(|| {
                copies.set(true);
                std::cmp::Ordering::Equal
            })
        });
        if copies.get() {
            for run in hits.chunk_by_mut(|a, b| (a.time, &a.id, &a.id2) == (b.time, &b.id, &b.id2)).filter(|r| r.len() > 1) {
                if self.time_field == f::STARTED_AT {
                    // The copy order sees the whole texts of the copies (owners.rs).
                    let mut texts = Texts::new(*fs, Owners::Commit(s), CALL_CACHE, counts.clone(), crate::packs::Set::none());
                    // (Not the old line: `order_copies` takes spans. The documents are read and put together as before.)
                    let exact = run
                        .iter()
                        .map(|h| {
                            let d = texts.whole(s.segment_reader(h.addr.segment_ord), h.addr.doc_id, s.doc::<TantivyDocument>(h.addr)?)?;
                            Parts::of(fs, &d)?.exact_span([None, None])
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let was: Vec<Hit> = run.to_vec();
                    for (slot, i) in run.iter_mut().zip(order_copies(&exact)?) {
                        *slot = was[i].clone();
                    }
                } else {
                    // A summary or a session row has one document per key; never two at one commit.
                    run.sort_unstable_by_key(|h| h.addr);
                }
            }
        }
        hits.truncate(self.limit);
        Ok(hits)
    }

    /// The sorted hits from the cursor on -> the rows of the page (at most `page`) and the cursor of the next.
    fn page(&self, mut hits: Vec<Hit>, list: &str, page: usize) -> (Vec<Hit>, Option<String>) {
        if let Some(p) = &self.after {
            // the rows with the cursor's key that the pages before returned
            let skip = hits.iter().take(usize::try_from(p.n).unwrap_or(usize::MAX)).take_while(|h| p.is(h)).count();
            hits.drain(..skip);
        }
        let more = hits.len() > page;
        hits.truncate(page);
        let next = match hits.last() {
            Some(last) if more => {
                let same = hits.iter().rev().take_while(|h| (h.time, &h.id, &h.id2) == (last.time, &last.id, &last.id2)).count();
                let before = match &self.after {
                    Some(p) if same == hits.len() && p.is(last) => p.n, // the whole page is more copies of the cursor's row
                    _ => 0,
                };
                let sort = if self.newest { Sort::Newest } else { Sort::Oldest };
                let p = Pos { list: list.into(), sort, time: last.time, id: last.id.clone(), id2: last.id2.clone(), n: before + same as u64 };
                Some(p.encode())
            }
            _ => None,
        };
        (hits, next)
    }
}
