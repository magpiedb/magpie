//! Saved sums ("rollups"): the count and the sums of the spans of each (hour, kind, model), kept by the writer.
//!
//! A row is a document in the traces index. At each commit the writer adds the spans written since the last
//! commit to their rows and takes away the spans they replace or delete, so a row always equals the sum over the
//! live spans of its hour, kind and model. A sum over many spans then reads one row per hour (query.rs,
//! `aggregate`), and only the parts of the time range that do not cover whole hours are read from the spans.
//!
//! Sums are kept in 128 bits (two 64-bit columns), so they are exact for any input, like the scan. The error count
//! needs 64: it is never more than the span count. The columns of a sum that is 0 are left out of the row.

use std::collections::HashMap;

use tantivy::collector::{Collector, SegmentCollector};
use tantivy::columnar::{Column, StrColumn};
use tantivy::query::{BooleanQuery, Query, RangeQuery, TermQuery};
use tantivy::schema::IndexRecordOption;
use tantivy::{DocId, DocSet, Searcher, SegmentOrdinal, SegmentReader, TantivyDocument, Term, TERMINATED};

use crate::span::{f, Fields, DOC_ROLLUP};
use crate::trace::SpanFact;
use crate::{Error, Result};

pub(crate) const HOUR_MS: i64 = 3_600_000;

/// The row of a span: its hour (`started_at` / 1 hour, rounded down), kind and model.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct RowKey {
    pub hour: i64,
    pub kind: String,
    pub model: Option<String>,
}

impl RowKey {
    pub fn of(s: &SpanFact) -> RowKey {
        RowKey { hour: s.started_at.div_euclid(HOUR_MS), kind: s.kind.clone(), model: s.model.clone() }
    }

    /// One unique string per key, for the key term: the kind's length makes it unambiguous for any text.
    pub fn term(&self) -> String {
        let model = self.model.as_deref().map_or("-".to_string(), |m| format!("={m}"));
        format!("{}:{}:{}{}", self.hour, self.kind.len(), self.kind, model)
    }

    pub fn parse(s: &str) -> Option<RowKey> {
        let (hour, rest) = s.split_once(':')?;
        let (len, rest) = rest.split_once(':')?;
        let len: usize = len.parse().ok()?;
        let (kind, model) = (rest.get(..len)?, rest.get(len..)?);
        let model = match model.strip_prefix('=') {
            Some(m) => Some(m.to_string()),
            None if model == "-" => None,
            None => return None,
        };
        Some(RowKey { hour: hour.parse().ok()?, kind: kind.to_string(), model })
    }
}

/// The sums of a row.
pub(crate) const N: usize = 10;

/// What a row holds: the span count, the count of failed spans, and the sums of `values`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Totals {
    pub count: u64,
    pub errors: u64,
    pub sums: [u128; N],
}

/// What a span adds to the sums of its row: input tokens, output tokens, cost (nano-dollars), duration, cache
/// read tokens, cache write tokens, reasoning tokens, input cost, output cost, time to first token. A span with
/// no value adds 0.
fn values(s: &SpanFact) -> [u128; N] {
    let duration = s.ended_at.map_or(0, |e| e.abs_diff(s.started_at)); // same as the span's duration column
    let [read, write, reasoning, input_cost, output_cost] = s.more;
    [s.input_tokens, s.output_tokens, s.cost_nanos, duration, read, write, reasoning, input_cost, output_cost, s.first_token_ms.unwrap_or(0)].map(u128::from)
}

/// The span columns of `values`, in its order.
pub(crate) const SPAN_COLS: [&str; N] = [
    f::INPUT_TOKENS,
    f::OUTPUT_TOKENS,
    f::COST_NANOS,
    f::DURATION_MS,
    f::CACHE_READ_TOKENS,
    f::CACHE_WRITE_TOKENS,
    f::REASONING_TOKENS,
    f::INPUT_COST_NANOS,
    f::OUTPUT_COST_NANOS,
    f::FIRST_TOKEN_MS,
];

