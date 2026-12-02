//! The references of pending spans (ANU-72 build step 3, change 3a-1; docs/DESIGN-PIECES.md 3.8, 7, 13).
//!
//! A store that has or makes pieces knows, for each span that is accepted and not committed, where its JSON is in
//! the write log (or, with `Durability::None`, in the spool), and can read that one span back. Nothing uses the
//! read-back yet but these tests and the check of `testing::READ_BACK` (the rebuild of change 3a-2 will).
//!
//! Here: the read-back itself; the mark `wal/DAMAGED` for bytes that the running writer finds changed; a read call
//! that fails; an append that fails; a commit while a later batch is in the queue; a crash between the two commits;
//! the spool. The switches of these tests are for one thread or one store (`testing::HOLD`, `FAIL_READS`,
//! `FAIL_APPEND`), so the tests run side by side.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;

use magpiedb::*;

/// A child process has, from its start to its `exec`, a copy of every file that this process has open: also of the
/// lock file of a store that another test has open. The lock of the operating system stays held while that copy
/// lives. A test that drops its store and opens it again in that moment is refused ("another writer has this
/// store open"). Seen: 3 runs of this file in 80 failed that way, each in another test, and 0 in 120 without the
/// two tests that start a child (`crates/core/docs/agent-storage.md`: what the writer lock does not cover).
/// So: a test that starts a child process does it while no other test of this file runs (`alone`), and every
/// other test holds `together` from its first line to its end.
static CHILDREN: std::sync::RwLock<()> = std::sync::RwLock::new(());

fn together() -> std::sync::RwLockReadGuard<'static, ()> {
    CHILDREN.read().unwrap_or_else(|e| e.into_inner())
}

/// Runs the test `child` of this file in a process of its own, with `var` set to `d`. It must stop itself.
fn child(name: &str, var: &str, d: &Path) -> Result<()> {
    let _alone = CHILDREN.write().unwrap_or_else(|e| e.into_inner());
    let out = std::process::Command::new(std::env::current_exe()?).args([name, "--exact", "--test-threads=1", "--nocapture"]).env(var, d).output()?;
    assert!(!out.status.success(), "the child did not stop: {}", String::from_utf8_lossy(&out.stderr));
    Ok(())
}

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-references-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn opts(durability: Durability) -> Options {
    Options { commit_interval: None, durability, ..Default::default() }
}

/// A text that the cutter cuts (made-up words: `crates/core/docs/agent-pieces.md`), with `mark` as a word in it.
fn long(mark: &str) -> String {
    (0..90).map(|i| if i == 40 { format!("{mark} ") } else { format!("w{i}{mark} ") }).collect()
}

fn sp(trace: &str, id: &str, at: i64, mark: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.output, s.ended_at) = (long(mark), format!("short answer {mark}"), Some(at + 1));
    s
}

/// A store that makes pieces: the one kind of store that keeps references. (`check`: also `testing::READ_BACK`,
/// which reads every pending span back before each commit and compares it with the span that was applied.)
fn open(d: &Path, o: Options, check: bool) -> Result<Store> {
    testing::READ_BACK.set(check);
    testing::DIRTY.set(0);
    Store::open(d, Options { pieces: true, ..o })
}

/// The same store with the test hook of change 3a-2 on (`testing::DIRTY`: every span marks its hour dirty) and no
/// check of `READ_BACK`: its commits rebuild every hour that was written to, and the rebuild is what reads the
/// pending spans back by their references. The tests that the design gives "a forced rebuild" run a second time
/// with it (`for rebuild in [false, true]`); before change 3a-2 only `testing::read_back` and the check stood in.
fn open_rebuilding(d: &Path, o: Options) -> Result<Store> {
    testing::READ_BACK.set(false);
    testing::DIRTY.set(1);
    let st = Store::open(d, Options { pieces: true, ..o });
    testing::DIRTY.set(0);
    st
}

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

/// The files of one folder of a store: (name, bytes).
fn files(d: &Path, sub: &str) -> Vec<(String, Vec<u8>)> {
    let mut v: Vec<(String, Vec<u8>)> = match std::fs::read_dir(d.join(sub)) {
        Ok(list) => list.flatten().filter(|e| e.path().is_file()).map(|e| (e.file_name().to_string_lossy().to_string(), std::fs::read(e.path()).unwrap())).collect(),
        Err(_) => Vec::new(),
    };
    v.sort();
    v
}

/// The bytes of records in a folder.
fn record_bytes(d: &Path, sub: &str) -> usize {
    files(d, sub).iter().filter(|f| f.0.ends_with(".log")).map(|f| f.1.len()).sum()
}

fn ids(spans: &[Span]) -> Vec<(&str, &str)> {
    spans.iter().map(|s| (s.trace_id.as_str(), s.span_id.as_str())).collect()
}

fn err<T>(r: Result<T>) -> String {
    match r {
        Ok(_) => "(no error)".into(),
        Err(e) => e.to_string(),
    }
}

/// Lets a thread that a test holds go on when the test ends, also by a failed assert: a writer thread that waits
/// keeps its store from closing, and the test would hang and not fail. Make it AFTER the store.
struct LetGo(Arc<testing::Hold>);

impl Drop for LetGo {
    fn drop(&mut self) {
        self.0.release.store(true, Relaxed);
    }
}

