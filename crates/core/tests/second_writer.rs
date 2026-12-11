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

/// Lets a merge that a case holds go on when the case ends, also by a failed assert: a store that is dropped waits
/// for its merges, so without this a failed case would hang and not fail. Make it AFTER the store (it must be
/// dropped before the store).
struct LetGo(Option<PathBuf>);

impl Drop for LetGo {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(d) = &self.0 {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o755));
        }
        testing::HOLD_RELEASE.store(true, Relaxed);
    }
}

/// A line that the test runner does not hide (it hides what `println!` and `eprintln!` print when a test passes).
fn say(line: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "{line}");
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
        let d = dir("panic");
        let (live, traces) = with_a_merge_at_its_end(&d, opts())?;
        let _let_go = LetGo(None);
        testing::PANIC_WRITER_NOW.store(true, Relaxed);
        let _ = live.write(one("lost-with-the-panic"));
        assert!(live.commit().is_err(), "panic: the writer thread did not panic");
        testing::PANIC_WRITER_NOW.store(false, Relaxed);
        after_the_old_store("panic", &d, live, &traces)?; // either way is right here: the wait, or the fence
        std::fs::remove_dir_all(&d)?;
    }
    // 6. The same, but the store fails with an error of the disk: the folder cannot be written, and the indexing
    // thread of the span index fails when its memory is full and it wants to write a segment (before any commit).
    // Tantivy's wait for the merges then returns that error BEFORE it has waited (`wait_merging_threads` joins the
    // indexing threads first), so the close does not wait for the merge. What keeps the old merge from the folder
    // then is the fence of the store.
    #[cfg(unix)]
    if only("disk-error") {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("disk-error");
        // the smallest memory Tantivy takes for an indexing thread: 15 MB
        let (live, traces) = with_a_merge_at_its_end(&d, Options { writer_heap_bytes: 15_000_000, indexing_threads: 1, ..opts() })?;
        // The folder that the store writes its segments into: the store folder, or its generation.
        let ro = testing::live(&d);
        let _let_go = LetGo(Some(ro.clone()));
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555))?;
        if std::fs::write(ro.join("probe"), b"").is_ok() {
            // root: the folder can still be written, so this case cannot make the disk error. Only this case is
            // left out, and the line below is not hidden.
            std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755))?;
            let _ = std::fs::remove_file(ro.join("probe"));
            testing::HOLD_RELEASE.store(true, Relaxed);
            live.close()?;
            say("two_writers_on_one_folder: the case disk-error was NOT RUN: this user can write a read-only folder (root). The fence is not tested in this run.");
        } else {
            // Text with many different words, until the indexing thread has more than it may hold, wants to write
            // a segment, cannot, and ends with an error: the store then refuses a write. NO commit here: a commit
            // would join the failed thread itself, and the wait of the close would then wait for the merge as always.
            let mut failed = false;
            for i in 0..400u64 {
                let mut big = Span::new("too-much-for-the-memory", format!("s{i}"), "k", 1_000_000 + i as i64);
                big.input = (0..150_000u64).map(|w| format!("w{} ", i * 1_000_000 + w)).collect();
                if live.write(vec![big]).is_err() {
                    failed = true;
                    break;
                }
            }
            std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755))?;
            assert!(failed, "disk-error: 400 writes of 1 MB went into a folder that cannot be written and none was refused");
            // This case must come to the fence: the close does not wait for the merge here.
            assert!(after_the_old_store("disk-error", &d, live, &traces)?, "disk-error: the close waited for the merge, so the case did not test the fence");
        }
        drop(_let_go);
        std::fs::remove_dir_all(&d)?;
    }
    // 7. A folder where a download from a bucket did not finish (the S3 writer leaves a file there until the folder
    // is whole) is not a store: no open. A plain writer once opened one and committed; the download, run again as
    // it may be for such a folder, then put the store of the bucket over that commit.
    if only("unfinished-download") {
        let d = dir("unfinished-download");
        std::fs::create_dir_all(&d)?;
        std::fs::write(d.join(internals::UNFINISHED_DOWNLOAD), b"")?;
        for read_only in [false, true] {
            let e = Store::open(&d, Options { read_only, ..opts() }).err().map(|e| e.to_string()).unwrap_or_default();
            assert!(e.contains("did not finish"), "unfinished-download: an open (read_only {read_only}) of a folder with a download that did not finish: {e:?}");
        }
        // The same for a folder that is whole but for the mark (both `meta.json` are there, the mark is not yet
        // taken away), through every way to open it: `open_on` gets folders, not a path.
        let whole = dir("unfinished-download-whole");
        let st = Store::open(&whole, opts())?;
        st.write(one("t1"))?;
        st.close()?;
        std::fs::write(whole.join(internals::UNFINISHED_DOWNLOAD), b"")?;
        // `open_on` looks for the mark in the span folder it gets (in a run in the generation layout: another one).
        std::fs::write(magpiedb::testing::live(&whole).join(internals::UNFINISHED_DOWNLOAD), b"")?;
        let folder = |p: &Path| tantivy::directory::MmapDirectory::open(p).unwrap();
        let on = Store::open_on(folder(&magpiedb::testing::live(&whole)), folder(&magpiedb::testing::live(&whole).join("traces"))).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(on.contains("did not finish"), "unfinished-download: open_on took a folder with a download that did not finish: {on:?}");
        for read_only in [false, true] {
            assert!(Store::open(&whole, Options { read_only, ..opts() }).is_err(), "unfinished-download: a whole folder with the mark opened (read_only {read_only})");
        }
        std::fs::remove_file(whole.join(internals::UNFINISHED_DOWNLOAD))?;
        let _ = std::fs::remove_file(magpiedb::testing::live(&whole).join(internals::UNFINISHED_DOWNLOAD));
        let st = Store::open_on(folder(&magpiedb::testing::live(&whole)), folder(&magpiedb::testing::live(&whole).join("traces")))?;
        assert_eq!(st.get_trace("t1")?.len(), 1);
        st.close()?;
        std::fs::remove_dir_all(&whole)?;
        let left: Vec<String> = std::fs::read_dir(magpiedb::testing::live(&d))?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.ends_with(".lock")).collect();
        assert_eq!(left, [internals::UNFINISHED_DOWNLOAD], "unfinished-download: the refused opens made files");
        std::fs::remove_file(d.join(internals::UNFINISHED_DOWNLOAD))?;
        Store::open(&d, opts())?.close()?; // with the file gone it is a folder like any other
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// A store with some small commits and one merge that has come to its end and waits there, before its save of
/// `meta.json` (`testing::HOLD_MERGE_END`). No clock: the count of the merges that the merge rule started says when
/// to stop committing, so the next save of a `meta.json` that is not a commit's is the end of that merge.
fn with_a_merge_at_its_end(d: &Path, opts: Options) -> Result<(Store, Vec<String>)> {
    let live = Store::open(d, opts)?;
    testing::HOLD_WAITING.store(false, Relaxed);
    testing::HOLD_RELEASE.store(false, Relaxed);
    testing::HOLD_MERGE_END.store(true, Relaxed);
    let before = testing::MERGES_STARTED.load(Relaxed);
    let mut traces = Vec::new();
    for i in 0..200 {
        let t = format!("p{i}");
        live.write((0..20).map(|j| Span::new(&t, format!("s{j}"), "k", i * 100 + j)).collect::<Vec<_>>())?;
        live.commit()?;
        traces.push(t);
        if testing::MERGES_STARTED.load(Relaxed) > before {
            break;
        }
    }
    assert!(testing::MERGES_STARTED.load(Relaxed) > before, "no merge started in 200 commits: the case needs one");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while !testing::HOLD_WAITING.load(Relaxed) {
        assert!(std::time::Instant::now() < end, "a merge started and did not come to its save of meta.json in 120 s");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    Ok((live, traces))
}

/// `live` has failed, and one merge of it waits at its end. The store is closed. Then, whatever the close did:
/// - if the folder gets free while the old merge still waits, a new store opens it, commits and closes; then the
///   old merge goes on. It must not change the folder: the next opens find the committed traces of the old store
///   and the commit of the new one;
/// - if the close waits for the merge (the folder stays taken), the merge is let go, and the store then opens with
///   its committed traces.
/// Returns true when the folder got free while the old merge waited (the first way).
fn after_the_old_store(what: &str, d: &Path, live: Store, traces: &[String]) -> Result<bool> {
    let closing = std::thread::spawn(move || live.close());
    // The folder is free only when the old store is gone. 10 s for that; a close that waits for the held merge
    // keeps it taken for as long as this test holds the merge.
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let next = loop {
        match Store::open(d, opts()) {
            Ok(st) => break Some(st),
            Err(_) if std::time::Instant::now() < end => std::thread::sleep(std::time::Duration::from_millis(20)),
            Err(_) => break None,
        }
    };
    let got_the_folder = next.is_some();
    if let Some(next) = next {
        next.write(one("after"))?;
        next.commit()?;
        next.close()?;
        // Now the old merge goes on, next to a store that has committed since. It must be refused at the fence.
        let refused = testing::FENCED.load(Relaxed);
        testing::HOLD_RELEASE.store(true, Relaxed);
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while testing::FENCED.load(Relaxed) == refused && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(testing::FENCED.load(Relaxed) > refused, "{what}: the folder was free while a merge of the old store still ran, and that merge was not refused at its save of meta.json");
    } else {
        testing::HOLD_RELEASE.store(true, Relaxed);
    }
    assert!(closing.join().unwrap().is_err(), "{what}: the close of a failed store said ok");
    for round in 0..3 {
        let st = Store::open(d, opts()).map_err(|e| Error::InvalidQuery(format!("{what}: the store does not open after its old merge went on (round {round}): {e}")))?;
        for t in traces {
            assert_eq!(st.get_trace(t)?.len(), 20, "{what}: the committed trace {t}");
        }
        if got_the_folder {
            assert_eq!(st.get_trace("after")?.len(), 1, "{what}: the commit of the store that came after");
        }
        st.close()?;
    }
    eprintln!("{what}: {}", if got_the_folder { "the folder got free while the old merge waited; the merge was refused at the fence" } else { "the close waited for the merge" });
    Ok(got_the_folder)
}
