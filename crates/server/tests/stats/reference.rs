//! `stats::compute_counted` as it was before F194 (commit d8d33ff), word for word: pages of `find_traces`. Only for the
//! tests of `../stats.rs`: the reference that the reader of numbers must equal in every field. Never change it with the
//! code: when the RULE of the route changes (a decision in docs/PLAN.md), change it here by hand too.

use magpie_server::stats::{bucket_width, Bucket, Stats, Work};
use magpiedb::{Error, Filter, Sort, Store, TraceFilter, TraceQuery};

/// Traces per call of `find_traces` (the API's own most).
const PAGE: usize = 10_000;
/// The first time window, back from the query's end (or now): one minute.
const FIRST_WINDOW: i64 = 60_000;

/// What a bucket needs of a read trace.
struct Read {
    at: i64,
    failed: bool,
    input: u64,
    output: u64,
    cost: u64,
}

/// The number of buckets of width `w` aligned to the epoch that cover `[from, to)` (`to > from`).
fn count(from: i64, to: i64, w: i128) -> i128 {
    (to as i128 - 1).div_euclid(w) - (from as i128).div_euclid(w) + 1
}

/// The buckets of width `w` aligned to the epoch that cover `[from, to)`: the first bucket start and the count.
fn aligned(from: i64, to: i64, w: i64) -> (i64, i64) {
    (from.div_euclid(w) * w, count(from, to, w as i128) as i64)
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
    for c in f.root.iter_mut().chain(f.any_span.iter_mut()) {
        bound_span(c, at);
    }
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

fn bound_span(c: &mut Filter, at: i64) {
    c.from = Some(c.from.map_or(at, |f| f.max(at)));
}

pub fn compute_counted(store: &Store, query: &TraceQuery, bars: u32, now: i64, max: usize) -> Result<(Stats, Work), Error> {
    let mut work = Work::default();
    // Every read trace (start, failed, tokens, cost), and the durations of the ended ones.
    let mut starts: Vec<Read> = Vec::new();
    let mut durations: Vec<u64> = Vec::new();
    let (mut failed, mut input, mut output, mut cost) = (0u64, 0u64, 0u64, 0u64);
    // No trace starts before the oldest trace of the store: one summary of a column, no condition, no join.
    let oldest = store.find_traces(&TraceQuery { sort: Sort::Oldest, limit: 1, ..Default::default() })?.traces.first().map(|t| t.started_at);
    let (lo, hi) = (query.filter.from, query.filter.to);
    let mut complete = true;
    let mut total = 0u64;
    if let Some(oldest) = oldest {
        let floor = lo.map_or(oldest, |l| l.max(oldest));
        // The windows go back from the newest trace of the store (or from the query's end when that is earlier), not
        // from the clock: for a store whose newest trace is old (an import), a window from the clock would be long and
        // hold all its matches (re-check of e934aff, N1: 3,300 counted for a cap of 100 at 912 days).
        let newest = store.find_traces(&TraceQuery { sort: Sort::Newest, limit: 1, ..Default::default() })?.traces.first().map_or(oldest, |t| t.started_at);
        let anchor = hi.map_or(newest.saturating_add(1), |h| h.min(newest.saturating_add(1)));
        let (mut upper, mut width) = (hi, FIRST_WINDOW);
        'windows: loop {
            // The window [start, upper): the first one has the query's end (none: also traces after now).
            let start = anchor.saturating_sub(width).max(floor);
            if upper.is_some_and(|u| u <= start) {
                if start <= floor {
                    break;
                }
                width = width.saturating_mul(2);
                continue;
            }
            let mut q = query.clone();
            q.sort = Sort::Newest;
            q.preview_chars = None;
            q.cursor = None;
            q.filter.from = Some(start);
            q.filter.to = upper;
            bound_filter(&mut q.filter, start);
            for c in q.root.iter_mut().chain(q.any_span.iter_mut()) {
                bound_span(c, start);
            }
            loop {
                if starts.len() >= max {
                    complete = false;
                    break 'windows;
                }
                q.limit = PAGE.min(max - starts.len());
                let page = store.find_traces(&q)?;
                work.calls += 1;
                work.counted += page.count;
                if q.cursor.is_none() {
                    total += page.count;
                }
                for t in &page.traces {
                    let bad = t.error_count > 0;
                    failed += bad as u64;
                    input = input.saturating_add(t.input_tokens);
                    output = output.saturating_add(t.output_tokens);
                    cost = cost.saturating_add(t.cost_nanos);
                    if let Some(end) = t.ended_at {
                        durations.push(end.saturating_sub(t.started_at).max(0) as u64);
                    }
                    starts.push(Read { at: t.started_at, failed: bad, input: t.input_tokens, output: t.output_tokens, cost: t.cost_nanos });
                }
                match page.next_cursor {
                    Some(c) if !page.traces.is_empty() => q.cursor = Some(c),
                    _ => break,
                }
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
        (q.limit, q.sort, q.preview_chars, q.cursor) = (0, Sort::Newest, None, None);
        // With a time that nothing has, so the check costs nothing on a large store.
        (q.filter.from, q.filter.to) = (Some(i64::MAX), Some(i64::MAX));
        bound_filter(&mut q.filter, i64::MAX);
        q.root.iter_mut().chain(q.any_span.iter_mut()).for_each(|c| bound_span(c, i64::MAX));
        store.find_traces(&q)?;
    }
    // A window that ends exactly at the cap is complete only when nothing older matches; the loop above leaves
    // `complete` true only when it read down to the floor.
    if complete && starts.len() as u64 != total {
        complete = false;
    }
    durations.sort_unstable();
    let scanned = starts.len() as u64;

    let from = lo.or_else(|| starts.iter().map(|s| s.at).min());
    let to = hi.or_else(|| if lo.is_some() { Some(now) } else { starts.iter().map(|s| s.at.saturating_add(1)).max() });
    let (mut bucket_ms, mut buckets) = (None, Vec::new());
    if let (Some(f), Some(t)) = (from, to) {
        if t > f {
            let w = bucket_width(f, t, bars.max(1) as i64);
            let (first, n) = aligned(f, t, w);
            buckets = (0..n)
                .map(|i| Bucket { at: first.saturating_add(i.saturating_mul(w)), count: 0, failed: 0, input_tokens: 0, output_tokens: 0, cost_nanos: 0 })
                .collect();
            let end = first as i128 + n as i128 * w as i128;
            for r in &starts {
                if r.at >= first && (r.at as i128) < end {
                    let b = &mut buckets[((r.at - first) / w) as usize];
                    b.count += 1;
                    b.failed += r.failed as u64;
                    b.input_tokens = b.input_tokens.saturating_add(r.input);
                    b.output_tokens = b.output_tokens.saturating_add(r.output);
                    b.cost_nanos = b.cost_nanos.saturating_add(r.cost);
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
