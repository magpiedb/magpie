//! The tight pack, gate 5: the repairs after its review (ANU-157; docs/agent-pack-job.md, "After the review";
//! review/pack-fixes-45.md). Only in a build with the test format:
//!
//! `cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test pack_job_fixes`
//!
//! First the findings F1 to F5 and F7 of `review/pack-gate5.md` (each `review_` test is a probe of that review), then
//! a test for each planted bug that no test caught (B1, B4, B5, B6, B7, B8, B10). The memory of the list of
//! candidates: `tests/pack_job_memory.rs`.
//!
//! `the_thread_packs_only_what_is_older_than_pack_after` sets the switches of the thread for the whole process: no
//! other test of this file opens a store whose thread may start a job.
#![cfg(feature = "test-next-format")]
#![allow(dead_code)] // the helpers of `pack_job_support/common.rs`: each file uses some

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing::{self, PackOutcome, PackPlan};
use magpiedb::*;

include!("pack_job_support/common.rs");

/// The plan of a test: every trace is old enough, no quiet time, no least size, small frames.
fn plan() -> PackPlan {
    PackPlan { quiet: Duration::ZERO, min_new: 0, shape: small_shape(), ..PackPlan::before(i64::MAX) }
}

fn done(out: PackOutcome) -> testing::Published {
    match out {
        PackOutcome::Done(done) => done,
        other => panic!("the job did not publish: {other:?}"),
    }
}

fn nothing(out: PackOutcome) -> String {
    match out {
        PackOutcome::Nothing(why, _) => why,
        other => panic!("the job did not end with nothing: {other:?}"),
    }
}

/// 6 runs of 8 steps with texts that grow, half an hour apart, each in a commit of its own.
fn six(tag: &str) -> Pair {
    let mut p = Pair::new(tag, false, true);
    let mut rng = Rng(77);
    for t in 0..6 {
        let spans = run(&mut rng, &format!("t{t}"), 8, t as i64 * HOUR / 2);
        p.write(spans, false);
        p.commit();
    }
    p
}

/// The new text of each of the six traces of `six`.
fn sizes() -> Vec<u64> {
    let p = six("sizes");
    let one = PackPlan { close_at: 1, ..plan() };
    (0..6).map(|_| done(testing::pack_now(p.packed(), &one, None).unwrap()).new_text).collect()
}

/// A small trace of `n` spans with a few bytes of text each.
fn small(trace: &str, n: usize, at: i64) -> Vec<Span> {
    (0..n)
        .map(|i| {
            let mut s = Span::new(trace, format!("{trace}-s{i:02}"), "tool_call", at + i as i64);
            s.output = format!("ok {trace} {i}");
            s
        })
        .collect()
}

/// The files of the span index: (the count, their names).
fn tree(p: &Pair) -> BTreeSet<String> {
    let folder = magpiedb::internals::live_folder(&p.dirs[0]).unwrap();
    std::fs::read_dir(folder).unwrap().map(|e| e.unwrap()).filter(|e| e.file_type().unwrap().is_file()).map(|e| e.file_name().to_string_lossy().to_string()).collect()
}

fn pack_folder(p: &Pair) -> PathBuf {
    magpiedb::internals::live_folder(&p.dirs[0]).unwrap().join("packs")
}

fn pack_files(p: &Pair) -> usize {
    std::fs::read_dir(pack_folder(p)).map_or(0, |d| d.count())
}

// ---------------------------------------------------------------------------------------------------------------
// F1: a job that had too little text does not stop the later jobs
// ---------------------------------------------------------------------------------------------------------------

