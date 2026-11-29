//! `magpie-scale segments`: how well the segments of a store follow time (ANU-35). Opens a store read-only
//! (`--name` of a run kept with `--keep`, or `--store DIR` of any store) and reads `Store::segments`.
//!
//! Three questions, each with a count that a reader can check:
//! - Depth: how many span segments cover one moment? 1 = each moment is in one segment (perfect time order);
//!   the number of segments = every segment covers the whole time range.
//! - Retention: if everything before a cutoff goes, how much of it is in segments that lie wholly before the cutoff
//!   (their files can be dropped), and how much is in segments that cross it (they keep dead documents)?
//! - Time filter: for a query on the newest part of the range, how many segments does the range touch, and how
//!   many spans are in them, against the spans that match?
//! No times: the counts do not depend on the machine.

use magpiedb::*;
use serde_json::{json, Value};

/// Share of the store's time range before each retention cutoff, and the share that each time filter covers (the
/// newest part).
const CUTOFFS: [f64; 4] = [0.1, 0.25, 0.5, 0.75];
const NEWEST: [f64; 3] = [0.01, 0.1, 0.25];
const DEPTH_POINTS: i64 = 1000;

pub fn run(st: &Store) -> Result<Value, String> {
    let e = |e: Error| e.to_string();
    let all = st.segments().map_err(e)?;
    let mut out = serde_json::Map::new();
    for index in ["spans", "traces"] {
        // (from, to, docs, deleted) of the segments that have a time, by start
        let mut segs: Vec<(i64, i64, u64, u64)> =
            all.iter().filter(|s| s.index == index).filter_map(|s| Some((s.from?, s.to?, s.docs as u64, s.deleted_docs as u64))).collect();
        segs.sort();
        if segs.is_empty() {
            continue;
        }
        let (lo, hi) = (segs.iter().map(|s| s.0).min().unwrap(), segs.iter().map(|s| s.1).max().unwrap());
        let width = (hi - lo).max(1);
        let at = |share: f64| lo + (width as f64 * share) as i64;
        let depths: Vec<usize> = (0..DEPTH_POINTS).map(|i| lo + width / DEPTH_POINTS * i + width / DEPTH_POINTS / 2).map(|t| segs.iter().filter(|s| s.0 <= t && t <= s.1).count()).collect();
        let docs: u64 = segs.iter().map(|s| s.2).sum();
        let mut v = json!({
            "segments": segs.len(),
            "docs": docs,
            "deleted_docs": segs.iter().map(|s| s.3).sum::<u64>(),
            "from": lo,
            "to": hi,
            "depth_mean": depths.iter().sum::<usize>() as f64 / depths.len() as f64,
            "depth_max": depths.iter().max().unwrap(),
            "list": segs.iter().map(|s| json!({"from_share": (s.0 - lo) as f64 / width as f64, "to_share": (s.1 - lo) as f64 / width as f64, "docs": s.2, "deleted_docs": s.3})).collect::<Vec<_>>(),
        });
        if index == "spans" {
            // Spans with a start in [a, b): from the engine, not from the segment list.
            let count = |a: Option<i64>, b: Option<i64>| st.count(&Filter { from: a, to: b, ..Default::default() }).map_err(e);
            let mut cuts = Vec::new();
            for share in CUTOFFS {
                let c = at(share);
                let before = count(None, Some(c))?;
                let whole: Vec<_> = segs.iter().filter(|s| s.1 < c).collect();
                let cross: Vec<_> = segs.iter().filter(|s| s.0 < c && s.1 >= c).collect();
                let in_whole: u64 = whole.iter().map(|s| s.2).sum();
                cuts.push(json!({
                    "cutoff_share": share,
                    "spans_before": before,
                    "segments_wholly_before": whole.len(),
                    "spans_in_them": in_whole,
                    "share_dropped_as_whole_files": if before == 0 { 1.0 } else { in_whole as f64 / before as f64 },
                    "segments_that_cross": cross.len(),
                    "spans_in_crossing_segments": cross.iter().map(|s| s.2).sum::<u64>(),
                    "dead_spans_left_in_them": before - in_whole.min(before),
                }));
            }
            v["retention"] = cuts.into();
            let mut filters = Vec::new();
            for share in NEWEST {
                let a = at(1.0 - share);
                let touched: Vec<_> = segs.iter().filter(|s| s.1 >= a).collect();
                filters.push(json!({
                    "newest_share": share,
                    "spans_that_match": count(Some(a), None)?,
                    "segments_touched": touched.len(),
                    "spans_in_touched_segments": touched.iter().map(|s| s.2).sum::<u64>(),
                }));
            }
            v["time_filter"] = filters.into();
        }
        out.insert(index.into(), v);
    }
    Ok(out.into())
}