fn wait_for(hold: &testing::Hold) {
    let start = std::time::Instant::now();
    while !hold.waiting.load(Relaxed) {
        assert!(start.elapsed().as_secs() < 60, "the thread did not come to the place where the test holds it");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Only a store that has or makes pieces keeps references and, with no log, a spool. Every other store runs as it
/// always did: no reference, no file in a spool, and the same bytes in its write log.
#[test]
fn only_a_store_with_pieces_keeps_references() -> Result<()> {
    let _together = together();
    let log_of = |tag: &str, cut: bool| -> Result<Vec<Vec<u8>>> {
        let d = dir(tag);
        testing::READ_BACK.set(false);
        let st = Store::open(&d, Options { pieces: cut, ..opts(Durability::Os) })?;
        st.write(vec![sp("t", "a", 1, "one"), sp("t", "b", 2, "two")])?;
        st.upsert(vec![sp("u", "a", 3, "three")])?;
        let back = testing::read_back(&st).map(|v| v.len());
        assert_eq!(back.as_ref().ok().copied(), cut.then_some(3), "cut {cut}: {}", err(back));
        let log: Vec<Vec<u8>> = files(&d, "wal").into_iter().map(|f| f.1).filter(|b| !b.is_empty()).collect();
        st.commit()?; // a store with no references is not failed by the question
        assert_eq!(st.span_count(), 3);
        drop(st);
        std::fs::remove_dir_all(&d)?;
        Ok(log)
    };
    let (plain, with) = (log_of("gate-plain", false)?, log_of("gate-cut", true)?);
    assert!(plain.len() == 1 && plain == with, "a store that keeps references writes other bytes into its write log");

    // No log: a spool only for the store that makes pieces.
    for cut in [false, true] {
        let d = dir(&format!("gate-none-{cut}"));
        let st = Store::open(&d, Options { pieces: cut, ..opts(Durability::None) })?;
        st.write(vec![sp("t", "a", 1, "one")])?;
        assert_eq!((record_bytes(&d, "spool") > 0, record_bytes(&d, "wal")), (cut, 0), "cut {cut}");
        assert_eq!(testing::read_back(&st).is_ok(), cut);
        drop(st);
        std::fs::remove_dir_all(&d)?;
    }

    // A store that HAS pieces keeps references also when it makes none any more (`Options::pieces` is off at this open).
    let d = dir("gate-has");
    let st = open(&d, opts(Durability::Os), false)?;
    st.write(vec![sp("t", "a", 1, "one")])?;
    st.close()?;
    let st = Store::open(&d, Options { pieces: false, ..opts(Durability::Os) })?;
    st.write(vec![sp("t", "b", 2, "two")])?;
    assert_eq!(ids(&testing::read_back(&st)?), [("t", "b")]);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// For each durability: the pending spans, read back by their references, are the spans that were written and not
/// replaced or deleted since the last commit, in the order of the queue, and after the commit the store gives the
/// same spans. With the check of `testing::READ_BACK` on, so each commit compares them once more with the spans
/// that `apply` got. Then one batch larger than `max_queued_bytes`.
#[test]
fn pending_spans_are_read_back() -> Result<()> {
    let _together = together();
    for (durability, name) in [(Durability::Os, "os"), (Durability::Disk, "disk"), (Durability::None, "none")] {
        let d = dir(&format!("pending-{name}"));
        let prices = serde_json::from_str(r#"{"perMillionTokens": {"gpt-4o": {"input": 2.5, "output": 10}}}"#).unwrap();
        let st = open(&d, Options { prices: Some(prices), ..opts(durability) }, true)?;
        let priced = |mut s: Span| {
            (s.model, s.input_tokens, s.output_tokens) = (Some("gpt-4o".into()), 1_234_567, 89);
            s
        };
        st.write(vec![sp("t", "a", 1, "one"), priced(sp("t", "b", 2, "two")), sp("u", "a", 3, "three")])?;
        st.commit()?;
        assert!(testing::read_back(&st)?.is_empty(), "{name}: a reference stayed after its commit");
        // One commit: a write, an upsert of it, a second copy of an id, a trace that is deleted and written again.
        st.write(vec![sp("t", "c", 4, "four"), sp("v", "a", 5, "five")])?;
        st.upsert(vec![priced(sp("t", "c", 4, "four again")), sp("t", "a", 1, "one again")])?;
        st.write(vec![sp("u", "b", 6, "six"), sp("u", "b", 6, "six twin")])?;
        st.delete_trace("v")?;
        st.write(vec![sp("v", "z", 7, "seven")])?;
        let back = testing::read_back(&st)?;
        assert_eq!(ids(&back), [("t", "c"), ("t", "a"), ("u", "b"), ("u", "b"), ("v", "z")], "{name}");
        // A write after a read-back goes to the end of the file, and the next read-back gives it too. (A read
        // through the handle that appends would move the place of the next record.)
        st.write(vec![sp("w", "s", 8, "eight")])?;
        let mut back = testing::read_back(&st)?;
        assert_eq!(back.pop().map(|s| (s.trace_id, s.span_id)), Some(("w".to_string(), "s".to_string())), "{name}");
        assert!(back[0].input.contains("four again") && back[1].input.contains("one again"), "{name}: the version that an upsert replaced was read back");
        assert_eq!((back[0].cost, back[0].cost_computed), (Some(3.0873075), true), "{name}: the cost as it was settled before the log record");
        st.commit()?;
        for want in &back {
            let got = st.get_trace(&want.trace_id)?.into_iter().filter(|s| s.span_id == want.span_id && s.input == want.input).collect::<Vec<_>>();
            assert_eq!(got, vec![want.clone()], "{name}: the span of the index after the commit is not the span read back before it");
        }
        let n = testing::read_back_counts(&st);
        let place = [(Durability::Os, 0), (Durability::Disk, 1), (Durability::None, 2)].iter().find(|p| p.0 == durability).unwrap().1;
        // 3 + 6 by the check of the two commits, 5 + 6 by the two calls of the test.
        assert_eq!((n[place], n.iter().sum::<u64>()), (20, 20), "{name}: {n:?}");
        st.close()?;
        std::fs::remove_dir_all(&d)?;
        // One batch larger than `max_queued_bytes`: it goes in alone, and the store commits right after it. The
        // check of that commit reads its four spans back.
        let st = open(&d, Options { max_queued_bytes: 1, ..opts(durability) }, true)?;
        st.write((0..4).map(|i| sp("big", &format!("s{i}"), i, "batch")).collect::<Vec<_>>())?;
        st.commit()?;
        let n = testing::read_back_counts(&st);
        assert_eq!((st.span_count(), n[place], n[4]), (4, 4, 4), "{name}, one oversized batch: {n:?}");
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// Where the first record of `log` starts and ends, and the second: a record is `len u32 | crc32 u32 | seq u64 | JSON`.
fn two_records(log: &[u8]) -> [std::ops::Range<usize>; 2] {
    let end = |at: usize| at + 16 + u32::from_le_bytes(log[at..at + 4].try_into().unwrap()) as usize;
    [0..end(0), end(0)..end(end(0))]
}

/// One committed trace, then two answered writes (`Durability::Disk`) in one log file, then one letter of the
/// first of them is changed on disk (the JSON stays good JSON: only a checksum can see it). The commit reads the
/// spans back (`testing::READ_BACK`), so it fails. Returns the folder, the name of the log file, the bytes of
/// that file, and the place of the changed byte. The store is dropped. `rebuild`: no check of `READ_BACK`; the
/// commit rebuilds the hours of the two writes (`open_rebuilding`), and that rebuild reads the spans back.
fn damaged_store(tag: &str, rebuild: bool) -> Result<(PathBuf, String, Vec<u8>, usize)> {
    let d = dir(tag);
    let st = if rebuild { open_rebuilding(&d, opts(Durability::Disk))? } else { open(&d, opts(Durability::Disk), true)? };
    st.write(vec![sp("c", "s", 1, "committed")])?;
    st.commit()?;
    st.write(vec![sp("a", "s", 2, "FIRSTWRITE")])?;
    st.write(vec![sp("b", "s", 3, "SECONDWRITE")])?;
    let log: Vec<(String, Vec<u8>)> = files(&d, "wal").into_iter().filter(|f| !f.1.is_empty()).collect();
    assert_eq!(log.len(), 1, "the two writes are in one log file");
    let (name, mut bytes) = log.into_iter().next().unwrap();
    let at = bytes.windows(10).position(|w| w == b"FIRSTWRITE").expect("the text of the first write is in the log");
    bytes[at] = b'G';
    {
        use std::io::{Seek, Write};
        let mut f = std::fs::OpenOptions::new().write(true).open(d.join("wal").join(&name))?;
        f.seek(std::io::SeekFrom::Start(at as u64))?;
        f.write_all(b"G")?;
        f.sync_all()?;
    }
    let before = testing::MARK_FLUSHES.each_ref().map(|n| n.load(Relaxed));
    let e = err(st.commit());
    assert!(e.contains("the write log is damaged") && e.contains(&name) && e.contains("record 2") && e.contains("is marked"), "the commit: {e}");
    // The mark is there, and flushed (the file and its folder), when the first caller knows of the failure.
    let mark = std::fs::read_to_string(d.join("wal/DAMAGED")).map_err(|e| Error::InvalidQuery(format!("the commit failed and there is no mark: {e}")))?;
    let after = testing::MARK_FLUSHES.each_ref().map(|n| n.load(Relaxed));
    assert!(after[0] > before[0] && after[1] > before[1], "the mark was written and not flushed to the drive: {before:?} {after:?}");
    // It names the file, the record and the byte range of the span, and the changed byte is in the range.
    let range: Vec<usize> = mark.split(", bytes ").nth(1).and_then(|r| r.split(" (").next()).map(|r| r.split(" to ").map(|n| n.parse().unwrap()).collect()).unwrap_or_default();
    assert!(mark.contains(&name) && mark.contains("record 2") && range.len() == 2 && (range[0]..range[1]).contains(&at), "the mark: {mark}");
    // The store is failed: no write, no commit.
    for e in [err(st.write(vec![sp("x", "s", 9, "late")])), err(st.commit())] {
        assert!(e.contains("failed earlier"), "{e}");
    }
    drop(st);
    Ok((d, name, bytes, at))
}

/// V1 of the design: bytes of a record that the running writer finds changed are not a crash tail. The commit
/// fails, the store refuses writes, and the mark `wal/DAMAGED` is on the drive before anybody knows. The log file
/// keeps every byte of the second write. No open, writer or read-only, gets past the mark, and no open changes a
/// file of the log folder.
#[test]
fn a_bad_checksum_at_read_back_marks_the_store() -> Result<()> {
    let _together = together();
    for rebuild in [false, true] {
        let (d, name, bytes, _) = damaged_store(&format!("bad-checksum-{rebuild}"), rebuild)?;
        let log = files(&d, "wal");
        let on_disk = &log.iter().find(|f| f.0 == name).expect("the log file is gone").1;
        let second = two_records(&bytes)[1].clone();
        assert!(on_disk.len() >= second.end && on_disk[second.clone()] == bytes[second], "a byte of the second write is gone from the log file");
        for read_only in [false, true, false] {
            let e = err(Store::open(&d, Options { read_only, pieces: true, ..opts(Durability::Disk) }));
            assert!(e.contains("marked as damaged") && e.contains("DAMAGED") && e.contains(&name) && e.contains("remove the file"), "read-only {read_only}: {e}");
            assert!(files(&d, "wal") == log, "read-only {read_only}: an open of a marked store changed a file of the log folder");
        }
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// After the mark is removed the store opens by the rule of the write log: the damaged record ends its file, and
/// the write after it in that file is given up. What was committed is there, and the store takes writes again.
#[test]
fn a_marked_store_opens_after_the_mark_is_removed() -> Result<()> {
    let _together = together();
    for rebuild in [false, true] {
        let (d, ..) = damaged_store(&format!("mark-removed-{rebuild}"), rebuild)?;
        std::fs::remove_file(d.join("wal/DAMAGED"))?;
        let st = if rebuild { open_rebuilding(&d, opts(Durability::Disk))? } else { open(&d, opts(Durability::Disk), true)? };
        assert_eq!((st.span_count(), st.get_trace("c")?.len(), st.get_trace("a")?.len(), st.get_trace("b")?.len()), (1, 1, 0, 0));
        st.write(vec![sp("d", "s", 4, "after")])?;
        st.commit()?;
        assert_eq!(st.span_count(), 2);
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// A read call that fails while the bytes on disk are good. One failure: the second try, with a new file handle,
/// reads the span. Two: the read-back fails and the store fails, with NO mark, and the next open applies the log
/// again: every answered write is there.
#[test]
fn a_transient_read_failure_replays() -> Result<()> {
    let _together = together();
    for fail in [1, 2] {
        let d = dir(&format!("transient-{fail}"));
        testing::FAIL_READS.set([1, 3][fail - 1]); // the first read call fails; the first two
        let st = open(&d, opts(Durability::Os), false);
        testing::FAIL_READS.set(0);
        let st = st?;
        st.write(vec![sp("a", "s", 1, "one")])?;
        st.write(vec![sp("b", "s", 2, "two"), sp("b", "t", 3, "three")])?;
        let back = testing::read_back(&st);
        if fail == 1 {
            assert_eq!(ids(&back?), [("a", "s"), ("b", "s"), ("b", "t")]);
            assert_eq!(testing::read_back_counts(&st)[5], 1, "one read was tried a second time");
            st.write(vec![sp("c", "s", 4, "four")])?;
        } else {
            let e = err(back);
            assert!(e.contains("the read failed two times") && e.contains("No mark was written"), "{e}");
            assert!(err(st.write(vec![sp("c", "s", 4, "four")])).contains("failed earlier"), "the store takes a write after a read-back that failed");
        }
        drop(st);
        assert!(!d.join("wal/DAMAGED").exists(), "{fail}: a read call that failed left the mark");
        let st = open(&d, opts(Durability::Os), true)?;
        assert_eq!([st.get_trace("a")?.len(), st.get_trace("b")?.len(), st.get_trace("c")?.len()], [1, 2, if fail == 1 { 1 } else { 0 }], "{fail}: an answered write is gone after the reopen");
        st.close()?;
        std::fs::remove_dir_all(&d)?;

        // The same by a forced rebuild: the commit is what reads the spans back.
        let d = dir(&format!("transient-rebuild-{fail}"));
        testing::FAIL_READS.set([1, 3][fail - 1]);
        let st = open_rebuilding(&d, opts(Durability::Os));
        testing::FAIL_READS.set(0);
        let st = st?;
        st.write(vec![sp("a", "s", 1, "one")])?;
        st.write(vec![sp("b", "s", 2, "two"), sp("b", "t", 3, "three")])?;
        let committed = st.commit();
        if fail == 1 {
            committed?;
            assert_eq!((testing::read_back_counts(&st)[5], testing::rebuild_counts(&st)[3], st.span_count()), (1, 3, 3), "one read was tried a second time, and the rebuild wrote the three spans");
        } else {
            let e = err(committed);
            assert!(e.contains("the read failed two times") && e.contains("No mark was written"), "{e}");
            assert!(err(st.write(vec![sp("c", "s", 4, "four")])).contains("failed earlier"), "the store takes a write after a rebuild that failed");
        }
        drop(st);
        assert!(!d.join("wal/DAMAGED").exists(), "{fail}: a read call that failed in a rebuild left the mark");
        let st = open(&d, opts(Durability::Os), true)?;
        assert_eq!([st.get_trace("a")?.len(), st.get_trace("b")?.len()], [1, 2], "{fail}: an answered write is gone after the reopen");
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// Two callers. The append of the first fails after a part of its record is in the file. The second had looked at
/// the failed state of the store before that and waits for the lock of the log. It must be refused and append
/// nothing: a record after a cut record is lost at the next open (the cut record ends its file), so a caller
/// that is answered there loses its write. For the write log, and for the spool.
#[test]
fn inflight_submit_after_partial_append_is_refused() -> Result<()> {
    let _together = together();
    for (durability, sub) in [(Durability::Os, "wal"), (Durability::None, "spool")] {
        let d = dir(&format!("inflight-{sub}"));
        let st = Arc::new(open(&d, opts(durability), false)?);
        st.write(vec![sp("w1", "s", 1, "one")])?;
        let hold = Arc::new(testing::Hold::default());
        let _let_go = LetGo(hold.clone());
        let (second, held) = (st.clone(), hold.clone());
        let waiting = std::thread::spawn(move || {
            testing::HOLD.set(Some((2, held)));
            second.write(vec![sp("w3", "s", 3, "three")])
        });
        wait_for(&hold);
        testing::FAIL_APPEND.set(true);
        let first = st.write(vec![sp("w2", "s", 2, "two")]);
        assert!(err(first).contains("a part of the record can be in the file"), "{sub}: the append that failed");
        let after_cut = record_bytes(&d, sub);
        hold.release.store(true, Relaxed);
        let waited = waiting.join().unwrap();
        let appended = record_bytes(&d, sub) != after_cut;
        if waited.is_ok() && sub == "wal" {
            // What it costs (the code before this change): the caller was answered, and its write is gone.
            drop(st);
            let st = open(&d, opts(durability), false)?;
            let (w1, w3) = (st.get_trace("w1")?.len(), st.get_trace("w3")?.len());
            assert!(w3 == 1, "{sub}: the caller that waited was answered with success, its record is after the cut record, and after a reopen its write is gone (w1 has {w1} span, w3 has {w3})");
            unreachable!("{sub}: a record after a cut record came back");
        }
        assert!(waited.is_err() && !appended, "{sub}: the caller that waited was not refused (answered with success: {}) or appended after the cut record ({appended})", waited.is_ok());
        assert!(err(waited).contains("failed earlier"));
        // The store is failed for every later caller too.
        for e in [err(st.write(vec![sp("w4", "s", 4, "four")])), err(st.commit())] {
            assert!(e.contains("failed earlier"), "{sub}: {e}");
        }
        assert_eq!(record_bytes(&d, sub), after_cut, "{sub}");
        drop(st);
        let st = open(&d, opts(durability), true)?;
        let want = if sub == "wal" { [1, 0, 0, 0] } else { [0, 0, 0, 0] }; // no log: what was not committed is lost
        assert_eq!(["w1", "w2", "w3", "w4"].map(|t| st.get_trace(t).unwrap().len()), want, "{sub}");
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// A commit while a later batch is in the queue. The record of that batch is in the log file of the batch before
/// it, and the file must stay until the commit that holds the later batch: its references name the file.
#[test]
fn log_rotation_with_a_queued_tail() -> Result<()> {
    let _together = together();
    for (durability, sub, rebuild) in [(Durability::Os, "wal", false), (Durability::None, "spool", false), (Durability::Os, "wal", true), (Durability::None, "spool", true)] {
        let d = dir(&format!("rotation-{sub}-{rebuild}"));
        let hold = Arc::new(testing::Hold::default());
        testing::HOLD.set(Some((1, hold.clone())));
        let st = Arc::new(if rebuild { open_rebuilding(&d, opts(durability))? } else { open(&d, opts(durability), false)? });
        let _let_go = LetGo(hold.clone());
        st.write(vec![sp("a", "s", 1, "one")])?;
        let committer = st.clone();
        let commit = std::thread::spawn(move || committer.commit());
        wait_for(&hold); // the writer thread is at the start of the commit that holds "a"
        st.write(vec![sp("b", "s", 2, "two"), sp("b", "t", 3, "three")])?;
        st.upsert(vec![sp("b", "t", 3, "three again")])?;
        let one_file = files(&d, sub).into_iter().filter(|f| !f.1.is_empty()).count();
        hold.release.store(true, Relaxed);
        commit.join().unwrap()?;
        assert_eq!((one_file, st.span_count()), (1, 1), "{sub}: the later batches went into the file of the first, and the commit holds only the first");
        // The tail: read back from the file that the commit left.
        let back = testing::read_back(&st)?;
        assert_eq!(ids(&back), [("b", "s"), ("b", "t")], "{sub}");
        assert!(back[1].input.contains("three again"));
        assert!(record_bytes(&d, sub) > 0, "{sub}");
        let before = testing::rebuild_counts(&st)[3];
        st.commit()?;
        // With the hook: the rebuild of this commit read the two spans of the tail by their references, from the
        // file that the commit before left.
        assert_eq!(testing::rebuild_counts(&st)[3] - before, if rebuild { 2 } else { 0 }, "{sub}: pending spans that the rebuild of the next commit read back");
        assert_eq!(st.get_span("b", "t")?.map(|s| s.input.contains("three again")), Some(true), "{sub}");
        assert_eq!((st.span_count(), record_bytes(&d, sub)), (3, 0), "{sub}: the file goes at the commit that holds its last record");
        assert!(testing::read_back(&st)?.is_empty());
        drop(_let_go);
        Arc::try_unwrap(st).ok().expect("one handle").close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// The child half of `repair_keeps_the_references`. Does nothing unless that test started it.
#[test]
fn repair_keeps_the_references_child() -> Result<()> {
    let Ok(d) = std::env::var("MAGPIE_REFERENCES_REPAIR") else { return Ok(()) };
    let st = open(Path::new(&d), opts(Durability::Os), false)?;
    st.write(vec![sp("a", "s", 1, "one"), sp("a", "t", 2, "two")])?;
    st.commit()?;
    st.write(vec![sp("a", "u", 3, "three"), sp("b", "s", 4, "four")])?;
    st.upsert(vec![sp("a", "s", 1, "one again"), sp("b", "s", 4, "four again")])?;
    st.write(vec![sp("c", "s", 5, "five")])?;
    testing::ABORT_BETWEEN_COMMITS.store(true, Relaxed);
    st.commit()?;
    unreachable!("the commit did not stop the process");
}

/// A crash between the two commits. The next open takes the traces commit back (a commit of the traces index
/// alone, at the old number: it must delete no log file that a later record is in), then applies the log again
/// and commits. Every reference of that replay is read back before the commit, and gives the span that was applied.
#[test]
fn repair_keeps_the_references() -> Result<()> {
    let d = dir("repair");
    child("repair_keeps_the_references_child", "MAGPIE_REFERENCES_REPAIR", &d)?;
    let _together = together();
    // The folder as the crash left it, a second time: for the replay with a forced rebuild.
    let again = dir("repair-rebuild");
    copy_dir(&d, &again);
    let st = open(&d, opts(Durability::Os), true)?;
    let n = testing::read_back_counts(&st);
    // The pending spans at the commit of the replay: a/u, a/s (the upsert), b/s (the upsert), c/s.
    assert_eq!((n[0], n[3]), (4, 4), "the spans read back in the replay: {n:?}");
    assert_eq!((st.span_count(), st.get_trace("a")?.len(), st.count(&Filter { text: Some(Text::words("again")), ..Default::default() })?), (5, 3, 2));
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    // The replay with a forced rebuild: the commit of the open rebuilds the hours of a, b and c, and every
    // reference of the replay is read by a rebuild. a/t is committed and not replaced: it is copied.
    let st = open_rebuilding(&again, opts(Durability::Os))?;
    let (n, r) = (testing::read_back_counts(&st), testing::rebuild_counts(&st));
    assert_eq!((n[0], n[3], r[1], r[2], r[3], r[10]), (4, 4, 3, 1, 4, 3), "the replay with a rebuild: spans read back {n:?}, the rebuilds {r:?}");
    assert_eq!((st.span_count(), st.get_trace("a")?.len(), st.count(&Filter { text: Some(Text::words("again")), ..Default::default() })?), (5, 3, 2));
    st.close()?;
    std::fs::remove_dir_all(&again)?;
    Ok(())
}

/// A second open of a live store with `Durability::None`, as a writer (refused) and read-only: every file of the
/// spool stays as it is, and the live store still reads its pending spans back. And the spool is no file of a
/// commit point, so no uploader (S3) copies it.
#[test]
fn second_writer_cannot_clear_spool() -> Result<()> {
    let _together = together();
    for rebuild in [false, true] {
    let d = dir(&format!("second-writer-{rebuild}"));
    let live = if rebuild { open_rebuilding(&d, opts(Durability::None))? } else { open(&d, opts(Durability::None), false)? };
    live.write(vec![sp("a", "s", 1, "one")])?;
    live.commit()?;
    live.write(vec![sp("b", "s", 2, "two")])?;
    live.write(vec![sp("b", "t", 3, "three")])?;
    let spool = files(&d, "spool");
    assert!(record_bytes(&d, "spool") > 0);
    assert!(err(open(&d, opts(Durability::None), false)).contains("another writer"), "a second writer opened a live store");
    assert!(err(open(&d, opts(Durability::Os), false)).contains("another writer"));
    let reader = Store::open(&d, Options { read_only: true, pieces: true, ..opts(Durability::None) })?;
    assert_eq!(reader.span_count(), 1);
    drop(reader);
    assert!(files(&d, "spool") == spool, "a second open changed the spool of a live store");
    assert_eq!(ids(&testing::read_back(&live)?), [("b", "s"), ("b", "t")]);
    let named = Arc::new(std::sync::Mutex::new(Vec::new()));
    let names = named.clone();
    live.on_commit(move |cp| names.lock().unwrap().extend(cp.files().unwrap()))?;
    let before = testing::rebuild_counts(&live)[3];
    live.commit()?;
    // With the hook: a rebuild of the live store still read the two pending spans from the spool.
    assert_eq!((testing::rebuild_counts(&live)[3] - before, live.span_count()), (if rebuild { 2 } else { 0 }, 3), "rebuild {rebuild}");
    let named = named.lock().unwrap();
    assert!(!named.is_empty() && named.iter().all(|f| !f.starts_with("spool") && !f.starts_with("wal")), "a commit point names a file of the spool or of the log: {named:?}");
    assert_eq!(record_bytes(&d, "spool"), 0, "the spool is thrown away at the commit");
    drop(named);
    live.close()?;
    std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// A store with a spool whose append fails (a full disk): the first answered write, then the append of the second
/// stops after a part of its record. Returns the store and its folder.
fn cut_spool(tag: &str) -> Result<(Store, PathBuf)> {
    let d = dir(tag);
    let st = open(&d, opts(Durability::None), false)?;
    st.write(vec![sp("c", "s", 1, "committed")])?;
    st.commit()?;
    st.write(vec![sp("a", "s", 2, "one"), sp("a", "t", 3, "two")])?;
    // The writer thread has the two spans (it answers the question after it took them): it takes no batch any
    // more once the store has failed.
    assert_eq!(testing::read_back(&st)?.len(), 2);
    let whole = record_bytes(&d, "spool");
    testing::FAIL_APPEND.set(true);
    let e = err(st.write(vec![sp("b", "s", 4, "three")]));
    assert!(e.contains("a part of the record can be in the file"), "{e}");
    assert!(record_bytes(&d, "spool") > whole, "the test has no part of a record at the end of the spool");
    Ok((st, d))
}

/// An append to the spool that fails refuses the write before it is answered, and the store fails: after a part
/// of a record the place of the next one is not known.
#[test]
fn spool_full_disk_before_ack() -> Result<()> {
    let _together = together();
    let (st, d) = cut_spool("spool-full")?;
    for e in [err(st.write(vec![sp("x", "s", 9, "late")])), err(st.upsert(vec![sp("x", "s", 9, "late")])), err(st.commit())] {
        assert!(e.contains("failed earlier"), "{e}");
    }
    drop(st);
    // Nothing of the refused write, and nothing that was not committed: there is no log.
    let st = open(&d, opts(Durability::None), true)?;
    assert_eq!((st.span_count(), st.get_trace("c")?.len()), (1, 1));
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A part of a record at the end of the spool is never read as a span: the running store reads back exactly the
/// spans of its whole records, and an open of the folder as it is (a kill) reads nothing of the spool, with any
/// durability, and empties it.
#[test]
fn an_interrupted_spool_record() -> Result<()> {
    let _together = together();
    let (st, d) = cut_spool("spool-cut")?;
    assert_eq!(ids(&testing::read_back(&st)?), [("a", "s"), ("a", "t")]);
    for (durability, name) in [(Durability::None, "none"), (Durability::Os, "os")] {
        let killed = d.with_extension(name);
        let _ = std::fs::remove_dir_all(&killed);
        copy_dir(&d, &killed);
        assert!(record_bytes(&killed, "spool") > 0);
        let again = open(&killed, opts(durability), true)?;
        assert_eq!((again.span_count(), again.get_trace("c")?.len(), record_bytes(&killed, "spool")), (1, 1, 0), "{name}");
        again.close()?;
        std::fs::remove_dir_all(&killed)?;
    }
    drop(st);
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// Bytes of the spool that changed under the running store: the read-back fails and the store fails, with NO mark
/// (the mark is for the write log: nothing of the spool was promised over a restart). The next open is the plain
/// open of a store with no log: its last commit.
#[test]
fn damaged_bytes_in_the_spool_leave_no_mark() -> Result<()> {
    let _together = together();
    let d = dir("spool-damaged");
    let st = open(&d, opts(Durability::None), false)?;
    st.write(vec![sp("c", "s", 1, "committed")])?;
    st.commit()?;
    st.write(vec![sp("a", "s", 2, "SPOOLEDTEXT")])?;
    let (name, bytes) = files(&d, "spool").into_iter().find(|f| !f.1.is_empty()).expect("a record in the spool");
    let at = bytes.windows(11).position(|w| w == b"SPOOLEDTEXT").expect("the text is in the spool");
    {
        use std::io::{Seek, Write};
        let mut f = std::fs::OpenOptions::new().write(true).open(d.join("spool").join(&name))?;
        f.seek(std::io::SeekFrom::Start(at as u64))?;
        f.write_all(b"T")?;
    }
    let e = err(testing::read_back(&st));
    assert!(e.contains("read back from the spool is damaged") && e.contains(&name), "{e}");
    assert!(err(st.write(vec![sp("x", "s", 9, "late")])).contains("failed earlier"));
    drop(st);
    assert!(!d.join("wal/DAMAGED").exists(), "damaged bytes in the spool left the mark of the write log");
    let st = open(&d, opts(Durability::None), true)?;
    assert_eq!((st.span_count(), st.get_trace("c")?.len()), (1, 1));
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A store that failed commits nothing more, also not on its commit timer. Here the writer thread gets an error in
/// a batch of three spans after the first of them is in the index. The write was answered (its record is in the
/// log). A commit on the timer after that would hold one span of the three and the number of their record: the
/// log file would go, and the other two spans with it.
#[test]
fn a_failed_store_does_not_commit_on_the_timer() -> Result<()> {
    let _together = together();
    let d = dir("failed-timer");
    testing::FAIL_APPLY.set(true);
    let st = open(&d, Options { commit_interval: Some(std::time::Duration::from_millis(50)), ..opts(Durability::Os) }, false);
    testing::FAIL_APPLY.set(false);
    let st = st?;
    st.write(vec![sp("a", "s", 1, "one"), sp("a", "t", 2, "two"), sp("a", "u", 3, "three")])?;
    // Until the store has failed (the writer thread came to the batch), then many times the commit interval.
    let start = std::time::Instant::now();
    while st.write(vec![sp("probe", "s", 9, "probe")]).is_ok() {
        assert!(start.elapsed().as_secs() < 60, "the store did not fail");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    std::thread::sleep(std::time::Duration::from_millis(1000));
    let stopped = d.with_extension("stopped");
    let _ = std::fs::remove_dir_all(&stopped);
    copy_dir(&d, &stopped);
    drop(st);
    let again = open(&stopped, opts(Durability::Os), true)?;
    assert_eq!(again.get_trace("a")?.len(), 3, "an answered write of three spans has not all its spans after the store failed and was opened again: the failed store committed a part of it");
    again.close()?;
    std::fs::remove_dir_all(&stopped)?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The child half of `spool_cleanup_after_kill`. Does nothing unless that test started it.
#[test]
fn spool_cleanup_after_kill_child() -> Result<()> {
    let Ok(d) = std::env::var("MAGPIE_REFERENCES_SPOOL") else { return Ok(()) };
    let st = open(Path::new(&d), opts(Durability::None), false)?;
    st.write(vec![sp("a", "s", 1, "one")])?;
    st.commit()?;
    st.write(vec![sp("b", "s", 2, "two"), sp("b", "t", 3, "three")])?;
    st.upsert(vec![sp("a", "s", 1, "one again")])?;
    std::process::abort();
}

/// A store with a spool is killed with whole records in the spool. The next writer empties the spool and applies
/// nothing of it: the store is at its last commit, as a store with no log always was after a crash.
#[test]
fn spool_cleanup_after_kill() -> Result<()> {
    let d = dir("spool-kill");
    child("spool_cleanup_after_kill_child", "MAGPIE_REFERENCES_SPOOL", &d)?;
    let _together = together();
    assert!(record_bytes(&d, "spool") > 0, "the kill left no record in the spool: the test proves nothing");
    // A read-only open first: it leaves the spool as it is.
    let spool = files(&d, "spool");
    drop(Store::open(&d, Options { read_only: true, ..opts(Durability::None) })?);
    assert!(files(&d, "spool") == spool, "a read-only open changed the spool");
    let st = open(&d, opts(Durability::None), true)?;
    assert_eq!(record_bytes(&d, "spool"), 0, "the next writer did not empty the spool");
    let a = st.get_trace("a")?;
    assert_eq!((st.span_count(), a.len(), st.get_trace("b")?.len(), a[0].input.contains("again")), (1, 1, 0, false), "a record of the spool was applied again");
    assert_eq!(testing::read_back_counts(&st)[3], 0);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A span that is read back is the span of the record: it is not priced and not masked a second time. Seen in a
/// replay by a store with a price table and a mask policy that the store which wrote the record did not have:
/// the replay applies the record as it is, and the read-back must give the same span.
#[test]
fn a_span_read_back_is_not_priced_or_masked_again() -> Result<()> {
    let _together = together();
    let d = dir("no-second-mask");
    let first = open(&d, opts(Durability::Os), false)?;
    let mut s = sp("t", "s", 1, "bob@example.com");
    (s.model, s.input_tokens, s.output_tokens) = (Some("gpt-4o".into()), 1000, 10);
    first.write(vec![s.clone()])?;
    let stopped = d.with_extension("stopped");
    let _ = std::fs::remove_dir_all(&stopped);
    copy_dir(&d, &stopped);
    drop(first);
    let prices = serde_json::from_str(r#"{"perMillionTokens": {"gpt-4o": {"input": 2.5, "output": 10}}}"#).unwrap();
    let mask = MaskPolicy { rules: vec![MaskRule::builtin("email")], ..Default::default() };
    // The same folder a second time, for a replay with a forced rebuild: there the span that is read back is the
    // span that the index gets.
    let again = d.with_extension("stopped-rebuild");
    let _ = std::fs::remove_dir_all(&again);
    copy_dir(&stopped, &again);
    let with = Options { prices: Some(prices), mask: Some(mask), ..opts(Durability::Os) };
    let st = open(&stopped, with.clone(), true)?;
    assert_eq!(testing::read_back_counts(&st)[3], 1, "the replay read no span back");
    assert_eq!(st.get_trace("t")?, vec![s.clone()]);
    st.close()?;
    std::fs::remove_dir_all(&stopped)?;
    let st = open_rebuilding(&again, with)?;
    assert_eq!((testing::read_back_counts(&st)[3], testing::rebuild_counts(&st)[3]), (1, 1), "the rebuild of the replay read no span back");
    assert_eq!(st.get_trace("t")?, vec![s]);
    st.close()?;
    std::fs::remove_dir_all(&again)?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

// ---------------------------------------------------------------- after the review of change 3a-1

/// Spans whose `attributes` and `events` hold every kind of JSON value: nested objects and lists, integers, large
/// integers, floats that need an exact round trip, `null`, booleans, strings with escapes. And the two keys that
/// `serde_json` itself reads in another way when one of its features is on in the build (`raw_value`: an object
/// whose first key is `$serde_json::private::RawValue` is read as the JSON that the value holds;
/// `arbitrary_precision` has `$serde_json::private::Number`). Cargo turns a feature on for every crate of a build
/// when one crate asks for it (axum asks for `raw_value`), so the store must read such a key as any other key.
fn json_spans() -> Vec<Span> {
    let mut a = sp("j", "a", 1, "one");
    a.attributes = Some(serde_json::json!({
        "nested": {"$serde_json::private::RawValue": "1"},
        "deep": {"list": [1, -2, 0.1, [true, false, null, {"x": {"y": "z"}}], "text"], "int": 9007199254740993u64, "neg": -9007199254740993i64, "float": 0.30000000000000004, "tiny": 5e-324, "third": 1.0000000000000002},
        "escapes": "quote \" back \\ slash / tab \t line \n sep \u{2028} nul \u{0} é 日本 🙂",
        "none": null, "yes": true, "no": false,
        "$serde_json::private::Number": "12.50",
        "num": {"$serde_json::private::Number": "7"},
    }));
    a.events = Some(serde_json::json!([
        {"name": "exception", "attributes": {"$serde_json::private::RawValue": "{\"a\":[1,2]}", "n": 1.5}},
        {"$serde_json::private::RawValue": "null"},
        [1, {"k": {"$serde_json::private::Number": "7"}}],
        "text", 3, null, 0.30000000000000004
    ]));
    // The whole value is an object with the key first.
    let mut b = sp("j", "b", 2, "two");
    b.attributes = Some(serde_json::json!({"$serde_json::private::RawValue": "[1,2]"}));
    b.events = Some(serde_json::json!([{"$serde_json::private::RawValue": "true"}]));
    // Not a string under the key, and more keys after it: a build that reads the key in its own way cannot read the
    // record at all.
    let mut c = sp("k", "c", 3, "three");
    c.attributes = Some(serde_json::json!({"$serde_json::private::RawValue": 5, "z": {"$serde_json::private::RawValue": {"deep": [1.5]}}}));
    c.events = Some(serde_json::json!([{"$serde_json::private::RawValue": "not JSON {", "after": 1}]));
    vec![a, b, c]
}

/// What a store gives for the spans of `json_spans`: the two traces, each span alone, the export, and counts of
/// filters on attribute paths.
#[derive(Debug, PartialEq)]
struct JsonView {
    traces: Vec<Span>,
    alone: Vec<Option<Span>>,
    export: String,
    counts: Vec<u64>,
}

fn json_view(st: &Store) -> Result<JsonView> {
    let mut traces = st.get_trace("j")?;
    traces.extend(st.get_trace("k")?);
    let alone = [("j", "a"), ("j", "b"), ("k", "c")].iter().map(|(t, s)| st.get_span(t, s)).collect::<Result<Vec<_>>>()?;
    let mut export = String::new();
    for chunk in st.export(&ExportQuery::default())? {
        export.push_str(&chunk?);
    }
    let paths = [
        ("nested.$serde_json::private::RawValue", serde_json::json!("1")),
        ("$serde_json::private::RawValue", serde_json::json!("[1,2]")),
        ("$serde_json::private::RawValue", serde_json::json!(5)),
        ("$serde_json::private::Number", serde_json::json!("12.50")),
        ("num.$serde_json::private::Number", serde_json::json!("7")),
        ("deep.float", serde_json::json!(0.30000000000000004)),
        ("deep.third", serde_json::json!(1.0000000000000002)),
        ("yes", serde_json::json!(true)),
        ("nested", serde_json::json!(1)),
    ];
    let counts = paths.into_iter().map(|(path, v)| st.count(&Filter { attributes: vec![(path.to_string(), v)], ..Default::default() })).collect::<Result<Vec<_>>>()?;
    Ok(JsonView { traces, alone, export, counts })
}

/// Finding 1 of the review. An accepted span must be the same span after a crash: the store that applies its write
/// log again gives, for every span, `get_trace`, `get_span`, the export and the filters on attribute paths as the
/// store that committed without a crash, and both give the spans that were written. With `Disk` and `Os`, with
/// references (`Options::pieces`) and without. With the feature `raw_value` of `serde_json` on in the build, the
/// replay read `{"nested": {"$serde_json::private::RawValue": "1"}}` as `{"nested": 1}`.
#[test]
fn json_values_survive_recovery() -> Result<()> {
    let _together = together();
    let written = json_spans();
    for (durability, name) in [(Durability::Disk, "disk"), (Durability::Os, "os")] {
        for cut in [false, true] {
            let ctx = format!("{name}, cut {cut}");
            let d = dir(&format!("json-{name}-{cut}"));
            testing::READ_BACK.set(false);
            let st = Store::open(&d, Options { pieces: cut, ..opts(durability) })?;
            st.write(written[..2].to_vec())?;
            st.upsert(written[2..].to_vec())?;
            let stopped = d.with_extension("stopped");
            let _ = std::fs::remove_dir_all(&stopped);
            copy_dir(&d, &stopped);
            st.commit()?;
            let before = json_view(&st)?;
            st.close()?;
            for (got, want) in before.traces.iter().zip(&written) {
                assert!(got.attributes == want.attributes, "{ctx}: span {}: the store that committed does not give the span that was written:\n attributes written {:?}\n attributes read    {:?}", want.span_id, want.attributes, got.attributes);
                assert!(got.events == want.events, "{ctx}: span {}: the store that committed does not give the span that was written:\n events written {:?}\n events read    {:?}", want.span_id, want.events, got.events);
            }
            assert!(before.traces == written, "{ctx}: the store that committed does not give the spans that were written");
            assert_eq!(before.counts, [1, 1, 1, 1, 1, 1, 1, 1, 0], "{ctx}");
            let again = Store::open(&stopped, Options { pieces: cut, ..opts(durability) }).map_err(|e| Error::InvalidQuery(format!("{ctx}: the store does not open after the crash: {e}")))?;
            let after = json_view(&again)?;
            again.close()?;
            for (got, want) in after.traces.iter().zip(&before.traces) {
                assert!(got.attributes == want.attributes, "{ctx}: span {}: an accepted span changed at recovery:\n attributes before {:?}\n attributes after  {:?}", want.span_id, want.attributes, got.attributes);
                assert!(got.events == want.events, "{ctx}: span {}: an accepted span changed at recovery:\n events before {:?}\n events after  {:?}", want.span_id, want.events, got.events);
            }
            assert!(after == before, "{ctx}: the store after the crash is not the store that committed (get_trace, get_span, the export, or a count of an attribute filter)");
            std::fs::remove_dir_all(&stopped)?;
            std::fs::remove_dir_all(&d)?;
        }
    }
    Ok(())
}

/// Changes one letter of `mark` in the one file of `sub` that has records, on disk, while the store has the file
/// open. Returns the name of the file and its bytes before the change.
fn change_a_letter(d: &Path, sub: &str, mark: &[u8]) -> Result<(String, Vec<u8>)> {
    use std::io::{Seek, Write};
    let (name, bytes) = files(d, sub).into_iter().find(|f| !f.1.is_empty()).expect("a file with records");
    let at = bytes.windows(mark.len()).position(|w| w == mark).expect("the text is in the file");
    let mut f = std::fs::OpenOptions::new().write(true).open(d.join(sub).join(&name))?;
    f.seek(std::io::SeekFrom::Start(at as u64))?;
    f.write_all(b"G")?;
    f.sync_all()?;
    Ok((name, bytes))
}

/// Finding 2 of the review: wrong bytes win. Two answered writes with `Durability::Disk`; one letter of the first
/// is changed on disk; one of the two tries of the read-back fails in the read call (the first, or the second),
/// and the other one gets the changed bytes. That is damage that was seen: the mark is there and flushed, no open
/// gets past it, and the log file has every byte of the second write. (Before: "the read failed two times", no
/// mark, and the next open gave up both answered writes with no word.)
#[test]
fn wrong_bytes_in_one_try_leave_the_mark() -> Result<()> {
    let _together = together();
    for (which, name) in [(1, "call-then-bytes"), (2, "bytes-then-call")] {
        let d = dir(&format!("mixed-{name}"));
        testing::FAIL_READS.set(which);
        let st = open(&d, opts(Durability::Disk), false);
        testing::FAIL_READS.set(0);
        let st = st?;
        st.write(vec![sp("a", "s", 1, "FIRSTWRITE")])?;
        st.write(vec![sp("b", "s", 2, "SECONDWRITE")])?;
        let (file, bytes) = change_a_letter(&d, "wal", b"FIRSTWRITE")?;
        let before = testing::MARK_FLUSHES.each_ref().map(|n| n.load(Relaxed));
        let e = err(testing::read_back(&st));
        let marked = d.join("wal/DAMAGED").exists();
        drop(st);
        let after = testing::MARK_FLUSHES.each_ref().map(|n| n.load(Relaxed));
        let reopened = Store::open(&d, Options { pieces: true, ..opts(Durability::Disk) }).map(|st| (st.get_trace("a").unwrap().len(), st.get_trace("b").unwrap().len()));
        assert!(marked && reopened.is_err(), "{name}: bytes that were seen wrong left no mark ({marked}); the read-back said: {e}; the next open: {:?} spans of the two answered writes", reopened.ok());
        assert!(e.contains("the write log is damaged") && e.contains(&file) && e.contains("is marked"), "{name}: {e}");
        assert!(after[0] > before[0] && after[1] > before[1], "{name}: the mark was not flushed");
        let log = files(&d, "wal");
        let second = two_records(&bytes)[1].clone();
        let on_disk = &log.iter().find(|f| f.0 == file).expect("the log file is gone").1;
        assert!(on_disk[second.clone()] == bytes[second], "{name}: a byte of the second write is gone");
        for read_only in [false, true] {
            let e = err(Store::open(&d, Options { read_only, pieces: true, ..opts(Durability::Disk) }));
            assert!(e.contains("marked as damaged") && e.contains(&file), "{name}, read-only {read_only}: {e}");
        }
        assert!(files(&d, "wal") == log, "{name}: an open changed the log folder");
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// Finding 4 of the review. Two spans of one batch with the same trace id, span id and start, and another text
/// and another cost. Each must keep its own reference: the check of `testing::READ_BACK` compares the span read
/// back with the span of the SAME place in the batch, every field. (Before, the check tied a reference to its
/// span by the three ids only, and the span it expected moved with the reference: two such spans with their
/// references changed over passed. Planted bug 24 is that change.)
#[test]
fn twins_in_one_batch_keep_their_own_references() -> Result<()> {
    let _together = together();
    for (durability, name) in [(Durability::Os, "os"), (Durability::None, "none")] {
        let d = dir(&format!("twins-{name}"));
        let st = open(&d, opts(durability), true)?;
        let (mut a, mut b, mut c) = (sp("t", "same", 1, "first version"), sp("t", "same", 1, "second version"), sp("t", "same", 1, "third version"));
        (a.cost, b.cost, c.cost) = (Some(0.25), Some(0.5), Some(0.75));
        st.write(vec![a.clone(), b.clone(), c.clone()])?;
        let back = testing::read_back(&st)?;
        assert!(back == [a.clone(), b.clone(), c.clone()], "{name}: the spans read back are not the spans of the batch in their order");
        st.commit().map_err(|e| Error::InvalidQuery(format!("{name}: the check of the commit: {e}")))?;
        assert_eq!(st.get_trace("t")?.len(), 3);
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// Every file under a folder, with its bytes.
fn all_files(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let (mut out, mut dirs) = (Vec::new(), vec![root.to_path_buf()]);
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => dirs.push(e.path()),
                _ => out.extend(std::fs::read(e.path()).ok().map(|b| (e.path(), b))), // a file that a merge just removed is skipped
            }
        }
    }
    out
}

fn holds(bytes: &[u8], word: &[u8]) -> bool {
    bytes.windows(word.len()).any(|w| w == word)
}

/// Gives a folder its permissions back when a test ends, also by a failed assert: else the folder cannot be removed.
struct Writable(PathBuf);

impl Drop for Writable {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
        }
    }
}

/// Finding 3 of the review. A store with no log that failed leaves a spool with the text of a user. A writer open
/// that cannot empty the spool (here: the folder does not let a file go) FAILS, names the file, and has changed
/// nothing in the store folder. With the permission back the open works and the file is gone; then the user is
/// deleted and purged, and no file under the store folder holds the text. (Before: the open went on, the file
/// stayed for ever, and a purge said that nothing of the user was left.) As root the folder cannot refuse: NOT RUN.
#[test]
#[cfg(unix)]
fn a_spool_that_cannot_be_emptied_stops_the_open() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let _together = together();
    const SECRET: &[u8] = b"DELETEDUSERSECRETQXZJVW";
    let d = dir("spool-denied");
    let st = open(&d, opts(Durability::None), false)?;
    let of_user = |id: &str, at: i64| {
        let mut s = sp("u", id, at, "DELETEDUSERSECRETQXZJVW");
        s.user_id = Some("deleted-user".into());
        s
    };
    st.write(vec![of_user("committed", 1)])?;
    st.commit()?;
    st.write(vec![of_user("pending", 2)])?;
    assert_eq!(testing::read_back(&st)?.len(), 1); // the writer thread has it
    testing::FAIL_APPEND.set(true);
    assert!(st.write(vec![sp("x", "refused", 3, "refused")]).is_err());
    drop(st);
    let spool = d.join("spool");
    let left: Vec<String> = files(&d, "spool").into_iter().filter(|f| holds(&f.1, SECRET)).map(|f| f.0).collect();
    assert_eq!(left.len(), 1, "the test has no file in the spool with the text of the user");
    let _writable = Writable(spool.clone());
    std::fs::set_permissions(&spool, std::fs::Permissions::from_mode(0o555))?;
    if std::fs::remove_file(spool.join(&left[0])).is_ok() {
        eprintln!("a_spool_that_cannot_be_emptied_stops_the_open: NOT RUN (this user can delete a file of a folder with no write permission: root?)");
        return Ok(());
    }
    // An open with a log and one with none; with pieces off and on: none may get past the spool.
    let before: Vec<(PathBuf, usize)> = all_files(&d).into_iter().map(|f| (f.0, f.1.len())).filter(|f| !f.0.ends_with(".magpie-writer.lock")).collect();
    for (durability, cut) in [(Durability::Os, false), (Durability::None, true)] {
        testing::READ_BACK.set(false);
        let opened = Store::open(&d, Options { pieces: cut, ..opts(durability) });
        let e = err(opened.map(|st| st.span_count()));
        assert!(e.contains("spool") && e.contains(&left[0]) && e.contains("cannot be removed"), "cut {cut}: a writer open went on with a spool that it could not empty: {e}");
        let after: Vec<(PathBuf, usize)> = all_files(&d).into_iter().map(|f| (f.0, f.1.len())).filter(|f| !f.0.ends_with(".magpie-writer.lock")).collect();
        assert!(after == before, "cut {cut}: the open that failed changed a file of the store folder");
    }
    // A read-only open never touches the spool, and it is not stopped by it.
    drop(Store::open(&d, Options { read_only: true, pieces: true, ..opts(Durability::None) })?);
    std::fs::set_permissions(&spool, std::fs::Permissions::from_mode(0o755))?;
    let st = Store::open(&d, Options { pieces: false, ..opts(Durability::Os) })?;
    assert!(!spool.join(&left[0]).exists(), "the open did not empty the spool");
    assert_eq!(st.get_trace("u")?.len(), 1, "what the spool held was not committed, and is not there");
    let report = st.delete_user("deleted-user")?;
    assert_eq!(report.traces_deleted, 1);
    let purge = st.purge_deleted()?;
    assert_eq!(purge.segments_with_deleted, 0);
    let holding: Vec<PathBuf> = all_files(&d).into_iter().filter(|f| holds(&f.1, SECRET)).map(|f| f.0).collect();
    assert!(holding.is_empty(), "after the delete and the purge these files hold the text of the user: {holding:?}");
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A file of the write log or of the spool that a commit cannot delete is an error of that commit, with the name
/// of the file: the store says so and fails, it does not go on as if the file were gone (a purge would then say
/// that the text of a deleted user is nowhere while that file holds it). The next writer open deletes the file.
#[test]
fn a_log_file_that_a_commit_cannot_delete_is_reported() -> Result<()> {
    let _together = together();
    for (durability, sub) in [(Durability::Os, "wal"), (Durability::None, "spool")] {
        let d = dir(&format!("unlink-{sub}"));
        testing::FAIL_UNLINKS.set(1);
        let st = open(&d, opts(durability), false);
        testing::FAIL_UNLINKS.set(0);
        let st = st?;
        st.write(vec![sp("a", "s", 1, "LEFTBEHINDTEXT")])?;
        let e = err(st.commit());
        let left: Vec<String> = files(&d, sub).into_iter().filter(|f| holds(&f.1, b"LEFTBEHINDTEXT")).map(|f| f.0).collect();
        assert!(left.len() == 1, "{sub}: the test did not keep the file ({left:?})");
        assert!(e.contains("cannot be removed") && e.contains(&left[0]), "{sub}: the commit did not report the file that it could not delete: {e}");
        assert!(err(st.write(vec![sp("b", "s", 2, "late")])).contains("failed earlier"), "{sub}");
        drop(st);
        // The commit itself is on disk (both indexes): the span is there, and the next open deletes the file.
        let st = open(&d, opts(durability), true)?;
        assert_eq!((st.get_trace("a")?.len(), files(&d, sub).into_iter().filter(|f| holds(&f.1, b"LEFTBEHINDTEXT")).count()), (1, 0), "{sub}");
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// The spool is a place where text of a user is, so the rules of the write log hold for it. A store with a mask
/// policy and no log: the spool holds the masked text only, never the text that came. And after a delete of the
/// user and a purge no file under the store folder holds a word of the user: the spool of that moment has only
/// records of writes that came after the delete (`delete_traces` commits what was accepted before it, and a file
/// of the spool goes at the commit that holds its last record; the first commit of the purge covers every record
/// that was appended before the purge was asked for).
#[test]
fn the_spool_holds_masked_text_and_is_purged() -> Result<()> {
    let _together = together();
    const WORD: &[u8] = b"SPOOLEDWORDOFTHEUSERQXZJVW";
    let d = dir("spool-privacy");
    let mask = MaskPolicy { rules: vec![MaskRule::builtin("email")], ..Default::default() };
    let st = open(&d, Options { mask: Some(mask), ..opts(Durability::None) }, true)?;
    let of_user = |id: &str, at: i64| {
        let mut s = sp("u", id, at, "SPOOLEDWORDOFTHEUSERQXZJVW");
        s.output = "write to carol.secret@example.com please".into();
        s.user_id = Some("deleted-user".into());
        s
    };
    st.write(vec![of_user("committed", 1)])?;
    st.commit()?;
    st.write(vec![of_user("pending", 2)])?;
    st.upsert(vec![of_user("committed", 1)])?;
    // Before the commit: the spool has the two pending spans, masked.
    let spool: Vec<u8> = files(&d, "spool").into_iter().flat_map(|f| f.1).collect();
    assert!(holds(&spool, WORD), "the pending spans of the user are not in the spool: the test proves nothing");
    assert!(!holds(&spool, b"carol.secret") && holds(&spool, b"[EMAIL]"), "the spool holds text that was not masked");
    // A write of another user stays pending over the delete and the purge.
    let report = st.delete_user("deleted-user")?;
    assert_eq!((report.traces_deleted, report.spans_deleted), (1, 2));
    st.write(vec![sp("other", "s", 3, "OTHERUSERTEXT")])?;
    assert_eq!(testing::read_back(&st)?.len(), 1);
    let purge = st.purge_deleted()?;
    assert_eq!(purge.segments_with_deleted, 0);
    let holding: Vec<PathBuf> = all_files(&d).into_iter().filter(|f| holds(&f.1, WORD) || holds(&f.1, b"carol.secret")).map(|f| f.0).collect();
    assert!(holding.is_empty(), "after the delete and the purge these files hold text of the user: {holding:?}");
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

// ---------------------------------------------------------------- after the second review of change 3a-1

/// A value that is `levels` levels deep: lists in lists around a number. (A list or an object is one level; a
/// number, a text, `true`, `null` is none.)
fn nested(levels: usize) -> serde_json::Value {
    (0..levels).fold(serde_json::json!(0), |v, _| serde_json::Value::Array(vec![v]))
}

/// A span whose `attributes` are `a` levels deep and whose `events` are `e` levels deep (0: not set).
fn deep(id: &str, a: usize, e: usize) -> Span {
    let mut s = sp("deep", id, 1, "deep");
    s.attributes = (a > 0).then(|| serde_json::json!({ "k": nested(a - 1) }));
    s.events = (e > 0).then(|| nested(e));
    s
}

/// One depth rule for the JSON values of a span, where a span is accepted: 64 levels (`MAX_JSON_DEPTH`). A span
/// with 64 levels in its attributes and in its events is stored and comes back, also from a replay of the write
/// log after a crash, for each durability, with pieces off and on. A span with 65 is refused BEFORE the log, with
/// an error that names the field and the limit, and the batch it is in is refused whole.
///
/// Before the rule a span with 125 levels was accepted and its `Disk` write answered, and after a crash the store
/// did not open ("record 1 is whole but cannot be read (recursion limit exceeded)"): a record of the log adds
/// levels of its own around a span, and the reader of JSON stops at 128. That was so on `main` too.
#[test]
fn a_span_nested_deeper_than_64_levels_is_refused_before_the_log() -> Result<()> {
    let _together = together();
    assert_eq!(MAX_JSON_DEPTH, 64);
    for (durability, name) in [(Durability::Disk, "disk"), (Durability::Os, "os"), (Durability::None, "none")] {
        for cut in [false, true] {
            let ctx = format!("{name}, cut {cut}");
            let d = dir(&format!("depth-{name}-{cut}"));
            testing::READ_BACK.set(cut);
            let st = Store::open(&d, Options { pieces: cut, ..opts(durability) })?;
            let fits = vec![deep("fits", 64, 64), deep("flat", 1, 1), deep("none", 0, 0)];
            st.write(fits.clone())?;
            let logged = record_bytes(&d, "wal") + record_bytes(&d, "spool");
            // What the store did before: it took the span, and then could not read its own log.
            if st.write(vec![deep("too-deep", 125, 0)]).is_ok() {
                let stopped = d.with_extension("stopped");
                let _ = std::fs::remove_dir_all(&stopped);
                copy_dir(&d, &stopped);
                let opened = Store::open(&stopped, Options { pieces: cut, ..opts(durability) }).map(|st| st.span_count());
                panic!("{ctx}: a span with attributes 125 levels deep was accepted; the store after a crash: {opened:?}");
            }
            for (bad, field) in [(deep("a", 65, 0), "attributes"), (deep("e", 0, 65), "events"), (deep("both", 200, 200), "attributes")] {
                for replace in [false, true] {
                    let batch = vec![deep("ok", 3, 3), bad.clone()];
                    let e = err(if replace { st.upsert(batch) } else { st.write(batch) });
                    assert!(e.contains("invalid span") && e.contains(field) && e.contains("64 levels"), "{ctx}: {field}: {e}");
                }
                assert!(err(bad.validate()).contains("64 levels"), "{ctx}: `Span::validate` does not have the rule");
            }
            assert_eq!(record_bytes(&d, "wal") + record_bytes(&d, "spool"), logged, "{ctx}: a refused span is in the log");
            assert!(deep("fits", 64, 64).validate().is_ok());
            // After a crash (a log: the copy applies it again), and after a commit and a reopen.
            if durability != Durability::None {
                let stopped = d.with_extension("stopped");
                let _ = std::fs::remove_dir_all(&stopped);
                copy_dir(&d, &stopped);
                let again = Store::open(&stopped, Options { pieces: cut, ..opts(durability) }).map_err(|e| Error::InvalidQuery(format!("{ctx}: the store does not open after a crash: {e}")))?;
                assert!(again.get_trace("deep")? == fits, "{ctx}: the spans after a crash are not the spans that were written");
                again.close()?;
                std::fs::remove_dir_all(&stopped)?;
            }
            st.close()?;
            let st = Store::open(&d, Options { pieces: cut, ..opts(durability) })?;
            assert!(st.get_trace("deep")? == fits, "{ctx}: the spans after a reopen are not the spans that were written");
            assert_eq!(st.get_span("deep", "ok")?, None, "{ctx}: a span of a refused batch is in the store");
            st.close()?;
            std::fs::remove_dir_all(&d)?;
        }
    }
    Ok(())
}

/// One record of the write log, as a store appends it: `len u32 | crc32 u32 | seq u64 | JSON`.
fn log_record(seq: u64, json: &str) -> Vec<u8> {
    let mut rec = Vec::new();
    rec.extend_from_slice(&(json.len() as u32).to_le_bytes());
    rec.extend_from_slice(&crc32fast::hash(json.as_bytes()).to_le_bytes());
    rec.extend_from_slice(&seq.to_le_bytes());
    rec.extend_from_slice(json.as_bytes());
    rec
}

/// The depth rule is for a span that comes in. A record that an OLDER build wrote, from before the rule, with a
/// deeper span, is in a write log: the store must apply it again as it is. A check at the replay would stop the
/// open of a store that was good. And the span must come back WITH its attributes and its events, from the
/// replay, from the stored document after a commit and a reopen, and in an export line: a reader that gives a
/// span with no events would be a wrong answer with no word.
///
/// How deep: the reader of JSON reads 127 levels. A store with no pieces reads a record whole: a span of 123
/// levels (its record is 127). A store that has or makes pieces reads a record span by span: a span of 126 levels,
/// the deepest that an older build took as JSON (a package call, a request, an import line). One level more is
/// the error of `main`, "record N is whole but cannot be read": so a store of an older build with a span of 124 to
/// 126 levels in its log does not open after a crash when it has no pieces, as with the code of `main` (`4adb084`).
#[test]
fn a_record_of_an_older_build_with_a_deeper_value_still_replays() -> Result<()> {
    let _together = together();
    for (cut, levels, read) in [(false, 100, true), (false, 123, true), (false, 124, false), (false, 126, false), (true, 100, true), (true, 126, true), (true, 127, false)] {
        let ctx = format!("pieces {cut}, {levels} levels");
        let old = deep("old", levels, levels);
        assert!(err(old.validate()).contains("64 levels"));
        let d = dir(&format!("depth-old-{cut}-{levels}"));
        testing::READ_BACK.set(false);
        Store::open(&d, Options { pieces: false, ..opts(Durability::Os) })?.close()?;
        // The record of `write([old, plain])` as every build writes it, and one of an `upsert` after it.
        let plain = sp("deep", "plain", 2, "plain");
        let batch = |replace: bool, spans: &[&Span]| format!(r#"{{"Spans":{{"replace":{replace},"spans":[{}]}}}}"#, spans.iter().map(|s| serde_json::to_string(s).unwrap()).collect::<Vec<_>>().join(","));
        let log = [log_record(1, &batch(false, &[&old, &plain])), log_record(2, &batch(true, &[&old]))].concat();
        let empty: Vec<String> = files(&d, "wal").into_iter().filter(|f| f.1.is_empty()).map(|f| f.0).collect();
        assert_eq!(empty, ["00000000000000000001.log"], "the store left another log file than the test thinks");
        std::fs::write(d.join("wal").join(&empty[0]), log)?;
        testing::READ_BACK.set(cut);
        let st = match Store::open(&d, Options { pieces: cut, ..opts(Durability::Os) }) {
            Ok(st) if read => st,
            Ok(_) => panic!("{ctx}: a record that the reader of JSON does not read was applied"),
            Err(e) if read => panic!("{ctx}: a record of an older build stops the open: {e}"),
            Err(e) => {
                assert!(e.to_string().contains("record 1 is whole but cannot be read (recursion limit exceeded"), "{ctx}: {e}");
                std::fs::remove_dir_all(&d)?;
                continue;
            }
        };
        let whole = [old.clone(), plain];
        assert!(st.get_trace("deep")? == whole, "{ctx}: the record was not applied as it is");
        // New writes have the rule.
        assert!(err(st.write(vec![deep("new", 65, 0)])).contains("64 levels"));
        // After a commit and a reopen the span comes from its stored document: the same span, with its events, in
        // `get_trace`, in `get_span` and in an export line.
        st.commit()?;
        st.close()?;
        testing::READ_BACK.set(false);
        let st = Store::open(&d, Options { pieces: cut, ..opts(Durability::Os) })?;
        assert!(st.get_trace("deep")? == whole, "{ctx}: the span of the stored document is not the span of the record");
        let one = st.get_span("deep", "old")?.expect("the span is gone");
        assert!(one.events == old.events && one.events.is_some() && one.attributes == old.attributes, "{ctx}: the events or the attributes of the stored span");
        let lines: Vec<String> = st.export(&ExportQuery::default())?.collect::<Result<_>>()?;
        let events = serde_json::to_string(old.events.as_ref().unwrap()).unwrap();
        assert!(lines.iter().any(|l| l.contains(&events)), "{ctx}: no export line has the events of the span");
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// The child half of `a_delete_filter_nested_too_deep_is_refused_before_the_log`.
#[test]
fn a_delete_filter_nested_too_deep_child() -> Result<()> {
    let Ok(d) = std::env::var("MAGPIE_REFERENCES_DEEP_FILTER") else { return Ok(()) };
    let st = Store::open(Path::new(&d), Options { pieces: false, ..opts(Durability::Os) })?;
    let mut s = sp("kept", "s", 1, "kept");
    s.user_id = Some("u".into());
    st.write(vec![s])?;
    st.commit()?;
    // "not not .. not (user u)", 126 times: an even number, so the filter is "user u".
    let mut filter = TraceFilter { user_id: Some("u".into()), ..Default::default() };
    for _ in 0..126 {
        filter = TraceFilter { not: Some(Box::new(filter)), ..Default::default() };
    }
    // The process stops between the two commits of the delete: its record is in the log, and the next open reads it.
    testing::ABORT_IN_DELETE.store(true, Relaxed);
    let _ = st.delete_traces(&DeleteTraces::Filter(filter));
    std::process::abort();
}

/// A delete by filter is a record of the write log too, and a filter is a tree. A filter 126 levels deep was
/// taken, its record was appended, and a store that stopped before the commit of the delete could not read its
/// log again. The rule of a filter (32 levels, tests/depth.rs): a deeper delete is refused before the log.
#[test]
fn a_delete_filter_nested_too_deep_is_refused_before_the_log() -> Result<()> {
    let d = dir("depth-filter");
    child("a_delete_filter_nested_too_deep_child", "MAGPIE_REFERENCES_DEEP_FILTER", &d)?;
    let _together = together();
    testing::READ_BACK.set(false);
    let st = Store::open(&d, Options { pieces: false, ..opts(Durability::Os) }).map_err(|e| Error::InvalidQuery(format!("a delete by a deep filter was accepted, and the store does not open after a crash: {e}")))?;
    assert_eq!(st.get_trace("kept")?.len(), 1, "the delete was refused, so the trace is there");
    let level = |n: usize| (0..n).fold(TraceFilter { user_id: Some("u".into()), ..Default::default() }, |f, _| TraceFilter { not: Some(Box::new(f)), ..Default::default() });
    let logged = record_bytes(&d, "wal");
    let e = err(st.delete_traces(&DeleteTraces::Filter(level(126))));
    assert!(e.contains("32 levels"), "{e}");
    assert_eq!(record_bytes(&d, "wal"), logged, "a refused delete is in the log");
    // A filter of some levels is a delete as before.
    assert_eq!(st.delete_traces(&DeleteTraces::Filter(level(20)))?.traces_deleted, 1);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// D99, the third case: the first try of a read-back gets wrong bytes, and the second try, with a new file handle,
/// reads the span. The span is returned, the second try is counted, there is NO mark, and the store goes on.
#[test]
fn wrong_bytes_then_a_good_read_give_the_span() -> Result<()> {
    let _together = together();
    for (durability, sub) in [(Durability::Os, "wal"), (Durability::None, "spool")] {
        let d = dir(&format!("wrong-then-good-{sub}"));
        testing::WRONG_READS.set(1);
        let st = open(&d, opts(durability), false);
        testing::WRONG_READS.set(0);
        let st = st?;
        st.write(vec![sp("a", "s", 1, "one")])?;
        st.write(vec![sp("b", "s", 2, "two"), sp("b", "t", 3, "three")])?;
        let back = testing::read_back(&st)?;
        assert!(back == [sp("a", "s", 1, "one"), sp("b", "s", 2, "two"), sp("b", "t", 3, "three")], "{sub}: the spans read back are not the spans written");
        assert_eq!(testing::read_back_counts(&st)[5], 1, "{sub}: one read was tried a second time");
        assert!(!d.join("wal/DAMAGED").exists(), "{sub}: a read that was good at the second try left the mark");
        st.write(vec![sp("c", "s", 4, "four")])?;
        st.commit()?;
        assert_eq!(st.span_count(), 4);
        st.close()?;
        open(&d, opts(durability), true)?.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}
