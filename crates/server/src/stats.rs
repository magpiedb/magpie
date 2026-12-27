//! `POST /v1/traces/stats`: the numbers of the viewer's summary strip (D-ui-4). For the traces of a trace query:
//! how many failed, the typical and the slow duration, the tokens and the cost, and per time bucket the count of
//! traces (and of failed ones), their tokens and their cost; and how many match, when all of them were read. Read-only. The
//! engine has no sum per trace, so this reads the numbers of the newest matching traces, at most `MAX_TRACES`, from
//! their columns (`internals::TraceReader`): the traces that `Store::find_traces` gives, with no string of a row (F194).
//! All of one call is of one commit.
//!
//! The work is bounded before it runs (D-ui-9): the traces are read newest first in time windows that double
//! (`FIRST_WINDOW`, then 2, 4, 8 ... times it), back from the newest trace of the store, and in each window every span
//! condition of the query gets the window's start as its lowest start time. That bound changes no answer (every span of
//! a trace that starts in the window starts at or after the window's start), and it keeps the engine's joins and counts
//! to the spans and traces of the windows read. The reading stops at `MAX_TRACES`: a store with more matches does no
//! more work.
//!
//! Each window is a whole query plan, and a plan with a join is dear (a `contains` walks the word list). So for a query
//! with a join the first windows are read as one: up to and with the first one that holds `MAX_TRACES` traces, whatever
//! they match (`TraceReader::window_of`), or all of them when none does. The reading can never stop before that window,
//! as the smaller ones hold fewer traces than the cap: the traces read, the matches counted and the answer are the same,
//! `complete` too.

use magpiedb::internals::{TraceNumbers, TraceReader};
use magpiedb::{Error, Filter, Store, TraceFilter, TraceQuery};
use serde::{Deserialize, Serialize};

/// The most traces one call reads (the newest ones). More matching traces: `complete` is false, `count` is none, and
/// every number is of the newest `MAX_TRACES`.
pub const MAX_TRACES: usize = 100_000;
/// The first time window, back from the query's end (or now): one minute.
const FIRST_WINDOW: i64 = 60_000;
/// Bars when the request names none, and the fewest and the most it may ask for. Two at least: a window that holds
/// the epoch (1970) is always cut there, whatever the width.
pub const DEFAULT_BARS: u32 = 48;
pub const MIN_BARS: u32 = 2;
pub const MAX_BARS: u32 = 200;

/// The request: the conditions of a trace query (as for `/v1/traces/find`; its `limit`, `cursor`, `sort` and
/// `previewChars` are not used) and the number of bars of the time chart.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StatsIn {
    /// `null`: no conditions, as a query that is left out (README "Query API").
    #[serde(default, deserialize_with = "null_default")]
    pub query: TraceQuery,
    #[serde(default)]
    pub bars: Option<u32>,
}

fn null_default<'de, D: serde::Deserializer<'de>>(d: D) -> Result<TraceQuery, D::Error> {
    Ok(Option::deserialize(d)?.unwrap_or_default())
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    /// Every trace that matches (as `count` of `/v1/traces/find`), when all of them were read (`complete`); none
    /// when the reading stopped at `MAX_TRACES` (counting the rest would be the work the cap avoids).
    pub count: Option<u64>,
    /// The traces read for every number below: the newest `scanned` matching traces.
    pub scanned: u64,
    /// Every matching trace was read.
    pub complete: bool,
    /// Read traces with at least one failed span.
    pub failed: u64,
    /// Read traces that have an end: the durations are of these only.
    pub ended: u64,
    /// Durations (ms, end minus start of the trace) by the nearest-rank rule, as the engine's percentiles: the value
    /// at rank `ceil(p / 100 * n)` of the `n` durations in ascending order. None: no trace has ended.
    pub duration_p50_ms: Option<u64>,
    pub duration_p95_ms: Option<u64>,
    /// Sums over the read traces (saturating).
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_nanos: u64,
    /// The chart: buckets of trace start times, `bucket_ms` wide, aligned to the Unix epoch, from the bucket of
    /// `from` to the bucket of `to - 1`, every bucket (zeros too), oldest first, at most the bars asked for. A read
    /// trace that starts in `[from, to)` is in exactly one bucket, so with a `to` in the query (or no `from`) the
    /// buckets add up to `scanned`, `failed`, the tokens and the cost (the Grafana tiles sum them and draw them as
    /// their line); with a `from` and no `to`, a trace that starts after now is in none. `from`
    /// is the query's `filter.from`, else the oldest read trace; `to` the query's `filter.to`, else now when
    /// `filter.from` is set, else just after the newest read trace. No window (no trace and no `from`): no buckets.
    pub bucket_ms: Option<i64>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub buckets: Vec<Bucket>,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bucket {
    /// The start of the bucket, ms.
    pub at: i64,
    pub count: u64,
    pub failed: u64,
    /// The sums of the traces of the bucket (saturating), as the sums of the whole answer.
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_nanos: u64,
}

/// What the reading cost the engine, for the tests: the calls of `TraceReader::newest` (one per window read), and the
/// sum of their counts (the matching traces the engine counted).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Work {
    pub calls: u64,
    pub counted: u64,
}

