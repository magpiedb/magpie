//! `magpie-scale delete`: deletes every trace of one user from a kept store (ANU-38), then takes the bytes off the
//! disk, and reports what each of the two steps cost.
//!
//! 1. `Store::delete_user(--user)`: traces, spans and scores deleted, span segments touched.
//! 2. Close and open again (a close waits for the merges that the merge rule started after the delete): documents
//!    that those merges wrote again, deleted documents still in the files, bytes.
//! 3. `Store::purge_deleted`: segments and live documents written again, deleted documents removed, bytes. Then
//!    close and open again: documents that the merge rule wrote again after the purge returned (ANU-65: a purge
//!    must leave nothing for the rule to join).
//!
//! In the data of this tool, user `user_0` has the most traces (a share of `users ^ -1/3`: 1% with the default
//! `--users 1000000`, 5% with `--users 8000`), spread over the whole time range: a span of that user is in every
//! segment. The most memory the process held during each call is reported too (`phys_footprint`).
//!
//! Counts and bytes do not depend on the machine. Times (`*_ms`) do: the result names the power source, and a time
//! counts only from a quiet machine on AC power (AGENTS.md rule 2).
//!
//! The store is changed in place: run it on a copy if the store is needed again (`cp -cR` on APFS costs no disk).
//! The result goes to stdout and `--out` only.

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use magpiedb::*;
use serde_json::{json, Value};

use crate::retention::{note, shape, state, Seen};

