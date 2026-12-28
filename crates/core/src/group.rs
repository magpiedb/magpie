//! Sums of spans per group: `Store::aggregate_query` (ANU-53, D395 to D397).
//!
//! "Top 10 users by cost" over 100 M spans has about a million groups. The work is in three steps, the way column
//! engines do a GROUP BY with many groups (Tantivy's terms aggregation for the first step: a table by term ordinal;
//! ClickHouse's two-level aggregation and DuckDB's partitioned aggregation for the third: the merge split by key and
//! run on all threads):
//!
//! 1. Each segment adds its matching spans into groups by a small number: for one key that is a string column, the
//!    term ordinal of the span's value indexes a table (no hash, no allocation per group); for any other key, a
//!    hash of the (time bucket, key) numbers. The count and the sums of the groups are in flat arrays (`Accs`).
//! 2. At the end of a segment its groups get their keys, with one walk of the column's dictionary in ordinal order,
//!    which is the order of the keys. The segment gives a RUN: its groups sorted by key, each key once.
//! 3. The runs are merged by key: cut at a few keys of the largest run into parts, each part merged on a search
//!    thread, the parts in key order. Rows sorted by a count or a sum keep only the first `limit`: a selection, not a
//!    sort of all groups, and only the kept rows get their percentiles.
//!
//! Before (main at `a7a28b49`): one `HashMap` entry with a SipHash and a `Vec` allocation per group in each segment;
//! every group of every segment named with its own `String` and merged into one `HashMap` by its string on ONE
//! thread; then a sort of all groups by key and a second sort by value. The answers are the same: the rule of the
//! rows (`top` below) did not change, and `tests/group_sums.rs` checks every shape against a plain reference.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;

use tantivy::collector::{Collector, SegmentCollector};
use tantivy::columnar::{Column, StrColumn};
use tantivy::query::BitSetDocSet;
use tantivy::schema::{Field, IndexRecordOption, Type, ValueBytes};
use tantivy::{BitSet, DocId, DocSet, Executor, SegmentOrdinal, SegmentReader, Term, TERMINATED};

use crate::percentile::{nearest_rank, Sketch};
use crate::query::{
    ords_to_strings, rollup_plan, AggregateQuery, Filter, GroupBy, GroupKey, GroupRow, GroupSort, GroupSortBy, Metric, Num,
    Order, Percentile,
};
use crate::rollup::HOUR_MS;
use crate::span::f;
use crate::{Error, Result, Store};

type Relevance = tantivy::Score;

/// The key of a group: (bucket, key) with two keys, (key, None) with one.
type Key = (GroupKey, Option<GroupKey>);

/// A string column with more terms than this in a segment groups by hash, not by a table of one slot per term (4
/// bytes each, made at the first matching span). Tantivy's terms aggregation uses its paged table up to the same
/// number (`MAX_NUM_TERMS_FOR_PAGED_MAP`, tantivy 0.27 `term_agg/mod.rs`).
const ORDS_MAX: usize = 8_000_000;

/// Below this many groups in all the runs, one thread merges them: handing work to threads costs more.
const PARALLEL_GROUPS: usize = 50_000;

/// Parts of the merge per search thread: parts of unequal size still keep every thread busy.
const PARTS_PER_THREAD: usize = 4;

/// Segments that grouped by a table of term ordinals, in this process (`testing::ORDS_TABLES`).
pub static ORDS_TABLES: AtomicU64 = AtomicU64::new(0);
/// Merges of all groups that were cut into parts on the search threads, in this process (`testing::PARALLEL_MERGES`).
pub static PARALLEL_MERGES: AtomicU64 = AtomicU64::new(0);

/// Count, exact integer sums and percentiles per group, over matching spans. Rows are sorted by key, or by
/// `q.sort`, then cut to `q.limit`. With `q.then_by`: one row per time bucket and value, and `sort` and `limit`
/// are about the series (`AggregateQuery::then_by`). The doc of `Store::aggregate_query` has the whole rule.
pub(crate) fn aggregate(st: &Store, q: &AggregateQuery) -> Result<Vec<GroupRow>> {
    q.filter.check_depth()?;
    // One call: its queries (the filter and the edges of its hours) share one budget and fuel (gate 4b, D191).
    let (_scope, _) = crate::fast::ask_scope(&st.scan.reader);
    let (filter, metrics) = (&q.filter, &q.metrics);
    let bad = |m: String| Err(Error::InvalidQuery(m));
    if matches!(q.group_by, GroupBy::Time { bucket_ms } if bucket_ms <= 0) {
        return bad("bucket_ms must be > 0".into());
    }
    // The key of the groups, and the time buckets when there are two keys.
    let (time, by) = match (&q.group_by, &q.then_by) {
        (g, None) => (None, g),
        (GroupBy::Time { bucket_ms }, Some(t @ (GroupBy::Field(_) | GroupBy::Attribute(_)))) => (Some(*bucket_ms), t),
        (GroupBy::Time { .. }, Some(t)) => {
            return bad(format!("thenBy must be a field or an attribute, got {}", serde_json::to_string(t).unwrap_or_default()))
        }
        (g, Some(_)) => {
            let g = serde_json::to_string(g).unwrap_or_default();
            return bad(format!("thenBy needs a time bucket in groupBy ({{\"time\": {{\"bucketMs\": ..}}}}), got groupBy {g}"));
        }
    };
    let ps = q.percentiles.iter().map(Percentile::p_e4).collect::<Result<Vec<u32>>>()?;
    // The value columns that the percentiles read (one per `of`), and for each percentile its column.
    let mut vals: Vec<ValCol> = Vec::new();
    let mut val_of = Vec::with_capacity(ps.len());
    for p in &q.percentiles {
        let metric = p.of.unwrap_or(Metric::DurationMs);
        if metric == Metric::ErrorCount {
            return bad("percentile of errorCount: it is a count of spans, not a value of a span".into());
        }
        let i = vals.iter().position(|v| v.metric == metric).unwrap_or_else(|| {
            vals.push(ValCol { metric, exact: false, approx: false });
            vals.len() - 1
        });
        vals[i].exact |= !p.approx;
        vals[i].approx |= p.approx;
        val_of.push(i);
    }
    if let Some(GroupSort { by, .. }) = q.sort {
        let (i, n) = match by {
            GroupSortBy::Count => (0, 1),
            GroupSortBy::Sum(i) => (i, metrics.len()),
            GroupSortBy::Percentile(i) => (i, ps.len()),
        };
        if i >= n {
            let by = serde_json::to_string(&by).unwrap_or_default();
            return bad(format!("sort by {by}: the query has {} metrics and {} percentiles", metrics.len(), ps.len()));
        }
    }
    let (s, ts, packs) = st.all(); // one commit for the rows, the spans of the edges and the packs
    let at = crate::packs::At::new(&s, &packs);
    let n_vals = vals.len();
    let sum = GroupSum { time, by: by.clone(), metrics: metrics.to_vec(), vals, attributes: st.fields.attributes };
    // The saved rows hold sums only: a percentile needs every span.
    let plan = if q.percentiles.is_empty() { rollup_plan(filter, time, by) } else { None };
    let runs: Vec<Run> = match plan {
        None => st.run(&s, &*st.build(&at, filter)?, &sum, true)?,
        Some(plan) => {
            let rows = RollupSum { time, by: by.clone(), metrics: metrics.to_vec() };
            let mut runs = st.run(&ts, &*st.rollup_query(filter, plan.hours)?, &rows, true)?;
            for (from, to) in plan.edges {
                let any_time = Filter { from: None, to: None, ..filter.clone() };
                runs.extend(st.run(&s, &*crate::edge::within(st.build(&at, &any_time)?, from, to), &sum, true)?);
            }
            runs
        }
    };
    let parts = merge_runs(runs, metrics.len(), n_vals, &st.executor)?;
    // A sum that does not fit a row is an error, also in a row that `limit` cuts.
    for part in &parts {
        if let Some(i) = (0..part.len()).find(|&i| part.accs.sums(i).iter().any(|&x| x > u64::MAX as u128)) {
            let (key, key2) = &part.keys[i];
            let key2 = key2.as_ref().map_or(String::new(), |k| format!(", {k:?}"));
            return bad(format!("a sum in group {key:?}{key2} does not fit in 64 bits"));
        }
    }
    let how = Finish { q, ps: &ps, val_of: &val_of };
    if q.then_by.is_none() {
        return Ok(how.one_key(parts));
    }
    Ok(how.two_keys(parts))
}

