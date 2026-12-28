//! Reads for very large traces and for export (ANU-57, ANU-59): the light list of the spans of one trace, one span
//! by its ids, and every span of a filter (or every score) as JSON lines.

use std::cmp::Reverse;
use std::borrow::Cow;
use std::collections::{BinaryHeap, HashMap, VecDeque};

use serde::{Deserialize, Serialize};
use tantivy::collector::DocSetCollector;
use tantivy::columnar::{Column, StrColumn};
use tantivy::query::{BooleanQuery, EnableScoring, Query, Weight};
use tantivy::schema::document::{DeserializeError, DocumentDeserialize, DocumentDeserializer};
use tantivy::schema::{Field, IndexRecordOption, OwnedValue, Value as _};
use tantivy::store::StoreReader;
use tantivy::tokenizer::MAX_TOKEN_LEN;
use tantivy::{DocAddress, DocId, DocSet, Searcher, SegmentOrdinal, SegmentReader, TantivyDocument, TERMINATED};

use crate::owners::{Texts, CALL_CACHE, EXPORT_CACHE};
use crate::packs::{Frames, Set, EXPORT_FRAMES};
use std::sync::Arc;
use crate::query::{default_limit, is_zero, limit_or_default, term, time_range, Hit, ListWork, Pos, Strings};
use crate::rollup::HOUR_MS;
use crate::store::testing;
use crate::span::{dollars, f, Fields, DOC_SCORE};
use crate::trace::{copy_cmp, SpanFact};
use crate::{Filter, Result, Score, Sort, Span, Store};

/// The `Pos::list` of the light list: its cursors are refused by the other lists.
const LIST_TRACE_SPANS: &str = "trace spans";

/// The arguments of `Store::trace_spans`: the JSON shape of the call. `{"traceId": "t1", "limit": 500, "cursor": c}`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TraceSpansQuery {
    pub trace_id: String,
    /// 0 = only the count. JSON: `DEFAULT_LIMIT` when left out or `null`.
    #[serde(default = "default_limit", deserialize_with = "limit_or_default")]
    pub limit: usize,
    /// The `next_cursor` of the page before. The rule while writes go on: `TraceQuery::cursor`.
    #[serde(default)]
    pub cursor: Option<String>,
}

/// One span of a trace without its text: what a trace view needs to draw the tree and the timeline.
///
/// The fields have the names and the values of the same fields of `Span`; `has_error` is `Span::has_error`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceSpan {
    pub span_id: String,
    pub parent_span_id: Option<String>,
    pub name: String,
    pub kind: String,
    pub model: Option<String>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    /// `status` is `Error` or `error` is set. (The status itself and the error message are in the full span.)
    pub has_error: bool,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost: Option<f64>,
    /// As in `Span`, and like there left out of the JSON when 0 or not set.
    #[serde(skip_serializing_if = "is_zero")]
    pub cache_read_tokens: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub cache_write_tokens: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub reasoning_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_to_first_token_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_cost: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_cost: Option<f64>,
}

/// One page of `Store::trace_spans`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceSpanList {
    /// All spans of the trace, not only the returned ones.
    pub count: u64,
    pub spans: Vec<TraceSpan>,
    /// Give it back as `cursor` for the next page. None: no span after this page (at the time of the query).
    pub next_cursor: Option<String>,
}

/// The arguments of `Store::get_span` in JSON: `{"traceId": "t1", "spanId": "s1"}`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpanKey {
    pub trace_id: String,
    pub span_id: String,
}

/// The arguments of `Store::export`: the JSON shape of the call. `{"filter": {"from": 0, "to": 1000}}`; `{}` is
/// every span.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct ExportQuery {
    #[serde(deserialize_with = "crate::null_default")]
    pub filter: Filter,
}

/// The arguments of `Store::export_scores`: the JSON shape of the call. `{}` is every score.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct ScoreExportQuery {
    /// at >= from (ms): the time of the score, not of its trace.
    pub from: Option<i64>,
    /// at < to (ms).
    pub to: Option<i64>,
}

/// The columns of the span index that the light list reads, for one segment.
struct SpanColumns {
    name: Option<StrColumn>,
    kind: Option<StrColumn>,
    model: Option<StrColumn>,
    ended_at: Column<i64>,
    is_root: Column<bool>,
    has_error: Column<bool>,
    input_tokens: Column<u64>,
    output_tokens: Column<u64>,
    cost_nanos: Column<u64>,
    /// Cache read, cache write and reasoning tokens, time to first token, input cost, output cost.
    more: Vec<Column<u64>>,
    /// For the parent id: the only field of a row that is not a column.
    store: StoreReader,
}

/// The parent id of a stored span, and nothing else of it. A stored span has its fields in the order in which
/// `Fields::to_doc` adds them, and the parent id comes before the texts: the read stops at the parent id, so the
/// text of the span is not copied out of its block. (For a 30 MB span, reading the whole document for this one id
/// took 94 MB at the peak; `magpie-stress bigtrace`, step `span-list`.)
struct ParentOf(Option<String>);

thread_local! {
    /// The field `ParentOf` looks for, set from the store right before its reads. Not one value for the process: an
    /// upgrade reads a store of an older format, where the field can have another number (ANU-118).
    static PARENT: std::cell::Cell<Option<Field>> = const { std::cell::Cell::new(None) };
}

impl DocumentDeserialize for ParentOf {
    fn deserialize<'de, D: DocumentDeserializer<'de>>(mut d: D) -> std::result::Result<ParentOf, DeserializeError> {
        let parent = PARENT.get();
        while let Some((field, value)) = d.next_field::<OwnedValue>()? {
            if Some(field) == parent {
                return Ok(ParentOf(match value {
                    OwnedValue::Str(id) => Some(id),
                    _ => None,
                }));
            }
        }
        Ok(ParentOf(None))
    }
}

