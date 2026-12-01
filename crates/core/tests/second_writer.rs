//! Two writers on one store folder. One of them is refused, and the one that is refused must not have changed a
//! file of the store on its way: not the write log, not `meta.json`. And the one that opens must read the state of
//! the store when nobody else can change it any more.
//! One test in its own file: its switches are for the whole process.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::thread::JoinHandle;

use magpiedb::*;

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (p, q) = (e.path(), to.join(e.file_name()));
        if p.is_dir() {
            copy_dir(&p, &q);
        } else {
            let _ = std::fs::copy(&p, &q); // a temporary file of Tantivy can be gone: it is not part of the store
        }
    }
}

fn opts() -> Options {
    Options { commit_interval: None, durability: Durability::Os, ..Default::default() }
}

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-second-writer-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(d.with_extension("crashed"));
    d
}

fn one(trace: &str) -> Vec<Span> {
    vec![Span::new(trace, "s", "k", 1)]
}

/// A second writer that opens `d` on a thread of its own and stops at `place` (see `testing::hold`). Returns when
/// it waits there, or when its open ended before it got there (it was refused first).
fn second_writer(d: &Path, place: u8) -> JoinHandle<Result<Store>> {
    testing::HOLD_WAITING.store(false, Relaxed);
    testing::HOLD_RELEASE.store(false, Relaxed);
    let d = d.to_path_buf();
    let t = std::thread::spawn(move || {
        testing::HOLD_AT.set(place);
        Store::open(&d, opts())
    });
    while !testing::HOLD_WAITING.load(Relaxed) && !t.is_finished() {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    t
}

fn release(t: JoinHandle<Result<Store>>) -> Result<Store> {
    testing::HOLD_RELEASE.store(true, Relaxed);
    t.join().unwrap()
}

/// The store stops with no word (a copy of its files as they are), a new process opens the copy: every trace of
/// `traces` has its span.
fn after_a_crash(what: &str, d: &Path, traces: &[&str]) -> Result<()> {
    let crashed = d.with_extension("crashed");
    let _ = std::fs::remove_dir_all(&crashed);
    copy_dir(d, &crashed);
    let st = Store::open(&crashed, opts()).map_err(|e| Error::InvalidQuery(format!("{what}: the store does not open after a crash: {e}")))?;
    for t in traces {
        assert_eq!(st.get_trace(t)?.len(), 1, "{what}: the accepted write {t} is gone");
    }
    st.close()?;
    std::fs::remove_dir_all(&crashed)?;
    Ok(())
}

/// `TWO_WRITERS_ONLY=<case>` runs one case (to see each one fail alone on code that has the bug).
fn only(case: &str) -> bool {
    std::env::var("TWO_WRITERS_ONLY").map_or(true, |v| v == case)
}

#[test]
fn two_writers_on_one_folder() -> Result<()> {
    // 1. The second writer has read the commit numbers. The live store commits and accepts one more write. The
    // second writer once opened the write log with its old number, saw a gap, and deleted the live store's log file.
    if only("gap") {
        let d = dir("gap");
        let live = Store::open(&d, opts())?;
        live.write(one("t1"))?;
        live.commit()?;
        let second = second_writer(&d, 1);
        live.write(one("t2"))?;
        live.commit()?;
        live.write(one("t3"))?;
        assert!(release(second).is_err(), "gap: a second writer opened a live store");
        after_a_crash("gap", &d, &["t1", "t2", "t3"])?;
        live.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    // 2. The same, but the second writer is in the open of the write log, just before it makes the new log file,
    // and that file is the EMPTY current file of the live store. The live store then accepts a write into it.
    if only("truncate") {
        let d = dir("truncate");
        let live = Store::open(&d, opts())?;
        live.write(one("t1"))?;
        live.commit()?;
        let second = second_writer(&d, 3);
        live.write(one("t2"))?;
        assert!(release(second).is_err(), "truncate: a second writer opened a live store");
        after_a_crash("truncate", &d, &["t1", "t2"])?;
        live.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    // 3. The second writer has read the commit numbers; then the first store commits once more and CLOSES. The
    // second writer now gets the store, but with an old number: its first write got a record number that the last
    // commit already had, and a replay after a crash left it out.
    if only("stale") {
        let d = dir("stale");
        let first = Store::open(&d, opts())?;
        first.write(one("t1"))?;
        first.commit()?;
        let second = second_writer(&d, 1);
        first.write(one("t2"))?;
        first.commit()?;
        first.close()?;
        match release(second) {
            // refused while the first store was open: then nothing of it may be left that stops a new open
            Err(_) => {
                let st = Store::open(&d, opts())?;
                st.write(one("t3"))?;
                after_a_crash("stale, after a refusal", &d, &["t1", "t2", "t3"])?;
                st.close()?;
            }
            Ok(st) => {
                st.write(one("t3"))?;
                after_a_crash("stale", &d, &["t1", "t2", "t3"])?;
                st.close()?;
            }
        }
        std::fs::remove_dir_all(&d)?;
    }
    // 4. A new folder. One writer is about to write the first `meta.json` of the span index (an empty index). The
    // other creates the store, writes and commits. The first once went on and put its empty `meta.json` over the
    // one of the commit, and was refused only after that.
    if only("create") {
        let d = dir("create");
        let slow = second_writer(&d, 2);
        match Store::open(&d, opts()) {
            Ok(live) => {
                live.write(one("t1"))?;
                live.commit()?;
                live.write(one("t2"))?;
                assert!(release(slow).is_err(), "create: two writers have one new store");
                after_a_crash("create", &d, &["t1", "t2"])?;
                live.close()?;
            }
            // the slow one was first and holds the folder: it gets the store, whole
            Err(_) => {
                let st = release(slow)?;
                st.write(one("t1"))?;
                st.commit()?;
                st.write(one("t2"))?;
                after_a_crash("create, the first one has it", &d, &["t1", "t2"])?;
                st.close()?;
            }
        }
        std::fs::remove_dir_all(&d)?;
    }
    // 5. A merge runs (it is about to save `meta.json`) when the writer thread panics. The store then closed with no
    // wait for that merge: the folder was free, a new store opened it, committed and closed, and after that the
    // old merge put its `meta.json` over the new one. The next open found files missing.
    if only("panic") {
        static ARM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let d = dir("panic");
        let live = Store::open(&d, opts())?;
        testing::HOLD_WAITING.store(false, Relaxed);
        testing::HOLD_RELEASE.store(false, Relaxed);
        // The hook runs on the thread that saved a `meta.json` (one thread for each of the two indexes) and arms
        // that thread: its next save of a `meta.json` that is not a commit's waits (`testing::COMMITTING`). That is
        // the end of a merge.
        live.on_commit(|_| {
            if ARM.load(Relaxed) {
                testing::HOLD_AT.set(2);
            }
        })?;
        // Small commits, until the merge rule joins some of them and that merge comes to its end.
        let mut traces = Vec::new();
        ARM.store(true, Relaxed);
        for i in 0..200 {
            let t = format!("p{i}");
            live.write((0..20).map(|j| Span::new(&t, format!("s{j}"), "k", i * 100 + j)).collect::<Vec<_>>())?;
            live.commit()?;
            traces.push(t);
            std::thread::sleep(std::time::Duration::from_millis(50));
            if testing::HOLD_WAITING.load(Relaxed) {
                break;
            }
        }
        ARM.store(false, Relaxed);
        assert!(testing::HOLD_WAITING.load(Relaxed), "panic: no merge came to its save of meta.json in 200 commits: the case needs one");
        // The writer thread panics at this write; then the store is closed on a thread of its own.
        testing::PANIC_WRITER_NOW.store(true, Relaxed);
        let _ = live.write(one("lost-with-the-panic"));
        let closing = std::thread::spawn(move || live.close());
        let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !closing.is_finished() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        testing::PANIC_WRITER_NOW.store(false, Relaxed);
        if closing.is_finished() {
            // The close did not wait for the merge. What a new store then does must still be there after the old
            // merge has ended.
            let _ = closing.join().unwrap();
            let next = Store::open(&d, opts())?;
            next.write(one("after"))?;
            next.commit()?;
            next.close()?;
            testing::HOLD_RELEASE.store(true, Relaxed);
            for _ in 0..40 {
                std::thread::sleep(std::time::Duration::from_millis(50));
                let st = Store::open(&d, opts()).map_err(|e| Error::InvalidQuery(format!("panic: the store closed while a merge of it still ran, and the merge then changed the folder of the next store: {e}")))?;
                assert_eq!(st.get_trace("after")?.len(), 1, "panic: the commit of the next store is gone");
                st.close()?;
            }
        } else {
            // The close waits for the merge, and nobody else gets the folder until then.
            assert!(internals::writer_lock(&d).is_err(), "panic: the folder is free while a merge of the old store runs");
            testing::HOLD_RELEASE.store(true, Relaxed);
            assert!(closing.join().unwrap().is_err(), "panic: the close of a store whose writer panicked said ok");
            let next = Store::open(&d, opts())?;
            for t in &traces {
                assert_eq!(next.get_trace(t)?.len(), 20, "panic: the committed trace {t}");
            }
            next.write(one("after"))?;
            after_a_crash("panic", &d, &["after"])?;
            next.close()?;
        }
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}
