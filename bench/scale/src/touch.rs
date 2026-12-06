//! `magpie-scale touch`: what a rebuild of old trace hours does to the time order of the segments, against what a
//! plain `upsert` of old spans does today (ANU-72 build step 3, change 3a-2; docs/DESIGN-PIECES.md section 13,
//! "Measured"). Counts, no times.
//!
//! On a kept store, for one trace in `--every` (oldest first): its oldest span is written again by `upsert`, as it
//! is. One commit for each 100 such traces.
//! - Without `--rebuild`: a plain `upsert`, as every store does today. The new version of the span lands in the
//!   newest segment.
//! - With `--rebuild`: the same calls with the test hook `testing::DIRTY` on, so the hour of that span of its trace
//!   is rebuilt: every document of the trace and hour is written again into the newest segment.
//! Then the report of `magpie-scale segments` on the store. Compare `depth_mean` of the two runs on two copies of
//! one store (the stop rule: with rebuilds at most 1.1 times the value with plain upserts).
//!
//! The store is changed in place: run it on a copy (`cp -cR` on APFS costs no disk).

use std::path::Path;

use magpiedb::*;
use serde_json::{json, Value};

pub fn run(dir: &Path, every: u64, rebuild: bool) -> Result<Value, String> {
    let e = |e: Error| e.to_string();
    testing::DIRTY.set(rebuild as u64);
    let st = Store::open(dir, Options { commit_interval: None, durability: Durability::None, pieces: crate::pieces(), ..Options::default() }).map_err(e)?;
    testing::DIRTY.set(0);
    let before = crate::segments::run(&st)?;
    // One trace in `every`, oldest first.
    let (mut ids, mut cursor, mut seen) = (Vec::new(), None, 0u64);
    loop {
        let page = st.find_traces(&TraceQuery { sort: Sort::Oldest, limit: 10_000, cursor, ..Default::default() }).map_err(e)?;
        for t in &page.traces {
            if seen % every == 0 {
                ids.push(t.trace_id.clone());
            }
            seen += 1;
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    let (mut spans_of_touched, mut commits) = (0u64, 0u64);
    for batch in ids.chunks(100) {
        for id in batch {
            let mut spans = st.get_trace(id).map_err(e)?;
            spans_of_touched += spans.len() as u64;
            spans.sort_by_key(|s| s.started_at);
            st.upsert(spans.into_iter().take(1)).map_err(e)?;
        }
        st.commit().map_err(e)?;
        commits += 1;
    }
    let counts = testing::rebuild_counts(&st);
    let after = crate::segments::run(&st)?;
    let spans = st.span_count();
    st.close().map_err(e)?;
    let depth = |v: &Value| v["spans"]["depth_mean"].clone();
    Ok(json!({
        "pass": true, "store": dir, "mode": if rebuild { "the oldest span of each touched trace by upsert, with testing::DIRTY on: its trace hour is rebuilt" } else { "the oldest span of each touched trace by a plain upsert" },
        "one_trace_in": every, "traces": seen, "traces_touched": ids.len(), "spans_of_the_touched_traces": spans_of_touched, "commits": commits, "spans_in_the_store": spans,
        "rebuild": testing::REBUILD_NAMES.iter().zip(counts).map(|(k, v)| (k.to_string(), json!(v))).collect::<serde_json::Map<_, _>>(),
        "segments_that_cover_one_moment_before": depth(&before), "segments_that_cover_one_moment_after": depth(&after),
        "segments_before": before, "segments_after": after,
    }))
}