/// What the rows of a query need from it.
struct Finish<'a> {
    q: &'a AggregateQuery,
    /// The percentiles in ten-thousandths, and the value column of each.
    ps: &'a [u32],
    val_of: &'a [usize],
}

impl Finish<'_> {
    /// Percentile `j` of group `i` (it reorders the kept values of the group).
    fn percentile(&self, accs: &mut Accs, i: usize, j: usize) -> Option<u64> {
        let v = accs.values.get_mut(i)?.as_mut()?.get_mut(self.val_of[j])?;
        if self.q.percentiles[j].approx { v.sketch.percentile(self.ps[j]) } else { nearest_rank(&mut v.all, self.ps[j]) }
    }

    /// The finished group `i`: sums still in 128 bits (the sum of a whole series may not fit a row).
    fn done(&self, accs: &mut Accs, i: usize) -> Done {
        let percentiles = (0..self.ps.len()).map(|j| self.percentile(accs, i, j)).collect();
        Done { count: accs.counts[i], sums: accs.sums(i).to_vec(), percentiles }
    }

    fn row(key: GroupKey, key2: Option<GroupKey>, d: Done) -> GroupRow {
        let sums = d.sums.into_iter().map(|x| x as u64).collect(); // they fit: checked before
        GroupRow { key, key2, count: d.count, sums, percentiles: d.percentiles }
    }

    /// Rows of one key. `parts`: the groups in key order. The rule is `top`'s: by key, or by `sort` with ties in key
    /// order and rows with no value last in both orders; then the first `limit`.
    fn one_key(&self, mut parts: Vec<Run>) -> Vec<GroupRow> {
        let limit = self.q.limit.unwrap_or(usize::MAX);
        // (sort value, part, place in the part): the place in key order is the tie-break of `top`.
        let mut kept: Vec<(Option<u128>, u32, u32)> = Vec::new();
        match self.q.sort {
            None => {
                'all: for (p, part) in parts.iter().enumerate() {
                    for i in 0..part.len() {
                        if kept.len() >= limit {
                            break 'all;
                        }
                        kept.push((None, p as u32, i as u32));
                    }
                }
            }
            Some(GroupSort { by, order }) => {
                let total: usize = parts.iter().map(Run::len).sum();
                kept.reserve(total);
                for (p, part) in parts.iter_mut().enumerate() {
                    for i in 0..part.len() {
                        let v = match by {
                            GroupSortBy::Count => Some(part.accs.counts[i] as u128),
                            GroupSortBy::Sum(j) => Some(part.accs.sums(i)[j]),
                            GroupSortBy::Percentile(j) => self.percentile(&mut part.accs, i, j).map(u128::from),
                        };
                        kept.push((v, p as u32, i as u32));
                    }
                }
                let cmp = |a: &(Option<u128>, u32, u32), b: &(Option<u128>, u32, u32)| {
                    let by_value = match (a.0, b.0) {
                        (Some(x), Some(y)) if order == Order::Desc => y.cmp(&x),
                        (Some(x), Some(y)) => x.cmp(&y),
                        (x, y) => y.is_some().cmp(&x.is_some()), // no value last
                    };
                    by_value.then((a.1, a.2).cmp(&(b.1, b.2)))
                };
                if limit < kept.len() {
                    match limit {
                        0 => kept.clear(),
                        n => {
                            kept.select_nth_unstable_by(n - 1, cmp);
                            kept.truncate(n);
                        }
                    }
                }
                kept.sort_unstable_by(cmp);
            }
        }
        kept.into_iter()
            .map(|(_, p, i)| {
                let part = &mut parts[p as usize];
                let key = std::mem::replace(&mut part.keys[i as usize].0, GroupKey::All); // each place once
                Self::row(key, None, self.done(&mut part.accs, i as usize))
            })
            .collect()
    }

    /// Rows of two keys. A series is one `then_by` value over all buckets: `sort` and `limit` are about the series.
    fn two_keys(&self, parts: Vec<Run>) -> Vec<GroupRow> {
        let mut all = parts.into_iter().reduce(|mut a, b| {
            a.append(b);
            a
        });
        let Some(all) = all.as_mut() else { return vec![] };
        let by_percentile = matches!(self.q.sort, Some(GroupSort { by: GroupSortBy::Percentile(_), .. }));
        // ponytail: sort by an exact percentile copies every kept value once more. Take the rank from one merged list
        // (or from the sketch) if that memory shows up.
        let mut series = Accs::new(all.accs.m, if by_percentile { all.accs.n_vals } else { 0 });
        let mut series_of: HashMap<&GroupKey, usize> = HashMap::new();
        let mut names: Vec<&GroupKey> = Vec::new();
        for (i, (_, key2)) in all.keys.iter().enumerate() {
            let k = key2.as_ref().unwrap_or(&GroupKey::All);
            let s = *series_of.entry(k).or_insert_with(|| {
                names.push(k);
                series.push()
            });
            series.add_copy(s, &all.accs, i);
        }
        let rows: Vec<(GroupKey, Done)> = names.iter().enumerate().map(|(s, k)| ((*k).clone(), self.done(&mut series, s))).collect();
        let place: HashMap<GroupKey, usize> =
            top(rows, self.q.sort, self.q.limit).into_iter().enumerate().map(|(i, (k, _))| (k, i)).collect();
        let mut rows: Vec<(usize, GroupRow)> = Vec::new();
        for i in 0..all.len() {
            let (key, key2) = std::mem::replace(&mut all.keys[i], (GroupKey::All, None));
            if let Some(&p) = key2.as_ref().and_then(|k| place.get(k)) {
                rows.push((p, Self::row(key, key2, self.done(&mut all.accs, i))));
            }
        }
        rows.sort_by(|a, b| a.1.key.cmp(&b.1.key).then(a.0.cmp(&b.0)));
        rows.into_iter().map(|(_, r)| r).collect()
    }
}

