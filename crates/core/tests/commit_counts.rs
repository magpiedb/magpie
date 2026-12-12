//! The counters that say why a commit is slow (ANU-89 step 4): the spans since the commit before, the merges, the disk
//! reads and the page faults. ONE test in this file: it reads `testing::COMMIT_TIMES`, which count for the whole
//! process, and a second test in the same process would add to them.

use magpiedb::*;
use std::sync::atomic::Ordering::Relaxed;

/// Lets a held merge go, also when the test fails: a held merge keeps its store open for ever.
struct Release;
impl Drop for Release {
    fn drop(&mut self) {
        testing::HOLD_MERGE_END.store(false, Relaxed);
        testing::HOLD_RELEASE.store(true, Relaxed);
    }
}

fn until(what: &str, is: impl Fn() -> bool) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while !is() {
        if std::time::Instant::now() > end {
            testing::HOLD_RELEASE.store(true, Relaxed); // the commit on the other thread ends, and the test can fail
            panic!("120 s, and not: {what}");
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Disk reads, major and minor page faults of this process so far, as the system counts them: the test asks the system
/// itself.
#[cfg(unix)]
fn of_the_process() -> [u64; 3] {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) }, 0);
    [u.ru_inblock, u.ru_majflt, u.ru_minflt].map(|n| n as u64)
}

/// On the 1 B load of F-NEW-1 the rows of `magpie-scale` had the time of each part of a commit, and not its work: the
/// slowest commits were the ones with the most spans, and that was found only from a second file. Whether they also
/// waited for the disk, or for merges, no file says.
#[cfg(unix)]
#[test]
fn a_commit_says_its_spans_its_merges_and_its_disk_reads() -> Result<()> {
    let d = std::env::temp_dir().join(format!("magpie-commit-counts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let at = |name: &str| testing::COMMIT_TIME_NAMES.iter().position(|n| *n == name).unwrap_or_else(|| panic!("no counter {name:?}"));
    let applied = at("spans applied (count)");
    let applied_last = at("spans applied since the commit before, at the last commit (count, not a sum)");
    let (merges, tmerges) = (at("span index merge rule: merges started (count)"), at("traces index merge rule: merges started (count)"));
    let running = at("span index: merges of committed segments running at the start of the last commit (count, not a sum)");
    let running_bytes = at("span index: bytes of the segments in those merges (count, not a sum)");
    let trunning = at("traces index: merges of committed segments running at the start of the last commit (count, not a sum)");
    let process = [
        at("process: disk reads during the commits, in 512-byte blocks on Linux (count)"),
        at("process: major page faults during the commits (count)"),
        at("process: minor page faults during the commits (count)"),
    ];
    let in_commits = [
        at("writer thread: disk reads during its commits, in 512-byte blocks, Linux only (count)"),
        at("writer thread: major page faults during its commits, Linux only (count)"),
        at("writer thread: minor page faults during its commits, Linux only (count)"),
    ];
    let in_apply = [
        at("writer thread: disk reads while it applied writes, in 512-byte blocks, Linux only (count)"),
        at("writer thread: major page faults while it applied writes, Linux only (count)"),
        at("writer thread: minor page faults while it applied writes, Linux only (count)"),
    ];

    let st = Store::open(&d, Options { indexing_threads: 1, commit_interval: None, durability: Durability::None, ..Default::default() })?;
    let batch = |c: usize, n: usize| -> Vec<Span> {
        (0..n).map(|i| {
            let mut s = Span::new(&format!("t{c}-{}", i / 6), &format!("s{c}-{i}"), "tool_call", 1_000_000 + (c * 1_000 + i) as i64);
            s.input = format!("words of span {i} of batch {c}");
            s
        }).collect()
    };
    // The spans: two writes of one commit are summed, the next commit starts at 0.
    let outside = of_the_process();
    let start = testing::commit_times();
    st.write(batch(0, 700))?;
    st.write(batch(1, 300))?;
    st.commit()?;
    let one = testing::commit_times();
    assert_eq!((one[applied] - start[applied], one[applied_last]), (1_000, 1_000), "the spans of the first commit");
    st.write(batch(2, 40))?;
    st.commit()?;
    let two = testing::commit_times();
    assert_eq!((two[applied] - start[applied], two[applied_last]), (1_040, 40), "the spans of the second commit");

    // The merges that run: one is held at its end (as in tests/second_writer.rs; no merge may run before, or the hook
    // holds that one and the next commit waits for ever), and the commit that starts next to it says so. That commit
    // waits for the held merge, so it runs on a thread, and the merge is let go as soon as the commit has written its
    // numbers (the spans are written last).
    assert_eq!((two[merges] - start[merges], two[running]), (0, 0), "no merge yet");
    let held = {
        testing::HOLD_WAITING.store(false, Relaxed);
        testing::HOLD_RELEASE.store(false, Relaxed);
        testing::HOLD_MERGE_END.store(true, Relaxed);
        let _release = Release;
        let began = testing::MERGES_STARTED.load(Relaxed);
        for c in 3..203 {
            st.write(batch(c, 40))?;
            st.commit()?;
            if testing::MERGES_STARTED.load(Relaxed) > began {
                break;
            }
        }
        until("a merge comes to its end", || testing::HOLD_WAITING.load(Relaxed));
        st.write(batch(203, 41))?;
        std::thread::scope(|s| {
            let commit = s.spawn(|| st.commit());
            until("the commit next to the merge starts", || testing::commit_times()[applied_last] == 41);
            testing::HOLD_RELEASE.store(true, Relaxed);
            commit.join().unwrap()
        })?;
        testing::commit_times()
    };
    assert_eq!(held[applied_last], 41);
    assert!(held[running] >= 1 && held[running_bytes] > 0, "a merge was held, and the commit saw {} merges with {} bytes", held[running], held[running_bytes]);
    // The rules count what they start; the traces index gets a segment per commit too, and its rule joined eight.
    assert!(held[merges] - start[merges] >= held[running] && held[tmerges] - start[tmerges] >= held[trunning].max(1),
        "{} and {} merges started, {} and {} ran", held[merges] - start[merges], held[tmerges] - start[tmerges], held[running], held[trunning]);

    // The disk and the memory: what the commits counted is a part of what the process did in the same time, and the
    // writer thread is a part of the process. How many disk reads there are depends on the machine (a test store fits in
    // the page cache). Minor faults there always are: a commit takes new memory.
    st.close()?;
    let after = testing::commit_times();
    let now = of_the_process();
    for i in 0..3 {
        let name = |at: usize| testing::COMMIT_TIME_NAMES[at];
        let (commits, all) = (after[process[i]] - start[process[i]], now[i] - outside[i]);
        assert!(commits <= all, "{}: {commits}, and the whole process had {all}", name(process[i]));
        for thread in [in_commits[i], in_apply[i]] {
            let n = after[thread] - start[thread];
            if cfg!(target_os = "linux") {
                assert!(n <= all, "{}: {n}, and the whole process had {all}", name(thread));
            } else {
                assert_eq!(n, 0, "{}: this system does not count for one thread", name(thread)); // the name says it
            }
        }
        assert!(after[in_commits[i]] <= after[process[i]], "{}: over the process", name(in_commits[i]));
    }
    assert!(after[process[2]] > start[process[2]], "no minor page fault in all commits");
    if cfg!(target_os = "linux") {
        assert!(after[in_commits[2]] > start[in_commits[2]] && after[in_apply[2]] > start[in_apply[2]], "no minor page fault on the writer thread");
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}