impl SpanColumns {
    fn open(seg: &SegmentReader) -> Result<SpanColumns> {
        let ff = seg.fast_fields();
        Ok(SpanColumns {
            name: ff.str(f::NAME)?,
            kind: ff.str(f::KIND)?,
            model: ff.str(f::MODEL)?,
            ended_at: ff.i64(f::ENDED_AT)?,
            is_root: ff.bool(f::IS_ROOT)?,
            has_error: ff.bool(f::HAS_ERROR)?,
            input_tokens: ff.u64(f::INPUT_TOKENS)?,
            output_tokens: ff.u64(f::OUTPUT_TOKENS)?,
            cost_nanos: ff.u64(f::COST_NANOS)?,
            more: [f::CACHE_READ_TOKENS, f::CACHE_WRITE_TOKENS, f::REASONING_TOKENS, f::FIRST_TOKEN_MS, f::INPUT_COST_NANOS, f::OUTPUT_COST_NANOS]
                .iter()
                .map(|name| ff.u64(name))
                .collect::<tantivy::Result<_>>()?,
            // One block: the parents of a page are read in document order (`Store::trace_spans`).
            store: seg.get_store_reader(1)?,
        })
    }

    /// The row of one hit of the list, without its parent id. Returns also whether the span has a parent.
    fn row(&self, h: Hit) -> Result<(TraceSpan, bool)> {
        let doc = h.addr.doc_id;
        let text = |col: &Option<StrColumn>| -> Result<Option<String>> {
            let Some(col) = col else { return Ok(None) };
            let Some(ord) = col.term_ords(doc).next() else { return Ok(None) };
            let mut out = String::new();
            col.ord_to_str(ord, &mut out)?;
            Ok(Some(out))
        };
        let row = TraceSpan {
            span_id: h.id,
            parent_span_id: None,
            name: text(&self.name)?.unwrap_or_default(),
            kind: text(&self.kind)?.unwrap_or_default(),
            model: text(&self.model)?,
            started_at: h.time,
            ended_at: self.ended_at.first(doc),
            has_error: self.has_error.first(doc).unwrap_or(false),
            input_tokens: self.input_tokens.first(doc).unwrap_or(0),
            output_tokens: self.output_tokens.first(doc).unwrap_or(0),
            cost: self.cost_nanos.first(doc).map(|n| n as f64 / 1e9),
            cache_read_tokens: self.more[0].first(doc).unwrap_or(0),
            cache_write_tokens: self.more[1].first(doc).unwrap_or(0),
            reasoning_tokens: self.more[2].first(doc).unwrap_or(0),
            time_to_first_token_ms: self.more[3].first(doc),
            input_cost: self.more[4].first(doc).map(|n| n as f64 / 1e9),
            output_cost: self.more[5].first(doc).map(|n| n as f64 / 1e9),
        };
        Ok((row, !self.is_root.first(doc).unwrap_or(true)))
    }
}

