//! Bulk loads in groups (bulk.rs, ANU-131): whole segments side by side, with the answers of one worker.
//!
//! Every store here gets its own small limits (`testing::BULK`), so a load of a few hundred spans has many groups. The
//! planted bugs of `results/anu131-groups/plant/` say which test finds which bug.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use magpiedb::testing::{self, BulkLimits};
use magpiedb::*;

/// Seeds on four threads.
#[path = "shared/seeds.rs"]
mod seeds;
use seeds::each_seed;

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!("magpie-bulk-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const MB: usize = 1 << 20;

/// Groups of `text` bytes from the first span on, and nothing else that ends a group or commits.
fn groups_of(text: usize) -> BulkLimits {
    BulkLimits { workers: 3, text_bytes: text, held_bytes: 1 << 30, heap_bytes: 256 * MB, start_bytes: 0, commit_text: 1 << 40, commit_facts: 1 << 40, pieces_bytes: 0, commit_log: 1 << 40, max_wait_ms: 10_000, slow_ms: 0, fail_group: 0 }
}

fn manual() -> Options {
    Options { commit_interval: None, durability: Durability::Os, ..Default::default() }
}

/// Opens a store whose loads have these limits.
fn open(dir: &Path, opts: Options, limits: BulkLimits) -> Store {
    testing::BULK.set(Some(limits));
    let st = Store::open(dir, opts).unwrap();
    testing::BULK.set(None);
    st
}

/// Runs `f` on a thread of its own and fails when it has not ended after this time: a load that stands still must be a
/// failed test, not a test run that never ends.
fn within<T: Send + 'static>(time: Duration, what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    let t = std::thread::spawn(move || {
        let out = f();
        let _ = tx.send(());
        out
    });
    match rx.recv_timeout(time) {
        Ok(()) => t.join().unwrap(),
        Err(mpsc::RecvTimeoutError::Disconnected) => match t.join() {
            Err(panic) => std::panic::resume_unwind(panic),
            Ok(_) => unreachable!("the thread ended without its answer"),
        },
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("{what}: not done after {time:?}: the load stands still"),
    }
}

fn span(trace: &str, id: &str, at: i64, text: &str) -> Span {
    Span { input: text.into(), ..Span::new(trace, id, "llm", at) }
}

/// About `bytes` of words, some of them of this number only.
fn words(n: usize, bytes: usize) -> String {
    let mut s = format!("only{n} ");
    let mut i = n;
    while s.len() < bytes {
        i = i.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        s.push_str(&format!("word{} ", (i >> 33) % 500));
    }
    s
}

/// `n` spans of 4 KB, in traces of 10, one second apart.
fn spans(from: usize, n: usize) -> Vec<Span> {
    (from..from + n).map(|i| span(&format!("t{}", i / 10), &format!("s{i}"), i as i64 * 1000, &words(i, 4096))).collect()
}

fn segments(st: &Store) -> usize {
    st.segments().unwrap().iter().filter(|s| s.index == "spans").count()
}

fn found(st: &Store, text: &str) -> u64 {
    st.count(&Filter { text: Some(Text::words(text)), ..Default::default() }).unwrap()
}

/// Every span of the store with every field, and every answer that is made from spans: what must be equal.
fn everything(st: &Store) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let traces = st.find_traces(&TraceQuery { limit: 100_000, ..Default::default() }).unwrap();
    for t in &traces.traces {
        let mut spans = st.get_trace(&t.trace_id).unwrap();
        spans.sort_by_key(|s| serde_json::to_string(s).unwrap());
        out.insert(format!("trace {}", t.trace_id), serde_json::to_string(&(t, spans, st.get_scores(&t.trace_id).unwrap())).unwrap());
    }
    out.insert("counts".into(), format!("{} {}", st.span_count(), st.trace_count()));
    for word in ["word1", "word499", "only7", "end", "start"] {
        out.insert(format!("word {word}"), found(st, word).to_string());
    }
    for group_by in [GroupBy::All, GroupBy::Field(StrField::Name), GroupBy::Field(StrField::UserId)] {
        let mut rows: Vec<String> = st.aggregate(&Filter::default(), group_by.clone(), &[Metric::DurationMs]).unwrap().iter().map(|r| serde_json::to_string(r).unwrap()).collect();
        rows.sort();
        out.insert(format!("sums {group_by:?}"), rows.join("\n"));
    }
    out
}

