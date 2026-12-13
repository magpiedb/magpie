//! A bad negative gives a late span a second number. Check the numbers in both indexes
//! independently of the writer, including when the last summary was deleted before a crash.
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use magpiedb::*;

struct Folder(PathBuf, bool);

impl Folder {
    fn new(background: bool) -> Self {
        let d = std::env::temp_dir().join(format!("magpie-numbers-{}", tantivy::index::SegmentId::generate_random().uuid_string()));
        std::fs::create_dir(&d).unwrap();
        Self(d, background)
    }

    fn open(&self, durability: Durability) -> Result<Store> {
        testing::KNOWN_INLINE_IDS.set(if self.1 { 0 } else { 1 << 18 }); // read by a thread of their own, or not
        Store::open(&self.0, Options { trace_cache_spans: 0, commit_interval: None, durability, ..Options::default() })
    }

    // On a closed store. Exactly one summary per id, a different number per summary,
    // and the very same number on every live span. No match can come from the cache.
    fn numbers(&self) -> Result<BTreeMap<String, u64>> {
        let mut summaries = BTreeMap::new();
        let mut spans = BTreeSet::new();
        for (summary, path) in [(true, self.0.join("traces")), (false, self.0.clone())] {
            let s = internals::searcher(&internals::open_index(path)?)?;
            for seg in s.segment_readers() {
                let nums = seg.fast_fields().u64("trace_num")?;
                let ids = seg.fast_fields().str("trace_id")?;
                for doc in seg.doc_ids_alive() {
                    let Some(n) = nums.first(doc) else {
                        assert!(summary, "span with no number");
                        continue; // score, rollup, session or commit
                    };
                    let ids = ids.as_ref().unwrap();
                    let mut id = String::new();
                    assert!(ids.ord_to_str(ids.term_ords(doc).next().unwrap(), &mut id)?);
                    assert_ne!(n, 0);
                    if summary {
                        assert_eq!(summaries.insert(id.clone(), n), None, "two summaries for {id}");
                    } else {
                        assert_eq!(summaries.get(&id), Some(&n), "span and summary disagree for {id}");
                        spans.insert(id);
                    }
                }
            }
        }
        assert_eq!(summaries.len(), spans.len());
        assert_eq!(summaries.len(), summaries.values().collect::<BTreeSet<_>>().len());
        Ok(summaries)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn span(id: &str, name: &str, at: i64) -> Span {
    Span { input: name.into(), ..Span::new(id, name, "tool_call", at) }
}

#[test]
fn every_id_returns_after_growth_and_a_cold_start() -> Result<()> {
    [false, true].into_iter().try_for_each(every_id_returns_after_growth_and_a_cold_start_in)
}

fn every_id_returns_after_growth_and_a_cold_start_in(background: bool) -> Result<()> {
    let d = Folder::new(background);
    let mut ids: Vec<_> = (0..5000).map(|i| format!("id{i:08}")).collect();
    ids.extend(["A", "a", "a\0", "a\0b", "冬🐦"].map(String::from));
    ids.push("x".repeat(2048));
    let st = d.open(Durability::None)?;
    for batch in ids.chunks(1000) {
        st.write(batch.iter().map(|t| span(t, "first", 1)))?;
        st.commit()?;
    }
    // Reach every layer on the same writer, including keys that were false positives at insertion.
    st.write(ids.iter().map(|t| span(t, "second", 2)))?;
    st.commit()?;
    assert_eq!(st.trace_count(), ids.len() as u64);
    st.close()?;
    let before = d.numbers()?;
    assert_eq!(before.len(), ids.len());
    let st = d.open(Durability::None)?;
    st.upsert(ids.iter().rev().map(|t| span(t, "second", 3)))?;
    st.commit()?;
    assert_eq!(st.span_count(), 2 * ids.len() as u64);
    st.close()?;
    assert_eq!(d.numbers()?, before);
    Ok(())
}

#[test]
fn a_survivor_keeps_its_number_through_delete_purge_and_retention() -> Result<()> {
    [false, true].into_iter().try_for_each(a_survivor_keeps_its_number_through_delete_purge_and_retention_in)
}

fn a_survivor_keeps_its_number_through_delete_purge_and_retention_in(background: bool) -> Result<()> {
    const HOUR: i64 = 3_600_000;
    let d = Folder::new(background);
    let st = d.open(Durability::Os)?;
    st.write([span("a", "early", 5), span("a", "keep", HOUR), span("b", "die", 4), span("c", "old", 3), span("d", "keep", HOUR)])?;
    st.close()?;
    let before = d.numbers()?;
    let st = d.open(Durability::Os)?;
    st.write([span("a", "late", HOUR + 1)])?;
    st.commit()?;
    let segments = |st: &Store| -> Result<BTreeSet<_>> {
        Ok(st.segments()?.into_iter().filter(|s| s.index == "traces").map(|s| s.id).collect())
    };
    let old = segments(&st)?;
    st.delete_traces(&DeleteTraces::TraceIds(vec!["b".into()]))?;
    st.purge_deleted()?;
    assert!(!old.is_subset(&segments(&st)?), "no traces segment was replaced");
    st.write([span("d", "later", HOUR + 2), span("b", "again", HOUR + 2)])?;
    st.commit()?;
    st.drop_before(HOUR)?;
    st.write([span("a", "last", HOUR + 3), span("d", "last", HOUR + 4)])?;
    st.commit()?;
    assert_eq!((st.trace_count(), st.span_count()), (3, 7));
    assert_eq!(st.get_trace("b")?[0].span_id, "again");
    assert!(st.get_trace("c")?.is_empty());
    st.close()?;
    let after = d.numbers()?;
    for id in ["a", "d"] {
        assert_eq!(after[id], before[id]);
    }
    Ok(())
}

#[test]
fn repair_finds_an_orphan_on_spans_and_a_late_write_finds_the_repaired_summary() -> Result<()> {
    [false, true].into_iter().try_for_each(repair_finds_an_orphan_on_spans_and_a_late_write_finds_the_repaired_summary_in)
}

fn repair_finds_an_orphan_on_spans_and_a_late_write_finds_the_repaired_summary_in(background: bool) -> Result<()> {
    let d = Folder::new(background);
    let st = d.open(Durability::None)?;
    st.write([span("a", "first", 1), span("z", "guard", 1)])?;
    st.close()?;
    let before = d.numbers()?;
    let st = d.open(Durability::None)?;
    st.delete_trace("a")?;
    testing::fail_commits(&st, 1, 1); // summary gone, spans still live, no log
    assert!(st.commit().is_err());
    drop(st);
    let st = d.open(Durability::None)?;
    st.write([span("a", "second", 2)])?;
    st.commit()?;
    assert_eq!((st.trace_count(), st.span_count()), (2, 3));
    st.close()?;
    assert_eq!(d.numbers()?, before);
    Ok(())
}

/// The same orphan, when a merge took the dead summary out of the traces index too: the filter then says "new", and
/// only the spans still know the number.
#[test]
fn repair_finds_an_orphan_whose_summary_is_in_no_dictionary() -> Result<()> {
    let d = Folder::new(false);
    let st = d.open(Durability::None)?;
    st.write([span("a", "first", 1), span("z", "guard", 1)])?;
    st.close()?;
    let before = d.numbers()?;
    let st = d.open(Durability::None)?;
    st.delete_trace("a")?;
    testing::fail_commits(&st, 1, 1); // summary gone, spans still live, no log
    assert!(st.commit().is_err());
    drop(st);
    {
        let index = internals::open_index(d.0.join("traces"))?;
        let mut w = index.writer_with_num_threads::<tantivy::TantivyDocument>(1, 15_000_000)?;
        w.merge(&index.searchable_segment_ids()?).wait()?;
        w.wait_merging_threads()?;
        let id = index.schema().get_field("tr_id")?;
        for seg in magpiedb::internals::searcher(&index)?.segment_readers() {
            assert!(seg.inverted_index(id)?.terms().get(b"a")?.is_none(), "the dead summary is still in a dictionary");
        }
    }
    let st = d.open(Durability::None)?;
    st.write([span("a", "second", 2)])?;
    st.commit()?;
    assert_eq!((st.trace_count(), st.span_count()), (2, 3));
    st.close()?;
    assert_eq!(d.numbers()?, before);
    Ok(())
}

#[test]
fn replay_keeps_the_number_on_either_side_of_the_traces_commit() -> Result<()> {
    [false, true].into_iter().try_for_each(replay_keeps_the_number_on_either_side_of_the_traces_commit_in)
}

fn replay_keeps_the_number_on_either_side_of_the_traces_commit_in(background: bool) -> Result<()> {
    for at in [0, 1] {
        let d = Folder::new(background);
        let st = d.open(Durability::Disk)?;
        st.write([span("old", "first", 1)])?;
        st.close()?;
        let before = d.numbers()?;
        let st = d.open(Durability::Disk)?;
        st.write([span("old", "again", 2), span("new", "first", 2)])?;
        testing::fail_commits(&st, 1, at);
        assert!(st.commit().is_err());
        drop(st);
        let st = d.open(Durability::Disk)?;
        assert_eq!((st.trace_count(), st.span_count()), (2, 3));
        st.write([span("old", "last", 3), span("new", "last", 3)])?;
        st.commit()?;
        assert_eq!((st.trace_count(), st.span_count()), (2, 5));
        st.close()?;
        assert_eq!(d.numbers()?["old"], before["old"]);
    }
    Ok(())
}