impl Store {
    /// One page of the spans of a trace without their text (`TraceSpan`), with the count of all its spans.
    ///
    /// The order is that of `get_trace`: by `started_at`, then `span_id`. For a trace that is too big for `get_trace`:
    /// the page draws the tree, and `get_span` gets the text of the step that the user opens.
    ///
    /// No stored text is in it: the fields are read from columns. Only the parent id is read from the stored span, for
    /// the rows of the page that have a parent, and the compressed block of each such span is unpacked for it.
    ///
    /// Each page visits every span of the trace once in the time column (as every list by cursor does): to read a whole
    /// trace, use a large `limit` and few pages.
    // About 16 column values and 4 short strings per row. The parent id is not a column in this file format. The stored
    // spans are read in document order (neighbours share a compressed block), only their first fields are read
    // (`ParentOf`), and no block is kept after the call.
    // ponytail: a row with a parent costs the decompression of the block of its stored span (16 KB; for a 30 MB
    // span: 30 MB) to read one id. A column for `parent_span_id` ends that; it changes the file format
    // (`SCHEMA_VERSION`).
    pub fn trace_spans(&self, q: &TraceSpansQuery) -> Result<TraceSpanList> {
        self.still_live()?;
        let after = q.cursor.as_deref().map(|c| Pos::decode(c, LIST_TRACE_SPANS, Sort::Oldest)).transpose()?;
        let (s, packs) = self.spans();
        let query = term(self.fields.trace_id, &q.trace_id);
        let (count, hits, next_cursor) = self.count_and_page(&s, &*query, f::STARTED_AT, f::SPAN_ID, LIST_TRACE_SPANS, Sort::Oldest, q.limit, after, &packs)?;
        let mut cols: HashMap<SegmentOrdinal, SpanColumns> = HashMap::new(); // opened once per segment
        let mut spans = Vec::with_capacity(hits.len());
        let mut with_parent: Vec<(DocAddress, usize)> = Vec::new();
        for h in hits {
            let addr = h.addr;
            let c = match cols.entry(addr.segment_ord) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => e.insert(SpanColumns::open(s.segment_reader(addr.segment_ord))?),
            };
            let (row, has_parent) = c.row(h)?;
            if has_parent {
                with_parent.push((addr, spans.len()));
            }
            spans.push(row);
        }
        with_parent.sort_unstable();
        PARENT.set(Some(self.fields.parent_span_id));
        for (addr, i) in with_parent {
            spans[i].parent_span_id = cols[&addr.segment_ord].store.get::<ParentOf>(addr.doc_id)?.0;
        }
        Ok(TraceSpanList { count, spans, next_cursor })
    }

    /// The places of the stored copies that `get_span` chooses from: of the live spans with these ids, those with the
    /// latest start, in the order of the doc store. Empty: no such span.
    fn latest_of(&self, s: &Searcher, trace_id: &str, span_id: &str) -> Result<Vec<DocAddress>> {
        let q = BooleanQuery::intersection(vec![term(self.fields.trace_id, trace_id), term(self.fields.span_id, span_id)]);
        let mut latest: Vec<(i64, DocAddress)> = Vec::new(); // the copies with the latest start
        for a in s.search(&q, &DocSetCollector)? {
            let start = s.segment_reader(a.segment_ord).fast_fields().i64(f::STARTED_AT)?.first(a.doc_id).unwrap_or(0);
            match latest.first().map(|l| start.cmp(&l.0)) {
                None | Some(std::cmp::Ordering::Equal) => latest.push((start, a)),
                Some(std::cmp::Ordering::Greater) => latest = vec![(start, a)],
                Some(std::cmp::Ordering::Less) => {}
            }
        }
        let mut places: Vec<DocAddress> = latest.into_iter().map(|(_, a)| a).collect();
        places.sort_unstable();
        Ok(places)
    }

    /// `f` of the span that `get_span` gives for each of `span_ids` (a page of `trace_spans`), in the order of
    /// `span_ids`. None: no such span. All of one commit.
    ///
    /// The spans are read in the order of the doc store, so a block that many of them share is unpacked once, and
    /// each is dropped after its `f`: only what `f` gives is kept.
    pub(crate) fn map_spans<T>(&self, trace_id: &str, span_ids: &[&str], mut f: impl FnMut(&Span) -> T) -> Result<Vec<Option<T>>> {
        self.still_live()?;
        let (s, packs) = self.spans();
        let mut found = Vec::with_capacity(span_ids.len());
        for (i, id) in span_ids.iter().enumerate() {
            let places = self.latest_of(&s, trace_id, id)?;
            if !places.is_empty() {
                found.push((places, i));
            }
        }
        let mut out: Vec<Option<T>> = span_ids.iter().map(|_| None).collect();
        let mut spans = SpanReader::new(self, &s, packs);
        let mut found = found.into_iter().map(|(p, i)| Ok((spans.place(p[0])?, p, i))).collect::<Result<Vec<_>>>()?;
        found.sort_unstable();
        for (_, places, i) in found {
            out[i] = Some(f(&spans.span(&places)?));
            spans.texts.keep_few_stores();
        }
        Ok(out)
    }

    /// One span with all its fields, by trace id and span id. None: no such span. Reads one stored span, not the
    /// trace, and keeps no block of the document store after the call.
    ///
    /// When the span was written more than once with `write` (copies, see `Store::write`), the copy that started
    /// last is returned; of copies that start together, the least by the copy order (D140: the fact part, the kept
    /// texts, the line of `export`), so the answer does not depend on where the copies lie in the index.
    pub fn get_span(&self, trace_id: &str, span_id: &str) -> Result<Option<Span>> {
        self.still_live()?;
        let (s, packs) = self.spans();
        let latest = self.latest_of(&s, trace_id, span_id)?;
        // A text with a pointer is put together from its owners (owners.rs): the copy order sees whole texts too.
        // A packed span gives its texts from its pack (packs.rs).
        let mut texts = Texts::new(self.fields, Cow::Borrowed(s.segment_readers()), CALL_CACHE, self.owner_counts.clone(), packs);
        let mut read = |a: DocAddress| -> Result<TantivyDocument> {
            let seg = s.segment_reader(a.segment_ord);
            testing::doc_read(a.segment_ord, a.doc_id);
            texts.whole(seg, a.doc_id, seg.get_store_reader(0)?.get(a.doc_id)?)
        };
        let d = match latest.as_slice() {
            [] => return Ok(None),
            [a] => read(*a)?,
            _ => {
                let mut docs = latest.iter().map(|a| read(*a)).collect::<Result<Vec<_>>>()?;
                let i = least_copy(&self.fields, &docs)?;
                docs.swap_remove(i)
            }
        };
        Ok(Some(self.fields.from_doc(&d)?))
    }

    /// For each of `hits`, the places of the stored copies that `get_span` chooses from: of the live spans of the
    /// trace with its span id, those with the latest start, in the order of the doc store.
    ///
    /// `hits`: spans of this trace in `s`, each span id once, with the earliest start that it has (a list by start,
    /// oldest first, gives that one first). One pass over the columns of the trace's spans, not a search for each.
    /// Empty for a span id that has no term (over 65,530 bytes): `get_span` does not find it either.
    pub(crate) fn latest_copies(&self, s: &Searcher, trace_id: &str, hits: &[Hit]) -> Result<Vec<Vec<DocAddress>>> {
        let terms = self.terms();
        let work = ListWork::default(); // not a list: its counts go nowhere
        let mut latest: Vec<(i64, Vec<DocAddress>)> = hits.iter().map(|h| (h.time, Vec::new())).collect();
        for (ord, seg) in (0..).zip(s.segment_readers()) {
            let traces = seg.inverted_index(self.fields.trace_id)?;
            let Some(info) = traces.terms().get(trace_id.as_bytes())? else { continue };
            let start = seg.fast_fields().i64(f::STARTED_AT)?;
            let Some(col) = seg.fast_fields().str(f::SPAN_ID)? else { continue };
            let ids = Strings::new(seg, f::SPAN_ID, col.clone(), terms.as_ref().is_some_and(|t| t.there(seg)))?;
            // The wanted span ids that this segment can have such a copy of, by their ordinal in it.
            let mut wanted: HashMap<u64, usize> = HashMap::new();
            for (i, h) in hits.iter().enumerate().filter(|(_, h)| h.time <= start.max_value() && h.id.len() <= MAX_TOKEN_LEN) {
                let id = match h.addr.segment_ord == ord {
                    true => col.term_ords(h.addr.doc_id).next(),
                    false => Some(ids.position(&h.id, &work)?).filter(|(_, exact)| *exact).map(|(id, _)| id),
                };
                wanted.extend(id.map(|id| (id, i)));
            }
            if wanted.is_empty() {
                continue;
            }
            let mut docs = traces.read_postings_from_terminfo(&info, IndexRecordOption::Basic)?;
            let mut doc = docs.doc();
            while doc != TERMINATED {
                if let Some(&i) = col.term_ords(doc).next().and_then(|id| wanted.get(&id)).filter(|_| !seg.is_deleted(doc)) {
                    let (at, places) = &mut latest[i];
                    let t = start.first(doc).unwrap_or(0);
                    if t > *at {
                        (*at, *places) = (t, Vec::new());
                    }
                    if t == *at {
                        places.push(DocAddress::new(ord, doc));
                    }
                }
                doc = docs.advance();
            }
        }
        Ok(latest.into_iter().map(|(_, places)| places).collect())
    }

    /// Every span that matches the filter, oldest first (by `started_at`), as JSON Lines: one span per line, in the
    /// shape that `write` takes.
    ///
    /// So the lines load back into a store with `write`, and the loaded store gives the same answers. Scores are not in
    /// it: `export_scores`.
    ///
    /// The result is an iterator of chunks of text. Each chunk is a number of whole lines, each ended by `\n`: at
    /// most 4 MiB plus one line. Write the chunks to a file or a socket one after the other; the export does the work of a chunk when
    /// it is asked for it.
    ///
    /// **One line per span.** A line has no line break but the `\n` at its end: JSON writes the control characters in
    /// strings as escapes, and U+0085, U+2028 and U+2029 (which some line readers also take as a line end) are written
    /// as `\u` escapes too. Spans with one start time come in no promised order.
    ///
    /// **One commit.** The export reads the commit that the store shows when `export` is called, from start to end.
    /// Writes, commits, merges and deletes that come later do not change what it returns.
    ///
    /// **Memory** does not grow with the store, when its segments follow time. The export holds:
    ///
    /// - Per open segment: 16 bytes for each matching span of the segment, and one unpacked block of stored spans
    ///   (`Options::docstore_block_bytes` plus at most one span).
    /// - Per chunk: its lines, at most 4 MiB plus one span, and for a moment the same bytes again as the chunk itself.
    /// - One span while it becomes a line: its block, its document and its JSON. With the chunk, that is about 4 times
    ///   the size of the largest span.
    /// - In a store with pointers (`Options::pieces`): also up to 64 MiB of pieces, and the blocks and lists that find
    ///   them.
    ///
    /// A segment is opened when the export reaches the earliest start in it, and dropped after its last span. With
    /// segments in time order, only the few segments that hold the current time are open. A store whose segments all
    /// cover the same time (a bulk load in no time order) has them all open.
    ///
    /// Measured with blocks of 16 KB (`results/stress-export-small.json`): the export of 809,982 spans, 1.2 GB of
    /// lines, from 3 segments that all cover the same time, took 23 MB at its peak.
    ///
    /// **Disk.** The export keeps open the files of the segments it has not finished. When a merge or a delete replaces
    /// such a segment, its disk space is free only when the export has passed it, or is dropped.
    ///
    /// So a long export of a store with many merges can hold up to one more copy of the part it has not read yet. Drop
    /// the `Export` to give up early.
    // Per open segment: the start and the place of each matching span, sorted. Per chunk: `CHUNK_BYTES` (most chunks
    // are a quarter to a half of that); its spans are read in the order of the document store, so a block is
    // decompressed once per chunk.
    //
    // 4 times the largest span: `magpie-stress bigtrace`, step `span-export`. The run of 23 MB is of 2026-11-30, before
    // the default of a block became 1 MiB (D74). Segments follow time: merge.rs.
    // ponytail: in a store written in no time order, the rows of a chunk are spread over the whole document store,
    // so nearly every span costs the decompression of one block (16 KB). A bigger look-ahead if such exports show.
    pub fn export(&self, q: &ExportQuery) -> Result<Export> {
        self.still_live()?;
        q.filter.check_depth()?;
        // The snapshot first: the query is built for the packs of the commit that it runs on.
        let (s, packs) = self.spans();
        let query = self.build(&crate::packs::At::new(&s, &packs), &q.filter)?;
        Export::new(&s, packs, &*query, self.fields, Kind::Spans, self.owner_counts.clone())
    }

    /// Every score (with a time range on `at`, if given) as JSON Lines, in the shape that `write_scores` takes.
    ///
    /// Scores of traces that have no span are in it too. The lines are in no promised order. That does not matter when
    /// they are loaded: a score replaces the one with the same target, name, source, author and eval id.
    ///
    /// Chunks, lines, the commit it reads and the disk it holds: as `export`. Memory: one segment of the traces index
    /// at a time, 16 bytes per score of that segment, and one chunk.
    pub fn export_scores(&self, q: &ScoreExportQuery) -> Result<Export> {
        self.still_live()?;
        let mut must = vec![self.of_type(DOC_SCORE)];
        must.extend(time_range(self.fields.sc_at, q.from, q.to));
        Export::new(&self.tsearcher(), Set::none(), &BooleanQuery::intersection(must), self.fields, Kind::Scores, crate::owners::counts())
    }
}