const S: i64 = 1000;
const M: i64 = 60 * S;
const H: i64 = 60 * M;
const D: i64 = 24 * H;
/// Bucket widths, so that labels fall on round times.
const STEPS: [i64; 21] = [S, 5 * S, 15 * S, 30 * S, M, 2 * M, 5 * M, 10 * M, 15 * M, 30 * M, H, 2 * H, 3 * H, 6 * H, 12 * H, D, 2 * D, 7 * D, 14 * D, 30 * D, 90 * D];
const YEAR: i64 = 365 * D;

/// The number of buckets of width `w` aligned to the epoch that cover `[from, to)` (`to > from`).
fn count(from: i64, to: i64, w: i128) -> i128 {
    (to as i128 - 1).div_euclid(w) - (from as i128).div_euclid(w) + 1
}

/// The buckets of width `w` aligned to the epoch that cover `[from, to)`: the first bucket start and the count.
fn aligned(from: i64, to: i64, w: i64) -> (i64, i64) {
    (from.div_euclid(w) * w, count(from, to, w as i128) as i64)
}

/// The smallest round width whose buckets, aligned to the epoch, cover `[from, to)` with at most `bars` of them
/// (`to > from`; fewer than `MIN_BARS` counts as `MIN_BARS`). Past 90 days the width is whole years, and for a very
/// long window not the smallest number of years: it grows by an eighth until it fits (a few dozen steps at most).
pub fn bucket_width(from: i64, to: i64, bars: i64) -> i64 {
    let bars = bars.max(MIN_BARS as i64) as i128;
    if let Some(w) = STEPS.iter().copied().find(|&w| count(from, to, w as i128) <= bars) {
        return w;
    }
    let year = YEAR as i128;
    let mut years = ((to as i128 - from as i128) / year / bars).max(1);
    // With two bars or more, a width as wide as the farthest end from the epoch always fits: the loop ends.
    while count(from, to, years * year) > bars {
        years += (years / 8).max(1);
    }
    (years * year).min(i64::MAX as i128) as i64
}

/// Nearest rank of a sorted list: the value at rank `ceil(p / 100 * n)`, at least 1.
fn rank(sorted: &[u64], p: u64) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let n = sorted.len() as u64;
    let r = ((p * n).div_ceil(100)).max(1);
    Some(sorted[(r - 1) as usize])
}

/// Every span condition of a trace filter, with `at` as its lowest start (`Filter::from`): the conditions at the top
/// of the filter, in `and`, `or` and `not` (in `not` too: on traces that start at or after `at`, every span does).
fn bound_filter(f: &mut TraceFilter, at: i64) {
    bound_spans(&mut f.root, &mut f.any_span, at);
    for c in &mut f.and {
        bound_filter(c, at);
    }
    for c in f.or.iter_mut().flatten() {
        bound_filter(c, at);
    }
    if let Some(c) = &mut f.not {
        bound_filter(c, at);
    }
}

fn bound_spans(root: &mut Option<Filter>, any_span: &mut [Filter], at: i64) {
    // A root condition with only a name stays as it is: the engine reads the name of the summary, with no join. With
    // a start it is a join, where any copy of a root span that was written twice counts, and the numbers were then not
    // those of the list (ANU-155).
    let root = root.iter_mut().filter(|r| Filter { name: None, ..(**r).clone() } != Filter::default());
    for c in root.chain(any_span) {
        c.from = Some(c.from.map_or(at, |f| f.max(at)));
    }
}