/// Six old traces, five with a late write. The first job sees one quiet trace: too little. Later all six are quiet:
/// the count of candidates is the same, and there is enough text for a pack.
#[test]
fn review_a_store_with_enough_quiet_text_is_never_packed() {
    let sizes = sizes();
    let min_new = (sizes[0] + sizes.iter().sum::<u64>()) / 2;
    assert!(sizes[0] < min_new);
    testing::PACK_WRITE_TIMES.set(Some(Duration::from_secs(3600)));
    let mut p = six("stall");
    testing::PACK_WRITE_TIMES.set(None);
    std::thread::sleep(Duration::from_millis(1200));
    for t in 1..6 {
        let mut s = p.model.spans[&(format!("t{t}"), format!("t{t}-s03"))][0].clone();
        (s.span_id, s.input, s.output) = (format!("t{t}-late"), "late".into(), "late".into());
        p.write(vec![s], false);
    }
    p.commit();
    let plan = PackPlan { quiet: Duration::from_millis(1000), min_new, ..plan() };
    let why = nothing(testing::pack_now(p.packed(), &plan, None).unwrap());
    assert!(why.contains("a pack has at least"), "{why}");
    std::thread::sleep(Duration::from_millis(1300));
    let made = done(testing::pack_now(p.packed(), &plan, None).unwrap());
    assert_eq!(made.traces.len(), 6);
    p.same("after the pack of the six traces");
}

/// The same count of candidates, and another text: a replaced span makes the text enough.
#[test]
fn a_replaced_span_counts_with_its_new_text() {
    let all: u64 = sizes().iter().sum();
    let mut p = six("replaced");
    let plan = PackPlan { min_new: all + 20_000, ..plan() };
    nothing(testing::pack_now(p.packed(), &plan, None).unwrap());
    let mut s = p.model.spans[&("t2".to_string(), "t2-s07".to_string())][0].clone();
    s.output = words(&mut Rng(9), "more", 8_000);
    p.write(vec![s], true);
    p.commit();
    let made = done(testing::pack_now(p.packed(), &plan, None).unwrap());
    assert_eq!(made.rows, 48);
    p.same("after the pack");
}

/// A job with too little text keeps the size of each trace that it read. The next jobs read the new traces only.
/// (A merge gives the documents new places: then they are read once more. So here are few segments, and no merge.)
#[test]
fn a_job_does_not_read_again_what_was_too_little() {
    let all: u64 = sizes().iter().sum();
    let mut p = Pair::with("again", Options { indexing_threads: 1, ..options(false) }, None, true);
    let mut rng = Rng(77);
    for t in 0..6 {
        p.write(run(&mut rng, &format!("t{t}"), 8, t as i64 * HOUR / 2), false);
    }
    p.commit();
    let plan = PackPlan { min_new: all + 40_000, ..plan() };
    let read = |p: &Pair| testing::pack_status(p.packed()).unwrap().documents_read;
    nothing(testing::pack_now(p.packed(), &plan, None).unwrap());
    assert_eq!(read(&p), 48);
    nothing(testing::pack_now(p.packed(), &plan, None).unwrap());
    assert_eq!(read(&p), 48, "nothing is new");
    // One more small trace in each round, as a store with traffic has.
    for t in 0..3 {
        p.write(small(&format!("n{t}"), 5, 9 * HOUR), false);
        p.commit();
        let why = nothing(testing::pack_now(p.packed(), &plan, None).unwrap());
        assert!(why.contains("a pack has at least"), "{why}");
        assert_eq!(read(&p), 48 + (t + 1) * 5, "only the new trace is read");
    }
    // One large trace: with what is known it is enough, and the pack has everything.
    let mut big = small("big", 1, 10 * HOUR);
    big[0].output = words(&mut Rng(9), "big", 12_000);
    p.write(big, false);
    p.commit();
    let made = done(testing::pack_now(p.packed(), &plan, None).unwrap());
    assert_eq!((made.traces.len(), made.rows), (10, 48 + 15 + 1));
    p.same("after the pack");
}

// ---------------------------------------------------------------------------------------------------------------
// F2: a job that does not publish leaves no file
// ---------------------------------------------------------------------------------------------------------------