/// The readers of stored spans that `SpanReader` keeps, with one unpacked block in each.
const OPEN_READERS: usize = 4;

/// Reads many spans, each as `get_span` gives it. Read them in the order of `place`: neighbours share a block, or a
/// frame of a pack, and it is unpacked once for them.
///
/// It keeps at most `OPEN_READERS` unpacked blocks, whatever the number of segments, and the pieces and the owners'
/// blocks of `Texts`.
pub(crate) struct SpanReader<'a> {
    s: &'a Searcher,
    fields: Fields,
    texts: Texts<'a>,
    /// One for each copy of a span id: a run written twice is read at two places that go forward side by side.
    open: [Option<(SegmentOrdinal, StoreReader)>; OPEN_READERS],
}

impl<'a> SpanReader<'a> {
    /// `packs`: of the commit of `s` (`Store::spans`).
    pub(crate) fn new(st: &Store, s: &'a Searcher, packs: Arc<Set>) -> SpanReader<'a> {
        let texts = Texts::new(st.fields, Cow::Borrowed(s.segment_readers()), CALL_CACHE, st.owner_counts.clone(), packs);
        SpanReader { s, fields: st.fields, texts, open: [const { None }; OPEN_READERS] }
    }

    /// The span of these places (not empty) that `get_span` chooses from: of several, the least by the copy order (D140).
    pub(crate) fn span(&mut self, copies: &[DocAddress]) -> Result<Span> {
        let mut docs = copies.iter().enumerate().map(|(i, a)| self.doc(i % OPEN_READERS, *a)).collect::<Result<Vec<_>>>()?;
        let i = if docs.len() == 1 { 0 } else { least_copy(&self.fields, &docs)? };
        self.fields.from_doc(&docs.swap_remove(i))
    }

    /// The order in which to ask for many spans: `Texts::place`.
    pub(crate) fn place(&mut self, a: DocAddress) -> Result<(Option<(u64, u64)>, DocAddress)> {
        self.texts.place(self.s.segment_reader(a.segment_ord), a.doc_id, a)
    }

    fn doc(&mut self, slot: usize, a: DocAddress) -> Result<TantivyDocument> {
        let seg = self.s.segment_reader(a.segment_ord);
        let open = &mut self.open[slot];
        if open.as_ref().is_some_and(|(ord, _)| *ord != a.segment_ord) {
            *open = None; // its block goes before the next one comes
        }
        let store = match open {
            Some((_, store)) => store,
            None => &open.insert((a.segment_ord, seg.get_store_reader(1)?)).1,
        };
        testing::doc_read(a.segment_ord, a.doc_id);
        self.texts.whole(seg, a.doc_id, store.get(a.doc_id)?)
    }
}

/// The lines of one chunk hold at most this many bytes, plus one line.
const CHUNK_BYTES: usize = 4 << 20;
/// A chunk has at most this many lines.
const CHUNK_ROWS: usize = 4096;

#[derive(Clone, Copy)]
enum Kind {
    /// Spans, by start.
    Spans,
    /// Scores, segment by segment.
    Scores,
}

/// A segment the export is reading.
struct Open {
    /// (order key, document) of every matching document, sorted. The key is the start of the span.
    rows: Vec<(i64, DocId)>,
    /// The next row of `rows` to hand out.
    at: usize,
    /// Rows handed out and not yet in a chunk: the segment stays open for them.
    out: usize,
    /// Keeps one decompressed block.
    store: StoreReader,
    seg: SegmentReader,
}

/// The chunks of an export (`Store::export`, `Store::export_scores`): an iterator of `Result<String>`. After an
/// error it gives nothing more.
pub struct Export {
    fields: Fields,
    kind: Kind,
    weight: Box<dyn Weight>,
    /// Segments not opened yet, with the smallest key one of their rows can have; the smallest is last.
    waiting: Vec<(i64, SegmentReader)>,
    /// A slot per opened segment; None when all its rows are in chunks.
    open: Vec<Option<Open>>,
    /// (key of its next row, slot) of every open segment that has rows to hand out.
    heap: BinaryHeap<Reverse<(i64, usize)>>,
    /// (key, slot, document) of rows handed out and not yet in a chunk, in order.
    pending: VecDeque<(i64, usize, DocId)>,
    /// Rows to try for the next chunk.
    batch: usize,
    /// This chunk reads its packed rows from the last frame to the first: every second one (`chunk_of`).
    back: bool,
    /// The owners of the pieces that a text with a pointer points to (owners.rs, docs/DESIGN-PIECES.md 5.2): looked
    /// for in a list of ALL segments of the commit that own a piece, kept apart from the rows. A segment there is
    /// not one of `waiting` or `open`: an owner can be in a segment with no matching row, or in one that the rows
    /// have not reached (its spans start later in the hour).
    texts: Texts<'static>,
    /// For each segment of that list: the end of the last hour that a span of it starts in (ms; None: the end of
    /// time). It leaves the list when every row that starts before that is a line (`drop_owners`).
    owner_ends: Vec<(tantivy::index::SegmentId, Option<i64>)>,
}

/// One row of an export as a value (`Export::entries`).
pub(crate) enum Entry {
    Span(Box<Span>),
    Score(Box<Score>),
}

impl Export {
    /// The spans that `q` finds in the span index of `s`, by start: for a reader that has no `Store` (the source
    /// of an upgrade in place, `store/upgrade.rs`).
    pub(crate) fn spans_of(s: &Searcher, q: &dyn Query, fields: Fields) -> Result<Export> {
        // No store, so no packs: a packed span is an error of the read, never an empty text (gate 9 carries packs).
        Export::new(s, Set::none(), q, fields, Kind::Spans, crate::owners::counts())
    }