fn span_cols(seg: &SegmentReader) -> tantivy::Result<Vec<Column<u64>>> {
    SPAN_COLS.iter().map(|name| seg.fast_fields().u64(name)).collect()
}

/// The change of a row in one commit.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Delta {
    count: i64,
    errors: i64,
    sums: [i128; N],
}

impl Delta {
    pub fn add(&mut self, s: &SpanFact, sign: i64) {
        self.count += sign;
        self.errors += sign * i64::from(s.has_error);
        for (d, v) in self.sums.iter_mut().zip(values(s)) {
            *d += sign as i128 * v as i128;
        }
    }
}

impl Totals {
    /// `self + d`. A row below zero is a bug in the writer: an error, never a wrong sum.
    pub fn apply(self, d: &Delta, key: &RowKey) -> Result<Totals> {
        let bad = || Error::Io(std::io::Error::other(format!("saved sums of {key:?} would go below zero")));
        let count = u64::try_from(self.count as i128 + d.count as i128).map_err(|_| bad())?;
        let errors = u64::try_from(self.errors as i128 + d.errors as i128).map_err(|_| bad())?;
        let mut sums = [0u128; N];
        for i in 0..N {
            sums[i] = u128::try_from(self.sums[i] as i128 + d.sums[i]).map_err(|_| bad())?;
        }
        if errors > count || (count == 0 && sums != [0; N]) {
            return Err(bad());
        }
        Ok(Totals { count, errors, sums })
    }
}

/// Field names of the sums, low and high 64 bits, in the order of `values`.
pub(crate) fn sum_fields() -> impl Iterator<Item = (&'static str, &'static str)> {
    [(f::RU_IN_LO, f::RU_IN_HI), (f::RU_OUT_LO, f::RU_OUT_HI), (f::RU_COST_LO, f::RU_COST_HI), (f::RU_DUR_LO, f::RU_DUR_HI)].into_iter().chain(f::RU_MORE)
}

/// The (low, high) columns of the sums of one segment, in the order of `values`.
pub(crate) fn sum_cols(seg: &SegmentReader) -> tantivy::Result<Vec<(Column<u64>, Column<u64>)>> {
    let ff = seg.fast_fields();
    sum_fields().map(|(lo, hi)| Ok((ff.u64(lo)?, ff.u64(hi)?))).collect()
}

pub(crate) fn row_doc(fs: &Fields, k: &RowKey, t: &Totals) -> TantivyDocument {
    let mut d = TantivyDocument::default();
    d.add_u64(fs.doc_type, DOC_ROLLUP);
    d.add_text(fs.ru_key, k.term());
    d.add_i64(fs.ru_hour, k.hour);
    d.add_text(fs.kind, &k.kind);
    if let Some(m) = &k.model {
        d.add_text(fs.model, m);
    }
    d.add_u64(fs.ru_count, t.count);
    d.add_u64(fs.ru_errors, t.errors);
    for (i, (lo, hi)) in fs.ru_sums.iter().chain(&fs.ru_more).enumerate() {
        // A column with no value reads as 0: most rows have no cached tokens, and no sum above 64 bits.
        for (field, half) in [(*lo, t.sums[i] as u64), (*hi, (t.sums[i] >> 64) as u64)] {
            if half > 0 {
                d.add_u64(field, half);
            }
        }
    }
    d
}

/// The sum columns of one segment.
struct SumColumns {
    count: Column<u64>,
    errors: Column<u64>,
    sums: Vec<(Column<u64>, Column<u64>)>,
}

impl SumColumns {
    fn open(seg: &SegmentReader) -> tantivy::Result<SumColumns> {
        let ff = seg.fast_fields();
        Ok(SumColumns { count: ff.u64(f::RU_COUNT)?, errors: ff.u64(f::RU_ERRORS)?, sums: sum_cols(seg)? })
    }