/// The query has a condition on spans or scores: each window can cost a join.
fn joins(q: &TraceQuery) -> bool {
    fn filter(f: &TraceFilter) -> bool {
        f.root.is_some() || !f.any_span.is_empty() || !f.any_score.is_empty() || f.and.iter().chain(f.or.iter().flatten()).chain(f.not.as_deref()).any(filter)
    }
    q.root.is_some() || !q.any_span.is_empty() || !q.any_score.is_empty() || filter(&q.filter)
}

/// The numbers of the newest `MAX_TRACES` matching traces. `now`: the server's clock (ms), the end of a window
/// that has a start and no end.
pub fn compute(store: &Store, query: &TraceQuery, bars: u32, now: i64) -> Result<Stats, Error> {
    Ok(compute_counted(store, query, bars, now, MAX_TRACES)?.0)
}

pub fn compute_with(store: &Store, query: &TraceQuery, bars: u32, now: i64, max: usize) -> Result<Stats, Error> {
    Ok(compute_counted(store, query, bars, now, max)?.0)
}

pub fn compute_counted(store: &Store, query: &TraceQuery, bars: u32, now: i64, max: usize) -> Result<(Stats, Work), Error> {
    let mut work = Work::default();
    let mut reader = TraceReader::new(store)?;
    // Every read trace.
    let mut read: Vec<TraceNumbers> = Vec::new();
    let (lo, hi) = (query.filter.from, query.filter.to);
    let mut complete = true;
    // No trace starts before the oldest trace of the store: one value of a column, no condition, no join.
    if let Some((oldest, newest)) = reader.ends()? {
        let floor = lo.map_or(oldest, |l| l.max(oldest));
        // The windows go back from the newest trace of the store (or from the query's end when that is earlier), not
        // from the clock: for a store whose newest trace is old (an import), a window from the clock would be long and
        // hold all its matches (re-check of e934aff, N1: 3,300 counted for a cap of 100 at 912 days).
        let anchor = hi.map_or(newest.saturating_add(1), |h| h.min(newest.saturating_add(1)));
        let (mut upper, mut width) = (hi, FIRST_WINDOW);
        // Steps keep the small windows: the engine refuses a pattern with too many candidate traces in ONE call
        // (`StepLimits`), so a wider window could refuse a query that is answered now.
        let steps = !query.steps.is_empty() || query.any_of.is_some();
        if max > 0 && !steps && joins(query) {
            width = reader.window_of(floor, anchor, FIRST_WINDOW, max)?.unwrap_or(i64::MAX);
        }
        loop {
            // The window [start, upper): the first one has the query's end (none: also the newest trace).
            let start = anchor.saturating_sub(width).max(floor);
            if upper.is_some_and(|u| u <= start) {
                if start <= floor {
                    break;
                }
                width = width.saturating_mul(2);
                continue;
            }
            let mut q = query.clone();
            q.filter.from = Some(start);
            q.filter.to = upper;
            bound_filter(&mut q.filter, start);
            bound_spans(&mut q.root, &mut q.any_span, start);
            if read.len() >= max {
                complete = false;
                break;
            }
            let before = read.len();
            let count = reader.newest(&q, max - before, &mut read)?;
            work.calls += 1;
            work.counted += count;
            if count > (read.len() - before) as u64 {
                complete = false;
                break;
            }
            if start <= floor {
                break;
            }
            upper = Some(start);
            width = width.saturating_mul(2);
        }
    }
    if work.calls == 0 {
        // No trace was asked for (an empty store, a window outside its traces), so nothing has read the query yet: a
        // query that is wrong is the same error as with data, never a 200 with zeros (D673).
        let mut q = query.clone();
        // With a time that nothing has, so the check costs nothing on a large store.
        (q.filter.from, q.filter.to) = (Some(i64::MAX), Some(i64::MAX));
        bound_filter(&mut q.filter, i64::MAX);
        bound_spans(&mut q.root, &mut q.any_span, i64::MAX);
        reader.newest(&q, 0, &mut read)?;
    }
    let (mut failed, mut input, mut output, mut cost) = (0u64, 0u64, 0u64, 0u64);
    // The durations of the ended ones.
    let mut durations: Vec<u64> = Vec::new();
    for t in &read {
        failed += (t.error_count > 0) as u64;
        input = input.saturating_add(t.input_tokens);
        output = output.saturating_add(t.output_tokens);
        cost = cost.saturating_add(t.cost_nanos);
        if let Some(end) = t.ended_at {
            durations.push(end.saturating_sub(t.started_at).max(0) as u64);
        }
    }
    durations.sort_unstable();
    let scanned = read.len() as u64;

    let from = lo.or_else(|| read.iter().map(|t| t.started_at).min());
    let to = hi.or_else(|| if lo.is_some() { Some(now) } else { read.iter().map(|t| t.started_at.saturating_add(1)).max() });
    let (mut bucket_ms, mut buckets) = (None, Vec::new());
    if let (Some(f), Some(t)) = (from, to) {
        if t > f {
            let w = bucket_width(f, t, bars.max(1) as i64);
            let (first, n) = aligned(f, t, w);
            buckets = (0..n)
                .map(|i| Bucket { at: first.saturating_add(i.saturating_mul(w)), count: 0, failed: 0, input_tokens: 0, output_tokens: 0, cost_nanos: 0 })
                .collect();
            let end = first as i128 + n as i128 * w as i128;
            for t in &read {
                if t.started_at >= first && (t.started_at as i128) < end {
                    let b = &mut buckets[((t.started_at - first) / w) as usize];
                    b.count += 1;
                    b.failed += (t.error_count > 0) as u64;
                    b.input_tokens = b.input_tokens.saturating_add(t.input_tokens);
                    b.output_tokens = b.output_tokens.saturating_add(t.output_tokens);
                    b.cost_nanos = b.cost_nanos.saturating_add(t.cost_nanos);
                }
            }
            bucket_ms = Some(w);
        }
    }
    let stats = Stats {
        count: complete.then_some(scanned),
        scanned,
        complete,
        failed,
        ended: durations.len() as u64,
        duration_p50_ms: rank(&durations, 50),
        duration_p95_ms: rank(&durations, 95),
        input_tokens: input,
        output_tokens: output,
        cost_nanos: cost,
        bucket_ms,
        from,
        to,
        buckets,
    };
    Ok((stats, work))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_are_round_and_give_at_most_the_bars() {
        assert_eq!(bucket_width(0, 24 * H, 48), 30 * M);
        assert_eq!(bucket_width(0, H, 48), 2 * M);
        assert_eq!(bucket_width(0, 7 * D, 48), 6 * H);
        assert_eq!(bucket_width(0, 1, 48), S);
        assert_eq!(bucket_width(0, 10 * 365 * D, 48), 90 * D);
        assert_eq!(bucket_width(0, 100 * 365 * D, 48), 3 * 365 * D);
        // A window that is not on the grid (the review's case: 49 buckets of 30 minutes for 48 bars).
        assert_eq!(aligned(1, 86_400_001, bucket_width(1, 86_400_001, 48)).1, 24 + 1);
        assert_eq!(bucket_width(1, 86_400_001, 49), 30 * M, "a rolling day in 30 minutes needs 49 bars");
        // Any window, any bars: never more buckets than bars, and the buckets cover the window.
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for _ in 0..20_000 {
            let from = (next() % 4_000_000_000_000) as i64 - 1_000_000_000_000;
            let span = [1, 999, 61_000, 86_400_001, 31 * D + 7, 400 * D, 9000 * D][(next() % 7) as usize] + (next() % 1000) as i64;
            let bars = [2, 3, 7, 48, 49, 200][(next() % 6) as usize];
            let w = bucket_width(from, from + span, bars);
            let (first, n) = aligned(from, from + span, w);
            assert!(n <= bars && n >= 1, "{from} {span} {bars}: {n} buckets of {w}");
            assert!(first <= from && first + n * w >= from + span, "{from} {span} {bars}");
        }
        // The far ends of the time line, across the epoch, with the fewest bars.
        for (from, to) in [(i64::MIN / 2, i64::MAX / 2), (-1, 1), (i64::MIN + 1, i64::MAX), (-345_885_323_945, 431_714_676_519)] {
            let w = bucket_width(from, to, 2);
            assert!(count(from, to, w as i128) <= 2, "{from}..{to}: width {w}");
        }
    }

    #[test]
    fn nearest_rank() {
        assert_eq!(rank(&[], 50), None);
        assert_eq!(rank(&[7], 50), Some(7));
        assert_eq!(rank(&[7], 95), Some(7));
        let v: Vec<u64> = (1..=20).collect();
        assert_eq!((rank(&v, 50), rank(&v, 95)), (Some(10), Some(19)));
        let v: Vec<u64> = (1..=21).collect();
        assert_eq!((rank(&v, 50), rank(&v, 95)), (Some(11), Some(20)));
    }
}
