//! What a delete and a purge write again (ANU-65): a delete alone writes nothing, a purge writes every live
//! document at most once and leaves segments that the merge rule does not join after it, and a purge that loses a
//! race against a merge of the rule still takes every deleted document off the disk.
//!
//! These tests set switches of `magpiedb::testing` that hold for the whole process: they run one at a time (`ONE`),
//! and they are not in `delete.rs` because of that.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};

use magpiedb::*;

const HOUR: i64 = 3_600_000;
static ONE: Mutex<()> = Mutex::new(());

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-purge-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn span(t: &str, s: &str, at: i64, user: &str, input: &str) -> Span {
    let mut x = Span::new(t, s, "model_generation", at);
    x.user_id = Some(user.into());
    x.input = input.into();
    x.ended_at = Some(at + 9);
    x
}

/// The span segments in time order: (id, live documents, deleted documents).
fn span_segments(st: &Store) -> Result<Vec<(String, u32, u32)>> {
    let mut v: Vec<(i64, String, u32, u32)> = st.segments()?.into_iter().filter(|s| s.index == "spans").map(|s| (s.from.unwrap_or(i64::MAX), s.id, s.docs, s.deleted_docs)).collect();
    v.sort();
    Ok(v.into_iter().map(|(_, id, docs, dead)| (id, docs, dead)).collect())
}

fn sizes(segs: &[(String, u32, u32)]) -> Vec<(u32, u32)> {
    segs.iter().map(|s| (s.1, s.2)).collect()
}

/// Every span segment that a `meta.json` of the store names from now on, with the documents it was written with.
/// A segment that the list did not hold before was written by a merge (no span is written in these tests after it).
fn watch(st: &Store) -> Result<Arc<Mutex<BTreeMap<String, u64>>>> {
    let seen: Arc<Mutex<BTreeMap<String, u64>>> = Default::default();
    let for_hook = seen.clone();
    st.on_commit(move |cp| {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&cp.spans_meta) else { return };
        for seg in v["segments"].as_array().into_iter().flatten() {
            if let (Some(id), Some(docs)) = (seg["segment_id"].as_str(), seg["max_doc"].as_u64()) {
                for_hook.lock().unwrap().entry(id.replace('-', "")).or_insert(docs);
            }
        }
    })?;
    Ok(seen)
}

/// The documents of the span segments in `seen` that `had` does not hold, sorted.
fn written(seen: &Mutex<BTreeMap<String, u64>>, had: &BTreeSet<String>) -> Vec<u64> {
    let mut v: Vec<u64> = seen.lock().unwrap().iter().filter(|(id, _)| !had.contains(*id)).map(|(_, docs)| *docs).collect();
    v.sort();
    v
}

/// The smallest segment limit: a span segment with more than 1,000 documents is finished, and no merge makes one
/// with more than 2,000 (`Writer::update_merge_policy`).
fn small_cap() -> Options {
    Options { commit_interval: None, durability: Durability::None, final_segment_bytes: 1, ..Default::default() }
}

/// Five commits, one span segment each, in time order: three of 1,040 spans (finished: over half the cap) and two
/// of 600 (open: two neighbours wait for a third). Traces have 8 spans. In each big segment 13 traces of 130 are of
/// user `u0`: 104 spans, 10%. The small ones have no span of that user.
fn build(d: &Path) -> Result<Store> {
    let st = Store::open(d, small_cap())?;
    for (seg, traces) in [130, 130, 130, 75, 75].into_iter().enumerate() {
        let mut batch = Vec::new();
        for t in 0..traces {
            let who = if traces == 130 && t % 10 == 0 { "u0".to_string() } else { format!("u{}", 1 + t % 7) };
            for s in 0..8 {
                batch.push(span(&format!("t{seg}-{t}"), &format!("s{s}"), seg as i64 * HOUR + (t * 8 + s) as i64, &who, "refund the order"));
            }
        }
        st.write(batch)?;
        st.commit()?;
    }
    Ok(st)
}

/// Closes the store (that waits for the merges of the merge rule) and opens it again.
fn settle(st: Store, d: &Path) -> Result<Store> {
    st.close()?;
    Store::open(d, small_cap())
}