    fn get(&self, doc: DocId) -> Totals {
        let mut t = Totals { count: self.count.first(doc).unwrap_or(0), errors: self.errors.first(doc).unwrap_or(0), sums: [0; N] };
        for (i, (lo, hi)) in self.sums.iter().enumerate() {
            t.sums[i] = (hi.first(doc).unwrap_or(0) as u128) << 64 | lo.first(doc).unwrap_or(0) as u128;
        }
        t
    }
}

/// The saved rows with these keys (`RowKey::term`, sorted), from the traces index. Keys with no row are absent.
pub(crate) fn rows(s: &Searcher, fs: &Fields, sorted_terms: &[&str]) -> Result<HashMap<String, Totals>> {
    let mut out = HashMap::new();
    for seg in s.segment_readers() {
        let inv = seg.inverted_index(fs.ru_key)?;
        let mut cols: Option<SumColumns> = None;
        for term in sorted_terms {
            let Some(info) = inv.terms().get(term.as_bytes())? else { continue };
            let mut postings = inv.read_postings_from_terminfo(&info, IndexRecordOption::Basic)?;
            let mut doc = postings.doc();
            while doc != TERMINATED {
                if !seg.is_deleted(doc) {
                    let c = match &cols {
                        Some(c) => c,
                        None => cols.insert(SumColumns::open(seg)?),
                    };
                    out.insert((*term).to_string(), c.get(doc));
                }
                doc = postings.advance();
            }
        }
    }
    Ok(out)
}

/// A row computed from the spans themselves (after a crash between the two commits of a commit, `Writer::repair`).
pub(crate) fn from_spans(s: &Searcher, fs: &Fields, k: &RowKey) -> Result<Totals> {
    let clamp = |v: i128| v.clamp(i64::MIN as i128, i64::MAX as i128) as i64;
    let (from, to) = (k.hour as i128 * HOUR_MS as i128, (k.hour as i128 + 1) * HOUR_MS as i128);
    let q = BooleanQuery::intersection(vec![
        Box::new(TermQuery::new(Term::from_field_text(fs.kind, &k.kind), IndexRecordOption::Basic)) as Box<dyn Query>,
        Box::new(RangeQuery::new(
            std::ops::Bound::Included(Term::from_field_i64(fs.started_at, clamp(from))),
            match to > i64::MAX as i128 {
                true => std::ops::Bound::Unbounded,
                false => std::ops::Bound::Excluded(Term::from_field_i64(fs.started_at, clamp(to))),
            },
        )),
    ]);
    Ok(s.search(&q, &SpanTotals(k.model.clone()))?)
}

/// Count and sums of the matching spans that have this model (or no model).
struct SpanTotals(Option<String>);

struct SpanTotalsSeg {
    model: Option<StrColumn>,
    /// The model's ordinal in this segment. None: the model is not in this segment (or we want spans with none).
    want: Option<u64>,
    want_none: bool,
    has_error: Column<bool>,
    cols: Vec<Column<u64>>,
    total: Totals,
}

impl Collector for SpanTotals {
    type Fruit = Totals;
    type Child = SpanTotalsSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<SpanTotalsSeg> {
        let ff = seg.fast_fields();
        let model = ff.str(f::MODEL)?;
        let want = match (&self.0, &model) {
            (Some(m), Some(col)) => col.dictionary().term_ord(m.as_bytes())?,
            _ => None,
        };
        Ok(SpanTotalsSeg {
            model,
            want,
            want_none: self.0.is_none(),
            has_error: ff.bool(f::HAS_ERROR)?,
            cols: span_cols(seg)?,
            total: Totals::default(),
        })
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<Totals>) -> tantivy::Result<Totals> {
        let mut t = Totals::default();
        for x in fruits {
            t.count += x.count;
            t.errors += x.errors;
            for i in 0..N {
                t.sums[i] += x.sums[i];
            }
        }
        Ok(t)
    }
}

