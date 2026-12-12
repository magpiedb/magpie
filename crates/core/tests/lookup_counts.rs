//! The counts of the trace-number lookups of the writer (ANU-89 step 3). ONE test in this file: it reads the counters
//! of `testing::COMMIT_TIMES`, which count for the whole process, and a second test in the same process would add to
//! them.

use magpiedb::*;

fn span(t: &str, s: &str, at: i64) -> Span {
    let mut x = Span::new(t, s, "tool_call", at);
    x.input = format!("words of {s}");
    x
}

/// Only ids that may have a summary need a lookup in each traces segment (`Writer::number`).
/// Count ids and probes separately, including hits on terms with only deleted postings.
#[test]
fn the_trace_number_lookups_are_counted() -> Result<()> {
    let d = std::env::temp_dir().join(format!("magpie-lookup-counts-{}", tantivy::index::SegmentId::generate_random().uuid_string()));
    std::fs::create_dir(&d)?;
    let opts = || Options { commit_interval: None, trace_cache_spans: 0, durability: Durability::None, ..Default::default() };
    // Three traces, in two commits: the traces index has two segments (merges need more neighbours).
    let st = Store::open(d.join("warm"), opts())?;
    st.write(vec![span("t1", "a", 1_000), span("t2", "b", 2_000)])?;
    st.commit()?;
    st.write(vec![span("t3", "c", 3_000)])?;
    st.commit()?;
    st.close()?;
    // Opened again: the cache is empty, so a write to t1 looks it up, and t4 and t5 are new.
    let st = Store::open(d.join("warm"), opts())?;
    let segments = st.segments()?.iter().filter(|s| s.index == "traces").count() as u64;
    assert!(segments >= 2, "the test needs two traces segments, it has {segments}");
    let scans = || testing::TRACE_ID_SCANS.each_ref().map(|n| n.load(std::sync::atomic::Ordering::Relaxed));
    let [streams, terms] = scans();
    let before = testing::commit_times();
    st.write(vec![span("t1", "a2", 1_500), span("t4", "d", 4_000), span("t5", "e", 5_000), span("t5", "f", 5_100)])?;
    st.commit()?;
    let after = testing::commit_times();
    let delta = |i: usize| after[i] - before[i];
    assert_eq!(testing::COMMIT_TIME_NAMES[30], "trace ids looked up in the traces index during apply (count)");
    assert_eq!((delta(30), delta(31)), (3, 1), "ids looked up and found: t1, t4, t5 (t5 once), of them t1");
    // t1 has to reach every segment. Either fresh id may be a false positive.
    assert!((segments..=3 * segments).contains(&delta(32)));
    assert_eq!(delta(32) % segments, 0);
    assert_eq!(delta(33), 1, "t1 is in the dictionary of one segment");
    // The answers did not change: t1 has both spans, t4 and t5 are traces of their own.
    assert_eq!((st.span_count(), st.trace_count()), (7, 5));
    assert_eq!(scans(), [streams + segments, terms + 3]);
    println!("first lookup after reopen: streams={segments} terms=3 probes={} hits={}", delta(32), delta(33));
    let warm = scans();
    for i in 0..24 {
        st.write([span(&format!("new{i}"), "s", 6_000 + i)])?;
        st.commit()?;
        assert_eq!(scans(), warm, "scanned tr_id on warm commit {i}");
    }
    println!("24 warm one-span commits: extra streams=0 terms=0");
    // Retention leaves just one live trace. Purge removes any remaining dead
    // documents, and the following commit observes the smaller physical index.
    const HOUR: i64 = 3_600_000;
    st.write([span("survivor", "s", HOUR)])?;
    st.commit()?;
    st.drop_before(HOUR)?;
    st.purge_deleted()?;
    st.write([span("survivor", "again", HOUR + 1)])?;
    st.commit()?;
    st.write([span("survivor", "last", HOUR + 2)])?;
    st.commit()?;
    assert!(scans()[0] > warm[0], "did not reclaim and rebuild after shrink");
    assert_eq!((st.trace_count(), st.span_count()), (1, 3));
    st.close()?;
    // A positive after delete can be an actual dictionary hit with NO live
    // posting. Keep the deleted term in a segment with many live neighbours.
    let st = Store::open(d.join("deleted"), opts())?;
    st.write((0..32).map(|i| span(&format!("id{i}"), "s", i)))?;
    st.commit()?;
    st.delete_traces(&DeleteTraces::TraceIds(vec!["id7".into()]))?;
    assert!(st.segments()?.iter().any(|s| s.index == "traces" && s.deleted_docs > 0));
    let before = testing::commit_times();
    st.write([span("id7", "back", 100)])?;
    st.commit()?;
    let after = testing::commit_times();
    assert_eq!(after[31] - before[31], 0, "the old summary was deleted");
    assert_eq!(after[33] - before[33], 1, "the deleted term still exists");
    assert_eq!((st.span_count(), st.trace_count()), (32, 32));
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}