#[test]
fn a_delete_writes_nothing_again_and_a_purge_writes_each_document_once() -> Result<()> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    // (documents written by the purge and by the rule after it, span segments at the end) for the purge as it is,
    // and for the purge that writes each segment alone (before ANU-65).
    let mut counts = Vec::new();
    for alone in [false, true] {
        let d = dir(if alone { "alone" } else { "plan" });
        let mut st = settle(build(&d)?, &d)?;
        let before = span_segments(&st)?;
        assert_eq!(sizes(&before), [(1040, 0), (1040, 0), (1040, 0), (600, 0), (600, 0)], "one segment per commit, and the rule joins none");

        // The delete: 104 spans out of each big segment. They have 936 live documents then, under half the cap.
        let r = st.delete_user("u0")?;
        assert_eq!((r.traces_deleted, r.spans_deleted, r.segments_touched), (39, 312, 3));
        st = settle(st, &d)?;
        let after_delete = span_segments(&st)?;
        // The rule wrote nothing again: the same segments, with their deleted documents. (With "finished = more
        // live documents than half the cap" it joined 0 with 1 and 2 with 3 here.)
        assert_eq!(after_delete.iter().map(|s| &s.0).collect::<Vec<_>>(), before.iter().map(|s| &s.0).collect::<Vec<_>>(), "the delete made the merge rule write segments again");
        assert_eq!(sizes(&after_delete), [(936, 104), (936, 104), (936, 104), (600, 0), (600, 0)]);
        let dead_before: u64 = st.segments()?.iter().map(|s| s.deleted_docs as u64).sum();

        // The purge.
        testing::PURGE_ALONE.store(alone, Relaxed);
        let seen = watch(&st)?;
        let had: BTreeSet<String> = seen.lock().unwrap().keys().cloned().collect();
        let p = st.purge_deleted();
        testing::PURGE_ALONE.store(false, Relaxed);
        let p = p?;
        assert_eq!(p.segments_with_deleted, 0, "{p:?}");
        let at_return = sizes(&span_segments(&st)?);
        st = settle(st, &d)?;
        let end = sizes(&span_segments(&st)?);
        let new = written(&seen, &had);
        if alone {
            // Each of the three alone (936 documents each). They are open then, and the rule joins open neighbours:
            // which ones depends on which merges of the purge still run when it is asked (they are walls). Segment
            // 2 always has two open neighbours behind it, so at least one segment is written a second time.
            assert_eq!(new[..3], [936, 936, 936], "{p:?}");
            assert!(new.len() > 3 && new.iter().sum::<u64>() >= 2808 + 1536, "{new:?} {p:?}");
            assert_eq!(end.iter().map(|s| s.0).sum::<u32>(), 4008);
        } else {
            // 0 with 1 (1,872 live documents, under the cap of 2,000), and 2 with the clean segment 3 (1,536): the
            // rule would join them after it. The last segment is not written. Every live document of the four is
            // written once, and after the purge the rule joins nothing: the list at the return is the list after
            // the wait for the merges.
            assert_eq!(new, [1536, 1872], "{p:?}");
            assert_eq!(at_return, [(1872, 0), (1536, 0), (600, 0)]);
            // The report counts both indexes. Spans: 4 segments, 3,408 live documents written, 312 deleted ones
            // removed. The clean segment adds to the first two and nothing to the third. The traces index adds
            // its deleted documents (and the commit record that the purge's own commit replaced).
            assert!(p.segments_rewritten >= 4 && p.docs_rewritten >= 3408, "{p:?}");
            assert!((312..=dead_before + 2).contains(&p.docs_removed), "{p:?}, {dead_before} deleted documents before it");
            assert_eq!(end, at_return);
        }
        eprintln!("alone: {alone}: span segments written {new:?}, at the end {end:?}; {p:?}");
        assert!(end.iter().all(|s| s.1 == 0), "{end:?}");
        // What stays is all there.
        assert_eq!((st.span_count(), st.trace_count()), (4320 - 312, 540 - 39));
        assert_eq!(st.count(&Filter { user_id: Some("u0".into()), ..Default::default() })?, 0);
        assert_eq!(st.count(&Filter { text: Some(Text::words("refund")), ..Default::default() })?, 4320 - 312);
        counts.push((new.iter().sum::<u64>(), end.len()));
        st.close()?;
        let _ = std::fs::remove_dir_all(&d);
    }
    eprintln!("span documents written to take 312 deleted spans off the disk (4,008 stay): {:?} with the plan, {:?} with each segment alone (documents, segments at the end)", counts[0], counts[1]);
    assert_eq!(counts[0], (3408, 3));
    Ok(())
}

