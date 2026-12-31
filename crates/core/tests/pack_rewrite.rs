//! The rewrite of the segments that a pack job left mostly dead (`CappedMerges::dead_alone`, `Writer::pack_publish`
//! step 8, `Writer::dead_text_look`): next to a purge, writes, a drop, a backup and a reader; after a stop; and when it
//! could not run at the swap (no room, a merge held the segment). The plain case is in `pack_dead_text.rs`.
//!
//! `cargo test --release -p magpiedb --test pack_rewrite -- --test-threads=1`
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing;
use magpiedb::*;

include!("pack_job_support/common.rs");

fn span_segments(st: &Store) -> BTreeMap<String, (u32, u32)> {
    st.segments().unwrap().into_iter().filter(|s| s.index == "spans").map(|s| (s.id, (s.docs, s.deleted_docs))).collect()
}

fn over_the_line(segments: &BTreeMap<String, (u32, u32)>) -> Vec<(String, (u32, u32))> {
    segments.iter().filter(|(_, (live, dead))| *dead as f32 / (*live + *dead) as f32 > 0.3).map(|(k, v)| (k.clone(), *v)).collect()
}

/// Three commits (30, 15, 15 spans); the store is returned open.
fn three_commits(st: &Store, seed: u64) -> Vec<(String, String, String, String)> {
    let mut rng = Rng(seed);
    let mut all = Vec::new();
    for (commit, traces) in [(0, 6), (1, 3), (2, 3)] {
        for t in 0..traces {
            let spans = run(&mut rng, &format!("c{commit}t{t}"), 5, commit * HOUR + t as i64 * 60_000);
            all.extend(spans.iter().map(|s| (s.trace_id.clone(), s.span_id.clone(), s.input.clone(), s.output.clone())));
            st.write(spans).unwrap();
        }
        st.commit().unwrap();
    }
    all
}

