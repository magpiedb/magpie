//! Review of `claude/score-key-limit`: tests that the branch does not have.
//!
//! To run: copy this file to `crates/core/tests/score_key_extra.rs` on the merged branch, then
//! `cargo test --release -p magpiedb --test score_key_extra`.
//!
//! Tests 1 to 3 pass on the branch and each catches a planted bug that the tests of the branch miss
//! (`review/score-key-limit.md`, the planted bugs table). Tests 4 and 5 pass too: they write down two limits of
//! the rule as it is, they are not asked-for behaviour.

use std::path::PathBuf;

use magpiedb::*;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-review-key-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn opts() -> Options {
    Options { commit_interval: None, durability: Durability::Os, ..Default::default() }
}

/// The key of `Score::new("t", name, ..)` is "t", three separator bytes and the name.
fn name_for_key(bytes: usize) -> String {
    "n".repeat(bytes - 4)
}

/// 1. The long key is refused at every place of the batch (the branch only tests it as the last score).
#[test]
fn a_long_key_is_refused_at_every_place_of_a_batch() -> Result<()> {
    let d = dir("place");
    let st = Store::open(&d, opts())?;
    let ok = |name: &str| Score::new("t", name, 1.0, 5);
    let bad = || Score::new("t", name_for_key(65_531), 1.0, 5);
    for batch in [vec![bad(), ok("a"), ok("b")], vec![ok("a"), bad(), ok("b")], vec![ok("a"), ok("b"), bad()], vec![bad()]] {
        let e = st.write_scores(batch).unwrap_err().to_string();
        assert!(e.ends_with("are longer than 65530 bytes together"), "{e}");
    }
    st.commit()?;
    assert_eq!(st.get_scores("t")?.len(), 0, "a part of a refused batch was stored");
    st.close()?;
    std::fs::remove_dir_all(d).unwrap();
    Ok(())
}

/// 2. The rule counts bytes, as the index does, not characters (the branch only tests ASCII).
#[test]
fn the_rule_counts_bytes_not_characters() -> Result<()> {
    let d = dir("bytes");
    let st = Store::open(&d, opts())?;
    // 32,763 characters of 2 bytes: the key has 65,530 bytes and 32,767 characters.
    let fits = "\u{e9}".repeat(32_763);
    assert_eq!(fits.len() + 4, 65_530);
    for value in [1.0, 2.0] {
        st.write_scores([Score::new("t", fits.clone(), value, 5)])?;
        st.commit()?;
    }
    assert_eq!(st.get_scores("t")?.iter().map(|s| s.value).collect::<Vec<_>>(), [2.0], "the longest key was not replaced");
    // One byte more: 65,531 bytes in 32,768 characters.
    let long = format!("x{fits}");
    let e = st.write_scores([Score::new("t", long, 3.0, 5)]).unwrap_err().to_string();
    assert!(e.ends_with("are longer than 65530 bytes together"), "{e}");
    st.close()?;
    std::fs::remove_dir_all(d).unwrap();
    Ok(())
}

/// 3. An optional field that is `""` is "not set": it adds nothing to the key, so the longest key still fits.
#[test]
fn an_empty_optional_field_adds_nothing_to_the_key() -> Result<()> {
    let d = dir("empty");
    let st = Store::open(&d, opts())?;
    let s = Score { eval_id: Some(String::new()), author_id: Some(String::new()), source: Some(String::new()), span_id: Some(String::new()), ..Score::new("t", name_for_key(65_530), 1.0, 5) };
    st.write_scores([s])?;
    st.commit()?;
    assert_eq!(st.get_scores("t")?.len(), 1);
    st.close()?;
    std::fs::remove_dir_all(d).unwrap();
    Ok(())
}

/// 4. A LIMIT, written down: a score with a long key that an older build stored comes out in the export, and the
/// write of that line into a store of this build is refused. So such a score does not move by export and import.
#[test]
fn limit_an_old_long_key_does_not_come_back_from_an_export() -> Result<()> {
    let (d, d2) = (dir("export-old"), dir("export-new"));
    let st = Store::open(&d, opts())?;
    testing::OLD_IDS.set(true);
    st.write_scores([Score::new("t", name_for_key(65_531), 1.0, 5), Score::new("t", "short", 1.0, 5)])?;
    testing::OLD_IDS.set(false);
    st.commit()?;
    let text = st.export_scores(&ScoreExportQuery::default())?.collect::<Result<String>>()?;
    let lines: Vec<Score> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 2);
    let new = Store::open(&d2, opts())?;
    let taken = lines.into_iter().filter(|s| new.write_scores([s.clone()]).is_ok()).count();
    assert_eq!(taken, 1, "only the short one goes into a store of this build");
    st.close()?;
    new.close()?;
    [d, d2].iter().for_each(|d| std::fs::remove_dir_all(d).unwrap());
    Ok(())
}

/// 5. A LIMIT, written down: a trace id of 65,530 bytes is a valid id of a span, and no score can be on that trace
/// (the key is the trace id, three bytes and a name of one byte at least).
#[test]
fn limit_a_trace_with_the_longest_id_takes_no_score() -> Result<()> {
    let d = dir("longest-trace");
    let st = Store::open(&d, opts())?;
    let trace = "t".repeat(65_530);
    st.write(vec![Span::new(trace.clone(), "s", "agent_run", 1)])?;
    assert!(st.write_scores([Score::new(trace.clone(), "q", 1.0, 5)]).is_err());
    // The longest trace id that takes a score with a name of one byte.
    st.write_scores([Score::new("t".repeat(65_526), "q", 1.0, 5)])?;
    st.commit()?;
    st.close()?;
    std::fs::remove_dir_all(d).unwrap();
    Ok(())
}
