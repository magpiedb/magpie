//! What a commit costs as the store grows (ANU-89). ONE test in this file: it reads the counters of
//! `testing::COMMIT_TIMES`, which count for the whole process, and a second test in the same process would add to
//! them.

use magpiedb::*;

fn dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-commit-cost-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// The merge rule of the span index looks at the room on the disk for a merge, with the bytes of the segments
/// (merge.rs `BytesOf`). It read the folder of the index once for EACH segment, in each of its calls, and Tantivy
/// calls it about twenty times per commit (once per new segment, once per commit, once per merge that ends). On the
/// 1 B load (F106) the folder held about 4,800 files and 800 segments: an estimated 8,000 reads of 4,800 names per
/// commit (F125: estimated from its 101-segment row and the counts of F106, not measured at 1 B).
/// A call must read the folder at most once, however many segments the index has.
#[test]
fn a_call_of_the_merge_rule_reads_the_folder_at_most_once() -> Result<()> {
    let d = dir("reads");
    // One segment per commit; with the smallest merge limit (a cap of 2,000 documents) a segment of 1,100 spans is
    // finished (over half the cap) and never merges: each commit adds one committed segment.
    let st = Store::open(&d, Options { indexing_threads: 1, commit_interval: None, durability: Durability::None, final_segment_bytes: 1, ..Default::default() })?;
    let batch = |c: usize| -> Vec<Span> {
        (0..1_100).map(|i| {
            let mut s = Span::new(&format!("t{c}-{}", i / 6), &format!("s{c}-{i}"), "tool_call", 1_000_000 + (c * 1_100 + i) as i64);
            s.input = format!("words of span {i}");
            s
        }).collect()
    };
    for c in 0..8 {
        st.write(batch(c))?;
        st.commit()?;
    }
    let segments = st.segment_count();
    assert!(segments >= 8, "the test needs many committed span segments, it has {segments}");
    let before = testing::commit_times();
    st.write(batch(8))?;
    st.commit()?;
    st.close()?;
    let after = testing::commit_times();
    let (calls, reads) = (after[17] - before[17], after[21] - before[21]);
    assert!(calls > 0, "the merge rule of the span index was not asked");
    assert!(reads <= calls, "{reads} reads of the folder in {calls} calls of the merge rule, with {segments} span segments: a read per segment");
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}
