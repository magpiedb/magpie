//! How often a small commit reads `meta.json` in full, and asks the merge rules. ONE test in this file: it reads
//! counters of the whole process.

use magpiedb::*;
use std::sync::atomic::Ordering::Relaxed;

/// The merge rules and the readers want the list of the segments. They made the whole `meta.json` for it, with the schema
/// (24 of the 28 KB of the file): 10 times in a commit of one span. And Tantivy asked each rule two times, also when it had
/// no uncommitted segment.
#[test]
fn a_small_commit_never_makes_the_schema_again() -> Result<()> {
    let d = std::env::temp_dir().join(format!("magpie-commit-metas-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let at = |name: &str| testing::COMMIT_TIME_NAMES.iter().position(|n| *n == name).unwrap_or_else(|| panic!("no counter {name:?}"));
    let calls = [at("span index merge rule: calls (count)"), at("traces index merge rule: calls (count)")];
    let counts = || {
        let t = testing::commit_times();
        [tantivy::postings::COUNTS.whole_metas.load(Relaxed), t[calls[0]], t[calls[1]]]
    };
    let st = Store::open(&d, Options { indexing_threads: 1, commit_interval: None, durability: Durability::None, ..Default::default() })?;
    // (Fewer than eight segments: no merge starts, so nothing else asks the rules.)
    for i in 0..5 {
        st.write(vec![Span::new(format!("t{i}"), "s", "tool_call", 1_000_000 + i)])?;
        let before = counts();
        st.commit()?;
        let after = counts();
        let did: Vec<u64> = (0..3).map(|k| after[k] - before[k]).collect();
        // Each rule: once for the new segment, once for the commit.
        assert_eq!(did, [0, 2, 2], "commit {i}: whole reads of meta.json, calls of the span rule, of the traces rule");
    }
    st.close()?;
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}