/// A purge loses a race: a merge of the merge rule that began before the purge's commit holds a segment with a
/// deleted document, and ends first. That merge copied the document (it was live when the merge began), so the new
/// segment holds it as a deleted document. The second round of the purge must write that segment again.
///
/// The race is made on purpose: the purge waits between its plan and the start of its merges
/// (`testing::PURGE_PAUSE_MS`), so the rule's merge ends first, every time.
#[test]
fn a_purge_that_loses_a_race_still_removes_every_deleted_document() -> Result<()> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    const PER_COMMIT: usize = 12_000;
    let d = dir("race");
    let st = Store::open(&d, Options { commit_interval: None, durability: Durability::None, ..Default::default() })?;
    let text = "refund the order and tell the customer when the money is back ".repeat(4);
    let batch = |round: usize, n: usize| -> Vec<Span> { (0..PER_COMMIT).map(|i| span(&format!("t{round}-{n}-{i}"), "s0", (round * 8 + n) as i64 * HOUR + i as i64, "u1", &text)).collect() };
    let lost_before = testing::PURGE_LOST.load(Relaxed);
    let mut rounds = 0;
    // Up to 3 tries: on a very slow machine the rule's merge can end before the purge's plan, and then there is no race.
    while testing::PURGE_LOST.load(Relaxed) == lost_before && rounds < 3 {
        // 7 commits: 7 small segments that wait for an eighth.
        for n in 0..7 {
            st.write(batch(rounds, n))?;
            st.commit()?;
        }
        // The eighth commit: the rule starts a merge of the 8. While it runs, a span of the first of them is
        // replaced. The purge commits that (the old version is a deleted document of a segment in the merge now),
        // plans a merge of that one segment, and waits. The rule's merge ends. The purge's merge then fails.
        st.write(batch(rounds, 7))?;
        st.commit()?;
        st.upsert([span(&format!("t{rounds}-0-5"), "s0", (rounds * 8) as i64 * HOUR + 5, "u1", "the new version")])?;
        testing::PURGE_PAUSE_MS.store(4000, Relaxed);
        let p = st.purge_deleted();
        testing::PURGE_PAUSE_MS.store(0, Relaxed);
        let p = p?;
        rounds += 1;
        let segs = st.segments()?;
        assert_eq!(p.segments_with_deleted, 0, "try {rounds}: {p:?}, {segs:?}");
        assert!(segs.iter().all(|s| s.deleted_docs == 0), "try {rounds}: a deleted document is still in a file: {segs:?}");
        assert_eq!(st.span_count() as usize, rounds * 8 * PER_COMMIT);
        assert_eq!(st.count(&Filter { text: Some(Text::words("the new version")), ..Default::default() })? as usize, rounds);
    }
    let lost = testing::PURGE_LOST.load(Relaxed) - lost_before;
    eprintln!("purge: {lost} merges lost a race in {rounds} tries");
    assert!(lost > 0, "no merge of the purge lost a race in {rounds} tries: the test did not reach the second round");
    st.close()?;
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A purge next to writes, with a slow save of `meta.json` (ANU-66). When a merge ends, Tantivy takes the old
/// segments out of its list and saves `meta.json` after. In between, the file on disk still names a segment that
/// is gone. The purge read its segments from that file: its merge of the gone segment failed at once, and its last
/// check, again from the file, still saw the segment: "could not be written again", about 1 run in 40. The purge
/// now waits for Tantivy's running step before it reads the file (`Writer::settle`).
///
/// The slow save makes the gap 20 ms wide. Without the fix this test failed in 3 of 5 runs.
#[test]
fn a_purge_next_to_a_slow_meta_save() -> Result<()> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = dir("slow-meta");
    let st = Store::open(&d, Options { commit_interval: Some(std::time::Duration::from_millis(5)), max_queued_bytes: 4096, final_segment_bytes: 1, durability: Durability::None, ..Default::default() })?;
    const TRACES: usize = 150;
    testing::META_SAVE_PAUSE_MS.store(20, Relaxed);
    let res = std::thread::scope(|sc| -> Result<()> {
        // 3 writers; the second span of a trace comes in a second call, as an upsert.
        let writers: Vec<_> = (0..3)
            .map(|w| {
                let st = &st;
                sc.spawn(move || -> Result<()> {
                    for i in 0..TRACES {
                        let (t, u, at) = (format!("w{w}-{i}"), format!("u{}", i % 5), (i % 6) as i64 * HOUR + i as i64);
                        st.write(vec![span(&t, "r", at, &u, "slowword")])?;
                        st.upsert(vec![span(&t, "c", at + 1, &u, "slowword")])?;
                    }
                    Ok(())
                })
            })
            .collect();
        let mut purged = Ok(());
        for round in 0..12 {
            st.delete_user(&format!("u{}", round % 2))?;
            if let Err(e) = st.purge_deleted() {
                purged = Err(e); // the writers must end before the test does
                break;
            }
        }
        writers.into_iter().try_for_each(|w| w.join().unwrap())?;
        purged
    });
    testing::META_SAVE_PAUSE_MS.store(0, Relaxed);
    res?;
    st.delete_user("u0")?;
    st.delete_user("u1")?;
    let p = st.purge_deleted()?;
    let segs = st.segments()?;
    assert!(p.segments_with_deleted == 0 && segs.iter().all(|s| s.deleted_docs == 0), "{p:?} {segs:?}");
    let want = 3 * (0..TRACES).filter(|i| i % 5 >= 2).count() as u64;
    assert_eq!((st.trace_count(), st.span_count()), (want, 2 * want));
    st.close()?;
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}
