//! A backup of a running store (ANU-114, backup.rs; docs/PLAN.md D425 to D431).
//!
//! What these tests prove, each through the public calls: a backup while another thread writes and commits holds
//! exactly one commit (a prefix of the writes, with every answer of the store for it); a merge that deletes the
//! files of the commit while they are copied does not change the copy; a crash at every step leaves the store as
//! it was and a copy that every open refuses, or a whole one; a full disk is an error that names it and leaves no
//! copy; a backup holds what the store holds (after a purge, not the purged bytes); and the refusals.

mod folder;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;

use magpiedb::{testing, Compression, Durability, Filter, GroupBy, Metric, Options, Result, Score, Span, Store, Text, TraceQuery, UNFINISHED_BACKUP};

/// A new empty folder for one test, with a name no other run has.
fn fresh(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("magpie-backup-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir(&d).unwrap();
    d
}

fn words(t: &str) -> Filter {
    Filter { text: Some(Text::words(t)), ..Default::default() }
}

/// Spans per batch.
const K: usize = 4;

/// The writer thread of the concurrent test writes at most this many batches.
const MAX_BATCHES: usize = 50_000;

/// Batch `i`: one trace `t<i>` of `K` spans, with the word `w<i>` in each input and 3 input tokens per span.
fn batch(i: usize) -> Vec<Span> {
    (0..K)
        .map(|j| {
            let mut s = Span::new(&format!("t{i:06}"), &format!("s{j}"), if j == 0 { "agent_run" } else { "tool_call" }, 1_700_000_000_000 + (i * 10 + j) as i64);
            s.parent_span_id = (j > 0).then(|| "s0".into());
            s.input = format!("batch w{i} span {j} of a made up run with some more words to index");
            s.output = format!("answer {i}.{j}");
            s.input_tokens = 3;
            s.ended_at = Some(s.started_at + 5);
            s.session_id = Some(format!("sess{}", i % 7));
            s
        })
        .collect()
}

fn traces(st: &Store) -> Result<Vec<String>> {
    let mut ids: Vec<String> = st.find_traces(&TraceQuery { limit: 100_000, ..Default::default() })?.traces.into_iter().map(|t| t.trace_id).collect();
    ids.sort();
    Ok(ids)
}

/// What a store answers for these traces: the spans, the summary and the scores of each, as text.
fn answers(st: &Store, ids: &[String]) -> Result<String> {
    let all = st.find_traces(&TraceQuery { limit: 100_000, ..Default::default() })?.traces;
    let mut out = String::new();
    for id in ids {
        let summary = all.iter().find(|t| &t.trace_id == id).map(|t| serde_json::to_string(t).unwrap());
        let spans = serde_json::to_string(&st.get_trace(id)?).unwrap();
        let scores = serde_json::to_string(&st.get_scores(id)?).unwrap();
        out.push_str(&format!("{id}\n{summary:?}\n{spans}\n{scores}\n"));
    }
    Ok(out)
}

/// The sums of the whole store.
fn sums(st: &Store) -> Result<String> {
    Ok(format!("{:?}", st.aggregate(&Filter::default(), GroupBy::All, &[Metric::InputTokens, Metric::DurationMs])?))
}

/// The copy holds exactly the first `k` batches, and answers for them as the live store does.
fn holds_a_prefix(copy: &Path, live: &Store, written: usize) -> Result<usize> {
    let c = Store::open(copy, Options { read_only: true, ..Default::default() })?;
    let ids = traces(&c)?;
    let k = ids.len();
    let want: Vec<String> = (0..k).map(|i| format!("t{i:06}")).collect();
    assert_eq!(ids, want, "the copy is not a prefix of the writes");
    assert!(k <= written, "the copy has {k} batches, {written} were written");
    assert_eq!((c.span_count(), c.trace_count()), ((k * K) as u64, k as u64));
    assert_eq!(answers(&c, &ids)?, answers(live, &ids)?, "the copy answers otherwise than the store");
    let rows = c.aggregate(&Filter::default(), GroupBy::All, &[Metric::InputTokens, Metric::DurationMs])?;
    let n = (k * K) as u64;
    assert!(rows.len() == 1 && rows[0].count == n && rows[0].sums == [3 * n, 5 * n], "{rows:?}");
    if k > 0 {
        assert_eq!(c.count(&words(&format!("w{}", k - 1)))?, K as u64);
    }
    assert_eq!(c.count(&words(&format!("w{k}")))?, 0);
    Ok(k)
}

/// A backup while another thread writes and commits: each copy is one commit (the first `k` batches, every answer
/// as the store gives it), `Store::backup` holds every write accepted before the call, and both kinds of backup
/// (the store's, and the folder's from another thread) take turns with the writes and their merges.
#[test]
fn a_backup_while_another_thread_writes_holds_one_commit() -> Result<()> {
    let root = fresh("concurrent");
    let live = root.join("live");
    let st = Arc::new(Store::open(&live, Options { durability: Durability::Os, commit_interval: Some(std::time::Duration::from_millis(3)), ..Default::default() })?);
    let (written, stop) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
    let writer = {
        let (st, written, stop) = (st.clone(), written.clone(), stop.clone());
        std::thread::spawn(move || -> Result<()> {
            let mut i = 0;
            // A pause after each write keeps the store small (a few thousand batches) while the backups run.
            while (!stop.load(Relaxed) || i < 50) && i < MAX_BATCHES {
                st.write(batch(i))?;
                i += 1;
                written.store(i, Relaxed);
                std::thread::sleep(std::time::Duration::from_micros(300));
            }
            Ok(())
        })
    };
    let wait_for = |n: usize| {
        while written.load(Relaxed) < n {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    let mut seen = vec![];
    for round in 0..4 {
        wait_for(40 * (round + 1));
        // The store's backup: it commits first.
        let before = written.load(Relaxed);
        let to = root.join(format!("store-{round}"));
        let r = st.backup(&to)?;
        let k = holds_a_prefix(&to, &st, written.load(Relaxed))?;
        assert!(k >= before, "round {round}: {before} writes were accepted before the backup, the copy has {k}");
        assert_eq!((r.spans, r.traces), ((k * K) as u64, k as u64), "{r:?}");
        // The folder's backup, from another thread, while the writes go on.
        let to = root.join(format!("folder-{round}"));
        let (from, into) = (live.clone(), to.clone());
        let r2 = std::thread::spawn(move || magpiedb::backup(&from, &into)).join().unwrap()?;
        let k2 = holds_a_prefix(&to, &st, written.load(Relaxed))?;
        assert_eq!(r2.traces, k2 as u64, "{r2:?}");
        assert!(r2.wal_seq >= r.wal_seq, "{r2:?} {r:?}");
        seen.push((k, k2));
    }
    stop.store(true, Relaxed);
    writer.join().unwrap()?;
    assert!(st.segments()?.len() > 1, "the store had one segment: no merge could race");
    // The writes went on during the backups: no copy held them all.
    let total = written.load(Relaxed);
    assert!(total < MAX_BATCHES, "the writer stopped at its limit before the backups ended");
    assert!(seen.iter().all(|&(a, b)| a < total && b < total), "{seen:?} of {total}");
    drop(st);
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// The names of the files that a copy's `meta.json` files name (relative to the store folder).
fn named_files(copy: &Path) -> Vec<PathBuf> {
    let point = magpiedb::CommitPoint {
        wal_seq: 0,
        spans_meta: std::fs::read(magpiedb::testing::live(&copy).join("meta.json")).unwrap(),
        traces_meta: std::fs::read(magpiedb::testing::live(&copy).join("traces/meta.json")).unwrap(),
    };
    point.files().unwrap()
}

/// A merge (here: the purge after a delete) that deletes the files of the commit while the backup copies them does
/// not change the copy: the backup copies from the files it opened. The copy still has the trace that was deleted
/// and purged after the backup took its commit; the store does not.
#[test]
fn a_merge_that_deletes_the_files_during_the_copy_does_not_change_the_copy() -> Result<()> {
    let root = fresh("merge");
    let live = root.join("live");
    let st = Store::open(&live, Options { durability: Durability::Os, commit_interval: None, ..Default::default() })?;
    for i in 0..6 {
        let mut b = batch(i);
        b.iter_mut().for_each(|s| s.user_id = Some(format!("user{i}")));
        st.write(b)?;
        st.write_scores(vec![Score::new(&format!("t{i:06}"), "quality", i as f64, 1_700_000_000_000 + i as i64)])?;
        st.commit()?;
    }
    let all = traces(&st)?;
    let before = answers(&st, &all)?;
    let hold = Arc::new(testing::Hold::default());
    let to = root.join("copy");
    let backup = {
        let (from, to, hold) = (live.clone(), to.clone(), hold.clone());
        std::thread::spawn(move || {
            testing::BACKUP_HOLD.with_borrow_mut(|h| *h = Some((1, hold)));
            magpiedb::backup(&from, &to)
        })
    };
    while !hold.waiting.load(Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    // The backup has its commit and has copied one file. Now the store deletes trace 2 and writes its segments again.
    let r = st.delete_user("user2")?;
    assert_eq!(r.traces_deleted, 1, "{r:?}");
    let p = st.purge_deleted()?;
    assert!(p.segments_rewritten >= 1 && p.segments_with_deleted == 0, "{p:?}");
    hold.release.store(true, Relaxed);
    let report = backup.join().unwrap()?;
    // The race happened: files of the copied commit are gone from the store folder.
    let gone: Vec<PathBuf> = named_files(&to).into_iter().filter(|f| !magpiedb::testing::live(&live).join(f).exists()).collect();
    assert!(!gone.is_empty(), "no file of the copied commit was deleted: the test proves nothing");
    let c = Store::open(&to, Options { read_only: true, ..Default::default() })?;
    assert_eq!(traces(&c)?, all);
    assert_eq!(answers(&c, &all)?, before, "the copy is not the commit it took");
    assert_eq!((report.traces, report.spans), (6, 6 * K as u64));
    assert!(traces(&st)?.len() == 5 && st.get_trace("t000002")?.is_empty());
    drop((c, st));
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// A store of a few commits, closed. With scores, sessions and a delete.
fn small_store(dir: &Path, compression: Compression) -> Result<()> {
    let st = Store::open(dir, Options { durability: Durability::Os, commit_interval: None, compression, ..Default::default() })?;
    for i in 0..5 {
        st.write(batch(i))?;
        st.write_scores(vec![Score::new(&format!("t{i:06}"), "quality", 0.5, 1_700_000_000_000)])?;
        st.commit()?;
    }
    st.delete_trace("t000001")?;
    st.close()
}

/// The child half of `a_crash_at_any_step_of_a_backup`. Does nothing unless that test started it.
#[test]
fn a_crash_at_any_step_of_a_backup_child() -> Result<()> {
    let Ok(job) = std::env::var("MAGPIE_BACKUP_CHILD") else { return Ok(()) };
    let [from, to, at]: [&str; 3] = job.split('|').collect::<Vec<_>>().try_into().unwrap();
    testing::BACKUP_ABORT_AT.store(at.parse().unwrap(), Relaxed);
    magpiedb::backup(from, to)?;
    unreachable!("the backup did not stop the process at step {at}");
}

/// A crash (the process ends, nothing is cleaned up) after each step of a backup: the store is not changed by one
/// byte, and the copy is refused by every open (or not there, or an empty folder) until its last step, and whole
/// after it. A second backup into the folder of a crashed one is refused and names it.
#[test]
fn a_crash_at_any_step_of_a_backup() -> Result<()> {
    let root = fresh("crash");
    let live = root.join("live");
    small_store(&live, Compression::Zstd(3))?;
    let files = folder::files(&live);
    let reference = Store::open(&live, Options { read_only: true, ..Default::default() })?;
    let ids = traces(&reference)?;
    let want = (answers(&reference, &ids)?, sums(&reference)?);
    drop(reference);
    // The steps of a whole backup, by name.
    let to = root.join("steps");
    testing::BACKUP_STEPS.with_borrow_mut(|s| *s = Some(vec![]));
    magpiedb::backup(&live, &to)?;
    let steps = testing::BACKUP_STEPS.with_borrow_mut(|s| s.take().unwrap());
    std::fs::remove_dir_all(&to).unwrap();
    let unmark = steps.iter().position(|s| s == "unmark").unwrap() + 1;
    assert!(steps.iter().filter(|s| *s == "file").count() >= 10 && steps.len() > unmark, "{steps:?}");
    for (k, name) in (1..=steps.len()).zip(&steps) {
        let to = root.join(format!("at-{k}"));
        let out = std::process::Command::new(std::env::current_exe()?)
            .args(["a_crash_at_any_step_of_a_backup_child", "--exact", "--test-threads=1", "--nocapture"])
            .env("MAGPIE_BACKUP_CHILD", format!("{}|{}|{k}", live.display(), to.display()))
            .output()?;
        assert!(!out.status.success(), "step {k} ({name}): the child did not stop: {}", String::from_utf8_lossy(&out.stderr));
        assert!(folder::files(&live) == files, "step {k} ({name}): the store folder changed");
        if k < unmark {
            if k == 1 {
                assert!(!to.exists(), "step {k} ({name}): a folder before the claim");
                continue;
            }
            if k == 2 {
                // The folder is made, the mark not yet: an empty folder, which is no store.
                assert_eq!(std::fs::read_dir(&to)?.count(), 0, "step {k} ({name})");
                let e = Store::open(&to, Options { read_only: true, ..Default::default() }).err().expect("an empty folder opened");
                assert!(e.to_string().contains("no store"), "step {k} ({name}): {e}");
                continue;
            }
            assert!(to.join(UNFINISHED_BACKUP).exists(), "step {k} ({name}): no mark");
            for read_only in [true, false] {
                let e = Store::open(&to, Options { read_only, ..Default::default() }).err().unwrap_or_else(|| panic!("step {k} ({name}): an unfinished copy opened (read_only {read_only})"));
                assert!(e.to_string().contains("a backup into this folder did not finish"), "step {k} ({name}): {e}");
            }
            let e = magpiedb::backup(&live, &to).unwrap_err();
            assert!(e.to_string().contains("holds a backup that did not finish"), "step {k} ({name}): {e}");
        } else {
            let c = Store::open(&to, Options { read_only: true, ..Default::default() })?;
            assert_eq!((answers(&c, &traces(&c)?)?, sums(&c)?), want, "step {k} ({name})");
        }
    }
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// The child half of `a_backup_after_a_killed_writer_does_not_miss_accepted_writes`: a writer that commits batch 0,
/// takes batch 1 into its write log, and ends with no commit. Does nothing unless that test started it.
#[test]
fn a_killed_writer_child() -> Result<()> {
    let Ok(dir) = std::env::var("MAGPIE_BACKUP_KILLED_WRITER") else { return Ok(()) };
    let st = Store::open(&dir, Options { durability: Durability::Os, commit_interval: None, ..Default::default() })?;
    st.write(batch(0))?;
    st.commit()?;
    st.write(batch(1))?;
    std::process::abort();
}

/// A writer that was killed (a crash, `kill -9`) with accepted writes that only its write log holds: a backup with
/// no writer running would copy the last commit and miss them, though nothing will ever commit them but the next
/// writer. So it is refused, names the way out, makes no folder and changes no byte of the store. After a writer
/// open (it applies the log and commits) the backup holds every accepted write. With a writer running, the records
/// after its last commit are its own: the backup is then that commit, as documented.
#[test]
fn a_backup_after_a_killed_writer_does_not_miss_accepted_writes() -> Result<()> {
    let root = fresh("killed");
    let live = root.join("live");
    let out = std::process::Command::new(std::env::current_exe()?)
        .args(["a_killed_writer_child", "--exact", "--test-threads=1", "--nocapture"])
        .env("MAGPIE_BACKUP_KILLED_WRITER", &live)
        .output()?;
    assert!(!out.status.success(), "the child did not stop: {}", String::from_utf8_lossy(&out.stderr));
    let files = folder::files(&live);
    let e = magpiedb::backup(&live, root.join("copy")).unwrap_err().to_string();
    assert!(e.contains("1 accepted write is only in the write log") && e.contains("start the server"), "{e}");
    assert!(!root.join("copy").exists(), "a folder of a refused backup");
    assert!(folder::files(&live) == files, "the store folder changed");
    Store::open(&live, Options::default())?.close()?;
    let r = magpiedb::backup(&live, root.join("copy"))?;
    assert_eq!((r.spans, r.traces), (2 * K as u64, 2));
    let st = Store::open(&live, Options { durability: Durability::Os, commit_interval: None, ..Default::default() })?;
    st.write(batch(2))?;
    let r = magpiedb::backup(&live, root.join("copy2"))?;
    assert_eq!((r.spans, r.traces), (2 * K as u64, 2), "the backup next to a running writer is its last commit");
    st.close()?;
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// Lets a writer thread that a test holds go on when the test ends, also by a failed assert (its store waits for it).
struct LetGo(Arc<testing::Hold>);

impl Drop for LetGo {
    fn drop(&mut self) {
        self.0.release.store(true, Relaxed);
    }
}

/// A store whose writer thread stands between the two commits of its third commit: the traces index holds batches 0
/// to 2, the span index 0 and 1. The store, the thread that asked for that commit, and the hold.
fn between_two_commits(live: &Path) -> Result<(Arc<Store>, std::thread::JoinHandle<Result<u64>>, LetGo)> {
    let hold = Arc::new(testing::Hold::default());
    let st = Arc::new(Store::open(live, Options { durability: Durability::Os, commit_interval: None, ..Default::default() })?);
    let held = LetGo(hold.clone());
    for i in 0..2 {
        st.write(batch(i))?;
        st.commit()?;
    }
    st.write(batch(2))?;
    testing::hold_between_commits(&st, hold.clone());
    let commit = {
        let st = st.clone();
        std::thread::spawn(move || st.commit())
    };
    while !hold.waiting.load(Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    Ok((st, commit, held))
}

/// Between its two commits a writer has only the second commit itself to do (D549): the segment of the span index for
/// it, the texts of every span since the last commit, is on the disk before the traces index commits. Before, the
/// span index wrote it between the two: a busy server was apart for seconds of every commit. The same for the segments
/// that the groups of a bulk load make (bulk.rs).
#[test]
fn the_span_segments_of_a_commit_are_written_before_its_first_half() -> Result<()> {
    segments_before_the_first_half("order", None)?;
    let groups = testing::BulkLimits {
        workers: 2,
        text_bytes: 4 << 10,
        held_bytes: usize::MAX,
        heap_bytes: 64 << 20,
        start_bytes: 0,
        commit_text: usize::MAX,
        commit_facts: usize::MAX,
        pieces_bytes: 0,
        commit_log: usize::MAX,
        max_wait_ms: 60_000,
        slow_ms: 50,
        fail_group: 0,
    };
    segments_before_the_first_half("order-groups", Some(groups))
}

fn segments_before_the_first_half(name: &str, groups: Option<testing::BulkLimits>) -> Result<()> {
    let root = fresh(name);
    testing::BULK.set(groups);
    let live = root.join("live");
    let (st, commit, held) = between_two_commits(&live)?;
    testing::BULK.set(None);
    assert_eq!(testing::bulk_counts(&st)[0] > 0, groups.is_some(), "the groups of a bulk load");
    let named: BTreeSet<PathBuf> = named_files(&live).into_iter().collect();
    let words = || -> Vec<PathBuf> {
        let files = std::fs::read_dir(testing::live(&live)).unwrap().flatten().map(|e| PathBuf::from(e.file_name()));
        files.filter(|f| f.extension().is_some_and(|x| x == "term") && !named.contains(f)).collect()
    };
    let new = words();
    // Tantivy makes the files of a segment at its first document and writes its word list at its end: an empty file
    // is a segment that is still in memory.
    let written = new.iter().filter(|f| std::fs::metadata(testing::live(&live).join(f)).is_ok_and(|m| m.len() > 0)).count();
    assert!(written > 0, "the segment of the span index for the second commit is not written yet: {new:?}");
    drop(held);
    commit.join().unwrap()?;
    let later: Vec<PathBuf> = words().into_iter().filter(|f| !new.contains(f)).collect();
    assert!(later.is_empty(), "a segment was made between the two commits: {later:?}");
    assert_eq!((st.span_count(), st.trace_count()), (3 * K as u64, 3));
    drop(st);
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// The two indexes of a commit end their segments side by side (D610): each waits here until the other one is there
/// too. One after the other, a load of `real-wildchat` took 6% more time (F157).
#[test]
fn the_two_indexes_of_a_commit_end_their_segments_side_by_side() -> Result<()> {
    let root = fresh("side");
    let st = Arc::new(Store::open(root.join("live"), Options { durability: Durability::Os, commit_interval: None, ..Default::default() })?);
    st.write(batch(0))?;
    testing::meet_in_commit(&st, Arc::new(std::sync::Barrier::new(2)));
    let (tell, told) = std::sync::mpsc::channel();
    {
        let st = st.clone();
        std::thread::spawn(move || tell.send(st.commit().map(|_| st.trace_count())));
    }
    let traces = told.recv_timeout(std::time::Duration::from_secs(60)).expect("the two indexes never met: one waits for the other")?;
    assert_eq!(traces, 1);
    drop(st);
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// ANU-136. A writer that stands between its two commits for longer than the old wait of a backup (`READ_WAIT_MS`,
/// 10 s in the product, 200 ms here): the backup waits for it, says why it waits, and then holds that commit. Before,
/// it ended with "no whole commit to copy in 10s": a busy server had no backup.
#[test]
fn a_backup_waits_for_a_writer_between_its_two_commits() -> Result<()> {
    let root = fresh("between");
    let live = root.join("live");
    testing::READ_WAIT_MS.store(200, Relaxed);
    let (st, commit, held) = between_two_commits(&live)?;
    let (tell, told) = std::sync::mpsc::channel();
    let backup = {
        let (from, to) = (live.clone(), root.join("copy"));
        std::thread::spawn(move || {
            // The limit of the product; the first line after 300 ms, the next ones every 300 ms.
            testing::BACKUP_WAIT.set([600_000, 300, 300]);
            magpiedb::backup_keeping(&from, &to, None, &mut |line| tell.send(line.to_string()).unwrap())
        })
    };
    // Longer than the old wait, and until it has said two times that it waits.
    for _ in 0..2 {
        let line = told.recv_timeout(std::time::Duration::from_secs(60)).expect("the backup ended, or said nothing");
        assert!(line.contains("live") && line.contains("between the two commits") && line.contains("10 min"), "{line}");
    }
    assert!(!backup.is_finished() && !root.join("copy").exists());
    held.0.release.store(true, Relaxed);
    let r = backup.join().unwrap()?;
    commit.join().unwrap()?;
    assert_eq!((r.spans, r.traces), (3 * K as u64, 3), "the copy is the commit that was in work");
    assert_eq!(holds_a_prefix(&root.join("copy"), &st, 3)?, 3);
    drop((held, st));
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// The wait for a live writer has an end: a writer that never makes its second commit does not hold the backup for
/// ever. Nothing is made, and the writer goes on.
#[test]
fn the_wait_of_a_backup_for_a_live_writer_has_an_end() -> Result<()> {
    let root = fresh("end");
    let live = root.join("live");
    let (st, commit, held) = between_two_commits(&live)?;
    testing::BACKUP_WAIT.set([1_500, 2_000, 30_000]);
    let e = magpiedb::backup(&live, root.join("copy")).unwrap_err().to_string();
    assert!(e.contains("no whole commit to copy in 1.5s") && e.contains("the writer of the store runs") && e.contains("Nothing was copied"), "{e}");
    assert!(!root.join("copy").exists());
    held.0.release.store(true, Relaxed);
    commit.join().unwrap()?;
    assert_eq!(magpiedb::backup(&live, root.join("copy"))?.traces, 3);
    drop((held, st));
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// A copy of a folder between its two commits, with no writer on it: what a writer that was killed there leaves.
fn stopped_between(live: &Path, to: &Path) -> Result<()> {
    let (st, commit, held) = between_two_commits(live)?;
    folder::copy_dir(live, to);
    drop(held);
    commit.join().unwrap()?;
    drop(st);
    Ok(())
}

/// No writer runs and the two indexes are apart (a writer was killed between its two commits): nothing will bring
/// them together but the next writer, so the backup does not wait. It says so, and after one open for writing it
/// works and holds every accepted write.
#[test]
fn a_backup_of_a_store_that_a_dead_writer_left_apart_is_refused_at_once() -> Result<()> {
    let root = fresh("dead");
    let dead = root.join("dead");
    stopped_between(&root.join("live"), &dead)?;
    let files = folder::files(&dead);
    let t0 = std::time::Instant::now();
    let e = magpiedb::backup(&dead, root.join("copy")).unwrap_err().to_string();
    assert!(e.contains("no writer runs") && e.contains("Open the store for writing once") && e.contains("Nothing was copied"), "{e}");
    assert!(t0.elapsed() < std::time::Duration::from_secs(5), "it took {:?}", t0.elapsed());
    assert!(!root.join("copy").exists() && folder::files(&dead) == files, "the store folder changed");
    Store::open(&dead, Options::default())?.close()?;
    assert_eq!(magpiedb::backup(&dead, root.join("copy"))?.traces, 3);
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// A file that the last commit names is gone and no writer runs: a damaged store, not a merge. Refused at once, and
/// the error names the file.
#[test]
fn a_backup_of_a_store_with_a_missing_file_names_it() -> Result<()> {
    let root = fresh("missing");
    let live = root.join("live");
    small_store(&live, Compression::Zstd(3))?;
    let gone = named_files(&live).into_iter().find(|f| f.extension().is_some_and(|x| x == "store")).unwrap();
    std::fs::remove_file(testing::live(&live).join(&gone))?;
    let t0 = std::time::Instant::now();
    let e = magpiedb::backup(&live, root.join("copy")).unwrap_err().to_string();
    assert!(e.contains(&gone.display().to_string()) && e.contains("no writer runs") && e.contains("damaged"), "{e}");
    assert!(t0.elapsed() < std::time::Duration::from_secs(5), "it took {:?}", t0.elapsed());
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// A read-only open at its start has no commit to show: it waits for a live writer as the backup does, longer than
/// the old 10 s (200 ms here). A reader that is open keeps its commit: its `refresh` still fails after that time.
#[test]
fn a_read_only_open_waits_for_a_writer_between_its_two_commits() -> Result<()> {
    let root = fresh("open");
    let live = root.join("live");
    testing::READ_WAIT_MS.store(200, Relaxed);
    let ro = || Options { read_only: true, ..Default::default() };
    let hold = Arc::new(testing::Hold::default());
    let st = Arc::new(Store::open(&live, Options { durability: Durability::Os, commit_interval: None, ..Default::default() })?);
    let held = LetGo(hold.clone());
    st.write(batch(0))?;
    st.commit()?;
    let reader = Store::open(&live, ro())?;
    st.write(batch(1))?;
    testing::hold_between_commits(&st, hold.clone());
    let commit = {
        let st = st.clone();
        std::thread::spawn(move || st.commit())
    };
    while !hold.waiting.load(Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let e = reader.refresh().unwrap_err().to_string();
    assert!(e.contains("different commits"), "{e}");
    assert_eq!(reader.trace_count(), 1, "an open reader keeps its commit");
    let open = {
        let live = live.clone();
        std::thread::spawn(move || Store::open(&live, Options { read_only: true, ..Default::default() }).map(|s| s.trace_count()))
    };
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert!(!open.is_finished(), "the open did not wait: {:?}", open.join().unwrap());
    // It has an end too.
    testing::OPEN_WAIT_MS.set(800);
    let e = Store::open(&live, ro()).err().expect("an open of a store between its two commits").to_string();
    assert!(e.contains("the writer of the store runs"), "{e}");
    held.0.release.store(true, Relaxed);
    commit.join().unwrap()?;
    assert_eq!(open.join().unwrap()?, 2);
    // No writer runs: after the old wait, with the way out.
    let dead = root.join("dead");
    stopped_between(&root.join("live2"), &dead)?;
    let e = Store::open(&dead, ro()).err().expect("an open of a store that a dead writer left apart").to_string();
    assert!(e.contains("no writer runs") && e.contains("Open the store for writing once"), "{e}");
    drop((held, reader, st));
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// The look of a backup at the writer lock (does a writer run?) holds that lock for a moment when none does. A writer
/// that opens in that moment is not refused as a second writer: it sees that the lock is held for a look only, and
/// takes it right after. A second writer is still refused.
#[test]
fn a_look_at_the_writer_lock_never_stops_a_writer() -> Result<()> {
    let root = fresh("look");
    let live = root.join("live");
    std::fs::create_dir(&live)?;
    let stop = Arc::new(AtomicBool::new(false));
    let looks: Vec<_> = (0..3)
        .map(|_| {
            let (live, stop) = (live.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut seen = [0u32; 2];
                while !stop.load(Relaxed) {
                    seen[usize::from(testing::writer_runs(&live).unwrap())] += 1;
                }
                seen
            })
        })
        .collect();
    let mut refused = 0;
    for _ in 0..2_000 {
        match magpiedb::internals::writer_lock(&live) {
            Ok(_lock) => assert!(magpiedb::internals::writer_lock(&live).is_err(), "two writers"),
            Err(_) => refused += 1,
        }
    }
    stop.store(true, Relaxed);
    let seen: Vec<_> = looks.into_iter().map(|t| t.join().unwrap()).collect();
    // Of the three together: which of them has a CPU while the lock is held is the choice of the machine (on GitHub one of
    // the three once made 34,388 looks and met no writer, while the other two met 1,296).
    assert!((0..2).all(|i| seen.iter().any(|s| s[i] > 0)), "the looks saw no writer, or only writers: {seen:?}");
    assert_eq!(refused, 0, "a look stopped {refused} of 2,000 writers ({seen:?})");
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// Every file under `root`, with its bytes (a file that is gone at the read is passed over).
fn all_files(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = vec![];
    let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(magpiedb::testing::live(&d)).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                todo.push(e.path());
            } else if let Ok(b) = std::fs::read(e.path()) {
                out.push((e.path(), b));
            }
        }
    }
    out
}

/// The kinds (file endings) of the files under `root` that hold the middle of `needle` as raw bytes.
fn holding(root: &Path, needle: &str) -> BTreeSet<String> {
    let n = &needle.as_bytes()[3..needle.len() - 3];
    all_files(root).into_iter().filter(|(_, b)| b.windows(n.len()).any(|w| w == n)).map(|(p, _)| p.extension().map_or("?".into(), |e| e.to_string_lossy().to_string())).collect()
}

/// 40 letters with no four letters twice: LZ4 keeps such a word as it is, so a raw search finds it.
fn secret() -> String {
    let mut x = 0x2545_f491_4f6c_dd1du64;
    let mut used = BTreeSet::new();
    let mut w: Vec<u8> = vec![];
    while w.len() < 40 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        w.push(b"qxzjvwk"[(x % 7) as usize]);
        if w.len() >= 4 && !used.insert(w[w.len() - 4..].to_vec()) {
            w.pop();
        }
    }
    String::from_utf8(w).unwrap()
}

/// A backup holds what the store holds at its commit: after a delete and before the purge, the deleted text is
/// still in the files of the store and of the copy (no query gives it); after the purge, in neither.
#[test]
fn a_backup_holds_no_bytes_that_a_purge_removed() -> Result<()> {
    let root = fresh("purge");
    let live = root.join("live");
    let st = Store::open(&live, Options { durability: Durability::Os, commit_interval: None, compression: Compression::Lz4, ..Default::default() })?;
    let text = secret();
    for i in 0..3 {
        st.write(batch(i))?;
        st.commit()?;
    }
    let mut gone = batch(9);
    gone.iter_mut().for_each(|s| {
        s.user_id = Some("leaving".into());
        s.input = format!("before {text} after");
    });
    st.write(gone)?;
    st.write(batch(10))?;
    st.commit()?;
    assert!(holding(&live, &text).contains("store"), "the raw search does not see the text in the store: the test proves nothing");
    st.delete_user("leaving")?;
    let before_purge = root.join("before-purge");
    st.backup(&before_purge)?;
    assert!(holding(&before_purge, &text).contains("store"), "the copy before the purge lost bytes that the store holds");
    let p = st.purge_deleted()?;
    assert_eq!(p.segments_with_deleted, 0, "{p:?}");
    assert_eq!(holding(&live, &text), BTreeSet::new());
    let after_purge = root.join("after-purge");
    let r = st.backup(&after_purge)?;
    assert_eq!(holding(&after_purge, &text), BTreeSet::new(), "the copy holds text that the purge removed");
    assert_eq!((r.traces, r.spans), (4, 4 * K as u64));
    for copy in [&before_purge, &after_purge] {
        let c = Store::open(copy, Options { read_only: true, ..Default::default() })?;
        assert_eq!((c.count(&words(&text))?, c.trace_count()), (0, 4));
    }
    drop(st);
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// The copy is a store of its own: it opens for writing, takes writes after the commit it holds, and keeps them
/// over a close. Its lists of managed files let its own merges delete the files they replace.
#[test]
fn a_copy_opens_for_writing_and_takes_writes() -> Result<()> {
    let root = fresh("reopen");
    let live = root.join("live");
    small_store(&live, Compression::Zstd(3))?;
    let to = root.join("copy");
    let r = magpiedb::backup(&live, &to)?;
    assert!(!to.join("wal").exists() && !to.join(UNFINISHED_BACKUP).exists());
    let c = Store::open(&to, Options { durability: Durability::Os, commit_interval: None, ..Default::default() })?;
    assert_eq!(c.trace_count(), r.traces);
    for i in 20..40 {
        c.write(batch(i))?;
        c.commit()?;
    }
    let p = c.purge_deleted()?; // writes the segment with the deleted trace again: its old files must go
    assert_eq!(p.segments_with_deleted, 0, "{p:?}");
    // While the copy is open: Tantivy deletes only the files that its list names (`.managed.json`). (A writer open
    // deletes stray segment files too, `remove_unfinished`: a look after a reopen would not see a missing list.)
    let segment = |p: &Path| p.file_name().unwrap().to_string_lossy().split('.').next().is_some_and(|s| s.len() == 32);
    let stray = || -> Vec<PathBuf> {
        let named: BTreeSet<PathBuf> = named_files(&to).into_iter().collect();
        all_files(&to).into_iter().map(|(p, _)| p.strip_prefix(&to).unwrap().to_path_buf()).filter(|p| segment(p) && !named.contains(p)).collect()
    };
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !stray().is_empty() && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(stray(), Vec::<PathBuf>::new(), "segment files that no commit names stay in the open copy");
    c.close()?;
    let c = Store::open(&to, Options { durability: Durability::Os, commit_interval: None, ..Default::default() })?;
    assert_eq!(c.trace_count(), r.traces + 20);
    let named: BTreeSet<PathBuf> = named_files(&to).into_iter().collect();
    let on_disk: BTreeSet<PathBuf> = all_files(&to).into_iter().map(|(p, _)| p.strip_prefix(&to).unwrap().to_path_buf()).filter(|p| segment(p)).collect();
    assert_eq!(on_disk, named, "segment files that no commit names stay in the copy");
    drop(c);
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

/// What a backup refuses, before it writes anything: a target that is not empty, a target inside the store, a
/// folder that is no store. An empty store (no span) is backed up.
#[test]
fn what_a_backup_refuses() -> Result<()> {
    let root = fresh("refuse");
    let live = root.join("live");
    small_store(&live, Compression::Zstd(3))?;
    let full = root.join("full");
    std::fs::create_dir(&full)?;
    std::fs::write(full.join("notes.txt"), "mine")?;
    let e = magpiedb::backup(&live, &full).unwrap_err().to_string();
    assert!(e.contains("is not empty"), "{e}");
    assert_eq!(std::fs::read_dir(magpiedb::testing::live(&full))?.count(), 1);
    let e = magpiedb::backup(&live, live.join("copy")).unwrap_err().to_string();
    assert!(e.contains("inside the store folder") && !live.join("copy").exists(), "{e}");
    let e = magpiedb::backup(&live, &live).unwrap_err().to_string();
    assert!(e.contains("inside the store folder"), "{e}");
    let e = magpiedb::backup(&full, root.join("x")).unwrap_err().to_string();
    assert!(e.contains("no store.json") && !root.join("x").exists(), "{e}");
    let e = magpiedb::backup(root.join("nothing"), root.join("y")).unwrap_err().to_string();
    assert!(e.contains("no store at") && !root.join("y").exists(), "{e}");
    // An empty folder with a hidden file is taken; the hidden file stays.
    let empty = root.join("empty");
    std::fs::create_dir(&empty)?;
    std::fs::write(empty.join(".DS_Store"), "x")?;
    let r = magpiedb::backup(&live, &empty)?;
    assert_eq!((r.traces, std::fs::read(empty.join(".DS_Store"))?), (4, b"x".to_vec()));
    // A store with no span.
    let none = root.join("none");
    Store::open(&none, Options::default())?.close()?;
    let r = magpiedb::backup(&none, root.join("none-copy"))?;
    assert_eq!((r.spans, r.traces), (0, 0));
    std::fs::remove_dir_all(&root).unwrap();
    Ok(())
}

#[cfg(target_os = "macos")]
#[path = "shared/disk_image.rs"]
mod disk_image;

#[cfg(target_os = "macos")]
mod disk {
    //! A backup onto a volume that is full: an APFS disk image (as `tests/disk_space.rs`).
    use super::disk_image::Disk;
    use super::*;
    use std::io::Write as _;

    impl Disk {
        fn new(tag: &str, mb: u32) -> Disk {
            Disk::at(fresh(tag), mb)
        }

        /// Fills the volume until a write fails: not one block is left.
        fn fill(&self) {
            let mut f = std::fs::File::create(self.mnt.join("filler")).unwrap();
            let block: Vec<u8> = (0..1 << 20).map(|i: u32| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
            for size in [1 << 20, 4096, 512] {
                while f.write_all(&block[..size]).is_ok() {}
            }
            let _ = f.sync_all();
        }
    }

    /// A store of about `mb` MB of segment files: spans with long texts of made-up words that do not repeat.
    fn store_of(dir: &Path, segments: usize, mb: usize) -> Result<()> {
        let st = Store::open(dir, Options { durability: Durability::Os, commit_interval: None, ..Default::default() })?;
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        for seg in 0..segments {
            let spans: Vec<Span> = (0..(mb << 20) / segments / 8192)
                .map(|i| {
                    let mut s = Span::new(&format!("g{seg}-{i}"), "r", "agent_run", 1_700_000_000_000 + (seg * 100_000 + i) as i64);
                    let mut text = String::with_capacity(8192);
                    while text.len() < 8192 {
                        x ^= x << 13;
                        x ^= x >> 7;
                        x ^= x << 17;
                        text.push_str(&format!("{x:x} "));
                    }
                    s.input = text;
                    s
                })
                .collect();
            st.write(spans)?;
            st.commit()?;
        }
        st.close()
    }

    fn bytes(dir: &Path) -> u64 {
        all_files(dir).iter().map(|(_, b)| b.len() as u64).sum()
    }

    /// A volume with less room than the store: refused before anything is made, with `DISK_FULL`.
    #[test]
    fn a_backup_onto_a_volume_with_too_little_room_is_refused_before_it_starts() -> Result<()> {
        let root = fresh("small-volume");
        let live = root.join("live");
        store_of(&live, 2, 48)?;
        assert!(bytes(&live) > 40 << 20, "the store has {} bytes", bytes(&live));
        let files = folder::files(&live);
        let disk = Disk::new("small-volume-disk", 40);
        let to = disk.mnt.join("copy");
        let e = magpiedb::backup(&live, &to).unwrap_err();
        assert!(e.disk_full() && e.to_string().contains("DISK_FULL: the backup needs"), "{e}");
        assert!(!to.exists(), "a folder was made");
        assert!(folder::files(&live) == files, "the store changed");
        drop(disk);
        std::fs::remove_dir_all(&root).unwrap();
        Ok(())
    }

    /// The volume fills while the backup copies (another program takes the room): the backup fails with
    /// `DISK_FULL`, deletes its copy, and the store is not changed.
    #[test]
    fn a_volume_that_fills_during_the_backup_ends_it_and_its_copy_goes() -> Result<()> {
        let root = fresh("fills");
        let live = root.join("live");
        store_of(&live, 3, 9)?;
        let files = folder::files(&live);
        let disk = Disk::new("fills-disk", 64);
        let to = disk.mnt.join("copy");
        let hold = Arc::new(testing::Hold::default());
        let backup = {
            let (from, to, hold) = (live.clone(), to.clone(), hold.clone());
            std::thread::spawn(move || {
                testing::BACKUP_HOLD.with_borrow_mut(|h| *h = Some((1, hold)));
                magpiedb::backup(&from, &to)
            })
        };
        while !hold.waiting.load(Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(to.join(UNFINISHED_BACKUP).exists());
        disk.fill();
        hold.release.store(true, Relaxed);
        let e = backup.join().unwrap().unwrap_err();
        assert!(e.disk_full() && e.to_string().contains("DISK_FULL: the volume of"), "{e}");
        assert!(!to.exists(), "the half copy stayed");
        assert!(folder::files(&live) == files, "the store changed");
        let st = Store::open(&live, Options { read_only: true, ..Default::default() })?;
        assert!(st.span_count() > 0);
        drop((st, disk));
        std::fs::remove_dir_all(&root).unwrap();
        Ok(())
    }
}
