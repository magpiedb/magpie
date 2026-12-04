//! `POST /v1/traces/stats`: the numbers of the viewer's summary strip (D-ui-4). For the traces of a trace query:
//! how many match, how many failed, the typical and the slow duration, the tokens and the cost, and the count of
//! traces (and of failed ones) per time bucket. Read-only, and made from `Store::find_traces` alone: the engine has
//! no sum per trace, so this reads the summaries of the newest matching traces, at most `MAX_TRACES`.

use magpiedb::{Error, Sort, Store, TraceQuery};
use serde::{Deserialize, Serialize};

/// The most traces one call reads (the newest ones). More matching traces: `complete` is false, and every number
/// but `count` is of the newest `MAX_TRACES`.
pub const MAX_TRACES: usize = 100_000;
/// Traces per call of `find_traces` (the API's own most).
const PAGE: usize = 10_000;
/// Bars when the request names none, and the most it may ask for.
pub const DEFAULT_BARS: u32 = 48;
pub const MAX_BARS: u32 = 200;

/// The request: the conditions of a trace query (as for `/v1/traces/find`; its `limit`, `cursor`, `sort` and
/// `previewChars` are not used) and the number of bars of the time chart.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StatsIn {
    #[serde(default)]
    pub query: TraceQuery,
    #[serde(default)]
    pub bars: Option<u32>,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    /// Every trace that matches (as `count` of `/v1/traces/find`).
    pub count: u64,
    /// The traces read for every number below: the newest `scanned` of the `count`.
    pub scanned: u64,
    /// `scanned == count`.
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
    /// `from` to the bucket of `to - 1`, every bucket (zeros too), oldest first. `from` is the query's
    /// `filter.from`, else the oldest read trace; `to` the query's `filter.to`, else now when `filter.from` is set,
    /// else just after the newest read trace. No window (no trace and no `from`): no buckets.
    pub bucket_ms: Option<i64>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub buckets: Vec<Bucket>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Bucket {
    /// The start of the bucket, ms.
    pub at: i64,
    pub count: u64,
    pub failed: u64,
}

const S: i64 = 1000;
const M: i64 = 60 * S;
const H: i64 = 60 * M;
const D: i64 = 24 * H;
/// Bucket widths, so that labels fall on round times.
const STEPS: [i64; 21] = [S, 5 * S, 15 * S, 30 * S, M, 2 * M, 5 * M, 10 * M, 15 * M, 30 * M, H, 2 * H, 3 * H, 6 * H, 12 * H, D, 2 * D, 7 * D, 14 * D, 30 * D, 90 * D];

/// The smallest round width that cuts `span` ms into at most `bars` buckets of that width.
pub fn bucket_width(span: i64, bars: i64) -> i64 {
    let want = (span.max(1) + bars - 1) / bars;
    STEPS.iter().copied().find(|&w| w >= want).unwrap_or_else(|| {
        let year = 365 * D;
        (want + year - 1) / year * year
    })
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

/// The numbers of the newest `MAX_TRACES` matching traces. `now`: the server's clock (ms), the end of a window
/// that has a start and no end.
pub fn compute(store: &Store, query: &TraceQuery, bars: u32, now: i64) -> Result<Stats, Error> {
    compute_with(store, query, bars, now, MAX_TRACES)
}

pub fn compute_with(store: &Store, query: &TraceQuery, bars: u32, now: i64, max: usize) -> Result<Stats, Error> {
    let mut q = query.clone();
    q.sort = Sort::Newest;
    q.preview_chars = None;
    q.cursor = None;
    let mut count = None;
    // (start, failed) of every read trace, and the durations of the ended ones.
    let mut starts: Vec<(i64, bool)> = Vec::new();
    let mut durations: Vec<u64> = Vec::new();
    let (mut failed, mut input, mut output, mut cost) = (0u64, 0u64, 0u64, 0u64);
    loop {
        q.limit = PAGE.min(max - starts.len());
        let page = store.find_traces(&q)?;
        count.get_or_insert(page.count);
        for t in &page.traces {
            let bad = t.error_count > 0;
            failed += bad as u64;
            input = input.saturating_add(t.input_tokens);
            output = output.saturating_add(t.output_tokens);
            cost = cost.saturating_add(t.cost_nanos);
            if let Some(end) = t.ended_at {
                durations.push(end.saturating_sub(t.started_at).max(0) as u64);
            }
            starts.push((t.started_at, bad));
        }
        match page.next_cursor {
            Some(c) if starts.len() < max && !page.traces.is_empty() => q.cursor = Some(c),
            _ => break,
        }
    }
    durations.sort_unstable();
    let count = count.unwrap_or(0);
    let scanned = starts.len() as u64;

    let from = query.filter.from.or_else(|| starts.iter().map(|s| s.0).min());
    let to = query.filter.to.or_else(|| if query.filter.from.is_some() { Some(now) } else { starts.iter().map(|s| s.0.saturating_add(1)).max() });
    let (mut bucket_ms, mut buckets) = (None, Vec::new());
    if let (Some(f), Some(t)) = (from, to) {
        if t > f {
            let w = bucket_width(t - f, bars.max(1) as i64);
            let first = f.div_euclid(w) * w;
            let last = (t - 1).div_euclid(w) * w;
            buckets = (0..=(last - first) / w).map(|i| Bucket { at: first + i * w, count: 0, failed: 0 }).collect();
            for &(at, bad) in &starts {
                if at >= first && at < last + w {
                    let b = &mut buckets[((at - first) / w) as usize];
                    b.count += 1;
                    b.failed += bad as u64;
                }
            }
            bucket_ms = Some(w);
        }
    }
    Ok(Stats {
        count,
        scanned,
        complete: scanned == count,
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_are_round_and_give_at_most_the_bars() {
        assert_eq!(bucket_width(24 * H, 48), 30 * M);
        assert_eq!(bucket_width(H, 48), 2 * M);
        assert_eq!(bucket_width(7 * D, 48), 6 * H);
        assert_eq!(bucket_width(1, 48), S);
        assert_eq!(bucket_width(10 * 365 * D, 48), 90 * D);
        assert_eq!(bucket_width(100 * 365 * D, 48), 3 * 365 * D);
        for span in [1, 999, S, 61 * S, 25 * H, 30 * D, 400 * D, 9000 * D] {
            for bars in [1, 7, 48, 200] {
                let w = bucket_width(span, bars);
                assert!(w * bars >= span, "{span} {bars} {w}");
            }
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
