//! `magpie-scale retention`: drops the oldest part of a kept store (ANU-37) and reports what that cost.
//!
//! The store's time range is cut at `--keep-share` (0.5: the older half goes). With `--steps K` the cutoff moves
//! there in K equal steps, one `Store::drop_before` each: on the 30-day data of this tool, 15 steps to 0.5 are
//! one drop per day. After each step the store is closed (a close waits for the merges that the drop started) and
//! opened again, so the counts of a step hold everything that step caused.
//!
//! Counts per step: spans and traces dropped, traces cut, span segments before and after, segments that went as
//! whole files, files and bytes freed, documents that merges wrote again, dead span documents left. Times too
//! (the drop call, the wait for merges); like every time here they need a quiet machine.
//!
//! The store is changed in place: run it on a copy if the store is needed again (`cp -cR` on APFS costs no disk).
//! The result goes to stdout and `--out` only.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use magpiedb::*;
use serde_json::{json, Value};

/// Per index (spans, traces): every segment that a `meta.json` named, with the documents it was written with.
pub(crate) type Seen = Arc<Mutex<[HashMap<String, u64>; 2]>>;

pub(crate) fn note(seen: &Seen, cp: &CommitPoint) {
    let mut seen = seen.lock().unwrap();
    for (i, meta) in [&cp.spans_meta, &cp.traces_meta].into_iter().enumerate() {
        let Ok(v) = serde_json::from_slice::<Value>(meta) else { continue };
        for seg in v["segments"].as_array().into_iter().flatten() {
            if let (Some(id), Some(docs)) = (seg["segment_id"].as_str(), seg["max_doc"].as_u64()) {
                seen[i].entry(id.replace('-', "")).or_insert(docs);
            }
        }
    }
}

/// (files, bytes) of a folder and its sub-folders.
fn walk(d: &Path) -> (u64, u64) {
    let (mut files, mut bytes) = (0, 0);
    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
        match e.metadata() {
            Ok(m) if m.is_dir() => {
                let (f, b) = walk(&e.path());
                files += f;
                bytes += b;
            }
            Ok(m) => {
                files += 1;
                bytes += m.len();
            }
            Err(_) => {}
        }
    }
    (files, bytes)
}

/// (segments, live documents, dead documents) of one index.
pub(crate) fn shape(segs: &[SegmentInfo], index: &str) -> (u64, u64, u64) {
    let of: Vec<&SegmentInfo> = segs.iter().filter(|s| s.index == index).collect();
    (of.len() as u64, of.iter().map(|s| s.docs as u64).sum(), of.iter().map(|s| s.deleted_docs as u64).sum())
}

fn ids(segs: &[SegmentInfo], index: &str) -> HashSet<String> {
    segs.iter().filter(|s| s.index == index).map(|s| s.id.clone()).collect()
}

pub(crate) fn state(st: &Store, dir: &Path) -> Result<Value, String> {
    let segs = st.segments().map_err(|e| e.to_string())?;
    let ((span_segments, _, dead_spans), (traces_segments, _, dead_traces_docs)) = (shape(&segs, "spans"), shape(&segs, "traces"));
    let (files, bytes) = walk(dir);
    Ok(json!({"spans": st.span_count(), "traces": st.trace_count(), "span_segments": span_segments, "dead_span_docs": dead_spans,
        "traces_index_segments": traces_segments, "dead_traces_index_docs": dead_traces_docs, "files": files, "bytes": bytes}))
}