/// Too little text, cancelled, no room in the middle, over every limit: the folder of the span index has the files
/// of before, with no commit between. (A job whose check fails: `tests/pack_job_check.rs`.)
#[test]
fn a_job_that_does_not_publish_leaves_no_file_in_the_index_folder() {
    let p = six("left");
    let before = tree(&p);
    let names: Vec<String> = (0..6).map(|t| format!("t{t}")).collect();
    for i in 0..3 {
        let few = PackPlan { min_new: 1 << 30, traces: Some(names.clone()), ..plan() };
        nothing(testing::pack_now(p.packed(), &few, None).unwrap());
        assert_eq!(tree(&p), before, "after job {i} with too little text");
        assert_eq!(pack_files(&p), 0);
    }
    // Cancelled when the segment is on the disk, and by the writer at the publish.
    for at in [2, 12] {
        let mut look = |step: u64| {
            if step == at {
                p.packed().purge_deleted().unwrap();
            }
        };
        let out = testing::pack_now(p.packed(), &plan(), Some(&mut look)).unwrap();
        assert!(matches!(out, PackOutcome::Cancelled(_)), "{out:?}");
        // (The purge wrote the segments of the store again: the names are others.)
        let stems = |names: &BTreeSet<String>| names.iter().filter_map(|n| n.split('.').next()).filter(|s| s.len() == 32).map(str::to_string).collect::<BTreeSet<_>>().len();
        assert_eq!(stems(&tree(&p)), p.packed().segment_count(), "after a job that was cancelled at step {at}");
        assert_eq!(pack_files(&p), 0);
    }
    done(testing::pack_now(p.packed(), &plan(), None).unwrap());
    p.control().purge_deleted().unwrap();
    p.same("after a job that published");
}

// ---------------------------------------------------------------------------------------------------------------
// F3: the times of the last writes
// ---------------------------------------------------------------------------------------------------------------

#[test]
fn a_store_with_no_pack_after_keeps_no_times_of_writes() {
    let mut p = Pair::new("no-times", false, false);
    for t in 0..50 {
        p.write(small(&format!("t{t}"), 2, t * 1000), false);
    }
    p.commit();
    assert_eq!(testing::pack_writer_counts(p.packed())[1], 0);
    // So nobody knows a quiet time, and a job that asks for one is refused: it must not take silence for quiet.
    match testing::pack_now(p.packed(), &PackPlan { quiet: Duration::from_secs(1), ..plan() }, None).unwrap() {
        PackOutcome::Failed(why) => assert!(why.contains("keeps no times of writes"), "{why}"),
        other => panic!("{other:?}"),
    }
}

/// With no job that asks, the writer lets go of the old times by itself.
#[test]
fn the_times_of_writes_go_when_they_are_old() {
    testing::PACK_WRITE_TIMES.set(Some(Duration::from_millis(1)));
    let st = {
        let dir = Dir::new("times");
        let st = Store::open(dir.join("s"), options(false)).unwrap();
        testing::PACK_WRITE_TIMES.set(None);
        for t in 0..200 {
            st.write((0..100).map(|i| Span::new(format!("t{t}-{i}"), "s", "tool_call", t * 1000)).collect::<Vec<_>>()).unwrap();
            if t % 10 == 9 {
                st.commit().unwrap(); // the writer has the batch
                std::thread::sleep(Duration::from_millis(3));
            }
        }
        st.commit().unwrap();
        (testing::pack_writer_counts(&st)[1], dir)
    };
    // 1,000 traces are written between two sleeps, and the writer looks again at the latest after twice as many.
    assert!((1..=4_096).contains(&st.0), "the writer keeps the times of {} traces of 20,000", st.0);
}

// ---------------------------------------------------------------------------------------------------------------
// F4: the list of candidates has a bound (its memory: tests/pack_job_memory.rs)
// ---------------------------------------------------------------------------------------------------------------