/// A value column that percentiles read, and what to keep of it.
#[derive(Clone, Copy)]
struct ValCol {
    metric: Metric,
    /// Keep every value (exact percentiles).
    exact: bool,
    /// Keep a sketch of the values (approximate percentiles).
    approx: bool,
}

/// The values of one column, of the spans of a group that have one.
#[derive(Clone, Default)]
struct Values {
    /// Every one, if `ValCol::exact`.
    all: Vec<u64>,
    /// A sketch, if `ValCol::approx`.
    sketch: Sketch,
}

/// What groups collect, in flat arrays: the groups of a segment by slot, or of a run by place.
#[derive(Default)]
struct Accs {
    /// Sums per group.
    m: usize,
    /// Value columns of the percentiles. 0: `values` stays empty.
    n_vals: usize,
    counts: Vec<u64>,
    /// `m` per group.
    sums: Vec<u128>,
    /// One per group when `n_vals` > 0: the values of each column, None while no span of the group has one. One
    /// pointer wide, so a group of a sums-only query stays small (group by trace: many groups).
    #[allow(clippy::box_collection)]
    values: Vec<Option<Box<Vec<Values>>>>,
}

impl Accs {
    fn new(m: usize, n_vals: usize) -> Accs {
        Accs { m, n_vals, ..Default::default() }
    }

    fn with_capacity(m: usize, n_vals: usize, n: usize) -> Accs {
        Accs { m, n_vals, counts: Vec::with_capacity(n), sums: Vec::with_capacity(n * m), values: Vec::with_capacity(if n_vals > 0 { n } else { 0 }) }
    }

    fn sums(&self, i: usize) -> &[u128] {
        &self.sums[i * self.m..(i + 1) * self.m]
    }

    /// A new empty group; its slot.
    fn push(&mut self) -> usize {
        self.counts.push(0);
        self.sums.resize(self.sums.len() + self.m, 0);
        if self.n_vals > 0 {
            self.values.push(None);
        }
        self.counts.len() - 1
    }

    /// Moves group `i` of `o` to the end (its values go: each group is taken once).
    fn take_from(&mut self, o: &mut Accs, i: usize) {
        self.counts.push(o.counts[i]);
        self.sums.extend_from_slice(o.sums(i));
        if self.n_vals > 0 {
            self.values.push(o.values[i].take());
        }
    }

    /// Adds group `i` of `o` into group `j` (its values go).
    fn add_from(&mut self, j: usize, o: &mut Accs, i: usize) {
        self.counts[j] += o.counts[i];
        let m = self.m;
        self.sums[j * m..(j + 1) * m].iter_mut().zip(&o.sums[i * m..(i + 1) * m]).for_each(|(a, b)| *a += b);
        if self.n_vals > 0 {
            merge_values(&mut self.values[j], o.values[i].take());
        }
    }

    /// Adds group `i` of `o` into group `j`, and a copy of its values when this one keeps values.
    fn add_copy(&mut self, j: usize, o: &Accs, i: usize) {
        self.counts[j] += o.counts[i];
        let m = self.m;
        self.sums[j * m..(j + 1) * m].iter_mut().zip(o.sums(i)).for_each(|(a, b)| *a += b);
        if self.n_vals > 0 {
            merge_values(&mut self.values[j], o.values.get(i).cloned().flatten());
        }
    }

    /// The groups from `at` on.
    fn split_off(&mut self, at: usize) -> Accs {
        Accs {
            m: self.m,
            n_vals: self.n_vals,
            counts: self.counts.split_off(at),
            sums: self.sums.split_off(at * self.m),
            values: if self.n_vals > 0 { self.values.split_off(at) } else { vec![] },
        }
    }

    fn append(&mut self, mut o: Accs) {
        self.counts.append(&mut o.counts);
        self.sums.append(&mut o.sums);
        self.values.append(&mut o.values);
    }
}

