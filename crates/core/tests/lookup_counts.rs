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
    let [streams, terms, threads] = scans();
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
    assert_eq!(scans(), [streams + segments, terms + 3, threads], "a small store: the writer reads the ids itself");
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
    in_the_background(&d.join("background"))?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A store with many trace ids (here: over 0) is read by a thread of its own, and only when the exact probes of the
/// writer have cost as much: no write waits for it, and no id is lost between the two.
fn in_the_background(d: &std::path::Path) -> Result<()> {
    let opts = || Options { commit_interval: None, trace_cache_spans: 0, durability: Durability::None, ..Default::default() };
    let scans = || testing::TRACE_ID_SCANS.each_ref().map(|n| n.load(std::sync::atomic::Ordering::Relaxed));
    let probes = || testing::commit_times()[32];
    const OLD: i64 = 4_000;
    let st = Store::open(d, opts())?;
    st.write((0..OLD).map(|i| span(&format!("old{i}"), "s", i)))?;
    st.close()?;
    testing::KNOWN_INLINE_IDS.set(0);
    let st = Store::open(d, opts())?;
    // 4,000 ids cost as much to read as 500 probes: the first 499 new traces (one segment) start nothing.
    let (warm, mut n) = (scans(), 0);
    let mut write_new = |st: &Store, k: usize| -> Result<()> {
        st.write((0..k).map(|i| span(&format!("new{}", n + i), "s", 10_000)))?;
        n += k;
        Ok(())
    };
    write_new(&st, 499)?; // no commit: the traces index keeps its one segment
    st.write([span("old1", "back", 20_000)])?; // the 500th
    while scans()[1] < warm[1] + OLD as u64 {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    // The build read the snapshot of its start. These ids are in no snapshot of it: they are known from their commit.
    st.commit()?;
    // Written until the writer has taken the filter over: then a new id costs no probe.
    for k in 0.. {
        assert!(k < 1_000, "the filter never came");
        let before = probes();
        write_new(&st, 10)?;
        st.commit()?;
        if probes() == before {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(scans(), [warm[0] + 1, warm[1] + OLD as u64, warm[2] + 1], "one walk of the one segment, in a thread of its own");
    // Every id comes back, the ones of the old store and the ones written before, during and after the build.
    let (traces, spans) = (st.trace_count(), st.span_count());
    assert_eq!(traces, OLD as u64 + n as u64);
    st.write((0..OLD).map(|i| span(&format!("old{i}"), "again", 30_000)).chain((0..n).map(|i| span(&format!("new{i}"), "again", 30_000))))?;
    st.commit()?;
    assert_eq!((st.trace_count(), st.span_count()), (traces, spans + traces), "a trace got a second number");
    st.close()?;
    // A writer that gets few new traces never reads the ids.
    let st = Store::open(d, opts())?;
    let warm = scans();
    st.write([span("one", "s", 1), span("old7", "more", 40_000)])?;
    st.commit()?;
    assert_eq!(scans(), warm, "two ids do not pay for a walk of {traces}");
    assert_eq!(st.trace_count(), traces + 1);
    testing::KNOWN_INLINE_IDS.set(testing_default());
    st.close()
}

fn testing_default() -> u64 {
    std::thread::spawn(|| testing::KNOWN_INLINE_IDS.get()).join().unwrap()
}