/// The version of the first try stood still for ever here: it limited the groups by the segments that a worker had
/// open, and a worker of Tantivy closes a segment only when its heap is full. These groups fill a heap of 256 MB to 1%.
#[test]
fn groups_that_do_not_fill_the_heap_of_a_worker() {
    let (text, held) = (groups_of(64 << 10), BulkLimits { text_bytes: 1 << 30, held_bytes: 64 << 10, ..groups_of(0) });
    for (what, limits) in [("by text", text), ("by memory", held)] {
        for workers in [1, 2, 8] {
            let counts = within(Duration::from_secs(60), what, move || {
                let dir = Dir::new("still");
                let st = open(&dir.0, manual(), BulkLimits { workers, ..limits });
                for batch in spans(0, 1000).chunks(7) {
                    st.write(batch.to_vec()).unwrap();
                }
                st.commit().unwrap();
                assert_eq!((st.span_count(), found(&st, "only999"), st.trace_count()), (1000, 1, 100));
                // A second load after the commit, and an end with no commit.
                st.write(spans(1000, 200)).unwrap();
                let counts = testing::bulk_counts(&st);
                st.close().unwrap();
                let st = Store::open(&dir.0, manual()).unwrap();
                assert_eq!(st.span_count(), 1200);
                st.close().unwrap();
                counts
            });
            // 4 MB in groups of 64 KB. One more group than there are workers is in work at most.
            assert!(counts[0] >= 60 && counts[1] >= 60, "{what}, {workers} workers: {counts:?}");
            assert!(counts[5] <= workers as u64 + 1, "{what}, {workers} workers: {counts:?}");
        }
    }
}

/// A group has as many segments as its index needs heaps: no document is left out, and the order stays.
#[test]
fn a_group_larger_than_the_heap_of_a_worker() {
    let dir = Dir::new("heap");
    // A worker's index starts with some megabytes: every segment ends at its first documents.
    let st = open(&dir.0, manual(), BulkLimits { heap_bytes: 1 * MB, ..groups_of(8 * MB) });
    st.write(spans(0, 100)).unwrap();
    st.upsert(vec![span("t3", "s30", 30_000, "end")]).unwrap();
    st.commit().unwrap();
    let counts = testing::bulk_counts(&st);
    assert!(counts[1] > counts[0], "more segments than groups: {counts:?}");
    assert_eq!((st.span_count(), found(&st, "only30"), found(&st, "end"), found(&st, "only99")), (100, 0, 1, 1));
    st.close().unwrap();
}

/// A small deterministic generator.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % n
    }
}