/// With a list of 3 traces, or of a few documents, the jobs pack the same traces in the same order. Traces that are
/// no candidates (a span after the cutoff, over a limit) are more than the list, and older: they fill no place.
#[test]
fn a_short_list_of_candidates_packs_everything_in_the_same_order() {
    let mut packed: Vec<Vec<String>> = Vec::new();
    let cutoff = 20 * HOUR;
    for (tag, max_traces, max_rows) in [("whole", 1 << 16, 1 << 21), ("traces", 3, 1 << 21), ("rows", 1 << 16, 9), ("one", 1, 1)] {
        let mut p = Pair::new(&format!("short-{tag}"), false, false);
        let mut rng = Rng(3);
        for t in 0..8 {
            // Older than all others, and with a new span: no candidate.
            let mut spans = small(&format!("young{t}"), 3, t);
            spans[2].started_at = cutoff + t;
            p.write(spans, false);
            // Older too, and over the largest row: live for ever.
            let mut big = small(&format!("big{t}"), 1, 100 + t);
            big[0].input = "word ".repeat(900_000);
            p.write(big, false);
        }
        for t in 0..20 {
            // Written in another order than that of their starts, in two parts.
            let t = t * 7 % 20;
            let spans = small(&format!("t{t:02}"), 2 + rng.below(6), HOUR + t as i64 * 1000);
            let (a, b) = spans.split_at(1);
            p.write(b.to_vec(), false);
            if rng.one_in(3) {
                p.commit();
            }
            p.write(a.to_vec(), false);
        }
        p.commit();
        let plan = PackPlan { cutoff, max_traces, max_rows, ..plan() };
        let mut order = Vec::new();
        for _ in 0..100 {
            match testing::pack_now(p.packed(), &plan, None).unwrap() {
                PackOutcome::Done(made) => order.extend(made.traces),
                PackOutcome::Nothing(why, _) if why.contains("no trace is a candidate") => break,
                PackOutcome::Nothing(why, _) if why.contains("no candidate could be packed") => {}
                other => panic!("{tag}: {other:?}"),
            }
        }
        let want: Vec<String> = (0..20).map(|t| format!("t{t:02}")).collect();
        assert_eq!(order, want, "{tag}");
        assert_eq!(testing::pack_status(p.packed()).unwrap().traces_over_limit, 8, "{tag}");
        p.same(tag);
        packed.push(order);
    }
}

/// More small traces than the list holds, and all of the list together is under the least size: a pack is made all the
/// same, for no later job would see more.
#[test]
fn a_full_list_of_small_traces_is_packed() {
    let mut p = Pair::new("full-list", false, false);
    for t in 0..30 {
        p.write(small(&format!("t{t:02}"), 2, t * 1000), false);
    }
    p.commit();
    let plan = PackPlan { min_new: 1 << 20, max_traces: 10, ..plan() };
    let mut packed = 0;
    for _ in 0..2 {
        let made = done(testing::pack_now(p.packed(), &plan, None).unwrap());
        assert_eq!(made.traces.len(), 10);
        packed += made.traces.len();
    }
    // The last ten are the whole list, and wait for more text.
    let why = nothing(testing::pack_now(p.packed(), &plan, None).unwrap());
    assert!(why.contains("a pack has at least"), "{why}");
    assert_eq!(packed, 20);
    p.same("two packs");
}

/// The facts of a pack have a bound of memory: the pack is closed there, also under the least size.
#[test]
fn a_pack_is_closed_when_its_facts_take_too_much_memory() {
    let p = six("heap");
    let plan = PackPlan { heap: 1, min_new: 1 << 30, ..plan() };
    for t in 0..6 {
        assert_eq!(done(testing::pack_now(p.packed(), &plan, None).unwrap()).traces, vec![format!("t{t}")]);
    }
    p.same("six packs");
}

// ---------------------------------------------------------------------------------------------------------------
// F5: the free disk
// ---------------------------------------------------------------------------------------------------------------