/// Runs `f` and returns its answer, its time (ms) and the most memory the process held during it (MB).
fn measured<T>(f: impl FnOnce() -> T) -> (T, f64, f64) {
    let (stop, peak) = (AtomicBool::new(false), AtomicU64::new(crate::rss_now()));
    let t = Instant::now();
    let out = std::thread::scope(|sc| {
        sc.spawn(|| {
            while !stop.load(Relaxed) {
                peak.fetch_max(crate::rss_now(), Relaxed);
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        });
        let out = f();
        stop.store(true, Relaxed);
        out
    });
    (out, t.elapsed().as_secs_f64() * 1000.0, peak.load(Relaxed) as f64 / (1 << 20) as f64)
}

/// "AC Power", "Battery Power", or "not known" (not macOS).
pub(crate) fn power() -> String {
    let out = std::process::Command::new("pmset").args(["-g", "batt"]).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    out.split('\'').nth(1).unwrap_or("not known").to_string()
}

/// The span segments (count, documents) that the hook saw and `had` does not hold: written by merges.
fn written(seen: &Seen, had: &HashSet<String>, index: usize) -> (u64, u64) {
    let seen = seen.lock().unwrap();
    let v: Vec<u64> = seen[index].iter().filter(|(id, _)| !had.contains(*id)).map(|(_, docs)| *docs).collect();
    (v.len() as u64, v.iter().sum())
}

pub fn run(dir: &Path, user: &str) -> Result<Value, String> {
    let e = |e: Error| e.to_string();
    let opts = || Options { durability: Durability::None, commit_interval: None, pieces: crate::pieces(), ..Options::default() };
    let of_user = Filter { user_id: Some(user.into()), ..Default::default() };
    let mut st = Store::open(dir, opts()).map_err(e)?;
    let before = state(&st, dir)?;
    let depth = |st: &Store| -> Result<Value, String> { Ok(crate::segments::run(st)?["spans"]["depth_max"].clone()) };
    // Segments that cover one moment, mean over 1,000 moments (1.0: every moment is in one segment), and the sizes.
    let layout = |st: &Store| -> Result<Value, String> {
        let v = crate::segments::run(st)?;
        let docs = |index: &str| -> Vec<Value> { v[index]["list"].as_array().into_iter().flatten().map(|s| s["docs"].clone()).collect() };
        Ok(json!({"span_segments_that_cover_one_moment": v["spans"]["depth_mean"], "traces_index_segments_that_cover_one_moment": v["traces"]["depth_mean"],
            "span_segment_docs": docs("spans"), "traces_index_segment_docs": docs("traces")}))
    };
    let layout_before = layout(&st)?;
    let depth_before = depth(&st)?;
    let (spans_before, of_user_before) = (st.span_count(), st.count(&of_user).map_err(e)?);
    let traces_of_user = st.find_traces(&TraceQuery { any_span: vec![of_user.clone()], limit: 0, ..Default::default() }).map_err(e)?.count;

    // 1. The delete, and what the merge rule does after it.
    let seen: Seen = Default::default();
    let for_hook = seen.clone();
    st.on_commit(move |cp| note(&for_hook, cp)).map_err(e)?; // called now with the commit the store is at
    let had: [HashSet<String>; 2] = [0, 1].map(|i| seen.lock().unwrap()[i].keys().cloned().collect());
    let (report, delete_ms, delete_peak_mb) = measured(|| st.delete_user(user));
    let report = report.map_err(e)?;
    let at_commit = state(&st, dir)?;
    let t = Instant::now();
    st.close().map_err(e)?; // waits for the merges
    let merges_ms = t.elapsed().as_secs_f64() * 1000.0;
    st = Store::open(dir, opts()).map_err(e)?;
    let after_merges = state(&st, dir)?;
    let layout_after_delete = layout(&st)?;
    let (rule_segments, rule_docs) = written(&seen, &had[0], 0);
    let (rule_traces_segments, rule_traces_docs) = written(&seen, &had[1], 1);
    let left_before_purge = st.count(&of_user).map_err(e)?;

    // 2. The purge.
    let seen: Seen = Default::default();
    let for_hook = seen.clone();
    st.on_commit(move |cp| note(&for_hook, cp)).map_err(e)?;
    let had: [HashSet<String>; 2] = [0, 1].map(|i| seen.lock().unwrap()[i].keys().cloned().collect());
    let (purge, purge_ms, purge_peak_mb) = measured(|| st.purge_deleted());
    let purge = purge.map_err(e)?;
    // What the files hold when the call returns, and what merges of the rule write after that.
    let at_return = state(&st, dir)?;
    let had_at_return: [HashSet<String>; 2] = [0, 1].map(|i| seen.lock().unwrap()[i].keys().cloned().collect());
    st.close().map_err(e)?;
    st = Store::open(dir, opts()).map_err(e)?;
    let after_purge = state(&st, dir)?;
    let layout_after_purge = layout(&st)?;
    let (purge_span_segments, purge_span_docs) = written(&seen, &had[0], 0);
    let (purge_traces_segments, purge_traces_docs) = written(&seen, &had[1], 1);
    let (late_span_segments, late_span_docs) = written(&seen, &had_at_return[0], 0);
    let (late_traces_segments, late_traces_docs) = written(&seen, &had_at_return[1], 1);

    // The answers after it. Saved sums: with no filter the count comes from the rows of whole hours.
    let n = st.span_count();
    let left = st.count(&of_user).map_err(e)?;
    let traces_left = st.find_traces(&TraceQuery { any_span: vec![of_user], limit: 0, ..Default::default() }).map_err(e)?.count;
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
    let segs = st.segments().map_err(e)?;
    let dead_left = shape(&segs, "spans").2 + shape(&segs, "traces").2;
    let depth_after = depth(&st)?;
    let checks = json!({
        "spans_of_the_user_before": of_user_before,
        "traces_with_a_span_of_the_user_before": traces_of_user,
        "spans_of_the_user_after_the_delete": left_before_purge,
        "spans_of_the_user_after_the_purge": left,
        "traces_with_a_span_of_the_user_after": traces_left,
        "span_count": n,
        "spans_before_minus_deleted": spans_before - report.spans_deleted,
        "count_from_saved_sums": from_rows,
        "span_counts_of_all_summaries": in_summaries,
        "trace_ids_among_the_spans": traces_of_spans,
        "summaries": summaries,
        "trace_count": st.trace_count(),
        "deleted_docs_left_in_both_indexes": dead_left,
        "most_span_segments_over_one_moment_before": depth_before,
        "most_span_segments_over_one_moment_after": depth_after,
    });
    let pass = report.traces_deleted == traces_of_user
        && left_before_purge == 0
        && left == 0
        && traces_left == 0
        && n == spans_before - report.spans_deleted
        && from_rows == n
        && in_summaries == n
        && traces_of_spans == summaries
        && summaries == st.trace_count()
        && dead_left == 0
        && purge.segments_with_deleted == 0
        && depth_before == depth_after;
    let budget = magpiedb::testing::ledger(&st); // gate 6 (G6-BUDGET): the byte budgets of the last writer
    st.close().map_err(e)?;
    Ok(json!({
        "store": dir, "user": user, "power": power(), "budget": budget,
        "before": before,
        "delete": {
            "report": report, "delete_ms": delete_ms, "most_memory_mb": delete_peak_mb,
            "at_the_commit": at_commit,
            "span_segments_written_by_the_merge_rule": rule_segments, "span_docs_written_again_by_the_merge_rule": rule_docs,
            "traces_index_segments_written_after_the_commit": rule_traces_segments, "traces_index_docs_written_after_the_commit": rule_traces_docs,
            "wait_for_merges_ms": merges_ms,
            "after_the_merges": after_merges,
        },
        "purge": {
            "report": purge, "purge_ms": purge_ms, "most_memory_mb": purge_peak_mb,
            "span_segments_written": purge_span_segments, "span_docs_written": purge_span_docs,
            "traces_index_segments_written": purge_traces_segments, "traces_index_docs_written": purge_traces_docs,
            "at_the_return": at_return,
            "span_segments_written_by_the_merge_rule_after_the_return": late_span_segments, "span_docs_written_again_by_the_merge_rule_after_the_return": late_span_docs,
            "traces_index_segments_written_after_the_return": late_traces_segments, "traces_index_docs_written_after_the_return": late_traces_docs,
            "after": after_purge,
        },
        "bytes": {"before": before["bytes"], "after_the_delete_and_its_merges": after_merges["bytes"], "after_the_purge": after_purge["bytes"]},
        "layout": {"before": layout_before, "after_the_delete_and_its_merges": layout_after_delete, "after_the_purge": layout_after_purge},
        "checks": checks, "pass": pass,
    }))
}