    /// The scores that `q` finds in the traces index of `s`.
    pub(crate) fn scores_of(s: &Searcher, q: &dyn Query, fields: Fields) -> Result<Export> {
        Export::new(s, Set::none(), q, fields, Kind::Scores, crate::owners::counts())
    }

    /// `packs`: of the commit of `s`. The export holds them until it ends, as it holds the segments.
    fn new(s: &Searcher, packs: Arc<Set>, q: &dyn Query, fields: Fields, kind: Kind, counts: crate::owners::Counts) -> Result<Export> {
        let weight = q.weight(EnableScoring::disabled_from_searcher(s))?;
        let (mut owners, mut owner_ends) = (Vec::new(), Vec::new());
        if let Kind::Spans = kind {
            for seg in s.segment_readers() {
                let ff = seg.fast_fields();
                let own = [ff.u64(f::PIECE_COLUMNS[0])?, ff.u64(f::PIECE_COLUMNS[1])?];
                if own.iter().all(|c| c.values.num_vals() == 0) {
                    continue; // owns no piece: a store with no pieces keeps nothing here
                }
                let last = ff.i64(f::STARTED_AT)?.max_value();
                owner_ends.push((seg.segment_id(), last.div_euclid(HOUR_MS).checked_add(1).and_then(|h| h.checked_mul(HOUR_MS))));
                owners.push(seg.clone());
            }
        }
        let texts = Texts::new(fields, Cow::Owned(owners), EXPORT_CACHE, counts, packs).with_frames(Frames::new(EXPORT_FRAMES));
        let mut waiting = Vec::with_capacity(s.segment_readers().len());
        for (i, seg) in s.segment_readers().iter().enumerate() {
            let lo = match kind {
                Kind::Spans => {
                    let col = seg.fast_fields().i64(f::STARTED_AT)?;
                    if col.values.num_vals() == 0 {
                        continue; // no span in it
                    }
                    col.min_value() // of all its spans, deleted ones too: never above the first row
                }
                // The key of a score is the number of its segment: one segment after the other.
                Kind::Scores => i as i64,
            };
            waiting.push((lo, seg.clone()));
        }
        waiting.sort_by_key(|x| Reverse(x.0));
        // Only the segments are kept, not the searcher: a segment's files are free when the export has passed it.
        Ok(Export { fields, kind, weight, waiting, open: Vec::new(), heap: BinaryHeap::new(), pending: VecDeque::new(), batch: 64, back: false, texts, owner_ends })
    }

    /// Finds the matching documents of a segment and puts it among the open ones.
    fn open_segment(&mut self, lo: i64, seg: SegmentReader) -> Result<()> {
        let start = match self.kind {
            Kind::Spans => Some(seg.fast_fields().i64(f::STARTED_AT)?),
            Kind::Scores => None,
        };
        let alive = seg.alive_bitset();
        let mut rows: Vec<(i64, DocId)> = Vec::new();
        self.weight.for_each_no_score(&seg, &mut |docs| {
            for &doc in docs {
                // A deleted document stays in its segment until a merge: it is not in the commit.
                if alive.is_none_or(|a| a.is_alive(doc)) {
                    rows.push((start.as_ref().map_or(lo, |c| c.first(doc).unwrap_or(0)), doc));
                }
            }
        })?;
        if rows.is_empty() {
            return Ok(());
        }
        rows.sort_unstable();
        self.heap.push(Reverse((rows[0].0, self.open.len())));
        self.open.push(Some(Open { rows, at: 0, out: 0, store: seg.get_store_reader(1)?, seg }));
        Ok(())
    }

