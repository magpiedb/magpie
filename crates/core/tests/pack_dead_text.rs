//! The old text of packed spans leaves the disk in a store that gets no more writes (docs/pack-design.md 5.6,
//! D-pack-fs-8).
//!
//! A pack job deletes the documents of the spans that it packed. A segment that is then more than 30% dead is written
//! again, alone, by the writer right after the swap (`CappedMerges::dead_alone`): the merge rule lets an open segment
//! with an open neighbour wait for 8 neighbours, and in a store with no more writes they never come. On a real set one
//! such segment was 57.7% dead, and the store was 70 and not 91 times smaller than its text.
//!
//! `cargo test --release -p magpiedb --test pack_dead_text`
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing;
use magpiedb::*;

include!("pack_job_support/common.rs");

/// The span segments that the store shows: id -> (live, deleted).
fn span_segments(st: &Store) -> BTreeMap<String, (u32, u32)> {
    st.segments().unwrap().into_iter().filter(|s| s.index == "spans").map(|s| (s.id, (s.docs, s.deleted_docs))).collect()
}

/// Waits until the store shows no span segment that is more than 30% dead, at most `most`.
fn wait_for_no_dead_segment(st: &Store, most: Duration) -> BTreeMap<String, (u32, u32)> {
    let end = Instant::now() + most;
    loop {
        let segments = span_segments(st);
        let waits = segments.values().any(|(live, dead)| *dead as f32 / (*live + *dead) as f32 > 0.3);
        if !waits || Instant::now() >= end {
            return segments;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Three commits make three small segments (far from the 8 neighbours of a merge). A pack job takes four of the six
/// traces of the first one. No write comes after it. The first segment is written again, alone and once: its dead
/// documents and their text are gone, the two other segments are the same files, and every read is the same.
#[test]
fn a_segment_that_packing_left_mostly_dead_is_written_again_in_a_quiet_store() {
    for pieces in [false, true] {
        let dir = Dir::new(&format!("dead-text-{pieces}"));
        let st = Store::open(dir.join("store"), options(pieces)).unwrap();
        let mut rng = Rng(7);
        let mut all = Vec::new();
        for (commit, traces) in [(0, 6), (1, 3), (2, 3)] {
            for t in 0..traces {
                let spans = run(&mut rng, &format!("c{commit}t{t}"), 5, commit * HOUR + t as i64 * 60_000);
                all.extend(spans.iter().map(|s| (s.trace_id.clone(), s.span_id.clone(), s.input.clone(), s.output.clone())));
                st.write(spans).unwrap();
            }
            st.commit().unwrap();
        }
        let before = span_segments(&st);
        assert_eq!(before.len(), 3, "pieces {pieces}: three commits, three segments: {before:?}");
        let first: String = before.iter().find(|(_, v)| v.0 == 30).expect("the segment of the first commit").0.clone();

        let packed: Vec<String> = (0..4).map(|t| format!("c0t{t}")).collect();
        testing::publish_packs(&st, &packed, Some(small_shape())).unwrap();
        // Right after the swap the first segment has 20 dead documents of 30, and the store has one segment more
        // (the facts of the packed spans). Then nothing is written.
        let after = wait_for_no_dead_segment(&st, Duration::from_secs(20));
        let dead: Vec<_> = after.iter().filter(|(_, (live, dead))| *dead as f32 / (*live + *dead) as f32 > 0.3).collect();
        assert!(dead.is_empty(), "pieces {pieces}: a quiet store keeps a segment that is more than 30% dead, with the old text of the packed spans: {dead:?} (all: {after:?})");
        // The first segment went, a segment of its 10 live documents came; the two others are the files of before.
        assert!(!after.contains_key(&first), "pieces {pieces}: {after:?}");
        for (id, counts) in before.iter().filter(|(id, _)| **id != first) {
            assert_eq!(after.get(id), Some(counts), "pieces {pieces}: a segment that was fine was written again: {before:?} -> {after:?}");
        }
        assert_eq!(after.values().map(|v| v.0).sum::<u32>(), 60, "pieces {pieces}: {after:?}");
        assert!(after.values().any(|v| *v == (10, 0)), "pieces {pieces}: the live documents of the first segment, alone: {after:?}");
        assert_eq!(testing::pack_rewrites(&st), 1, "pieces {pieces}: one segment was written again, once");
        // No dead document, and no byte of a dead text, is in the span index.
        let left = testing::pack_text_left(&st).unwrap();
        assert_eq!((left[0], left[1], left[4]), (0, 0, 20), "pieces {pieces}: [dead documents, bytes of their texts, .., packed documents] {left:?}");
        // Every span reads as it was written, packed or not, and rule I4 holds.
        testing::pack_rule(&st).unwrap();
        for (trace, span, input, output) in &all {
            let got = st.get_span(trace, span).unwrap().unwrap_or_else(|| panic!("pieces {pieces}: {trace}/{span} is gone"));
            assert_eq!((&got.input, &got.output), (input, output), "pieces {pieces}: {trace}/{span}");
        }
        // The same after a close and an open: the rewrite is in the commit.
        st.close().unwrap();
        let st = Store::open(dir.join("store"), options(pieces)).unwrap();
        assert_eq!(span_segments(&st), after, "pieces {pieces}: after an open");
        assert_eq!(st.count(&Filter::default()).unwrap(), 60);
        st.close().unwrap();
    }
}

/// A segment that a pack job left LESS than 30% dead stays as it is: nothing is written again for it (the price is
/// the text of its dead documents, until a merge of the rule or `purge_deleted`).
#[test]
fn a_segment_under_the_line_is_not_written_again() {
    let dir = Dir::new("dead-text-under");
    let st = Store::open(dir.join("store"), options(false)).unwrap();
    let mut rng = Rng(9);
    for (commit, traces) in [(0, 6), (1, 3)] {
        for t in 0..traces {
            st.write(run(&mut rng, &format!("c{commit}t{t}"), 5, commit * HOUR + t as i64 * 60_000)).unwrap();
        }
        st.commit().unwrap();
    }
    let before = span_segments(&st);
    testing::publish_packs(&st, &["c0t0".to_string()], Some(small_shape())).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    let after = span_segments(&st);
    let first = before.iter().find(|(_, v)| v.0 == 30).unwrap().0;
    assert_eq!(after.get(first), Some(&(25, 5)), "5 of 30 documents are dead: under the line, the segment stays: {after:?}");
    assert_eq!(testing::pack_rewrites(&st), 0);
    st.close().unwrap();
}