/// The volume gets full while the job reads: the job stops and gives its room back. The next one does not start
/// before there is more room than the reserve and what the last one had written.
#[test]
fn a_job_stops_when_the_volume_gets_full_under_it() {
    let p = six("room");
    let before = tree(&p);
    let free = |n: Option<u64>| testing::free_bytes(p.packed(), n);
    let reserve = {
        free(Some(1));
        let why = nothing(testing::pack_now(p.packed(), &plan(), None).unwrap());
        why.split("the reserve of ").nth(1).unwrap().split(':').next().unwrap().parse::<u64>().unwrap()
    };
    let read = || testing::pack_status(p.packed()).unwrap().documents_read;
    for (at, reads) in [(10, 0), (1, 48)] {
        free(None);
        let read_before = read();
        let mut steps = Vec::new();
        let mut look = |step: u64| {
            steps.push(step);
            if step == at {
                free(Some(1));
            }
        };
        let why = nothing(testing::pack_now(p.packed(), &plan(), Some(&mut look)).unwrap());
        assert!(why.contains("under the reserve"), "{why}");
        assert_eq!(steps.last(), Some(&at), "the job stops at its next look");
        assert_eq!(read() - read_before, reads, "the documents that were read");
        assert_eq!((tree(&p), pack_files(&p)), (before.clone(), 0), "the job gave its room back");
    }
    // The last job had read every text. With a little more than the reserve the next one would end in the same way.
    free(Some(reserve + 1000));
    let mut steps = Vec::new();
    nothing(testing::pack_now(p.packed(), &plan(), Some(&mut |step| steps.push(step))).unwrap());
    assert!(steps.is_empty(), "the job started: {steps:?}");
    free(None);
    done(testing::pack_now(p.packed(), &plan(), None).unwrap());
    p.same("after the job with room");
}

/// The job asks for room while it reads, not only before and after: it stops before it has read 40 MB of texts.
#[test]
fn a_job_asks_for_room_while_it_reads() {
    let dir = Dir::new("room-read");
    let st = Store::open(dir.join("s"), options(false)).unwrap();
    let mut rng = Rng(11);
    for t in 0..40 {
        let mut spans = small(&format!("t{t:02}"), 1, t * 1000);
        spans[0].output = words(&mut rng, "big", 100_000);
        let end = spans[0].output.floor_char_boundary(1 << 20);
        spans[0].output.truncate(end);
        assert!(spans[0].output.len() > 1023 << 10);
        st.write(spans).unwrap();
    }
    st.commit().unwrap();
    let ask = |free: u64| {
        testing::free_bytes(&st, Some(free));
        let why = nothing(testing::pack_now(&st, &plan(), None).unwrap());
        let number = |after: &str| why.split(after).nth(1).unwrap().split(|c: char| !c.is_ascii_digit()).next().unwrap().parse::<u64>().unwrap();
        (number("the reserve of "), number("it needs "))
    };
    let reserve = ask(1).0;
    // Room for the start of the job, and not for the pack of all these texts.
    let (_, needs) = ask(reserve + (4 << 20));
    let read = testing::pack_status(&st).unwrap().documents_read;
    println!("ROOM: stopped after {read} documents of 40, with {needs} bytes to come");
    assert!((8..=10).contains(&read), "the job read {read} documents of 1 MiB before it asked again");
}

// ---------------------------------------------------------------------------------------------------------------
// F7: old spans with little text
// ---------------------------------------------------------------------------------------------------------------

