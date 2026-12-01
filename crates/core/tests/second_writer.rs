//! A second writer on a live store is refused, and it must not touch the store's write log on its way out.
//! One test in its own file: its switch makes every `Store::open` of the process wait.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

use magpiedb::*;

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (p, q) = (e.path(), to.join(e.file_name()));
        if p.is_dir() {
            copy_dir(&p, &q);
        } else if std::fs::copy(&p, &q).is_err() {
            // a temporary file of Tantivy that went away: not part of the store
        }
    }
}

/// The live store accepts a write, commits, and accepts one more write while a second writer is in its `open`
/// (it has read the commit numbers and has not yet been refused). Before the fix, the second writer opened the
/// write log with its old commit number BEFORE it asked for the writer lock: it saw a gap in the record numbers,
/// took the live store's log file for something that the last commit covers, and deleted it. The last accepted
/// write was then gone after a crash of the live store.
#[test]
fn a_refused_second_writer_leaves_the_log_of_the_live_store() -> Result<()> {
    let dir: PathBuf = std::env::temp_dir().join(format!("magpie-second-writer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let opts = Options { commit_interval: None, durability: Durability::Os, ..Default::default() };
    let live = Store::open(&dir, opts.clone())?;
    live.write(vec![Span::new("t1", "s", "k", 1)])?;
    live.commit()?;

    testing::HOLD_OPEN.store(true, Relaxed);
    let second = std::thread::spawn({
        let (dir, opts) = (dir.clone(), opts.clone());
        move || Store::open(&dir, opts).map(|_| ())
    });
    while !testing::WAITING_IN_OPEN.load(Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    // The live store goes on: one more commit, then a write that is accepted and in no commit.
    live.write(vec![Span::new("t2", "s", "k", 2)])?;
    live.commit()?;
    live.write(vec![Span::new("t3", "s", "k", 3)])?;
    testing::HOLD_OPEN.store(false, Relaxed);
    assert!(second.join().unwrap().is_err(), "a second writer opened a live store");

    // The live store stops with no word (a copy of its files as they are), and a new process opens the copy.
    let crashed = dir.with_extension("crashed");
    let _ = std::fs::remove_dir_all(&crashed);
    copy_dir(&dir, &crashed);
    let after = Store::open(&crashed, opts)?;
    for trace in ["t1", "t2", "t3"] {
        assert_eq!(after.get_trace(trace)?.len(), 1, "{trace}: an accepted write is gone after the second writer was refused");
    }
    after.close()?;
    live.close()?;
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&crashed);
    Ok(())
}