#[allow(clippy::box_collection)]
fn merge_values(to: &mut Option<Box<Vec<Values>>>, from: Option<Box<Vec<Values>>>) {
    match (to, from) {
        (Some(vs), Some(o)) => vs.iter_mut().zip(*o).for_each(|(v, o)| {
            v.all.extend(o.all);
            v.sketch.merge(o.sketch);
        }),
        (vs @ None, o) => *vs = o,
        (Some(_), None) => {}
    }
}

/// Groups sorted by key, each key once, with what they collected.
#[derive(Default)]
pub(crate) struct Run {
    keys: Vec<Key>,
    accs: Accs,
}

impl Run {
    fn with_capacity(m: usize, n_vals: usize, n: usize) -> Run {
        Run { keys: Vec::with_capacity(n), accs: Accs::with_capacity(m, n_vals, n) }
    }

    fn len(&self) -> usize {
        self.keys.len()
    }

    fn split_off(&mut self, at: usize) -> Run {
        Run { keys: self.keys.split_off(at), accs: self.accs.split_off(at) }
    }

    /// `o` after this run: its keys must all be greater.
    fn append(&mut self, mut o: Run) {
        self.keys.append(&mut o.keys);
        self.accs.append(o.accs);
    }
}

/// One run of two: a merge by key.
fn merge2(a: Run, b: Run) -> Run {
    let mut out = Run::with_capacity(a.accs.m, a.accs.n_vals, a.len() + b.len());
    let (mut a_accs, mut b_accs) = (a.accs, b.accs);
    let (mut ak, mut bk) = (a.keys.into_iter().peekable(), b.keys.into_iter().peekable());
    let (mut i, mut j) = (0, 0);
    loop {
        let ord = match (ak.peek(), bk.peek()) {
            (Some(x), Some(y)) => x.cmp(y),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => break,
        };
        match ord {
            Ordering::Less => {
                out.keys.extend(ak.next());
                out.accs.take_from(&mut a_accs, i);
                i += 1;
            }
            Ordering::Greater => {
                out.keys.extend(bk.next());
                out.accs.take_from(&mut b_accs, j);
                j += 1;
            }
            Ordering::Equal => {
                out.keys.extend(ak.next());
                bk.next();
                out.accs.take_from(&mut a_accs, i);
                out.accs.add_from(out.keys.len() - 1, &mut b_accs, j);
                i += 1;
                j += 1;
            }
        }
    }
    out
}

/// All runs as one: merged two by two, so each group moves once per round (log2 of the runs).
fn merge_all(mut runs: Vec<Run>) -> Option<Run> {
    while runs.len() > 1 {
        let mut next = Vec::with_capacity(runs.len().div_ceil(2));
        let mut it = runs.into_iter();
        while let Some(a) = it.next() {
            next.push(match it.next() {
                Some(b) => merge2(a, b),
                None => a,
            });
        }
        runs = next;
    }
    runs.pop()
}

/// The runs of all segments as parts in key order: every group of the query once, with all it collected. Many
/// groups: the key range is cut at keys of the largest run, and each part is merged on a search thread.
fn merge_runs(mut runs: Vec<Run>, m: usize, n_vals: usize, exec: &Executor) -> Result<Vec<Run>> {
    runs.retain(|r| r.len() > 0);
    let total: usize = runs.iter().map(Run::len).sum();
    let threads = match exec {
        Executor::ThreadPool(_) => crate::store::search_threads(),
        Executor::SingleThread => 1,
    };
    if runs.len() <= 1 || total < PARALLEL_GROUPS || threads < 2 {
        return Ok(merge_all(runs).into_iter().collect());
    }
    let n_parts = threads * PARTS_PER_THREAD;
    let big = runs.iter().max_by_key(|r| r.len()).expect("two runs or more");
    let mut cuts: Vec<Key> = (1..n_parts).map(|p| big.keys[big.len() * p / n_parts].clone()).collect();
    cuts.dedup();
    let mut pieces: Vec<Vec<Run>> = (0..=cuts.len()).map(|_| Vec::new()).collect();
    for mut run in runs {
        let at: Vec<usize> = cuts.iter().map(|c| run.keys.partition_point(|k| k < c)).collect();
        for p in (0..cuts.len()).rev() {
            let tail = run.split_off(at[p]);
            if tail.len() > 0 {
                pieces[p + 1].push(tail);
            }
        }
        if run.len() > 0 {
            pieces[0].push(run);
        }
    }
    PARALLEL_MERGES.fetch_add(1, Relaxed);
    let parts = exec.map(|piece: Vec<Run>| Ok(merge_all(piece)), pieces.into_iter())?;
    debug_assert!(parts.iter().flatten().all(|r| r.accs.m == m && r.accs.n_vals == n_vals));
    Ok(parts.into_iter().flatten().collect())
}

/// A finished group: sums still in 128 bits (the sum of a whole series may not fit a row).
struct Done {
    count: u64,
    sums: Vec<u128>,
    percentiles: Vec<Option<u64>>,
}

/// Rows by key, then by `sort` (ties stay in key order; rows with no value last in both orders), cut to `limit`.
/// The rule of the rows; `Finish::one_key` keeps it without the sort of every group by key.
fn top(mut rows: Vec<(GroupKey, Done)>, sort: Option<GroupSort>, limit: Option<usize>) -> Vec<(GroupKey, Done)> {
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    if let Some(GroupSort { by, order }) = sort {
        let v = |d: &Done| match by {
            GroupSortBy::Count => Some(d.count as u128),
            GroupSortBy::Sum(i) => Some(d.sums[i]),
            GroupSortBy::Percentile(i) => d.percentiles[i].map(u128::from),
        };
        // stable: ties stay in key order
        rows.sort_by(|a, b| match (v(&a.1), v(&b.1)) {
            (Some(x), Some(y)) if order == Order::Desc => y.cmp(&x),
            (Some(x), Some(y)) => x.cmp(&y),
            (x, y) => y.is_some().cmp(&x.is_some()), // no value last
        });
    }
    if let Some(n) = limit {
        rows.truncate(n);
    }
    rows
}