/// The same random writes, upserts, deletes, scores, drops and commits into a store with groups and into one without:
/// every answer is the same at each commit, with the first group of every three ready last.
#[test]
fn a_store_with_groups_gives_the_answers_of_a_store_without() {
    let counts = each_seed(24, |seed| {
        let mut r = Rng(seed * 77 + 5);
        let (a, b) = (Dir::new("with"), Dir::new("without"));
        let opts = Options {
            durability: if seed % 2 == 0 { Durability::Os } else { Durability::None },
            cluster_by_trace: seed % 3 == 0,
            trace_cache_spans: [0, 20, 500_000][(seed % 3) as usize],
            mask: (seed % 4 == 0).then(|| serde_json::from_str(r#"{"rules": [{"name": "w", "pattern": "word1[0-9]"}]}"#).unwrap()),
            ..manual()
        };
        let limits = BulkLimits { workers: 2 + (seed % 3) as usize, slow_ms: 3, heap_bytes: if seed % 5 == 0 { 2 * MB } else { 256 * MB }, ..groups_of([300, 3_000, 20_000][(seed / 3 % 3) as usize]) };
        let with = open(&a.0, opts.clone(), limits);
        let without = Store::open(&b.0, Options { load_memory_bytes: Some(0), ..opts }).unwrap();
        let both = [&with, &without];
        for step in 0..120 {
            let some = |r: &mut Rng, text: &str| -> Vec<Span> {
                (0..1 + r.below(6))
                    .map(|_| {
                        let (t, s) = (r.below(12), r.below(8));
                        Span {
                            user_id: Some(format!("u{}", t % 3)),
                            name: format!("n{}", s % 4),
                            attributes: Some(serde_json::json!({"step": step, "list": [1, {"a": "b"}]})),
                            ..span(&format!("t{t}"), &format!("s{s}"), (t * 3_600_000 / 2 + s * 1000) as i64, &format!("{text} {}", words(r.below(40) as usize, 200)))
                        }
                    })
                    .collect()
            };
            match r.below(20) {
                0..=6 => {
                    let v = some(&mut r, "start");
                    let _ = both.map(|s| s.write(v.clone()).unwrap());
                }
                7..=13 => {
                    let v = some(&mut r, "end");
                    let _ = both.map(|s| s.upsert(v.clone()).unwrap());
                }
                14 | 15 => {
                    let t = format!("t{}", r.below(12));
                    let _ = both.map(|s| s.delete_trace(&t).unwrap());
                }
                16 => {
                    let score = Score::new(format!("t{}", r.below(12)), "q", r.below(10) as f64, 5);
                    let _ = both.map(|s| s.write_scores(vec![score.clone()]).unwrap());
                }
                17 if step % 3 == 0 => {
                    let what = if r.below(2) == 0 { DeleteTraces::UserId(format!("u{}", r.below(3))) } else { DeleteTraces::TraceIds(vec![format!("t{}", r.below(12))]) };
                    let reports = both.map(|s| s.delete_traces(&what).unwrap());
                    assert_eq!(reports[0].spans_deleted, reports[1].spans_deleted, "seed {seed}, step {step}");
                }
                18 if step % 5 == 0 => {
                    let cutoff = r.below(4) as i64 * 3_600_000;
                    let reports = both.map(|s| s.drop_before(cutoff).unwrap());
                    assert_eq!(reports[0].spans_dropped, reports[1].spans_dropped, "seed {seed}, step {step}");
                }
                _ => {
                    let _ = both.map(|s| s.commit().unwrap());
                    assert_eq!(everything(&with), everything(&without), "seed {seed}, step {step}");
                }
            }
        }
        let counts = testing::bulk_counts(&with);
        assert_eq!(testing::bulk_counts(&without), [0; 6]);
        with.close().unwrap();
        without.close().unwrap();
        let (with, without) = (Store::open(&a.0, manual()).unwrap(), Store::open(&b.0, manual()).unwrap());
        assert_eq!(everything(&with), everything(&without), "seed {seed}, opened again");
        with.close().unwrap();
        without.close().unwrap();
        counts
    });
    let mut seen = [0u64; 6];
    counts.iter().for_each(|c| seen.iter_mut().zip(c).for_each(|(s, c)| *s += c));
    // The cases did happen: groups, documents taken out of a group, deletes that waited for a group.
    assert!(seen[0] > 500 && seen[2] > 100 && seen[3] > 200 && seen[5] > 24, "{seen:?}");
}

/// The places of a delete among the writes, one by one. The first group is ready last (`slow_ms`).
#[test]
fn a_delete_keeps_its_place_among_the_writes() {
    let one = |st: &Store, t: &str, s: &str, text: &str| st.upsert(vec![span(t, s, 1, text)]).map(drop);
    let fill = |st: &Store| st.write(spans(1000, 40)).map(drop).unwrap(); // more than a group
    type Case = (&'static str, fn(&Store, &dyn Fn(&Store), &dyn Fn(&Store, &str, &str, &str) -> Result<()>), (u64, u64));
    // (the end: how many spans hold "start", how many "end")
    let cases: [Case; 8] = [
        ("a version in a group at a worker", |st, fill, one| { one(st, "a", "1", "start").unwrap(); fill(st); one(st, "a", "1", "end").unwrap(); }, (0, 1)),
        ("a version in the same group", |st, _, one| { one(st, "a", "1", "start").unwrap(); one(st, "a", "1", "end").unwrap(); }, (0, 1)),
        ("three versions in the same group", |st, _, one| {
            for text in ["start", "start", "end"] {
                one(st, "a", "1", text).unwrap();
            }
        }, (0, 1)),
        ("two copies in two groups", |st, fill, one| {
            st.write(vec![span("a", "1", 1, "start")]).unwrap();
            fill(st);
            st.write(vec![span("a", "1", 1, "start")]).unwrap();
            one(st, "a", "1", "end").unwrap();
        }, (0, 1)),
        ("a trace with spans in two groups, and a span after its delete", |st, fill, _| {
            st.write(vec![span("a", "1", 1, "start"), span("b", "1", 1, "start")]).unwrap();
            fill(st);
            st.write(vec![span("a", "2", 1, "start")]).unwrap();
            st.delete_trace("a").unwrap();
            st.write(vec![span("a", "3", 1, "end")]).unwrap();
        }, (1, 1)),
        ("three versions, then the trace, then a fourth", |st, fill, one| {
            for _ in 0..3 {
                one(st, "a", "1", "start").unwrap();
                fill(st);
            }
            st.delete_trace("a").unwrap();
            one(st, "a", "1", "end").unwrap();
        }, (0, 1)),
        ("a version of the last commit", |st, fill, one| {
            one(st, "a", "1", "start").unwrap();
            st.commit().unwrap();
            fill(st);
            one(st, "a", "1", "end").unwrap();
            fill(st);
        }, (0, 1)),
        ("deletes after the last group of a commit", |st, fill, one| {
            one(st, "a", "1", "start").unwrap();
            fill(st);
            st.delete_trace("a").unwrap();
        }, (0, 0)),
    ];
    for (what, case, want) in cases {
        for text in [1, 60_000] {
            let dir = Dir::new("place");
            let st = open(&dir.0, manual(), BulkLimits { slow_ms: 40, ..groups_of(text) });
            case(&st, &fill, &one);
            st.commit().unwrap();
            assert_eq!((found(&st, "start"), found(&st, "end")), want, "{what}, groups of {text} bytes");
            st.close().unwrap();
            let st = Store::open(&dir.0, manual()).unwrap();
            assert_eq!((found(&st, "start"), found(&st, "end")), want, "{what}, groups of {text} bytes, opened again");
            st.close().unwrap();
        }
    }
}

/// A delete reaches a group before it that is not in the index yet, also when a merge starts in between: Tantivy gives a
/// segment that is added after a delete that delete too, but only until a merge (or a commit) has read it.
#[test]
fn a_delete_waits_for_the_groups_before_it_while_merges_run() {
    let dir = Dir::new("merging");
    // Each write is a group, and one of three takes 5 ms: merges run from 200 segments on.
    let st = open(&dir.0, manual(), BulkLimits { slow_ms: 5, ..groups_of(1) });
    for k in 0..800 {
        st.write(vec![span(&format!("t{}", k / 10), &format!("s{k}"), 1, "start")]).unwrap();
        st.upsert(vec![span(&format!("t{}", k / 10), &format!("s{k}"), 1, "end")]).unwrap();
    }
    st.commit().unwrap();
    assert!(segments(&st) < 400, "no merge ran: {} segments", segments(&st));
    assert_eq!((st.span_count(), found(&st, "start"), found(&st, "end")), (800, 0, 800));
    st.close().unwrap();
}

/// Copies a store folder as it is now (a hard stop of the process), without the lock files.
fn copy(from: &Path, to: &Path) {
    let (from, to) = (&testing::live(from), &testing::copy_layout(from, to).unwrap());
    for sub in ["", "wal", "traces"] {
        std::fs::create_dir_all(to.join(sub)).unwrap();
        for e in std::fs::read_dir(from.join(sub)).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if e.file_type().is_ok_and(|t| t.is_file()) && !name.contains("lock") && !name.ends_with(".tmp") {
                // A segment that a worker makes now can go or grow: it is in no commit.
                let _ = std::fs::copy(e.path(), to.join(sub).join(&name));
            }
        }
    }
}

/// A hard stop in the middle of groups: with the write log every accepted write comes back, in order, also when the
/// replay makes groups itself. Without it the store is at its last commit.
#[test]
fn a_hard_stop_in_the_middle_of_groups() {
    for durability in [Durability::Os, Durability::None] {
        let (dir, at) = (Dir::new("stop"), Dir::new("stop-copy"));
        let opts = Options { durability, ..manual() };
        let st = open(&dir.0, opts.clone(), BulkLimits { slow_ms: 200, ..groups_of(64 << 10) });
        st.write(spans(0, 100)).unwrap();
        st.commit().unwrap();
        st.write(spans(100, 300)).unwrap();
        st.upsert(vec![span("t0", "s0", 0, "end"), span("t20", "s200", 200_000, "end")]).unwrap();
        st.delete_trace("t5").unwrap();
        st.write_scores(vec![Score::new("t1", "q", 1.0, 1)]).unwrap();
        st.write(spans(400, 100)).unwrap();
        // The writer thread has some of them, its workers too, and some wait in the queue.
        copy(&dir.0, &at.0);
        st.close().unwrap();
        for groups in [true, false] {
            let again = Dir::new("stop-again");
            copy(&at.0, &again.0);
            let st = match groups {
                true => open(&again.0, opts.clone(), BulkLimits { slow_ms: 20, ..groups_of(64 << 10) }),
                false => Store::open(&again.0, opts.clone()).unwrap(),
            };
            if durability == Durability::None {
                assert_eq!((st.span_count(), found(&st, "end")), (100, 0));
            } else {
                assert_eq!((st.span_count(), st.trace_count(), found(&st, "end"), found(&st, "only200")), (490, 49, 2, 0));
                assert_eq!((st.get_trace("t5").unwrap().len(), st.get_scores("t1").unwrap().len(), found(&st, "only499")), (0, 1, 1));
                assert_eq!(testing::bulk_counts(&st)[0] > 10, groups, "the replay makes groups too");
            }
            // It takes writes again, and they stay.
            st.upsert(vec![span("t49", "s499", 499_000, "end")]).unwrap();
            let n = st.span_count();
            st.commit().unwrap();
            assert_eq!(found(&st, "only499"), 0);
            assert_eq!(st.span_count(), if durability == Durability::None { n + 1 } else { n });
            st.close().unwrap();
        }
    }
}

/// A group that cannot be written (a disk error, a panic) fails the store as any other failed write does: the writes
/// after it get the error, nothing stands still, and the next open has every accepted write from the log.
#[test]
fn a_group_that_fails_fails_the_store_and_loses_nothing() {
    for fail_group in [3, -3] {
        let dir = Dir::new("fails");
        let accepted = within(Duration::from_secs(60), "a failed group", {
            let dir = dir.0.clone();
            move || {
                let st = open(&dir, manual(), BulkLimits { fail_group, ..groups_of(64 << 10) });
                let mut accepted = 0;
                for batch in spans(0, 2000).chunks(10) {
                    match st.write(batch.to_vec()) {
                        Ok(n) => accepted += n,
                        Err(e) => {
                            assert!(e.to_string().contains("writer failed earlier"), "{e}");
                            break;
                        }
                    }
                }
                let e = st.commit().unwrap_err().to_string();
                assert!(e.contains("segment of a load"), "{e}");
                assert!(matches!(st.health(), Health::Failed(_)));
                let _ = st.close();
                accepted
            }
        });
        let st = Store::open(&dir.0, manual()).unwrap();
        assert_eq!(st.span_count(), accepted as u64);
        st.close().unwrap();
    }
}

/// A read-only store next to a load sees whole commits only: nothing of a group before its commit, and all after.
#[test]
fn a_follower_sees_a_load_at_its_commits() {
    let dir = Dir::new("follower");
    let st = open(&dir.0, manual(), groups_of(64 << 10));
    st.write(spans(0, 50)).unwrap();
    st.commit().unwrap();
    let follower = Store::open(&dir.0, Options { read_only: true, ..Default::default() }).unwrap();
    st.write(spans(50, 1000)).unwrap();
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!((follower.span_count(), st.span_count()), (50, 50));
    st.commit().unwrap();
    let start = Instant::now();
    while follower.span_count() != 1050 && start.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!((follower.span_count(), follower.trace_count(), found(&follower, "only1049")), (1050, 105, 1));
    st.close().unwrap();
}

/// The commit timer in a load: no commit while the writes go on (up to `max_wait_ms`), one at the first pause.
#[test]
fn the_timer_of_a_load_waits_for_a_pause_and_not_longer_than_its_limit() {
    let timer = Options { commit_interval: Some(Duration::from_millis(300)), ..manual() };
    for (max_wait_ms, early) in [(60_000, false), (900, true)] {
        let (st, _dir, n) = (0..10)
            .find_map(|_| {
                let dir = Dir::new("timer");
                let st = open(&dir.0, timer.clone(), BulkLimits { max_wait_ms, ..groups_of(64 << 10) });
                let start = Instant::now();
                let (mut n, mut last, mut pause) = (0, Instant::now(), Duration::ZERO);
                // Writes with no pause of 300 ms: 1.5 seconds long, or until the limit made a commit (a commit on a busy
                // machine can take seconds).
                while start.elapsed() < Duration::from_millis(1500) || (early && st.span_count() == 0 && start.elapsed() < Duration::from_secs(20)) {
                    st.write(spans(n, 5)).unwrap();
                    n += 5;
                    pause = pause.max(last.elapsed());
                    last = Instant::now();
                    std::thread::sleep(Duration::from_millis(10));
                }
                if !early && pause >= Duration::from_millis(250) {
                    return None; // the machine stood still: that is a pause for the timer too, so the round says nothing
                }
                assert_eq!(st.span_count() > 0, early, "max_wait_ms {max_wait_ms}, the longest pause {pause:?}");
                Some((st, dir, n))
            })
            .expect("a round with no pause");
        let start = Instant::now();
        while st.span_count() < n as u64 && start.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(st.span_count(), n as u64, "the pause commits");
        st.close().unwrap();
    }
}

/// A load commits by itself after `commit_text`: that bounds what a crash loses or applies again.
#[test]
fn a_load_commits_after_a_limit_of_text() {
    let dir = Dir::new("bound");
    let st = open(&dir.0, manual(), BulkLimits { commit_text: 1 * MB, ..groups_of(64 << 10) });
    for batch in spans(0, 1000).chunks(10) {
        st.write(batch.to_vec()).unwrap(); // 4 MB
    }
    let _ = testing::read_back(&st); // asks the writer thread, so it has every batch now
    let n = st.span_count();
    assert!((700..1000).contains(&n), "{n} spans of 1000 are in a commit");
    st.close().unwrap();
}

/// The commits that a load makes for its facts come at the end of a group: a commit in the middle of one leaves a segment
/// more. The groups are those of the same load with one commit.
#[test]
fn a_commit_of_a_load_cuts_no_group_short() {
    // 4 MB in groups of 200 KB: 4 or 5 batches each. The groups of the load, and the spans in a commit before its end.
    let load = |limits: BulkLimits| {
        let dir = Dir::new("whole-groups");
        let st = open(&dir.0, manual(), limits);
        for batch in spans(0, 1000).chunks(10) {
            st.write(batch.to_vec()).unwrap();
        }
        let _ = testing::read_back(&st); // asks the writer thread, so it has every batch now
        let early = st.span_count();
        st.commit().unwrap();
        let groups = testing::bulk_counts(&st)[0];
        st.close().unwrap();
        (groups, early)
    };
    let (one, early) = load(groups_of(200 << 10));
    assert!(early == 0 && one >= 10, "one commit, at the end: {early}, {one} groups");
    let (facts, early) = load(BulkLimits { commit_facts: 100 << 10, ..groups_of(200 << 10) });
    assert!(early > 700, "{early} spans were in a commit before the end");
    assert_eq!(facts, one, "commits for the facts");
}

/// The same for its time: a load commits at the end of a group when the next one could end after the time. The test asks
/// the writer after each batch, so it knows where the load is, and it looks at the clock before it says that a commit is
/// wrong: a round where the machine stood still until the time was over says nothing.
#[test]
fn a_commit_of_a_load_for_its_time_cuts_no_group_short() {
    const WAIT: u64 = 6000;
    let round = || -> Option<()> {
        let dir = Dir::new("whole-groups-time");
        let opts = Options { commit_interval: Some(Duration::from_millis(WAIT)), ..manual() };
        let st = open(&dir.0, opts, BulkLimits { max_wait_ms: WAIT, ..groups_of(200 << 10) });
        let all = spans(0, 300);
        let mut batches = all.chunks(10);
        // One batch, and the writer has it: the groups that ended, and the spans in a commit.
        let mut write = || {
            st.write(batches.next().unwrap().to_vec()).unwrap();
            let _ = testing::read_back(&st);
            (testing::bulk_counts(&st)[0], st.span_count())
        };
        // Ends the group in work: how many batches it took, and the spans in a commit after it.
        fn end(write: &mut impl FnMut() -> (u64, u64), groups: u64) -> (u64, u64) {
            (1..).map(|n| (n, write())).find(|(_, (now, _))| *now > groups).map(|(n, (_, committed))| (n, committed)).unwrap()
        }
        let late = |since: Instant, ms: u64| since.elapsed() >= Duration::from_millis(ms);
        let sleep_until = |since: Instant, ms: u64| std::thread::sleep(Duration::from_millis(ms).saturating_sub(since.elapsed()));

        // A fast group and the first batch of the second: the next group has time enough. No commit. (A group that takes two
        // fifths of the time gets one: the next could end after four fifths.)
        let start = Instant::now();
        let (n, committed) = end(&mut write, 0);
        let mut written = n * 10;
        if late(start, WAIT / 5 * 2) {
            return None;
        }
        assert_eq!(committed, 0, "a commit after the first group of a load that has just begun");
        let first = Instant::now(); // the writer had its first batch before this
        written += 10;
        let begun = write();
        // More than half of the time is over, in the middle of the group: a third one could end too late. The commit waits for
        // the end of this one, and is there then. (Not later than this: the machine needs the rest of the time to end it.)
        sleep_until(first, WAIT / 100 * 57);
        written += 10;
        let middle = write();
        let (n, committed) = end(&mut write, 1);
        written += n * 10;
        if late(start, WAIT) {
            return None;
        }
        assert_eq!((begun, middle), ((1, 0), (1, 0)), "a commit in the middle of a group");
        assert_eq!(committed, written, "a third group could end too late: a commit at the end of group 2");

        // A slow load: one group takes half of the time. The next one could end after it, so the commit comes now.
        let start = Instant::now();
        written += 10;
        assert_eq!(write().0, 2);
        let first = Instant::now();
        sleep_until(first, WAIT / 2);
        let (n, committed) = end(&mut write, 2);
        written += n * 10;
        if late(start, WAIT) {
            return None;
        }
        assert_eq!(committed, written, "a slow load: a commit at the end of group 3");
        st.close().unwrap();
        Some(())
    };
    assert!((0..10).any(|_| round().is_some()), "the machine stood still in ten rounds");
}

fn wait_for(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(60), "{what}: not after 60 seconds");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The merges of a load wait for its end: `close` leaves the groups as they are, the next open joins them in the
/// background, and the answers stay.
#[test]
fn the_merges_of_a_load_start_after_it() {
    let dir = Dir::new("merges");
    let st = open(&dir.0, manual(), groups_of(64 << 10));
    for batch in spans(0, 500).chunks(10) {
        st.write(batch.to_vec()).unwrap(); // 2 MB: about 32 groups
    }
    st.commit().unwrap();
    let groups = segments(&st);
    assert!(groups >= 30, "{groups} segments");
    let want = everything(&st);
    st.close().unwrap();
    // After the close: nothing merged. A read-only store sees them all.
    let ro = Store::open(&dir.0, Options { read_only: true, ..Default::default() }).unwrap();
    assert_eq!((segments(&ro), everything(&ro)), (groups, want.clone()));
    drop(ro);
    // A writer joins them by itself, with no write.
    let st = Store::open(&dir.0, manual()).unwrap();
    wait_for("the merges after an open", || segments(&st) < groups / 4);
    assert_eq!(everything(&st), want);
    st.close().unwrap();
    // The same in the process of the load: 1 second after its commit.
    let dir = Dir::new("merges-here");
    let st = open(&dir.0, manual(), groups_of(64 << 10));
    for batch in spans(0, 500).chunks(10) {
        st.write(batch.to_vec()).unwrap();
    }
    st.commit().unwrap();
    assert!(segments(&st) >= 30);
    wait_for("the merges after a load", || segments(&st) < groups / 4);
    assert_eq!(everything(&st), want);
    st.close().unwrap();
}

/// A load makes few commits, so it leaves a few segments of trace summaries: fewer than the rule of the merges waits for.
/// They become one after the load too, here and after an open. (With 5 of them a sum over 7 days took 1.6 times as long.)
#[test]
fn the_trace_summaries_of_a_load_become_one_segment() {
    let traces = |st: &Store| st.segments().unwrap().iter().filter(|s| s.index == "traces").count();
    let load = |dir: &Dir| {
        let st = open(&dir.0, manual(), BulkLimits { start_bytes: 400 << 10, ..groups_of(64 << 10) });
        for part in 0..4 {
            // 11,000 traces of one span, and a new version of 500 of the part before. So many that the rule does not
            // put such a segment next to those of a few small commits (`MIN_LEVEL_DOCS`).
            let from = part * 11_000 - if part > 0 { 500 } else { 0 };
            st.write((from..(part + 1) * 11_000).map(|i| span(&format!("t{i}"), "s", i as i64 * 1000, "a b")).collect::<Vec<_>>()).unwrap();
            st.commit().unwrap();
        }
        assert!(testing::bulk_counts(&st)[0] >= 4 && st.trace_count() == 44_000);
        st
    };
    // Every summary, in its order, and a sum.
    let answers = |st: &Store| {
        let all = st.find_traces(&TraceQuery { limit: 100_000, ..Default::default() }).unwrap().traces;
        assert_eq!((all.len(), all.iter().filter(|t| t.span_count == 2).count()), (44_000, 1500));
        (serde_json::to_string(&all).unwrap(), format!("{:?}", st.aggregate(&Filter::default(), GroupBy::All, &[Metric::DurationMs]).unwrap()))
    };
    let dir = Dir::new("summaries");
    let st = load(&dir);
    assert!(traces(&st) >= 4, "{} segments of summaries after the load", traces(&st));
    let want = answers(&st);
    wait_for("one segment of summaries after a load", || traces(&st) == 1);
    assert!(answers(&st) == want);
    st.close().unwrap();
    let dir = Dir::new("summaries-open");
    load(&dir).close().unwrap();
    let ro = Store::open(&dir.0, Options { read_only: true, ..Default::default() }).unwrap();
    assert!(traces(&ro) >= 4, "the close waits for no merge: {} segments", traces(&ro));
    drop(ro);
    let st = Store::open(&dir.0, manual()).unwrap();
    wait_for("one segment of summaries after an open", || traces(&st) == 1);
    assert!(answers(&st) == want);
    st.close().unwrap();
}

/// A store that gets small commits without a pause after a load joins what the load left too, at a commit. Two span
/// segments of 50,000 spans: the rule never takes them (it waits for 8 of one size level, and the small commits are more
/// than 4.8 times smaller), so only the join can make them one.
#[test]
fn a_store_that_is_never_calm_joins_a_load_too() {
    let dir = Dir::new("never-calm");
    let st = open(&dir.0, manual(), BulkLimits { start_bytes: 400 << 10, ..groups_of(8 * MB) });
    for part in 0..2 {
        for k in (0..50_000).step_by(10_000) {
            let from = part * 50_000 + k;
            st.write((from..from + 10_000).map(|i| span(&format!("t{}", i / 100), &format!("s{i}"), i as i64, "a b")).collect::<Vec<_>>()).unwrap();
        }
        st.commit().unwrap();
    }
    let spans = || st.segments().unwrap().iter().filter(|s| s.index == "spans").map(|s| s.docs as usize).collect::<Vec<_>>();
    assert_eq!((testing::bulk_counts(&st)[4], spans()), (1, vec![50_000; 2]), "a load of two groups");
    let start = Instant::now();
    for k in 0.. {
        st.write(vec![span(&format!("later{k}"), "s", 200_000 + k, "a b")]).unwrap();
        st.commit().unwrap(); // never calm for a second
        if spans().into_iter().max() >= Some(100_000) {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "the groups stay apart: {:?}", spans());
        std::thread::sleep(Duration::from_millis(200));
    }
    st.close().unwrap();
}

/// Only a load leaves segments that are joined with no need of the rule. A store with no load keeps the merges that it
/// always had: not one more after an open or with a later commit (it would do work that no user asked for, at every start
/// of a server), and its commits say nothing of a load. After a load the commits say so until the segments are joined.
#[test]
fn a_store_with_no_load_merges_as_before() {
    let says_load = |dir: &Dir| ["meta.json", "traces/meta.json"].map(|f| std::fs::read_to_string(testing::live(&dir.0).join(f)).unwrap().contains("after_load"));
    let batch = |part: usize| (0..12_000).map(|i| span(&format!("t{part}-{i}"), "s", (part * 12_000 + i) as i64 * 1000, "a b")).collect::<Vec<_>>();
    let parts = |st: &Store| ["spans", "traces"].map(|index| st.segments().unwrap().iter().filter(|s| s.index == index).count());
    let dir = Dir::new("no-load");
    // 3 neighbours of one size: the join after a load takes 2, the rule waits for 8.
    let st = Store::open(&dir.0, manual()).unwrap();
    for part in 0..3 {
        st.write(batch(part)).unwrap();
        st.commit().unwrap();
        std::thread::sleep(Duration::from_millis(600)); // the last commit comes more than a second after the open
    }
    assert_eq!((testing::bulk_counts(&st)[4], parts(&st), says_load(&dir)), (0, [3, 3], [false; 2]));
    std::thread::sleep(Duration::from_millis(2500));
    assert!(!testing::joining(&st));
    st.close().unwrap();
    let st = Store::open(&dir.0, manual()).unwrap();
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!((testing::joining(&st), parts(&st)), (false, [3, 3]), "merges after an open with no load before it");
    st.close().unwrap();
    // The same spans as a load.
    let dir = Dir::new("a-load");
    let st = open(&dir.0, manual(), groups_of(256 << 10));
    for part in 0..3 {
        st.write(batch(part)).unwrap();
        st.commit().unwrap();
    }
    assert!(testing::bulk_counts(&st)[4] >= 1);
    st.close().unwrap();
    assert_eq!(says_load(&dir), [true; 2], "the next open does not know of the load");
    let st = Store::open(&dir.0, manual()).unwrap();
    wait_for("the merges after the load", || parts(&st) == [1, 1]);
    wait_for("the end of them", || !testing::joining(&st));
    st.write(vec![span("later", "s", 1, "a b")]).unwrap();
    st.commit().unwrap();
    assert_eq!(says_load(&dir), [false; 2], "every later open would look for the groups of a load again");
    st.close().unwrap();
}

/// A load that commits by itself shortly before its end: little is left for the last commit, which ends the load. The
/// `close` after it still waits for no merge. But a store that goes on with small commits merges again.
#[test]
fn a_small_last_commit_of_a_load_starts_no_merge() {
    let dir = Dir::new("last");
    let limits = BulkLimits { start_bytes: 400 << 10, commit_text: 1900 << 10, ..groups_of(64 << 10) };
    let st = open(&dir.0, manual(), limits);
    for batch in spans(0, 500).chunks(10) {
        st.write(batch.to_vec()).unwrap(); // 2 MB: a commit near the end
    }
    st.commit().unwrap();
    let groups = segments(&st);
    st.close().unwrap();
    let ro = Store::open(&dir.0, Options { read_only: true, ..Default::default() }).unwrap();
    assert!(groups > 20 && segments(&ro) == groups, "{groups} segments before the close, {} after it", segments(&ro));
    drop(ro);
    let dir = Dir::new("goes-on");
    let st = open(&dir.0, manual(), limits);
    for batch in spans(0, 500).chunks(10) {
        st.write(batch.to_vec()).unwrap();
    }
    st.commit().unwrap();
    let (groups, mut k) = (segments(&st), 0);
    assert!(groups > 20, "{groups} segments");
    while segments(&st) >= groups {
        // From 200 segments on, the merges run also next to a load: that rule must not answer for this one.
        assert!(groups + k < 190, "{} segments after {k} small commits, {groups} before", segments(&st));
        st.write(spans(500 + k, 1)).unwrap();
        st.commit().unwrap(); // never calm for a second
        k += 1;
        std::thread::sleep(Duration::from_millis(100));
    }
    st.close().unwrap();
}

/// A load of any size keeps a bounded number of segments: from 200 on, merges run next to it.
#[test]
fn a_long_load_does_not_pile_up_segments() {
    let dir = Dir::new("long");
    let st = open(&dir.0, manual(), groups_of(16 << 10));
    for batch in spans(0, 4000).chunks(4) {
        st.write(batch.to_vec()).unwrap(); // 16 MB: about 1,000 groups
    }
    st.commit().unwrap();
    let (groups, left) = (testing::bulk_counts(&st)[0], segments(&st));
    assert!(groups >= 800 && left < 300, "{groups} groups, {left} segments");
    assert_eq!((st.span_count(), found(&st, "only3999")), (4000, 1));
    st.close().unwrap();
}

/// A script that opens a store, loads, commits and closes, again and again, never gives the merges after a load their
/// calm second. The load that finds many segments joins them first.
#[test]
fn a_load_script_that_runs_again_and_again_does_not_pile_up_segments() {
    let dir = Dir::new("again");
    let mut most = 0;
    for run in 0..20 {
        let st = open(&dir.0, manual(), groups_of(20_000));
        st.write(spans(run * 40, 40)).unwrap();
        st.commit().unwrap();
        assert_eq!(testing::bulk_counts(&st)[0], 8, "the groups of load {run}");
        st.close().unwrap();
        let st = Store::open(&dir.0, Options { read_only: true, ..Default::default() }).unwrap();
        assert_eq!(st.span_count(), (run as u64 + 1) * 40);
        most = most.max(segments(&st));
    }
    assert!(most <= 48, "{most} segments at most after 20 loads of 8 groups"); // 160 with no join
}

/// A store that takes small commits never makes a group: the path of before, with no thread of a load.
#[test]
fn small_commits_make_no_group() {
    let dir = Dir::new("small");
    let st = Store::open(&dir.0, Options { load_memory_bytes: Some(4 << 30), ..manual() }).unwrap();
    for k in 0..5 {
        st.write(spans(k * 1000, 1000)).unwrap(); // 4 MB each
        st.commit().unwrap();
    }
    assert_eq!(testing::bulk_counts(&st), [0; 6]);
    st.close().unwrap();
}

/// A real load with the limits of the product: 64 MB of text with no commit in between turns the groups on (on a
/// machine with 4 CPUs or more), and `Some(0)` never does.
#[test]
fn a_load_with_the_limits_of_the_product() {
    let cpus = std::thread::available_parallelism().unwrap().get();
    for (memory, on) in [(Some(2 << 30), cpus >= 4), (Some(0), false)] {
        let dir = Dir::new("product");
        let st = Store::open(&dir.0, Options { load_memory_bytes: memory, durability: Durability::None, ..manual() }).unwrap();
        let text = words(1, 60 << 10);
        for k in 0..110 {
            st.write((0..10).map(|i| span(&format!("t{k}"), &format!("s{i}"), k * 1000 + i, &text)).collect::<Vec<_>>()).unwrap();
        }
        st.commit().unwrap();
        let counts = testing::bulk_counts(&st);
        assert_eq!((st.span_count(), found(&st, "only1"), counts[4]), (1100, 1100, on as u64), "{counts:?}");
        st.close().unwrap();
    }
}
