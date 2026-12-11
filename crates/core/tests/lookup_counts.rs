//! The counts of the trace-number lookups of the writer (ANU-89 step 3). ONE test in this file: it reads the counters
//! of `testing::COMMIT_TIMES`, which count for the whole process, and a second test in the same process would add to
//! them.

use magpiedb::*;

fn dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-lookup-counts-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn span(t: &str, s: &str, at: i64) -> Span {
    let mut x = Span::new(t, s, "tool_call", at);
    x.input = format!("words of {s}");
    x
}

/// A write to a trace that is not pending and not in the writer's cache looks the trace id up in every traces
/// segment (`Writer::number`). The counters say how many ids were looked up and found, and how many dictionary
/// lookups that made and found the id: a new trace is found in no segment.
#[test]
fn the_trace_number_lookups_are_counted() -> Result<()> {
    let d = dir("counts");
    let opts = || Options { commit_interval: None, durability: Durability::None, ..Default::default() };
    // Three traces, in two commits: the traces index has two segments (merges need more neighbours).
    let st = Store::open(&d, opts())?;
    st.write(vec![span("t1", "a", 1_000), span("t2", "b", 2_000)])?;
    st.commit()?;
    st.write(vec![span("t3", "c", 3_000)])?;
    st.commit()?;
    st.close()?;
    // Opened again: the cache is empty, so a write to t1 looks it up, and t4 and t5 are new.
    let st = Store::open(&d, opts())?;
    let segments = st.segments()?.iter().filter(|s| s.index == "traces").count() as u64;
    assert!(segments >= 2, "the test needs two traces segments, it has {segments}");
    let before = testing::commit_times();
    st.write(vec![span("t1", "a2", 1_500), span("t4", "d", 4_000), span("t5", "e", 5_000), span("t5", "f", 5_100)])?;
    st.commit()?;
    let after = testing::commit_times();
    let delta = |i: usize| after[i] - before[i];
    assert_eq!(testing::COMMIT_TIME_NAMES[30], "trace ids looked up in the traces index during apply (count)");
    assert_eq!((delta(30), delta(31)), (3, 1), "ids looked up and found: t1, t4, t5 (t5 once), of them t1");
    assert_eq!(delta(32), 3 * segments, "one dictionary lookup per id and traces segment");
    assert_eq!(delta(33), 1, "t1 is in the dictionary of one segment");
    // The answers did not change: t1 has both spans, t4 and t5 are traces of their own.
    assert_eq!((st.span_count(), st.trace_count()), (7, 5));
    st.close()?;
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}