pub(crate) enum SegKey {
    All,
    Str(StrColumn),
    /// The segment has no value for the grouped field.
    Absent,
    /// started_at (ms) and the bucket width.
    Time(Column<i64>, i64),
    /// The hour number of a saved-sum row and the bucket width (a whole number of hours).
    Hours(Column<i64>, i64),
    /// An attribute path. There is no column: the groups are made at the end of the segment, from the list of
    /// spans of each value of the path (`GroupSumSeg::by_attribute`). `path`: what the terms of those values start
    /// with (the path and a 0 byte).
    Attr { inv: Arc<tantivy::InvertedIndexReader>, path: Vec<u8> },
}

/// The group of a document in its segment: (time bucket, key). A term ordinal, a bucket index as bits, the index of
/// an attribute value, or None for "no value". With one key the time part is `Some(0)`.
type Local = (Option<u64>, Option<u64>);

impl SegKey {
    /// `attributes`: the attributes field of a segment of spans. None: the segment holds saved-sum rows.
    fn open(seg: &SegmentReader, g: &GroupBy, attributes: Option<Field>) -> tantivy::Result<SegKey> {
        let ff = seg.fast_fields();
        Ok(match (g, attributes) {
            (GroupBy::All, _) => SegKey::All,
            (GroupBy::Field(sf), _) => ff.str(sf.name())?.map_or(SegKey::Absent, SegKey::Str),
            (GroupBy::Attribute(path), Some(field)) => SegKey::Attr {
                inv: seg.inverted_index(field)?,
                path: Term::from_field_json_path(field, path, true).serialized_value_bytes().to_vec(),
            },
            (GroupBy::Attribute(_), None) => SegKey::Absent, // a saved-sum row has no attributes
            (GroupBy::Time { bucket_ms }, None) => SegKey::Hours(ff.i64(f::RU_HOUR)?, *bucket_ms),
            (GroupBy::Time { bucket_ms }, Some(_)) => SegKey::Time(ff.i64(f::STARTED_AT)?, *bucket_ms),
        })
    }

    /// The time buckets of a query with two keys.
    fn open_time(seg: &SegmentReader, time: Option<i64>, attributes: Option<Field>) -> tantivy::Result<Option<SegKey>> {
        time.map(|bucket_ms| SegKey::open(seg, &GroupBy::Time { bucket_ms }, attributes)).transpose()
    }

    /// The group of a document (the first one, for a field with many values).
    fn one(&self, doc: DocId) -> Option<u64> {
        match self {
            SegKey::All => Some(0),
            SegKey::Str(c) => c.term_ords(doc).next(),
            SegKey::Absent | SegKey::Attr { .. } => None,
            SegKey::Time(c, b) => c.first(doc).map(|t| t.div_euclid(*b) as u64),
            SegKey::Hours(c, b) => c.first(doc).map(|h| (h as i128 * HOUR_MS as i128).div_euclid(*b as i128) as i64 as u64),
        }
    }

    /// Calls `f` with every group of a document: one, or one per value of a field with many values (tags).
    fn each(&self, doc: DocId, mut f: impl FnMut(Option<u64>)) {
        let SegKey::Str(c) = self else { return f(self.one(doc)) };
        let mut ords = c.term_ords(doc);
        match (ords.next(), ords.next()) {
            (first, None) => f(first),
            (first, second) => {
                // A value given twice on one span counts once.
                let mut all: Vec<u64> = first.into_iter().chain(second).chain(ords).collect();
                all.sort_unstable();
                all.dedup();
                all.into_iter().for_each(|ord| f(Some(ord)));
            }
        }
    }

    /// The keys of these groups of the segment. `values`: the values of an attribute path, by their index.
    fn names(&self, mut locals: Vec<Option<u64>>, values: &[GroupKey]) -> HashMap<Option<u64>, GroupKey> {
        locals.sort_unstable();
        locals.dedup();
        let named = |name: &dyn Fn(u64) -> GroupKey| locals.iter().map(|k| (*k, k.map_or(GroupKey::Missing, name))).collect();
        match self {
            SegKey::All => named(&|_| GroupKey::All),
            SegKey::Absent => named(&|_| GroupKey::Missing),
            // bucket start = index * width; in i128 because it can be below i64::MIN. Clamp: the first bucket.
            SegKey::Time(_, b) | SegKey::Hours(_, b) => named(&|k| GroupKey::Time((k as i64 as i128 * *b as i128).max(i64::MIN as i128) as i64)),
            SegKey::Attr { .. } => named(&|k| values[k as usize].clone()),
            SegKey::Str(col) => {
                let ords: Vec<u64> = locals.iter().flatten().copied().collect(); // sorted: None comes first
                let names = ords_to_strings(col, &ords);
                let mut out: HashMap<Option<u64>, GroupKey> = ords.into_iter().map(Some).zip(names.into_iter().map(GroupKey::Str)).collect();
                if locals.first() == Some(&None) {
                    out.insert(None, GroupKey::Missing);
                }
                out
            }
        }
    }
}

/// The key of an attribute term: its value bytes (`[type][value]`). None: not a string, a number or a boolean.
pub(crate) fn attr_key(value: &[u8]) -> Option<GroupKey> {
    let v = ValueBytes::wrap(value);
    Some(match Type::from_code(*value.first()?)? {
        Type::Str => GroupKey::Str(v.as_str()?.to_string()),
        Type::Bool => GroupKey::Bool(v.as_bool()?),
        Type::I64 => GroupKey::Num(Num::Int(v.as_i64()?)),
        Type::U64 => GroupKey::Num(Num::UInt(v.as_u64()?)),
        Type::F64 => GroupKey::Num(Num::Float(v.as_f64()?)),
        _ => return None,
    })
}

/// A hasher for the group numbers of one segment (`Local`): FxHash (the multiply-rotate hash of rustc and Firefox).
/// The numbers are term ordinals and bucket indexes of the store's own columns, not text of a caller.
#[derive(Default, Clone, Copy)]
struct Fx(u64);