/// 540,000 spans with 10 bytes of text or none: a pack is full of rows (524,288) long before 16 MiB of new text.
/// The plan is that of the product, with no quiet time.
#[test]
fn review_spans_with_little_text_are_read_and_never_packed() {
    let dir = Dir::new("rows");
    let st = Store::open(dir.join("s"), options(false)).unwrap();
    for t in 0..540 {
        let spans: Vec<Span> = (0..1000)
            .map(|i| {
                let mut s = Span::new(format!("t{t:04}"), format!("s{i:04}"), "tool_call", t as i64 * 1000 + i as i64);
                if t % 2 == 0 {
                    s.output = format!("ok {i:07}");
                }
                s
            })
            .collect();
        st.write(spans).unwrap();
        if t % 60 == 59 {
            st.commit().unwrap();
        }
    }
    st.commit().unwrap();
    let plan = PackPlan { quiet: Duration::ZERO, ..PackPlan::before(i64::MAX) };
    let made = done(testing::pack_now(&st, &plan, None).unwrap());
    assert_eq!((made.rows, made.traces.len()), (524_000, 524));
    let read = testing::pack_status(&st).unwrap().documents_read;
    // The other 16 traces have little text and few rows: they wait, and are read once.
    for _ in 0..3 {
        nothing(testing::pack_now(&st, &plan, None).unwrap());
    }
    assert_eq!(testing::pack_status(&st).unwrap().documents_read, read + 16_000);
    let rule = testing::pack_rule(&st).unwrap();
    assert_eq!((rule.packed, rule.documents, rule.packs), (524_000, 540_000, 1));
    for (t, i, want) in [(0, 0, "ok 0000000"), (1, 5, ""), (522, 999, "ok 0000999"), (538, 3, "ok 0000003")] {
        assert_eq!(st.get_span(&format!("t{t:04}"), &format!("s{i:04}")).unwrap().unwrap().output, want);
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The planted bugs of the review that no test caught
// ---------------------------------------------------------------------------------------------------------------

/// B1: the folder `packs/` is flushed after each pack file, and the store folder the first time.
#[test]
fn b1_the_folder_of_the_packs_is_flushed_before_the_publish() {
    let p = six("flush");
    let store = magpiedb::internals::live_folder(&p.dirs[0]).unwrap();
    for want in [vec![store.join("packs"), store.clone()], vec![store.join("packs")]] {
        testing::PACK_FLUSHED.set(Some(Vec::new()));
        let mut at_the_end = None;
        let mut look = |step: u64| {
            if step == 1 {
                at_the_end = testing::PACK_FLUSHED.with_borrow(Clone::clone);
            }
        };
        done(testing::pack_now(p.packed(), &PackPlan { close_at: 1, ..plan() }, Some(&mut look)).unwrap());
        testing::PACK_FLUSHED.set(None);
        assert_eq!(at_the_end, Some(want));
    }
}

/// B4: the pack was full before t3. A write to t3 while the job makes its file cancels nothing.
#[test]
fn b4_a_touch_of_a_trace_after_the_close_of_the_pack_cancels_nothing() {
    let mut p = six("let-go");
    let late = |t: &str| {
        let mut s = p.model.spans[&(t.to_string(), format!("{t}-s03"))][0].clone();
        s.span_id = format!("{t}-late");
        s
    };
    let [of_t3, of_t0] = ["t3", "t0"].map(late);
    let one = PackPlan { close_at: 1, ..plan() };
    let job = |s: &Span| {
        let mut look = |step: u64| {
            if step == 2 {
                p.packed().write(vec![s.clone()]).unwrap();
                p.packed().commit().unwrap();
            }
        };
        testing::pack_now(p.packed(), &one, Some(&mut look)).unwrap()
    };
    // The control of this test: a write to the trace of the pack does cancel.
    assert!(matches!(job(&of_t0), PackOutcome::Cancelled(_)));
    assert_eq!(done(job(&of_t3)).traces, vec!["t0".to_string()]);
    for s in [of_t0, of_t3] {
        p.control().write(vec![s.clone()]).unwrap();
        p.model.spans.insert((s.trace_id.clone(), s.span_id.clone()), vec![s]);
    }
    p.commit();
    p.same("after the pack of t0");
}

/// B5: a span that starts exactly at the cutoff is not before it: its trace is no candidate.
#[test]
fn b5_a_trace_with_a_span_exactly_at_the_cutoff_is_no_candidate() {
    let mut p = Pair::new("at-cutoff", false, false);
    p.write(small("before", 5, HOUR - 5), false); // the last one starts at HOUR - 1
    p.write(small("at", 5, HOUR - 4), false); // the last one starts at HOUR
    p.commit();
    let made = done(testing::pack_now(p.packed(), &PackPlan { cutoff: HOUR, ..plan() }, None).unwrap());
    assert_eq!((made.traces, made.rows), (vec!["before".to_string()], 5));
    let made = done(testing::pack_now(p.packed(), &PackPlan { cutoff: HOUR + 1, ..plan() }, None).unwrap());
    assert_eq!((made.traces, made.rows), (vec!["at".to_string()], 5));
    p.same("two packs");
}

/// B6: a trace over a limit is a candidate again when the count of its documents changes (D-pack-5-12).
#[test]
fn b6_a_trace_over_a_limit_is_a_candidate_again_after_a_change() {
    let mut p = Pair::new("over-again", false, false);
    let mut spans = small("big", 3, 0);
    spans[1].input = "word ".repeat(900_000); // 4.5 MB: over the largest row of a frame
    p.write(spans, false);
    p.commit();
    let over = |p: &Pair| testing::pack_status(p.packed()).unwrap().traces_over_limit;
    nothing(testing::pack_now(p.packed(), &plan(), None).unwrap());
    let why = nothing(testing::pack_now(p.packed(), &plan(), None).unwrap());
    assert!(why.contains("no trace is a candidate"), "{why}");
    assert_eq!(over(&p), 1);
    // One span more: it is asked again, and is still over the limit.
    p.write(small("big", 4, 0).split_off(3), false);
    p.commit();
    nothing(testing::pack_now(p.packed(), &plan(), None).unwrap());
    assert_eq!(over(&p), 2);
    // The large span is replaced, and one more comes: now it is packed.
    p.write(small("big", 2, 0).split_off(1), true);
    p.write(small("big", 5, 0).split_off(4), false);
    p.commit();
    assert_eq!(done(testing::pack_now(p.packed(), &plan(), None).unwrap()).rows, 5);
    p.same("after the pack");
}

/// B7: each publish settles the groups of a load by itself, also when no write waits. (The commit of step 1 does it
/// too: this is the second guard of 5.4, step 3.)
#[test]
fn b7_each_publish_settles_the_groups_of_a_load() {
    let p = six("settle");
    let one = PackPlan { close_at: 1, ..plan() };
    let mut settled = Vec::new();
    for _ in 0..4 {
        done(testing::pack_now(p.packed(), &one, None).unwrap());
        settled.push(testing::pack_writer_counts(p.packed())[0]);
    }
    assert_eq!(testing::pack_swaps(p.packed()), [4, 0], "no publish had to commit first");
    assert!(settled.windows(2).all(|w| w[1] == w[0] + 1), "one settle for each publish: {settled:?}");
}

/// B8: the reader of the writer has a later snapshot than the one that the store shows. The job's snapshot is the
/// shown one, and it is refused.
#[test]
fn b8_a_snapshot_that_is_not_the_last_of_the_writer_is_refused() {
    let mut p = six("later");
    testing::PACK_LATER_READER.set(true);
    let why = nothing(testing::pack_now(p.packed(), &plan(), None).unwrap());
    assert!(why.contains("a new snapshot at each try"), "{why}");
    p.write(small("more", 2, 0), false);
    p.commit(); // shows the last snapshot
    assert_eq!(done(testing::pack_now(p.packed(), &plan(), None).unwrap()).rows, 50);
    p.same("after the pack");
}

/// B10: the thread of the jobs packs the traces that are older than `Options::pack_after`, and no others.
#[test]
fn b10_the_thread_packs_only_what_is_older_than_pack_after() {
    testing::PACK_PERIOD_MS.store(5, Relaxed);
    for (i, n) in [0, 0, 64 << 20, 1].into_iter().enumerate() {
        testing::PACK_THREAD[i].store(n, Relaxed);
    }
    let packed = Options { pack_after: Some(Duration::from_secs(3600)), ..options(true) };
    let mut p = Pair::with("thread", options(true), Some(packed), false);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    p.write(small("old", 5, now - 2 * HOUR), false);
    p.write(small("young", 5, now - HOUR / 2), false);
    let mut half = small("half", 5, now - 2 * HOUR); // old, but for its last span
    half[4].started_at = now - HOUR / 2;
    p.write(half, false);
    p.commit();
    let status = || testing::pack_status(p.packed()).unwrap();
    let wait = |what: &str, until: &dyn Fn(&testing::PackStatus) -> bool| {
        for _ in 0..4000 {
            if until(&status()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("{what}: {:?}", status());
    };
    wait("the thread packs the old trace", &|s| s.jobs_done > 0);
    let at = status().jobs_nothing;
    wait("the thread goes on", &|s| s.jobs_nothing > at + 5);
    let rule = p.same("after the jobs of the thread");
    assert_eq!((rule.packs, rule.packed, rule.documents), (1, 5, 15));
    assert_eq!(p.packed().get_trace("old").unwrap().len(), 5);
}