impl SegmentCollector for SpanTotalsSeg {
    type Fruit = Totals;
    fn collect(&mut self, doc: DocId, _: tantivy::Score) {
        let ord = self.model.as_ref().and_then(|c| c.term_ords(doc).next());
        let hit = if self.want_none { ord.is_none() } else { ord.is_some() && ord == self.want };
        if !hit {
            return;
        }
        self.total.count += 1;
        self.total.errors += u64::from(self.has_error.first(doc).unwrap_or(false));
        for (s, c) in self.total.sums.iter_mut().zip(&self.cols) {
            *s += c.first(doc).unwrap_or(0) as u128;
        }
    }
    fn harvest(self) -> Totals {
        self.total
    }
}

impl Delta {
    /// Spans this change adds (below zero: takes away).
    pub fn count(&self) -> i64 {
        self.count
    }

    fn merge(&mut self, o: &Delta) {
        self.count += o.count;
        self.errors += o.errors;
        for (a, b) in self.sums.iter_mut().zip(o.sums) {
            *a += b;
        }
    }
}

/// What the matching spans take from the saved sums when they are deleted (`Store::delete_traces`): one change
/// below zero per row, and the number of segments with a matching span. Memory: one entry per row (hour, kind,
/// model) that loses a span, not per span.
pub(crate) struct Taken;

pub(crate) struct TakenSeg {
    time: Column<i64>,
    kind: Option<StrColumn>,
    model: Option<StrColumn>,
    has_error: Column<bool>,
    cols: Vec<Column<u64>>,
    /// By hour and by the ordinals of kind and model in this segment.
    rows: HashMap<(i64, Option<u64>, Option<u64>), Delta>,
}

impl Collector for Taken {
    type Fruit = (HashMap<RowKey, Delta>, u64);
    type Child = TakenSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<TakenSeg> {
        let ff = seg.fast_fields();
        Ok(TakenSeg {
            time: ff.i64(f::STARTED_AT)?,
            kind: ff.str(f::KIND)?,
            model: ff.str(f::MODEL)?,
            has_error: ff.bool(f::HAS_ERROR)?,
            cols: span_cols(seg)?,
            rows: HashMap::new(),
        })
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<std::io::Result<Vec<(RowKey, Delta)>>>) -> tantivy::Result<Self::Fruit> {
        let (mut out, mut segments): (HashMap<RowKey, Delta>, u64) = (HashMap::new(), 0);
        for rows in fruits {
            let rows = rows?;
            segments += u64::from(!rows.is_empty());
            for (k, d) in rows {
                out.entry(k).or_default().merge(&d);
            }
        }
        Ok((out, segments))
    }
}

impl SegmentCollector for TakenSeg {
    type Fruit = std::io::Result<Vec<(RowKey, Delta)>>;
    fn collect(&mut self, doc: DocId, _: tantivy::Score) {
        let ord = |c: &Option<StrColumn>| c.as_ref().and_then(|c| c.term_ords(doc).next());
        let hour = self.time.first(doc).unwrap_or(0).div_euclid(HOUR_MS);
        let d = self.rows.entry((hour, ord(&self.kind), ord(&self.model))).or_default();
        d.count -= 1;
        d.errors -= i64::from(self.has_error.first(doc).unwrap_or(false));
        for (s, c) in d.sums.iter_mut().zip(&self.cols) {
            *s -= c.first(doc).unwrap_or(0) as i128;
        }
    }
    fn harvest(self) -> Self::Fruit {
        let text = |c: &Option<StrColumn>, ord: Option<u64>| -> std::io::Result<Option<String>> {
            let (Some(c), Some(ord)) = (c, ord) else { return Ok(None) };
            let mut s = String::new();
            c.ord_to_str(ord, &mut s)?;
            Ok(Some(s))
        };
        self.rows.iter().map(|((hour, kind, model), d)| Ok((RowKey { hour: *hour, kind: text(&self.kind, *kind)?.unwrap_or_default(), model: text(&self.model, *model)? }, *d))).collect()
    }
}