    /// The next row in order: (key, slot, document).
    fn next_row(&mut self) -> Result<Option<(i64, usize, DocId)>> {
        loop {
            // A segment that can hold a row at or before the best row of the open ones is opened first.
            let best = self.heap.peek().map(|x| x.0 .0);
            if self.waiting.last().is_some_and(|(lo, _)| best.is_none_or(|b| *lo <= b)) {
                let (lo, seg) = self.waiting.pop().expect("checked above");
                self.open_segment(lo, seg)?;
                continue;
            }
            let Some(Reverse((_, slot))) = self.heap.pop() else { return Ok(None) };
            let o = self.open[slot].as_mut().expect("a slot in the heap is open");
            let (key, doc) = o.rows[o.at];
            (o.at, o.out) = (o.at + 1, o.out + 1);
            match o.rows.get(o.at) {
                Some(next) => self.heap.push(Reverse((next.0, slot))),
                None => o.rows = Vec::new(), // all handed out: free the list
            }
            return Ok(Some((key, slot, doc)));
        }
    }

    /// The stored document of a row as one JSON line (no `\n` at its end).
    fn line(&mut self, row: (i64, usize, DocId)) -> Result<String> {
        Ok(self.entry(row)?.1)
    }

    /// The stored document of a row as the value that `write` or `write_scores` takes, and its line.
    fn entry(&mut self, (_, slot, doc): (i64, usize, DocId)) -> Result<(Entry, String)> {
        let o = self.open[slot].as_ref().expect("a row keeps its segment open");
        let d: TantivyDocument = o.store.get(doc)?;
        let d = match self.kind {
            Kind::Spans => self.texts.whole(&o.seg, doc, d)?,
            Kind::Scores => d,
        };
        entry_of(&self.fields, self.kind, d)
    }

    /// Lets go of every segment of the owners whose last hour no row that is not a line yet starts in: the rows not
    /// made into lines are the ones handed out and waiting (`pending`), the ones of the open segments, and the ones
    /// of the segments not opened yet. (Not the rows handed out alone: their lines may be made in a later chunk.)
    fn drop_owners(&mut self) {
        let next = [self.pending.front().map(|r| r.0), self.heap.peek().map(|x| x.0 .0), self.waiting.last().map(|w| w.0)].into_iter().flatten().min();
        let done: Vec<tantivy::index::SegmentId> = self.owner_ends.iter().filter(|(_, end)| next.is_none_or(|n| end.is_some_and(|end| end <= n))).map(|(id, _)| *id).collect();
        for id in done {
            self.texts.forget_segment(id);
            self.owner_ends.retain(|(i, _)| *i != id);
        }
    }

    fn chunk(&mut self) -> Result<Option<String>> {
        let Some(lines) = self.chunk_of(|e, row| e.line(row).map(|l| (l.len(), l)))? else { return Ok(None) };
        let mut out = String::with_capacity(lines.iter().map(|l| l.len() + 1).sum());
        for line in lines {
            out.push_str(&line);
            out.push('\n');
        }
        Ok(Some(out))
    }

    /// The rows of the next chunk as values with their lines, in the order of the export: for the rebuild of an
    /// upgrade in place (`store/upgrade.rs`), which writes the values and sums the lines. None: the end.
    pub(crate) fn entries(&mut self) -> Result<Option<Vec<(Entry, String)>>> {
        self.chunk_of(|e, row| e.entry(row).map(|x| (x.1.len(), x)))
    }

    /// The next rows (at most `n`) in the order of the export, NOT read yet: another thread reads them, next to the
    /// threads that read the rows before and after (the rebuild of an upgrade in place). Not for a store with pieces
    /// (an owner of a text can be in a segment that these rows do not name). None: the end.
    pub(crate) fn rows(&mut self, n: usize) -> Result<Option<Rows>> {
        let mut out = Rows { fields: self.fields, kind: self.kind, rows: Vec::with_capacity(n.min(CHUNK_ROWS)), segs: Vec::new(), at: 0, batch: n };
        let mut place: HashMap<usize, usize> = HashMap::new();
        while out.rows.len() < n {
            let Some((_, slot, doc)) = self.next_row()? else { break };
            let o = self.open[slot].as_mut().expect("a row keeps its segment open");
            let seg = *place.entry(slot).or_insert_with(|| {
                out.segs.push((o.seg.clone(), None));
                out.segs.len() - 1
            });
            out.rows.push((seg, doc));
            o.out -= 1;
            if o.out == 0 && o.rows.is_empty() {
                self.open[slot] = None; // the rows keep its files open until they are read
            }
        }
        Ok((!out.rows.is_empty()).then_some(out))
    }