impl Hasher for Fx {
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes.chunks(8) {
            let mut w = [0u8; 8];
            w[..b.len()].copy_from_slice(b);
            self.write_u64(u64::from_le_bytes(w));
        }
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
    fn write_u8(&mut self, n: u8) {
        self.write_u64(n as u64)
    }
    fn write_u32(&mut self, n: u32) {
        self.write_u64(n as u64)
    }
    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64)
    }
    fn write_isize(&mut self, n: isize) {
        self.write_u64(n as u64)
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

type FxMap<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;

/// The slot of each group of a segment.
enum Table {
    /// One key, a string column: `slot_of[ord]` is the slot + 1 of that value (0: none yet), made at the first
    /// matching span (calloc: the system gives zero pages, so a segment pays for the pages its values touch).
    /// `ords[slot]`: the ordinal of each slot, `NO_ORD` for the group of spans with no value (`missing`).
    Ords { slot_of: Vec<u32>, ords: Vec<u64>, missing: Option<u32> },
    /// Any other key: the slot of each (time bucket, key) number, and the number of each slot.
    Map { slot_of: FxMap<Local, u32>, locals: Vec<Local> },
}

const NO_ORD: u64 = u64::MAX;

impl Table {
    fn new(time: Option<&SegKey>, key: &SegKey) -> Table {
        match (time, key) {
            (None, SegKey::Str(c)) if c.num_terms() <= ORDS_MAX => Table::Ords { slot_of: vec![], ords: vec![], missing: None },
            _ => Table::Map { slot_of: FxMap::default(), locals: vec![] },
        }
    }

    /// The slot of group `local`, made in `accs` if new. Only for `Map`.
    fn map_slot(slot_of: &mut FxMap<Local, u32>, locals: &mut Vec<Local>, accs: &mut Accs, local: Local) -> usize {
        *slot_of.entry(local).or_insert_with(|| {
            locals.push(local);
            accs.push() as u32
        }) as usize
    }
}

/// The groups of a `Map` table as a run: named (`SegKey::names`), sorted by key, two slots with one key as one
/// group (never for one segment today, but merging is always right).
fn map_run(time: Option<&SegKey>, key: &SegKey, values: &[GroupKey], locals: &[Local], mut accs: Accs) -> Run {
    let times = time.map(|t| t.names(locals.iter().map(|l| l.0).collect(), &[]));
    let keys = key.names(locals.iter().map(|l| l.1).collect(), values);
    let mut named: Vec<(Key, usize)> = locals
        .iter()
        .enumerate()
        .map(|(s, (t, k))| {
            let name = match &times {
                None => (keys[k].clone(), None),
                Some(times) => (times[t].clone(), Some(keys[k].clone())),
            };
            (name, s)
        })
        .collect();
    named.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut run = Run::with_capacity(accs.m, accs.n_vals, named.len());
    for (k, s) in named {
        if run.keys.last() == Some(&k) {
            run.accs.add_from(run.keys.len() - 1, &mut accs, s);
        } else {
            run.keys.push(k);
            run.accs.take_from(&mut accs, s);
        }
    }
    run
}

/// The groups of an `Ords` table as a run: the slots in the order of their ordinals (the order of the values),
/// named by one walk of the dictionary. The group with no value comes first (`GroupKey::Missing` < `Str`).
fn ords_run(col: &StrColumn, slot_of: &[u32], ords: &[u64], missing: Option<u32>, mut accs: Accs) -> tantivy::Result<Run> {
    ORDS_TABLES.fetch_add(1, Relaxed);
    let named = ords.len() - usize::from(missing.is_some());
    let order: Vec<(u64, u32)> = if named.saturating_mul(8) >= slot_of.len() {
        // many groups: a walk of the table is cheaper than a sort
        slot_of.iter().enumerate().filter(|(_, s)| **s != 0).map(|(o, s)| (o as u64, s - 1)).collect()
    } else {
        let mut v: Vec<(u64, u32)> = ords.iter().enumerate().filter(|(_, o)| **o != NO_ORD).map(|(s, o)| (*o, s as u32)).collect();
        v.sort_unstable();
        v
    };
    let mut run = Run::with_capacity(accs.m, accs.n_vals, ords.len());
    if let Some(s) = missing {
        run.keys.push((GroupKey::Missing, None));
        run.accs.take_from(&mut accs, s as usize);
    }
    let sorted: Vec<u64> = order.iter().map(|x| x.0).collect();
    let found = col.dictionary().sorted_ords_to_term_cb(&sorted, |b| run.keys.push((GroupKey::Str(String::from_utf8_lossy(b).into_owned()), None)))?;
    if !found || run.keys.len() != ords.len() {
        return Err(tantivy::TantivyError::InternalError("a term ordinal is missing from its own dictionary".into()));
    }
    for &(_, s) in &order {
        run.accs.take_from(&mut accs, s as usize);
    }
    Ok(run)
}

/// Count + exact sums per group, and the values for percentiles.
struct GroupSum {
    /// The width of the time buckets of a query with two keys. None: one key.
    time: Option<i64>,
    /// The key of the groups: `group_by`, or `then_by` when the query has one.
    by: GroupBy,
    metrics: Vec<Metric>,
    vals: Vec<ValCol>,
    attributes: Field,
}

/// A span column that a metric sums.
enum SumCol {
    U64(Column<u64>),
    /// true counts 1
    Bool(Column<bool>),
}

/// Adds a span to a group.
fn add_span(accs: &mut Accs, slot: usize, doc: DocId, cols: &[SumCol], vals: &[(Column<u64>, ValCol)]) {
    accs.counts[slot] += 1;
    let base = slot * accs.m;
    for (sum, col) in accs.sums[base..base + accs.m].iter_mut().zip(cols) {
        *sum += match col {
            SumCol::U64(c) => c.first(doc).unwrap_or(0) as u128,
            SumCol::Bool(c) => c.first(doc).unwrap_or(false) as u128,
        };
    }
    for (i, (col, keep)) in vals.iter().enumerate() {
        if let Some(v) = col.first(doc).or(keep.metric.none_is_zero().then_some(0)) {
            let vs = &mut accs.values[slot].get_or_insert_with(|| Box::new(vec![Values::default(); vals.len()]))[i];
            if keep.exact {
                vs.all.push(v);
            }
            if keep.approx {
                vs.sketch.add(v);
            }
        }
    }
}

struct GroupSumSeg {
    time: Option<SegKey>,
    key: SegKey,
    /// The matching spans, when the key is an attribute: their groups are made in `harvest`.
    docs: Option<BitSet>,
    cols: Vec<SumCol>,
    /// The value columns, when percentiles are asked for.
    vals: Vec<(Column<u64>, ValCol)>,
    table: Table,
    accs: Accs,
}

impl Collector for GroupSum {
    type Fruit = Vec<Run>;
    type Child = GroupSumSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<GroupSumSeg> {
        let ff = seg.fast_fields();
        let key = SegKey::open(seg, &self.by, Some(self.attributes))?;
        let time = SegKey::open_time(seg, self.time, Some(self.attributes))?;
        let cols = self
            .metrics
            .iter()
            .map(|m| match m {
                Metric::ErrorCount => Ok(SumCol::Bool(ff.bool(m.name())?)),
                _ => Ok(SumCol::U64(ff.u64(m.name())?)),
            })
            .collect::<tantivy::Result<Vec<_>>>()?;
        let vals = self.vals.iter().map(|v| Ok((ff.u64(v.metric.name())?, *v))).collect::<tantivy::Result<Vec<_>>>()?;
        Ok(GroupSumSeg {
            docs: matches!(key, SegKey::Attr { .. }).then(|| BitSet::with_max_value(seg.max_doc())),
            table: Table::new(time.as_ref(), &key),
            accs: Accs::new(self.metrics.len(), self.vals.len()),
            time,
            key,
            cols,
            vals,
        })
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<tantivy::Result<Run>>) -> tantivy::Result<Vec<Run>> {
        let mut out = Vec::with_capacity(fruits.len());
        for fr in fruits {
            let run = fr?;
            if run.len() > 0 {
                out.push(run);
            }
        }
        Ok(out)
    }
}

impl GroupSumSeg {
    /// The groups of the matching spans `docs` by the values of an attribute path. One term per value: its list
    /// of spans gives the group of each matching span in it. A span in no list has no value.
    fn by_attribute(&mut self, docs: BitSet) -> tantivy::Result<Vec<GroupKey>> {
        let GroupSumSeg { time, key: SegKey::Attr { inv, path }, table: Table::Map { slot_of, locals }, accs, cols, vals, .. } = self else {
            return Ok(vec![]);
        };
        let time = |doc: DocId| time.as_ref().map_or(Some(0), |t| t.one(doc));
        let mut values = Vec::new();
        let mut rest = docs.clone();
        if docs.len() > 0 {
            // The terms of the path: `[path]\0[type][value]`. A longer path goes on with the byte 1 in place of the 0.
            let mut end = path.clone();
            *end.last_mut().expect("a path ends with a 0 byte") = 1;
            let mut terms = inv.terms().range().ge(&*path).lt(&end).into_stream()?;
            while terms.advance() {
                let Some(key) = attr_key(&terms.key()[path.len()..]) else { continue };
                let mut spans = inv.read_postings_from_terminfo(terms.value(), IndexRecordOption::Basic)?;
                let mut doc = spans.doc();
                while doc != TERMINATED {
                    if docs.contains(doc) {
                        rest.remove(doc);
                        let slot = Table::map_slot(slot_of, locals, accs, (time(doc), Some(values.len() as u64)));
                        add_span(accs, slot, doc, cols, vals);
                    }
                    doc = spans.advance();
                }
                values.push(key);
            }
        }
        let mut rest = BitSetDocSet::from(rest);
        while rest.doc() != TERMINATED {
            let doc = rest.doc();
            let slot = Table::map_slot(slot_of, locals, accs, (time(doc), None));
            add_span(accs, slot, doc, cols, vals);
            rest.advance();
        }
        Ok(values)
    }
}

impl SegmentCollector for GroupSumSeg {
    type Fruit = tantivy::Result<Run>;
    fn collect(&mut self, doc: DocId, _: Relevance) {
        let GroupSumSeg { time, key, docs, cols, vals, table, accs } = self;
        if let Some(docs) = docs {
            docs.insert(doc);
            return;
        }
        match table {
            Table::Ords { slot_of, ords, missing } => {
                let SegKey::Str(col) = &*key else { unreachable!("an ordinal table is made for a string column only") };
                if slot_of.is_empty() {
                    *slot_of = vec![0; col.num_terms()];
                }
                key.each(doc, |k| {
                    let slot = match k {
                        Some(o) => {
                            let s = &mut slot_of[o as usize];
                            if *s == 0 {
                                ords.push(o);
                                *s = accs.push() as u32 + 1;
                            }
                            (*s - 1) as usize
                        }
                        None => *missing.get_or_insert_with(|| {
                            ords.push(NO_ORD);
                            accs.push() as u32
                        }) as usize,
                    };
                    add_span(accs, slot, doc, cols, vals);
                });
            }
            Table::Map { slot_of, locals } => {
                let t = time.as_ref().map_or(Some(0), |t| t.one(doc));
                key.each(doc, |k| {
                    let slot = Table::map_slot(slot_of, locals, accs, (t, k));
                    add_span(accs, slot, doc, cols, vals);
                });
            }
        }
    }
    fn harvest(mut self) -> tantivy::Result<Run> {
        let values = match self.docs.take() {
            Some(docs) => self.by_attribute(docs)?,
            None => vec![],
        };
        match (&self.table, &self.key) {
            (Table::Ords { slot_of, ords, missing }, SegKey::Str(col)) => ords_run(col, slot_of, ords, *missing, self.accs),
            (Table::Map { locals, .. }, _) => Ok(map_run(self.time.as_ref(), &self.key, &values, locals, self.accs)),
            (Table::Ords { .. }, _) => unreachable!("an ordinal table is made for a string column only"),
        }
    }
}

/// Count and sums per group over saved-sum rows (rollup.rs): the same answer as `GroupSum` over their spans.
struct RollupSum {
    time: Option<i64>,
    by: GroupBy,
    metrics: Vec<Metric>,
}

struct RollupSumSeg {
    time: Option<SegKey>,
    key: SegKey,
    count: Column<u64>,
    errors: Column<u64>,
    /// (low, high) 64 bits of the saved sums (`rollup::values`).
    sums: Vec<(Column<u64>, Column<u64>)>,
    metrics: Vec<Metric>,
    slot_of: FxMap<Local, u32>,
    locals: Vec<Local>,
    accs: Accs,
}

impl Collector for RollupSum {
    type Fruit = Vec<Run>;
    type Child = RollupSumSeg;
    fn for_segment(&self, _: SegmentOrdinal, seg: &SegmentReader) -> tantivy::Result<RollupSumSeg> {
        let ff = seg.fast_fields();
        let sums = crate::rollup::sum_cols(seg)?;
        Ok(RollupSumSeg {
            time: SegKey::open_time(seg, self.time, None)?,
            key: SegKey::open(seg, &self.by, None)?,
            count: ff.u64(f::RU_COUNT)?,
            errors: ff.u64(f::RU_ERRORS)?,
            sums,
            metrics: self.metrics.clone(),
            slot_of: FxMap::default(),
            locals: vec![],
            accs: Accs::new(self.metrics.len(), 0),
        })
    }
    fn requires_scoring(&self) -> bool {
        false
    }
    fn merge_fruits(&self, fruits: Vec<Run>) -> tantivy::Result<Vec<Run>> {
        Ok(fruits.into_iter().filter(|r| r.len() > 0).collect())
    }
}

impl SegmentCollector for RollupSumSeg {
    type Fruit = Run;
    fn collect(&mut self, doc: DocId, _: Relevance) {
        let sum = |i: usize| -> u128 {
            let (lo, hi) = &self.sums[i];
            (hi.first(doc).unwrap_or(0) as u128) << 64 | lo.first(doc).unwrap_or(0) as u128
        };
        let vals: Vec<u128> = self
            .metrics
            .iter()
            .map(|m| match m {
                Metric::ErrorCount => self.errors.first(doc).unwrap_or(0) as u128,
                m => m.saved().iter().map(|&i| sum(i)).sum(),
            })
            .collect();
        let count = self.count.first(doc).unwrap_or(0);
        let group = (self.time.as_ref().map_or(Some(0), |t| t.one(doc)), self.key.one(doc));
        let slot = Table::map_slot(&mut self.slot_of, &mut self.locals, &mut self.accs, group);
        self.accs.counts[slot] += count;
        let m = self.accs.m;
        self.accs.sums[slot * m..(slot + 1) * m].iter_mut().zip(vals).for_each(|(a, b)| *a += b);
    }
    fn harvest(self) -> Run {
        map_run(self.time.as_ref(), &self.key, &[], &self.locals, self.accs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run of string keys with counts and one sum, sorted and each key once.
    fn run(items: &[(&str, u64, u128)]) -> Run {
        let mut r = Run::with_capacity(1, 0, items.len());
        let mut items = items.to_vec();
        items.sort_by(|a, b| a.0.cmp(b.0));
        for (k, c, s) in items {
            r.keys.push((GroupKey::Str(k.to_string()), None));
            r.accs.counts.push(c);
            r.accs.sums.push(s);
        }
        r
    }

    fn flat(parts: Vec<Run>) -> Vec<(String, u64, u128)> {
        let mut out = vec![];
        for p in parts {
            for (i, (k, _)) in p.keys.iter().enumerate() {
                let GroupKey::Str(k) = k else { panic!("{k:?}") };
                out.push((k.clone(), p.accs.counts[i], p.accs.sums[i]));
            }
        }
        out
    }

    /// A random generator with no crate: xorshift.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    /// The merge of runs, on one thread and cut into parts on the threads, gives every key once in key order with
    /// all it collected: against a `BTreeMap` of the same groups.
    #[test]
    fn the_merge_of_runs_is_the_sum_of_the_groups() {
        let pool = Executor::multi_thread(4, "group-test-").unwrap();
        for (seed, runs, keys, per_run) in [(1, 1, 10, 5), (2, 3, 5, 5), (3, 40, 2_000, 1_500), (4, 9, 200_000, 30_000), (5, 2, 70_000, 60_000)] {
            let mut rng = Rng(u64::wrapping_mul(seed, 0x9E37_79B9_7F4A_7C15));
            let mut want: std::collections::BTreeMap<String, (u64, u128)> = Default::default();
            let mut all = vec![];
            for _ in 0..runs {
                let mut one: std::collections::BTreeMap<String, (u64, u128)> = Default::default();
                for _ in 0..per_run {
                    let k = format!("user_{}", rng.next() % keys);
                    let (c, s) = (rng.next() % 5 + 1, (rng.next() % 1_000) as u128);
                    let e = one.entry(k.clone()).or_default();
                    e.0 += c;
                    e.1 += s;
                    let w = want.entry(k).or_default();
                    w.0 += c;
                    w.1 += s;
                }
                let items: Vec<(&str, u64, u128)> = one.iter().map(|(k, (c, s))| (k.as_str(), *c, *s)).collect();
                all.push(run(&items));
            }
            let want: Vec<(String, u64, u128)> = want.into_iter().map(|(k, (c, s))| (k, c, s)).collect();
            let copy = |r: &Run| Run { keys: r.keys.clone(), accs: Accs { m: 1, n_vals: 0, counts: r.accs.counts.clone(), sums: r.accs.sums.clone(), values: vec![] } };
            let again: Vec<Run> = all.iter().map(copy).collect();
            let parts = merge_runs(all, 1, 0, &pool).unwrap();
            if want.len() >= PARALLEL_GROUPS && runs > 1 {
                assert!(parts.len() > 1, "seed {seed}: the merge was not cut into parts");
            }
            assert_eq!(flat(parts), want, "seed {seed}, on the threads");
            assert_eq!(flat(merge_runs(again, 1, 0, &Executor::single_thread()).unwrap()), want, "seed {seed}, one thread");
        }
    }

    #[test]
    fn no_runs_merge_to_no_parts() {
        let pool = Executor::multi_thread(2, "group-test-").unwrap();
        assert!(merge_runs(vec![], 1, 0, &pool).unwrap().is_empty());
        assert!(merge_runs(vec![Run::with_capacity(1, 0, 0)], 1, 0, &pool).unwrap().is_empty());
    }
}
