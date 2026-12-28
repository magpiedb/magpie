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
/// calls it about twenty times per commit (once per new segment, once per commit, once per merge that ends). The fix
/// of F125 read the folder once per call: still 34 reads per harness commit of a folder of 4,700 files on the 1 B
/// load of F137, and the rule grew 8.8 times. Now it keeps the bytes of each segment by its id (ANU-89 step 1): it
/// reads no folder at all, and a commit looks only at the files of the segments that are new to the rule.
#[test]
fn the_merge_rule_reads_no_folder_and_looks_only_at_new_segments() -> Result<()> {
    let d = dir("reads");
    let at = |name: &str| testing::COMMIT_TIME_NAMES.iter().position(|n| *n == name).unwrap_or_else(|| panic!("no counter {name:?}"));
    let (calls_at, reads_at) = (at("span index merge rule: calls (count)"), at("span index merge rule: reads of the folder (count)"));
    let (tcalls_at, treads_at) = (at("traces index merge rule: calls (count)"), at("traces index merge rule: reads of the folder (count)"));
    let start = testing::commit_times();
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
    let opened = || tantivy::postings::COUNTS.loaded_segments.load(std::sync::atomic::Ordering::Relaxed);
    let (before, open) = (testing::commit_times(), opened());
    st.write(batch(8))?;
    st.commit()?;
    let (after, open) = (testing::commit_times(), opened() - open);
    // The readers of the two indexes open what is new: the new segment of each, and the segment of the traces index with
    // the commit record and the sums that this commit replaced. (They opened every segment again: more than 9.)
    assert!((2..=4).contains(&open), "the readers opened {open} segments after one commit, with {segments} span segments before it");
    st.close()?;
    let all = testing::commit_times();
    // The counters are of the whole process, and this file has one test: the changes are this store's.
    let (calls, reads) = (all[calls_at] - start[calls_at], all[reads_at] - start[reads_at]);
    let (tcalls, treads) = (all[tcalls_at] - start[tcalls_at], all[treads_at] - start[treads_at]);
    assert!(calls > 0 && tcalls > 0, "the merge rules were not asked ({calls} and {tcalls} calls)");
    assert_eq!((reads, treads), (0, 0), "reads of the folder in {calls} calls of the span rule and {tcalls} of the traces rule, with {segments} span segments");
    // The one commit added one span segment: its six files, and nothing of the 8 segments the rule knows.
    let looks_at = at("span index merge rule: segment files looked at (count)");
    let looks = after[looks_at] - before[looks_at];
    assert!(looks <= 7, "{looks} files looked at for one new span segment, with {segments} segments");
    assert!(all[looks_at] - start[looks_at] >= 6 * segments as u64, "every segment was looked at once");
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}