    /// The rows of one chunk, each read with `read` (which says how many bytes its row holds).
    fn chunk_of<T>(&mut self, mut read: impl FnMut(&mut Export, (i64, usize, DocId)) -> Result<(usize, T)>) -> Result<Option<Vec<T>>> {
        let mut rows: Vec<(i64, usize, DocId)> = self.pending.drain(..self.batch.min(self.pending.len())).collect();
        while rows.len() < self.batch {
            match self.next_row()? {
                Some(r) => rows.push(r),
                None => break,
            }
        }
        if rows.is_empty() {
            return Ok(None);
        }
        // Neighbour chunks have rows of the same frames. When these are more than the reader keeps, an order that is
        // the same each time finds none of them: the oldest goes right before it is asked for. So every second chunk
        // goes backwards, and begins with the frames that the chunk before ended with (docs/agent-pack-pages.md).
        let mut places = Vec::with_capacity(rows.len());
        self.back = !self.back;
        for &(_, slot, doc) in &rows {
            let o = self.open[slot].as_ref().expect("a row keeps its segment open");
            places.push(match self.kind {
                Kind::Spans => match self.texts.place(&o.seg, doc, (slot, doc))? {
                    (Some((pack, row)), at) if self.back => (Some((!pack, !row)), at), // `!`: the largest first
                    place => place,
                },
                Kind::Scores => (None, (slot, doc)),
            });
        }
        let (lines, held, done) = read_rows(&rows, |i| places[i], |r| read(self, r))?;
        let n = lines.len();
        let mut out = Vec::with_capacity(n);
        for (line, &(_, slot, _)) in lines.into_iter().zip(&rows) {
            out.push(line);
            let o = self.open[slot].as_mut().expect("a row keeps its segment open");
            o.out -= 1;
            if o.out == 0 && o.rows.is_empty() {
                self.open[slot] = None; // frees its block and its files
            }
        }
        // The rows after the first one that was not read wait for the next chunk, and their lines are read again:
        // work done twice. So the next chunk tries half the rows that fitted. When all rows fitted in a quarter of
        // the limit, it tries twice as many: with spans of one size the chunks settle between a quarter and a
        // half of `CHUNK_BYTES`, and nothing is read twice.
        let all = done == rows.len();
        for r in rows.drain(n..).rev() {
            self.pending.push_front(r);
        }
        self.batch = match all {
            false => (done / 2).max(1),
            true if held < CHUNK_BYTES / 4 => (self.batch * 2).min(CHUNK_ROWS),
            true => self.batch,
        };
        self.drop_owners();
        Ok(Some(out))
    }
}

/// Reads rows in the order of `place` (of the row with this number): the document store, then the packs
/// (`Texts::place`), so that rows of one block or frame follow each other. It stops when
/// the values hold `CHUNK_BYTES`: the answer is then the values of the rows from the first up to the first one not
/// read, at least one. With them: the bytes of all that was read, and how many rows were.
fn read_rows<R: Copy, P: Ord, T>(rows: &[R], place: impl Fn(usize) -> P, mut read: impl FnMut(R) -> Result<(usize, T)>) -> Result<(Vec<T>, usize, usize)> {
    let mut by_place: Vec<usize> = (0..rows.len()).collect();
    by_place.sort_unstable_by_key(|&i| place(i));
    let mut values: Vec<Option<T>> = (0..rows.len()).map(|_| None).collect();
    let (mut held, mut done) = (0, 0);
    for i in by_place {
        if held >= CHUNK_BYTES {
            break;
        }
        let (bytes, value) = read(rows[i])?;
        (held, done) = (held + bytes, done + 1);
        values[i] = Some(value);
    }
    if let Some(first @ None) = values.first_mut() {
        *first = Some(read(rows[0])?.1);
    }
    Ok((values.into_iter().map_while(|v| v).collect(), held, done))
}

/// Rows of an export that are not read yet (`Export::rows`), in its order.
pub(crate) struct Rows {
    fields: Fields,
    kind: Kind,
    /// (place in `segs`, document).
    rows: Vec<(usize, DocId)>,
    /// Each segment, with its reader of stored documents (it keeps one unpacked block) once a row of it was read.
    segs: Vec<(SegmentReader, Option<StoreReader>)>,
    /// The first row that is in no part yet.
    at: usize,
    /// Rows to try for the next part.
    batch: usize,
}

impl Rows {
    pub(crate) fn len(&self) -> usize {
        self.rows.len() - self.at
    }