pub fn run(dir: &Path, keep_share: f64, steps: u64, rewrite_dead: bool) -> Result<Value, String> {
    let e = |e: Error| e.to_string();
    if !(0.0..1.0).contains(&keep_share) || steps == 0 {
        return Err("need 0 <= --keep-share < 1 and --steps >= 1".into());
    }
    // The rule we did not choose, to compare: write the segment that crosses the cutoff again when a third of it is dead.
    testing::REWRITE_RETIRING.store(rewrite_dead, Relaxed);
    let opts = || Options { durability: Durability::None, commit_interval: None, pieces: crate::pieces(), ..Options::default() };
    let mut st = Store::open(dir, opts()).map_err(e)?;
    let segs = st.segments().map_err(e)?;
    let spans: Vec<&SegmentInfo> = segs.iter().filter(|s| s.index == "spans").collect();
    let (Some(lo), Some(hi)) = (spans.iter().filter_map(|s| s.from).min(), spans.iter().filter_map(|s| s.to).max()) else {
        return Err("the store has no spans".into());
    };
    let end = lo + ((hi - lo) as f64 * (1.0 - keep_share)) as i64;
    let before = state(&st, dir)?;
    let mut list = Vec::new();
    let (mut dropped, mut written_again, mut peak_dead) = (0u64, [0u64; 2], 0u64);
    for step in 1..=steps {
        let cutoff = lo + ((end - lo) as i128 * step as i128 / steps as i128) as i64;
        let seen: Seen = Default::default();
        let for_hook = seen.clone();
        st.on_commit(move |cp| note(&for_hook, cp)).map_err(e)?; // called now with the commit the store is at
        let had: [HashSet<String>; 2] = [0, 1].map(|i| seen.lock().unwrap()[i].keys().cloned().collect());
        let segs = st.segments().map_err(e)?;
        let (files, bytes) = walk(dir);
        let t = Instant::now();
        let report = st.drop_before(cutoff).map_err(e)?;
        let drop_ms = t.elapsed().as_secs_f64() * 1000.0;
        let at_commit = st.segments().map_err(e)?;
        // Segments that are gone at the drop's commit, with no new segment in their place: whole files.
        let gone = ids(&segs, "spans").difference(&ids(&at_commit, "spans")).count();
        let t = Instant::now();
        st.close().map_err(e)?; // waits for the merges
        let merges_ms = t.elapsed().as_secs_f64() * 1000.0;
        st = Store::open(dir, opts()).map_err(e)?;
        let after = st.segments().map_err(e)?;
        let (files_after, bytes_after) = walk(dir);
        // A segment that no `meta.json` named before the drop. In the span index only a merge makes one (the drop
        // writes no span). In the traces index the drop itself writes some: summaries of cut traces, session rows.
        let seen = seen.lock().unwrap();
        let new = |i: usize| -> (u64, u64) {
            let v: Vec<u64> = seen[i].iter().filter(|(id, _)| !had[i].contains(*id)).map(|(_, docs)| *docs).collect();
            (v.len() as u64, v.iter().sum())
        };
        let ((span_merges, span_docs), (traces_new, traces_docs)) = (new(0), new(1));
        let dead = shape(&after, "spans").2;
        dropped += report.spans_dropped;
        written_again[0] += span_docs;
        written_again[1] += traces_docs;
        peak_dead = peak_dead.max(dead);
        list.push(json!({
            "step": step, "cutoff": report.cutoff, "spans_dropped": report.spans_dropped, "traces_dropped": report.traces_dropped,
            "traces_cut": report.traces_cut, "segments_removed_whole": report.segments_removed,
            "span_segments_before": shape(&segs, "spans").0, "span_segments_gone_at_the_commit": gone, "span_segments_at_the_commit": shape(&at_commit, "spans").0,
            "span_segments_after_merges": shape(&after, "spans").0,
            "span_segments_written_by_merges": span_merges, "span_docs_written_again_by_merges": span_docs,
            "traces_index_segments_written": traces_new, "traces_index_docs_written": traces_docs,
            "dead_span_docs_left": dead, "files_freed": files as i64 - files_after as i64, "bytes_freed": bytes as i64 - bytes_after as i64,
            "drop_ms": drop_ms, "wait_for_merges_ms": merges_ms,
        }));
    }
    // The answers after it. Saved sums: with no filter the count comes from the rows of whole hours.
    let cutoff = list.last().and_then(|s| s["cutoff"].as_i64()).unwrap_or(i64::MIN);
    let spans_before = before["spans"].as_u64().unwrap_or(0);
    let old_left = st.count(&Filter { to: Some(cutoff), ..Default::default() }).map_err(e)?;
    let from_rows: u64 = st.aggregate(&Filter::default(), GroupBy::All, &[]).map_err(e)?.iter().map(|r| r.count).sum();
    let traces_of_spans = st.aggregate(&Filter::default(), GroupBy::Field(StrField::TraceId), &[]).map_err(e)?.len() as u64;
    let summaries = st.find_traces(&TraceQuery { limit: 0, ..Default::default() }).map_err(e)?.count;
    let in_summaries: u64 = {
        // every summary's span count, page by page
        let (mut sum, mut cursor) = (0u64, None);
        loop {
            let page = st.find_traces(&TraceQuery { limit: 10_000, cursor, ..Default::default() }).map_err(e)?;
            sum += page.traces.iter().map(|t| t.span_count).sum::<u64>();
            cursor = page.next_cursor;
            if cursor.is_none() {
                break sum;
            }
        }
    };
    let checks = json!({
        "spans_before_the_cutoff_left": old_left,
        "span_count": st.span_count(),
        "spans_before_minus_dropped": spans_before - dropped,
        "count_from_saved_sums": from_rows,
        "span_counts_of_all_summaries": in_summaries,
        "trace_ids_among_the_spans": traces_of_spans,
        "summaries": summaries,
        "trace_count": st.trace_count(),
    });
    let n = st.span_count();
    let pass = old_left == 0 && n == spans_before - dropped && from_rows == n && in_summaries == n && traces_of_spans == summaries && summaries == st.trace_count();
    let after = state(&st, dir)?;
    let budget = magpiedb::testing::ledger(&st); // gate 6 (G6-BUDGET): the byte budgets of the last writer
    st.close().map_err(e)?;
    Ok(json!({
        "store": dir, "keep_share": keep_share, "steps": steps, "budget": budget,
        "rule": if rewrite_dead { "write the crossing segment again when a third of it is dead (--rewrite-dead; not the store's rule)" } else { "the store's rule: the crossing segment keeps its dead documents" },
        "time_range": {"from": lo, "to": hi, "last_cutoff": cutoff},
        "before": before, "after": after,
        "total": {"spans_dropped": dropped, "span_docs_written_again_by_merges": written_again[0], "traces_index_docs_written": written_again[1],
            "most_dead_span_docs_after_a_step": peak_dead,
            "files_freed": before["files"].as_i64().unwrap_or(0) - after["files"].as_i64().unwrap_or(0),
            "bytes_freed": before["bytes"].as_i64().unwrap_or(0) - after["bytes"].as_i64().unwrap_or(0)},
        "checks": checks, "pass": pass, "steps_list": list,
    }))
}
