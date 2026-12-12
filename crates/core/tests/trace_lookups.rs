//! One test only. COMMIT_TIMES is shared by all writers in a process.
use magpiedb::*;

#[test]
fn new_ids_skip_at_least_nine_in_ten_probes_at_each_segment_count() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("magpie-lookup-{}", tantivy::index::SegmentId::generate_random().uuid_string()));
    std::fs::create_dir(&dir)?;
    let opts = || Options { commit_interval: None, durability: Durability::None, trace_cache_spans: 0, ..Default::default() };
    let mut st = Store::open(&dir, opts())?;
    let mut most_segments = 0;
    let mut losses = Vec::new();
    let (mut probes, mut pairs) = (0, 0);
    const BATCH: u64 = 1024;
    for c in 0..40 {
        let cold = c == 2 || c == 30;
        if cold {
            st.close()?;
            st = Store::open(&dir, opts())?;
        }
        let segments = st.segments()?.iter().filter(|s| s.index == "traces").count() as u64;
        if c == 1 {
            assert_eq!(segments, 1);
        }
        let before = testing::commit_times();
        st.write((c * BATCH..(c + 1) * BATCH).map(|i| {
            // Interleave across segments. All ids share a prefix and the last byte.
            let id = format!("trace-{:016x}-a", i.wrapping_mul(0x9e3779b97f4a7c15));
            Span::new(id, "s", "tool_call", i as i64)
        }))?;
        st.commit()?;
        let after = testing::commit_times();
        let delta = |i: usize| after[i] - before[i];
        assert_eq!((delta(30), delta(31), delta(33)), (BATCH, 0, 0));
        assert_eq!((st.trace_count(), st.span_count()), ((c + 1) * BATCH, (c + 1) * BATCH));
        let possible = BATCH * segments;
        let actual = delta(32);
        println!("commit={c} reopen={cold} segments={segments} new={BATCH} pairs={possible} probes={actual}");
        probes += actual;
        pairs += possible;
        most_segments = most_segments.max(segments);
        // After an open the writer asks the dictionaries until that cost as much as reading the ids (known.rs): the
        // first commit after it may have no filter. It counts in the whole sum below.
        if actual * 10 > possible && !cold {
            // Finish the run so that the old writer prints every control row too.
            losses.push(c);
        }
    }
    st.close()?;
    std::fs::remove_dir_all(dir)?;
    println!("new={} pairs={pairs} probes={probes} most_segments={most_segments}", BATCH * 40);
    assert!(most_segments >= 8);
    assert!(losses.is_empty(), "missed the 90% target in commits {losses:?}");
    assert!(10 * probes <= pairs, "new ids still probe the dictionaries");
    Ok(())
}