    /// The next rows as values with their lines: at most `CHUNK_BYTES` of lines, and one line more. With them: the
    /// bytes of the lines. None: all rows are read.
    pub(crate) fn part(&mut self) -> Result<Option<(Vec<(Entry, String)>, usize)>> {
        if self.len() == 0 {
            return Ok(None);
        }
        let (fields, kind, segs) = (self.fields, self.kind, &mut self.segs);
        let rows = &self.rows[self.at..(self.at + self.batch).min(self.rows.len())];
        let (part, _, done) = read_rows(
            rows,
            |i| rows[i],
            |(seg, doc)| {
                let (seg, store) = &mut segs[seg];
                let store = match store {
                    Some(s) => s,
                    None => store.insert(seg.get_store_reader(1)?),
                };
                let x = entry_of(&fields, kind, store.get(doc)?)?;
                Ok((x.1.len(), x))
            },
        )?;
        if done < rows.len() {
            self.batch = (done / 2).max(1); // as `chunk_of`: rows that were read and not given are read again
        }
        self.at += part.len();
        let bytes = part.iter().map(|x| x.1.len()).sum();
        Ok(Some((part, bytes)))
    }
}

/// A whole stored document (no text of it has a pointer) as the value that `write` or `write_scores` takes, and its
/// line.
fn entry_of(fields: &Fields, kind: Kind, d: TantivyDocument) -> Result<(Entry, String)> {
    Ok(match kind {
        Kind::Spans => {
            let span = exact_span(fields, &d)?;
            drop(d); // one copy of a big span less while its JSON is made
            let line = span_line(&span)?;
            (Entry::Span(Box::new(span)), line)
        }
        Kind::Scores => {
            let score = fields.score_from_doc(&d);
            let line = score_line(&score)?;
            (Entry::Score(Box::new(score)), line)
        }
    })
}

/// The bindings and the server move an export to other threads.
const _: fn() = || {
    fn is_send<T: Send>() {}
    is_send::<Export>();
};

impl Iterator for Export {
    type Item = Result<String>;
    fn next(&mut self) -> Option<Result<String>> {
        let res = self.chunk();
        if res.is_err() {
            (self.waiting, self.open, self.heap, self.pending, self.owner_ends) = Default::default(); // nothing more after an error
            self.texts = Texts::new(self.fields, Cow::Owned(Vec::new()), 0, crate::owners::counts(), Set::none());
        }
        res.transpose()
    }
}

/// JSON text of one value -> one line for every line reader. serde_json writes the control characters below U+0020
/// as escapes, so the text has no `\n` and no `\r`. Three more characters end a line for some readers: U+2028 and
/// U+2029 (Node's `readline`, JavaScript source), and U+0085 with them (Python's `str.splitlines`). JSON allows
/// them as they are inside a string, and they can be nowhere else in the text; here they become `\u` escapes.
/// A stored span as `export` gives it: its costs as dollars that `write` turns back into the stored whole
/// nano-dollars (`dollars`).
pub(crate) fn exact_span(fs: &Fields, d: &TantivyDocument) -> Result<Span> {
    let mut span = fs.from_doc(d)?;
    let exact = |field: Field| d.get_first(field).and_then(|v| v.as_u64()).map(dollars);
    (span.cost, span.input_cost, span.output_cost) = (exact(fs.cost_nanos), exact(fs.input_cost_nanos), exact(fs.output_cost_nanos));
    Ok(span)
}

/// The line of `export` for a span (no `\n` at its end).
fn span_line(span: &Span) -> Result<String> {
    Ok(one_line(serde_json::to_string(span).map_err(std::io::Error::other)?))
}

/// The fact of a stored span as the writer made it when the span came (`SpanFact::of`), with its kept texts: parts 1
/// and 2 of the copy order (trace.rs `fact_cmp`, D140). The costs are the stored whole nano-dollars.
pub(crate) fn stored_fact(fs: &Fields, d: &TantivyDocument) -> Result<SpanFact> {
    Ok(SpanFact::of(&exact_span(fs, d)?))
}

/// Stored copies of one span in the copy order (D140): their places in `docs`, the least first. The key of each
/// copy is made once. Copies with the same line are the same answer, in any order.
pub(crate) fn order_copies(fs: &Fields, docs: &[TantivyDocument]) -> Result<Vec<usize>> {
    let keys = docs
        .iter()
        .map(|d| {
            let span = exact_span(fs, d)?;
            Ok((SpanFact::of(&span), span_line(&span)?))
        })
        .collect::<Result<Vec<(SpanFact, String)>>>()?;
    let mut order: Vec<usize> = (0..docs.len()).collect();
    order.sort_by(|a, b| copy_cmp(&keys[*a].0, &keys[*b].0).then_with(|| keys[*a].1.cmp(&keys[*b].1)));
    Ok(order)
}

/// Of stored copies of one span (not empty): the place of the least by the copy order (D140): the fact part, the
/// kept texts (`copy_cmp`), then the line of `export`. Copies with the same line are the same answer.
pub(crate) fn least_copy(fs: &Fields, docs: &[TantivyDocument]) -> Result<usize> {
    let key = |d: &TantivyDocument| -> Result<(SpanFact, String)> {
        let span = exact_span(fs, d)?;
        Ok((SpanFact::of(&span), span_line(&span)?))
    };
    let keys = docs.iter().map(key).collect::<Result<Vec<_>>>()?;
    let order = |a: &(SpanFact, String), b: &(SpanFact, String)| copy_cmp(&a.0, &b.0).then_with(|| a.1.cmp(&b.1));
    Ok((0..keys.len()).min_by(|a, b| order(&keys[*a], &keys[*b])).expect("not empty"))
}

/// The line of `export_scores` for a score (no `\n` at its end).
pub(crate) fn score_line(score: &Score) -> Result<String> {
    Ok(one_line(serde_json::to_string(score).map_err(std::io::Error::other)?))
}

fn one_line(line: String) -> String {
    if !line.contains(['\u{85}', '\u{2028}', '\u{2029}']) {
        return line;
    }
    line.replace('\u{85}', "\\u0085").replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_has_no_line_break() {
        let text = "a\nb\rc\u{b}d\u{c}e\u{1c}f\u{1d}g\u{1e}h\u{85}i\u{2028}j\u{2029}k \"q\" \\ é 日本 🙂";
        let json = serde_json::to_string(&serde_json::json!({ text: text })).unwrap();
        let line = one_line(json.clone());
        assert_ne!(line, json);
        // Every character that Python's str.splitlines (the widest rule in use) takes as a line end.
        assert!(!line.contains(['\n', '\r', '\u{b}', '\u{c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}', '\u{2029}']), "{line}");
        // The same value comes back.
        assert_eq!(serde_json::from_str::<serde_json::Value>(&line).unwrap()[text], text);
        assert_eq!(one_line("{\"a\":\"é 日本\"}".into()), "{\"a\":\"é 日本\"}");
    }

    /// A summary whose kept preview no live copy of its span starts with: a fault (two indexes that are not at one
    /// commit, a document written again with another text, a damaged file). A list with long previews fails, and the
    /// error names the trace and the span; it does not answer with the kept preview alone or with another copy
    /// (D142). The summary is made by hand: its document is written again with another preview, at the same commit
    /// payload, while the store is closed.
    #[test]
    fn no_copy_starts_with_the_kept_preview_is_an_error() {
        use crate::trace::{trace_doc, trace_nums, Running};
        use crate::{Durability, Options, Store, TraceQuery};
        let d = std::env::temp_dir().join(format!("magpie-no-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let opts = Options { commit_interval: None, durability: Durability::None, ..Default::default() };
        let st = Store::open(&d, opts.clone()).unwrap();
        let mut s = Span::new("t", "s", "agent_run", 10);
        s.input = "A".repeat(300);
        st.write(vec![s.clone()]).unwrap();
        st.commit().unwrap();
        st.close().unwrap();
        let index = crate::internals::open_index(d.join("traces")).unwrap();
        crate::tokenizer::register(&index);
        let fs = Fields::new(&index.schema()).unwrap();
        let payload = index.load_metas().unwrap().payload.expect("a commit of the store");
        let num = trace_nums(&index.reader().unwrap().searcher(), fs.tr_id, &["t"]).unwrap()["t"];
        let fact = SpanFact::of(&s);
        let mut sm = Running::of([&fact]).summary(|_| vec![]).unwrap();
        sm.input.as_mut().unwrap().text = Some("B".repeat(200));
        let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 15_000_000).unwrap();
        w.delete_term(tantivy::Term::from_field_text(fs.tr_id, "t"));
        w.add_document(trace_doc(&fs, "t", num, &sm)).unwrap();
        let mut c = w.prepare_commit().unwrap();
        c.set_payload(&payload);
        c.commit().unwrap();
        w.wait_merging_threads().unwrap();
        let st = Store::open(&d, Options { read_only: true, ..opts }).unwrap();
        let ask = |n| st.find_traces(&TraceQuery { limit: 10, preview_chars: Some(n), ..Default::default() });
        assert_eq!(ask(200).unwrap().traces[0].input_preview, Some("B".repeat(200)), "the kept preview");
        let e = ask(201).unwrap_err().to_string();
        assert!(e.contains("trace \"t\"") && e.contains("span \"s\""), "{e}");
        drop(st);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_cost_comes_back_as_the_same_nanos() {
        // As `Span::cost_nanos`.
        let (nanos, exact_cost) = (crate::span::nanos, dollars);
        let mut x = 0x9E3779B97F4A7C15u64;
        let (mut n, mut plain_differs) = (0, 0);
        for top in [1e-6, 1.0, 1e3, 2.2e6, 1e8, 1.8e10] {
            for _ in 0..200_000 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let want = nanos((x >> 11) as f64 / (1u64 << 53) as f64 * top);
                assert_eq!(nanos(exact_cost(want)), want, "{want} nano-dollars");
                assert!((0.0..=1.8e10).contains(&exact_cost(want)), "{want}: a cost that `write` takes");
                n += 1;
                plain_differs += u64::from(nanos(want as f64 / 1e9) != want);
            }
        }
        for want in [0, 1, 999_999_999, 1 << 51, 1 << 53, nanos(1.8e10)] {
            assert_eq!(nanos(exact_cost(want)), want);
        }
        // The plain quotient alone is not enough: this test would not see a broken `exact_cost` otherwise.
        assert!(plain_differs > 0, "{plain_differs} of {n}");
    }
}