/// Waits until the store shows no segment over the line, at most `most`.
fn wait_for_the_rewrite(st: &Store, most: Duration) -> BTreeMap<String, (u32, u32)> {
    let end = Instant::now() + most;
    loop {
        let now = span_segments(st);
        if over_the_line(&now).is_empty() || Instant::now() >= end {
            return now;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A store whose minute (the timers of its writer) is 200 ms.
fn open_with_a_short_minute(path: PathBuf, opts: Options) -> Store {
    testing::REST_MS.set(200);
    let st = Store::open(path, opts).unwrap();
    testing::REST_MS.set(0);
    st
}

/// One pack job of these traces. It commits no write that waits before it reads (`publish_packs` does).
fn pack_job(st: &Store, traces: Vec<String>, look: Option<testing::PackLook<'_>>) {
    let plan = testing::PackPlan { traces: Some(traces), shape: small_shape(), quiet: Duration::ZERO, min_new: 0, ..testing::PackPlan::before(i64::MAX) };
    let done = testing::pack_now(st, &plan, look).unwrap();
    assert!(matches!(done, testing::PackOutcome::Done(_)), "{done:?}");
}

fn packed_traces() -> Vec<String> {
    (0..4).map(|t| format!("c0t{t}")).collect()
}

/// A store with NO pack: 20 of the 30 documents of the first of three segments are deleted. The rule of main lets the
/// segment wait for neighbours. Nothing of the rewrite runs.
#[test]
fn a_store_with_no_pack_is_not_written_again() {
    let dir = Dir::new("rewrite-nopack");
    let st = Store::open(dir.join("store"), options(false)).unwrap();
    three_commits(&st, 7);
    let before = span_segments(&st);
    for t in packed_traces() {
        st.delete_trace(&t).unwrap();
    }
    st.commit().unwrap();
    std::thread::sleep(Duration::from_millis(2500));
    st.commit().unwrap();
    let after = span_segments(&st);
    println!("no pack: before {before:?} after {after:?}");
    assert_eq!(after.len(), 3, "{after:?}");
    assert!(after.values().any(|v| *v == (10, 20)), "the segment waits, as on main: {after:?}");
    assert_eq!(testing::pack_rewrites(&st), 0);
    assert!(!dir.join("store").join("packs").exists(), "a store with no pack has no folder packs/");
    st.close().unwrap();
}

/// A close right after the swap (a restart of the server). Wanted: the old text of the packed spans leaves the disk
/// after the next open too.
#[test]
fn a_close_right_after_the_swap_leaves_no_old_text() {
    let dir = Dir::new("rewrite-close");
    let st = Store::open(dir.join("store"), options(false)).unwrap();
    three_commits(&st, 7);
    testing::publish_packs(&st, &packed_traces(), Some(small_shape())).unwrap();
    let at_close = span_segments(&st);
    let took = Instant::now();
    st.close().unwrap();
    println!("close took {:?}; segments at the close: {at_close:?}", took.elapsed());
    let st = Store::open(dir.join("store"), options(false)).unwrap();
    let after = wait_for_the_rewrite(&st, Duration::from_secs(8));
    let left = testing::pack_text_left(&st).unwrap();
    println!("after the open and 8 s: {after:?}; [dead docs, bytes of their texts, ..] {left:?}");
    assert!(over_the_line(&after).is_empty(), "after a close and an open, a quiet store keeps a segment over the line, with {} bytes of old text of packed spans: {after:?}", left[1]);
    st.close().unwrap();
}

/// The child of the next test: ends by `abort` at step 9 (after the commit of the swap, before the rewrite starts).
#[test]
fn a_stop_before_the_rewrite_child() {
    let Ok(dir) = std::env::var("MAGPIE_REWRITE_DIR") else { return };
    let st = Store::open(&dir, Options { durability: Durability::Disk, ..options(false) }).unwrap();
    three_commits(&st, 7);
    testing::PACK_ABORT_AT.store(9, Relaxed);
    let out = testing::publish_packs(&st, &packed_traces(), Some(small_shape()));
    println!("not stopped: {:?}", out.is_ok());
}

/// A stop of the process between the swap and the rewrite. Wanted: the old text leaves the disk after the open.
#[test]
fn after_a_stop_between_the_swap_and_the_rewrite_the_old_text_goes() {
    let dir = Dir::new("rewrite-stop");
    let store = dir.join("store");
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["a_stop_before_the_rewrite_child", "--exact", "--test-threads=1", "--nocapture"])
        .env("MAGPIE_REWRITE_DIR", &store)
        .output()
        .unwrap();
    assert!(!out.status.success(), "the child did not stop: {}", String::from_utf8_lossy(&out.stdout));
    let st = Store::open(&store, options(false)).unwrap();
    assert_eq!(st.count(&Filter::default()).unwrap(), 60);
    testing::pack_rule(&st).unwrap();
    assert_eq!(testing::pack_status(&st).unwrap().packs, 1, "the swap is in the commit");
    let after = wait_for_the_rewrite(&st, Duration::from_secs(8));
    let left = testing::pack_text_left(&st).unwrap();
    println!("after the stop, the open and 8 s: {after:?}; [dead docs, bytes of their texts, ..] {left:?}");
    assert!(over_the_line(&after).is_empty(), "after a stop at step 9 a quiet store keeps a segment over the line, with {} bytes of old text of packed spans: {after:?}", left[1]);
    st.close().unwrap();
}

/// A purge right after the swap, while the rewrite of the same segment runs: many rounds. The purge says Ok only
/// with no deleted document left, and every span reads as written.
#[test]
fn a_purge_races_with_the_rewrite() {
    let mut lost = 0;
    for round in 0..40u64 {
        let dir = Dir::new(&format!("rewrite-purge-{round}"));
        let st = Store::open(dir.join("store"), options(round % 2 == 1)).unwrap();
        let all = three_commits(&st, 100 + round);
        let before = testing::PURGE_LOST.load(Relaxed);
        testing::publish_packs(&st, &packed_traces(), Some(small_shape())).unwrap();
        if round % 4 >= 2 {
            st.delete_trace("c1t0").unwrap(); // a delete after the rewrite began
        }
        if round % 3 == 0 {
            std::thread::sleep(Duration::from_micros(200 * round));
        }
        let report = st.purge_deleted().unwrap_or_else(|e| panic!("round {round}: the purge failed: {e}"));
        lost += testing::PURGE_LOST.load(Relaxed) - before;
        assert_eq!(report.segments_with_deleted, 0, "round {round}: {report:?}");
        let segments = span_segments(&st);
        assert!(segments.values().all(|v| v.1 == 0), "round {round}: a deleted document after a purge that said Ok: {segments:?}");
        let left = testing::pack_text_left(&st).unwrap();
        assert_eq!((left[0], left[1]), (0, 0), "round {round}: {left:?}");
        testing::pack_rule(&st).unwrap();
        let gone = round % 4 >= 2;
        for (trace, span, input, output) in &all {
            let got = st.get_span(trace, span).unwrap();
            if gone && trace == "c1t0" {
                assert!(got.is_none(), "round {round}: a deleted span is back");
                continue;
            }
            let got = got.unwrap_or_else(|| panic!("round {round}: {trace}/{span} is gone"));
            assert_eq!((&got.input, &got.output), (input, output), "round {round}: {trace}/{span}");
        }
        // No file of a segment that no commit names is left (the rewrite that lost removed its files).
        let named: BTreeSet<String> = segments.keys().map(|id| id.replace('-', "")).collect();
        std::thread::sleep(Duration::from_millis(50));
        let stray: Vec<String> = std::fs::read_dir(dir.join("store")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).filter(|n| n.ends_with(".store") && !named.iter().any(|id| n.starts_with(&id[..8]))).collect();
        assert!(stray.is_empty(), "round {round}: files of a segment that the store does not show: {stray:?} (shown: {named:?})");
        st.close().unwrap();
    }
    println!("merges of a purge that lost in 40 rounds: {lost}");
}

/// Writes, replaces, deletes, a drop of old spans, a backup and a second pack job right after a swap, while the
/// rewrite runs: every read is that of the control with no pack.
#[test]
fn writes_deletes_a_drop_and_a_backup_race_with_the_rewrite() {
    for round in 0..12u64 {
        let mut pair = Pair::new(&format!("rewrite-race-{round}"), round % 2 == 0, false);
        let mut rng = Rng(500 + round);
        for (commit, traces) in [(0, 6), (1, 3), (2, 3)] {
            for t in 0..traces {
                pair.write(run(&mut rng, &format!("c{commit}t{t}"), 5, commit * HOUR + t as i64 * 60_000), false);
            }
            pair.commit();
        }
        pair.publish(&packed_traces());
        match round % 6 {
            0 => {
                // A replace of a live span of the segment that is written again, and a delete of a trace in it.
                let mut x = pair.model.spans[&("c0t4".to_string(), pair.model.spans.keys().find(|k| k.0 == "c0t4").unwrap().1.clone())][0].clone();
                x.output = "a new output".into();
                pair.write(vec![x], true);
                pair.delete("c0t5");
                pair.commit();
            }
            1 => {
                // A drop of everything before the second commit: the whole first segment and the packed spans.
                for st in pair.stores.as_ref().unwrap() {
                    st.drop_before(HOUR).unwrap();
                }
                pair.model.spans.retain(|k, _| !k.0.starts_with("c0"));
            }
            2 => {
                // A backup while the rewrite runs: it opens, and it has every span.
                let to = pair._dir.join("backup");
                pair.packed().backup(&to).unwrap();
                let copy = Store::open(&to, Options { read_only: true, ..Default::default() }).unwrap();
                assert_eq!(copy.count(&Filter::default()).unwrap(), 60, "round {round}: the backup");
                for ((t, s), copies) in &pair.model.spans {
                    let got = copy.get_span(t, s).unwrap().unwrap_or_else(|| panic!("round {round}: the backup lost {t}/{s}"));
                    assert_eq!(got.input, copies[0].input);
                }
            }
            3 => {
                // A second pack job at once: of the live traces of the segment that is being written again.
                pair.publish(&["c0t4".to_string(), "c0t5".to_string()]);
            }
            4 => {
                // Many small commits: the rule gets neighbours and can take the same segment.
                for i in 0..9 {
                    pair.write(run(&mut rng, &format!("late{i}"), 2, 3 * HOUR + i as i64 * 1000), false);
                    pair.commit();
                }
            }
            _ => {
                pair.delete("c0t0"); // a packed trace
                pair.delete("c0t4"); // a live trace of the segment
                pair.commit();
                for st in pair.stores.as_ref().unwrap() {
                    st.purge_deleted().unwrap();
                }
            }
        }
        pair.same(&format!("round {round}, right after"));
        std::thread::sleep(Duration::from_millis(600));
        pair.commit();
        pair.same(&format!("round {round}, after the rewrite"));
        pair.reopen();
        pair.same(&format!("round {round}, after an open"));
    }
}

/// A read-only store on the same folder, opened before the swap, reads every span while and after the rewrite, and
/// after it followed the writer.
#[test]
fn a_reader_of_the_folder_reads_through_the_rewrite() {
    let dir = Dir::new("rewrite-reader");
    let st = Store::open(dir.join("store"), options(false)).unwrap();
    let all = three_commits(&st, 7);
    let reader = Store::open(dir.join("store"), Options { read_only: true, ..Default::default() }).unwrap();
    testing::publish_packs(&st, &packed_traces(), Some(small_shape())).unwrap();
    for when in ["right after the swap", "after the rewrite", "after a refresh"] {
        for (trace, span, input, output) in &all {
            let got = reader.get_span(trace, span).unwrap().unwrap_or_else(|| panic!("{when}: {trace}/{span} is gone for the reader"));
            assert_eq!((&got.input, &got.output), (input, output), "{when}: {trace}/{span}");
        }
        assert_eq!(reader.count(&Filter::default()).unwrap(), 60, "{when}");
        if when == "right after the swap" {
            let end = Instant::now() + Duration::from_secs(20);
            while testing::pack_rewrites(&st) == 0 || !over_the_line(&span_segments(&st)).is_empty() {
                assert!(Instant::now() < end, "no rewrite");
                std::thread::sleep(Duration::from_millis(20));
            }
        } else if when == "after the rewrite" {
            reader.refresh().unwrap();
        }
    }
    drop(reader);
    st.close().unwrap();
}

/// A segment that is over the line by plain deletes, and that the pack job did not touch, waits for the rule as on
/// main: only the segments of the job are asked (`dead_alone`).
#[test]
fn a_segment_that_the_job_did_not_touch_is_not_written_again() {
    let dir = Dir::new("rewrite-untouched");
    let st = Store::open(dir.join("store"), options(false)).unwrap();
    three_commits(&st, 7);
    // Two of the three traces of the second segment are deleted: 10 of 15 documents dead, over the line.
    st.delete_trace("c1t0").unwrap();
    st.delete_trace("c1t1").unwrap();
    st.commit().unwrap();
    assert!(span_segments(&st).values().any(|v| *v == (5, 10)));
    // The job packs one trace of the first segment: 5 of 30 dead there, under the line.
    testing::publish_packs(&st, &["c0t0".to_string()], Some(small_shape())).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    st.commit().unwrap();
    let after = span_segments(&st);
    assert_eq!(testing::pack_rewrites(&st), 0, "a segment that the job did not touch was written again: {after:?}");
    assert!(after.values().any(|v| *v == (5, 10)), "{after:?}");
    st.close().unwrap();
}

/// No room on the disk at the swap: the rewrite asks for it and does not start. With room again, and no write and no
/// other pack job, the old text goes.
#[test]
fn a_rewrite_with_no_room_starts_when_there_is_room() {
    let dir = Dir::new("rewrite-room");
    const RESERVE: u64 = 1 << 20;
    let st = open_with_a_short_minute(dir.join("store"), Options { min_free_bytes: Some(RESERVE), ..options(false) });
    three_commits(&st, 7);
    // The free space of the store falls to its reserve after the job asked for its own room, before the swap.
    let mut look = |step: u64| {
        if step == 2 {
            testing::free_bytes(&st, Some(RESERVE));
        }
    };
    pack_job(&st, packed_traces(), Some(&mut look));
    std::thread::sleep(Duration::from_millis(1000));
    println!("no room: {:?}", span_segments(&st));
    assert_eq!(testing::pack_rewrites(&st), 0, "a rewrite started with no room for its new segment");
    assert_eq!(over_the_line(&span_segments(&st)).len(), 1);
    testing::free_bytes(&st, None);
    let after = wait_for_the_rewrite(&st, Duration::from_secs(8));
    assert!(over_the_line(&after).is_empty(), "there is room again, and a quiet store keeps a segment over the line: {after:?}");
    assert_eq!((testing::pack_rewrites(&st), testing::pack_text_left(&st).unwrap()[1]), (1, 0));
    testing::pack_rule(&st).unwrap();
    st.close().unwrap();
}

/// A merge of the rule that began before the swap holds the segment: its new segment still has the dead documents, and
/// has another id. The commit that the swap makes first (a write waited) starts that merge.
#[test]
fn a_segment_that_a_merge_held_at_the_swap_is_written_again() {
    let dir = Dir::new("rewrite-held");
    let st = open_with_a_short_minute(dir.join("store"), options(false));
    let mut rng = Rng(11);
    // Seven commits: one less than a merge needs. Large texts: the merge of the eight runs longer than the swap.
    for c in 0..7 {
        for t in 0..2 {
            let mut spans = run(&mut rng, &format!("c{c}t{t}"), 5, c * HOUR + t * 60_000);
            for s in &mut spans {
                s.output = words(&mut rng, "large", 20_000);
            }
            st.write(spans).unwrap();
        }
        st.commit().unwrap();
    }
    st.write(run(&mut rng, "last", 5, 8 * HOUR)).unwrap();
    let packed: Vec<String> = (0..7).map(|c| format!("c{c}t0")).collect();
    let merges = testing::MERGES_STARTED.load(Relaxed);
    pack_job(&st, packed, None);
    // (The count is of the whole process: other tests add to it.)
    assert!(testing::MERGES_STARTED.load(Relaxed) > merges, "the commit before the swap starts the merge of the eight");
    assert_eq!(testing::pack_rewrites(&st), 0, "the merge ended before the swap: the test needs larger texts");
    let end = Instant::now() + Duration::from_secs(20);
    while testing::pack_text_left(&st).unwrap()[0] > 0 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
    let (after, left) = (span_segments(&st), testing::pack_text_left(&st).unwrap());
    assert_eq!((left[0], left[1]), (0, 0), "a quiet store keeps old text of packed spans after a merge that held their segments: {after:?}");
    assert_eq!(st.count(&Filter::default()).unwrap(), 75);
    testing::pack_rule(&st).unwrap();
    st.close().unwrap();
}

/// At an open only a segment with the text of PACKED spans is written again. One that plain deletes left over the line
/// waits for the rule, as in a store with no pack.
#[test]
fn an_open_leaves_the_segments_of_plain_deletes_to_the_rule() {
    let dir = Dir::new("rewrite-open-plain");
    let st = Store::open(dir.join("store"), options(false)).unwrap();
    three_commits(&st, 7);
    testing::publish_packs(&st, &["c0t0".to_string()], Some(small_shape())).unwrap();
    st.delete_trace("c1t0").unwrap();
    st.delete_trace("c1t1").unwrap();
    st.commit().unwrap();
    st.close().unwrap();
    let st = open_with_a_short_minute(dir.join("store"), options(false));
    std::thread::sleep(Duration::from_millis(1500));
    st.commit().unwrap();
    let after = span_segments(&st);
    assert_eq!(testing::pack_rewrites(&st), 0, "{after:?}");
    assert!(after.values().any(|v| *v == (5, 10)), "{after:?}");
    st.close().unwrap();
}
