//! A full disk (the user review of 2026-12-04, F2 and F3; docs/agent-storage.md "A full disk"). The reserve: a store
//! refuses new spans and scores, before their record, while its volume has less free space than
//! `Options::min_free_bytes`; its writer stays alive, and what makes room still runs. And the hard case, with the
//! reserve off: a write that fails on a disk that is really full fails the writer, and the next open has every
//! accepted write.
//!
//! The first tests set the free space that a store sees (`testing::free_bytes`), so they run on every system. The
//! tests at the end fill a small disk image for real (`hdiutil`: macOS only).

use std::path::{Path, PathBuf};

use magpiedb::*;

mod folder;
use folder::{copy_dir, files};

fn dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
    let d = std::env::temp_dir().join(format!("magpie-disk-space-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

const MIB: u64 = 1 << 20;

fn opts(durability: Durability) -> Options {
    Options { commit_interval: None, durability, min_free_bytes: Some(MIB), ..Default::default() }
}

fn sp(trace: &str, id: &str, at: i64, user: &str, input: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.output, s.ended_at, s.user_id) = (input.to_string(), "bye".to_string(), Some(at + 1), Some(user.to_string()));
    s
}

fn ids(st: &Store) -> Vec<String> {
    let mut ids: Vec<String> = st.find_traces(&TraceQuery { limit: 100, ..Default::default() }).unwrap().traces.into_iter().map(|t| t.trace_id).collect();
    ids.sort();
    ids
}

/// Is this the error of a write that the reserve refused?
fn full(r: &Result<usize>) -> bool {
    matches!(r, Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::StorageFull && e.to_string().starts_with("DISK_FULL: "))
}

/// The bytes of every file of `wal/`.
fn log(d: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    files(&magpiedb::testing::live(&d).join("wal")).into_iter().collect()
}

/// Under the reserve a store refuses NEW DATA and nothing else. `write`, `upsert` and `write_scores` give the
/// error `DISK_FULL` and put nothing in the write log. Every call that makes room, or that holds no new data, still
/// works: queries, `commit`, `delete_trace`, `delete_traces`, `drop_before`, `purge_deleted`. The writer does not
/// fail. With room again the next write passes: nothing has to recover. With a log on disk, in the page cache, and
/// with no log.
#[test]
fn under_the_reserve_new_data_is_refused_and_nothing_else() -> Result<()> {
    for durability in [Durability::Disk, Durability::Os, Durability::None] {
        let ctx = format!("{durability:?}");
        let d = dir("reserve");
        let st = Store::open(&d, opts(durability))?;
        st.write(vec![sp("old", "s", 1_000, "ann", "hello old"), sp("a", "s", 4_000_000, "ann", "hello ann"), sp("b", "s", 4_000_001, "bob", "hello bob")])?;
        st.write_scores(vec![Score::new("a", "quality", 0.5, 4_000_002)])?;
        st.write(vec![sp("c", "s", 4_000_003, "carl", "hello carl")])?; // accepted, in no commit
        assert_eq!(st.health(), Health::Ok, "{ctx}");
        // The volume has 1,000 bytes free: under the reserve of 1 MiB.
        testing::free_bytes(&st, Some(1_000));
        assert_eq!(st.health(), Health::LowSpace { free: 1_000, min: MIB }, "{ctx}");
        let before = log(&d);
        for (what, got) in [
            ("write", st.write(vec![sp("d", "s", 4_000_004, "dan", "hello dan")])),
            ("upsert", st.upsert(vec![sp("a", "s", 4_000_000, "ann", "changed")])),
            ("write_scores", st.write_scores(vec![Score::new("b", "quality", 0.9, 4_000_005)])),
        ] {
            assert!(full(&got), "{ctx}: {what} under the reserve must give DISK_FULL, got {got:?}");
        }
        assert!(log(&d) == before, "{ctx}: a refused write changed the write log");
        // A write of nothing is not new data.
        assert_eq!((st.write(Vec::new())?, st.write_scores(Vec::new())?), (0, 0), "{ctx}");
        // The store works: the commit of what was accepted, queries, and every call that makes room.
        st.commit()?;
        assert_eq!(ids(&st), ["a", "b", "c", "old"], "{ctx}");
        assert_eq!(st.count(&Filter { text: Some(Text::words("hello")), ..Default::default() })?, 4, "{ctx}");
        st.delete_trace("c")?;
        assert_eq!(st.delete_traces(&DeleteTraces::UserId("bob".into()))?.traces_deleted, 1, "{ctx}");
        assert_eq!(st.drop_before(3_600_000)?.spans_dropped, 1, "{ctx}");
        assert_eq!(st.purge_deleted()?.segments_with_deleted, 0, "{ctx}");
        assert_eq!((ids(&st), st.get_scores("a")?.len()), (vec!["a".to_string()], 1), "{ctx}");
        assert_eq!(st.health(), Health::LowSpace { free: 1_000, min: MIB }, "{ctx}: the writer must not fail");
        // One byte under the reserve is under it. The reserve itself is room for nothing new: a write needs the
        // reserve and the room of its own bytes (its record and its commit; a small span counts about 4 KB).
        testing::free_bytes(&st, Some(MIB - 1));
        assert!(full(&st.write(vec![sp("d", "s", 4_000_004, "dan", "hello dan")])), "{ctx}");
        testing::free_bytes(&st, Some(MIB));
        assert!(full(&st.write(vec![sp("d", "s", 4_000_004, "dan", "hello dan")])), "{ctx}");
        assert_eq!(st.refused_writes(), 5, "{ctx}");
        // While a write of the size of the last refused one would be refused, the store says that it is low.
        assert_eq!(st.health(), Health::LowSpace { free: MIB, min: MIB }, "{ctx}");
        // With room the store says so by itself (no write has to pass first), and the write passes.
        testing::free_bytes(&st, Some(MIB + (64 << 10)));
        assert_eq!((st.health(), st.write(vec![sp("d", "s", 4_000_004, "dan", "hello dan")])?), (Health::Ok, 1), "{ctx}");
        st.write_scores(vec![Score::new("d", "quality", 0.9, 4_000_005)])?;
        st.close()?;
        let st = Store::open(&d, opts(durability))?;
        assert_eq!((ids(&st), st.get_scores("d")?.len()), (vec!["a".to_string(), "d".to_string()], 1), "{ctx}: after a reopen");
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// The reserve is what an open needs: a store that stopped with accepted writes in its log opens while the volume
/// is under the reserve. The open applies the log again and commits (in the reserve), the store reads, deletes and
/// drops, and it refuses new data until there is room.
#[test]
fn a_store_opens_and_makes_room_under_the_reserve() -> Result<()> {
    let (d, copy) = (dir("open"), dir("open-copy"));
    let st = Store::open(&d, opts(Durability::Disk))?;
    st.write(vec![sp("a", "s", 4_000_000, "ann", "hello ann")])?;
    st.commit()?;
    st.write(vec![sp("b", "s", 4_000_001, "bob", "hello bob")])?; // in the log, in no commit
    copy_dir(&d, &copy); // the folder that a stop right now leaves
    let _ = std::fs::remove_file(copy.join(".magpie-writer.lock"));
    st.close()?;
    testing::FREE_BYTES.set(Some(1_000)); // the store that this thread opens next sees a volume with 1,000 bytes free
    let st = Store::open(&copy, opts(Durability::Disk))?;
    testing::FREE_BYTES.set(None);
    assert_eq!((st.health(), ids(&st)), (Health::LowSpace { free: 1_000, min: MIB }, vec!["a".to_string(), "b".to_string()]));
    assert!(full(&st.write(vec![sp("c", "s", 4_000_002, "carl", "hello carl")])));
    assert_eq!(st.delete_traces(&DeleteTraces::UserId("ann".into()))?.traces_deleted, 1);
    testing::free_bytes(&st, None); // the real volume: it has room
    assert_eq!((st.health(), st.write(vec![sp("c", "s", 4_000_002, "carl", "hello carl")])?), (Health::Ok, 1));
    st.close()?;
    std::fs::remove_dir_all(&copy)?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The room of what waits. A write that was accepted and is in no commit yet still needs room for its commit, so
/// it counts against the next write: with 3.5 MiB free and a reserve of 1 MiB, a first span of 512 KiB passes (it
/// needs the reserve and four times its bytes, for its record and for its commit: 3 MiB), and a second one is
/// refused while the first one waits (1 MiB, 1.5 MiB for the commit of the 512 KiB that wait, and 2 MiB: 4.5 MiB),
/// and passes after the commit. (Without this part of the rule a store took writes until the commit of what it had accepted
/// had no room, and its writer failed: F98.)
#[test]
fn an_accepted_write_keeps_room_for_its_commit() -> Result<()> {
    let d = dir("pending");
    let st = Store::open(&d, opts(Durability::Os))?;
    testing::free_bytes(&st, Some(3 * MIB + MIB / 2));
    let text = "word ".repeat((512 << 10) / 5);
    assert_eq!(st.write(vec![sp("a", "s", 1, "ann", &text)])?, 1);
    let second = st.write(vec![sp("b", "s", 2, "bob", &text)]);
    assert!(full(&second), "512 KiB wait for their commit: 3.5 MiB are not room for 512 KiB more, got {second:?}");
    // Also when the writer thread has taken the first span out of its queue and handed it to the index.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while testing::pending_bytes(&st)[0] != 0 {
        assert!(std::time::Instant::now() < until, "the writer thread did not take the span: {:?}", testing::pending_bytes(&st));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(testing::pending_bytes(&st)[1] >= 512 << 10, "{:?}", testing::pending_bytes(&st));
    let second = st.write(vec![sp("b", "s", 2, "bob", &text)]);
    assert!(full(&second), "512 KiB are in the index and in no commit: 3.5 MiB are not room for 512 KiB more, got {second:?}");
    assert_eq!(st.health(), Health::LowSpace { free: 3 * MIB + MIB / 2, min: MIB }, "a write of that size would still be refused");
    st.commit()?;
    assert_eq!(st.health(), Health::Ok, "after the commit nothing waits");
    assert_eq!(st.write(vec![sp("b", "s", 2, "bob", &text)])?, 1);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// Merges wait for room (D-FULL-h). A merge writes its whole new segment before the old ones go, so a merge that
/// starts under the reserve can fill the disk and take the room of the commits. With the reserve and not one byte
/// more, thirteen commits of one span each leave thirteen segments (with room the rule joins eight neighbours).
/// With room again the merges start by themselves at the next commit.
#[test]
fn under_the_reserve_no_merge_starts() -> Result<()> {
    let d = dir("merges");
    let st = Store::open(&d, opts(Durability::Os))?;
    let segments = |st: &Store| st.segments().unwrap().iter().filter(|s| s.index == "spans").count();
    let one_more = |n: i64, free_at_the_commit: Option<u64>| -> Result<()> {
        testing::free_bytes(&st, Some(64 * MIB)); // room for the write
        st.write(vec![sp(&format!("t{n}"), "s", 4_000_000 + n, "ann", "hello")])?;
        testing::free_bytes(&st, free_at_the_commit); // the rule looks for merges in the commit
        st.commit().map(drop)
    };
    for n in 0..12 {
        one_more(n, Some(MIB))?;
    }
    // A merge of eight segments of one span each, had one started, has ended by now. The next commit shows the
    // segments as they are (a store looks at its segments again in a commit).
    std::thread::sleep(std::time::Duration::from_secs(1));
    one_more(12, Some(MIB))?;
    assert_eq!((segments(&st), &testing::pending_bytes(&st)[2..]), (13, &[0, 0][..]), "a merge started with no room for it");
    // The real volume: it has room.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let mut commits = 13;
    while segments(&st) >= commits as usize {
        assert!(std::time::Instant::now() < until, "with room again no merge ran: {} segments after {commits} commits", segments(&st));
        one_more(commits, None)?;
        commits += 1;
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(ids(&st).len(), commits as usize);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The number of segments that the last commit of an index names (its `meta.json`). A merge that has ended is
/// there at once. `Store::segments` shows it only after the next commit of the store.
fn committed_segments(index: &Path) -> usize {
    let meta: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(magpiedb::testing::live(&index).join("meta.json")).unwrap()).unwrap();
    meta["segments"].as_array().unwrap().len()
}

/// A merge that has ended gives its room back (the review of 99dd8a2, M1). Eight commits of one span each: the rule
/// joins the eight segments into one. Tantivy then asks the rule with an EMPTY list (it does not give a rule one
/// segment that has no deleted document: segment_updater.rs `consider_merge_options`). The rule kept the bytes of
/// the merge that it knew last, so the store counted twice the bytes of segments that were gone, for as long as
/// no commit came: a write with room above the reserve was refused (`DISK_FULL`), and the health said `LowSpace`.
#[test]
fn a_finished_merge_must_give_back_its_room() -> Result<()> {
    let d = dir("merge-ends");
    let st = Store::open(&d, opts(Durability::Os))?;
    for n in 0..8 {
        let words: String = (0..400).map(|i| format!("word{n}x{i} ")).collect();
        st.write(vec![sp(&format!("t{n}"), "s", 4_000_000 + n, "ann", &words)])?;
        st.commit()?;
    }
    // The merge of the span index has ended: its commit names one segment.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while committed_segments(&d) != 1 {
        assert!(std::time::Instant::now() < until, "the merge did not end: {} span segments", committed_segments(&d));
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // Tantivy asks the rule right after it has written that commit. (The traces index can merge too: wait for both.)
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while testing::pending_bytes(&st)[2..] != [0, 0] && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let pending = testing::pending_bytes(&st);
    println!("after the merge: {} span segments, {} traces segments, pending {pending:?}", committed_segments(&d), committed_segments(&magpiedb::testing::live(&d).join("traces")));
    assert_eq!(&pending[2..], &[0, 0], "a merge that has ended still holds room: {pending:?}");
    // The reserve and 32 KiB more: room for a small write when nothing waits.
    testing::free_bytes(&st, Some(MIB + (32 << 10)));
    assert_eq!(st.health(), Health::Ok);
    assert_eq!(st.write(vec![sp("after", "s", 4_000_100, "ann", "hello")])?, 1);
    st.commit()?;
    assert_eq!(ids(&st).len(), 9);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// Scores count as what they are (the review of 99dd8a2, M2). A score counted as 256 bytes, whatever its comment
/// held, and as nothing once it was accepted. (1) Its text: 8 KiB above the reserve are no room for a score with a
/// comment of more than 1 MiB, and they are room for a small one. (2) Its commit: as for a span
/// (`an_accepted_write_keeps_room_for_its_commit`), a score of 512 KiB that waits for its commit counts against the
/// next write, of scores and of spans, until the commit. With a write log (the bytes of its record) and with none.
#[test]
fn scores_must_count_their_text_and_pending_commit() -> Result<()> {
    for durability in [Durability::Os, Durability::None] {
        let ctx = format!("{durability:?}");
        let d = dir("scores");
        let st = Store::open(&d, opts(durability))?;
        let score = |trace: &str, bytes: usize| {
            let mut s = Score::new(trace, "quality", 1.0, 4_000_000);
            s.comment = Some("synthetic comment ".repeat(bytes / 18));
            s
        };
        testing::free_bytes(&st, Some(MIB + (8 << 10)));
        let before = log(&d);
        let big = st.write_scores(vec![score("t", 18 * 65_536)]);
        assert!(full(&big), "{ctx}: a score of 1.1 MiB with 8 KiB above the reserve must give DISK_FULL, got {big:?}");
        assert!(log(&d) == before, "{ctx}: a refused score changed the write log");
        assert_eq!((st.write_scores(vec![Score::new("t", "quality", 1.0, 4_000_001)])?, st.health()), (1, Health::Ok), "{ctx}: a small score has room");
        st.commit()?;
        // (2) 3.5 MiB free, a reserve of 1 MiB: the first score of 512 KiB passes (four times its bytes: 2 MiB).
        testing::free_bytes(&st, Some(3 * MIB + MIB / 2));
        assert_eq!(st.write_scores(vec![score("a", 512 << 10)])?, 1, "{ctx}");
        let pending = testing::pending_bytes(&st);
        assert!(pending[0] + pending[1] >= 512 << 10, "{ctx}: an accepted score of 512 KiB counts as {pending:?}");
        let second = st.write_scores(vec![score("b", 512 << 10)]);
        assert!(full(&second), "{ctx}: 512 KiB of scores wait for their commit: 3.5 MiB are not room for 512 KiB more, got {second:?}");
        // Also when the writer thread has taken the score out of its queue and handed it to the index.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while testing::pending_bytes(&st)[0] != 0 {
            assert!(std::time::Instant::now() < until, "{ctx}: the writer thread did not take the score: {:?}", testing::pending_bytes(&st));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(testing::pending_bytes(&st)[1] >= 512 << 10, "{ctx}: a score of 512 KiB in the index and in no commit counts as {:?}", testing::pending_bytes(&st));
        let second = st.write_scores(vec![score("b", 512 << 10)]);
        assert!(full(&second), "{ctx}: 512 KiB of scores are in the index and in no commit: 3.5 MiB are not room for 512 KiB more, got {second:?}");
        let span = st.write(vec![sp("b", "s", 2, "bob", &"word ".repeat((512 << 10) / 5))]);
        assert!(full(&span), "{ctx}: nor for a span of 512 KiB, got {span:?}");
        assert!(matches!(st.health(), Health::LowSpace { .. }), "{ctx}: {:?}", st.health());
        st.commit()?;
        assert_eq!(st.health(), Health::Ok, "{ctx}: after the commit nothing waits");
        assert_eq!(st.write_scores(vec![score("b", 512 << 10)])?, 1, "{ctx}");
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// The room of a write is never less than its record in the write log (found with M2 of the review of 99dd8a2: the
/// same hole, for spans). A span counts its input, its output and its error; its record has its attributes and its
/// events too. A span with 1 MiB of attributes counted as 4 KB: with 64 KiB above the reserve it was taken, and
/// its record of 1 MiB went into the log.
#[test]
fn the_room_of_a_write_is_never_less_than_its_record() -> Result<()> {
    let d = dir("record");
    let st = Store::open(&d, opts(Durability::Os))?;
    testing::free_bytes(&st, Some(MIB + (64 << 10)));
    let mut big = sp("a", "s", 4_000_000, "ann", "hello");
    big.attributes = Some(serde_json::json!({ "blob": "synthetic value ".repeat(65_536) }));
    let before = log(&d);
    let got = st.write(vec![big]);
    assert!(full(&got), "a span with a record of 1 MiB and 64 KiB above the reserve must give DISK_FULL, got {got:?}");
    assert!(log(&d) == before, "a refused span changed the write log");
    assert_eq!(st.write(vec![sp("b", "s", 4_000_001, "bob", "hello")])?, 1, "a small span has room");
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A large write of a load with no log: its record goes into the spool after the call has returned (store/ahead.rs). So the
/// call asks for the room of the whole record, with its attributes and events, and for the records of the writes before it
/// that are not on the disk yet. A write that is refused fails nothing.
#[test]
fn a_large_write_of_a_load_asks_for_the_room_of_the_records_that_wait() -> Result<()> {
    let d = dir("ahead");
    let load = testing::BulkLimits { workers: 2, text_bytes: 1 << 40, held_bytes: 1 << 30, heap_bytes: 256 << 20, start_bytes: 0, commit_text: 1 << 40, commit_facts: 1 << 40, pieces_bytes: 0, commit_log: 1 << 40, max_wait_ms: 10_000, slow_ms: 0, fail_group: 0 };
    testing::BULK.set(Some(load));
    let st = Store::open(&d, Options { pieces: true, ..opts(Durability::None) })?;
    testing::BULK.set(None);
    st.write(vec![sp("p", "s", 1, "ann", "hello")])?;
    testing::read_back(&st)?; // the load is on
    let large = |id: &str, bytes: usize| sp("a", id, 2, "ann", &"word ".repeat(bytes / 5 + 1));
    testing::FAIL_AHEAD.set(testing::SLOW_AHEAD); // half a second before each write
    let mut heavy = large("s0", 512 << 10);
    heavy.attributes = Some(serde_json::json!({ "blob": "synthetic value ".repeat(1 << 18) }));
    testing::free_bytes(&st, Some(4 * MIB));
    let got = st.write(vec![heavy]);
    testing::FAIL_AHEAD.set(0);
    assert!(full(&got), "a record of 4.5 MiB, and 3 MiB above the reserve, got {got:?}");
    // 1 MiB of text counts 1.25 with its cuts, and needs 4 times that: its record, and 3 for its commit. The next one needs 5 of
    // its own, 3.75 and the record (1) for the first, and with the reserve that is 10.75. (When the record of the first is on
    // the disk, the disk has less free: not this one.)
    testing::free_bytes(&st, Some(10 * MIB + MIB / 4));
    assert_eq!(st.write(vec![large("s1", 1 << 20)])?, 1);
    let got = st.write(vec![large("s2", 1 << 20)]);
    assert!(full(&got), "the record of the write before is not on the disk yet, got {got:?}");
    testing::read_back(&st)?;
    assert_eq!(st.write(vec![large("s2", 1 << 20)])?, 1, "the record of the write before is on the disk");
    st.commit()?;
    assert_eq!((st.health(), st.span_count()), (Health::Ok, 3));
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A write that goes to the thread next to the caller is let in with the number that it then counts, its cuts too. So a store
/// that took a write has room for it: with the same free space it does not say `LowSpace` right after.
#[test]
fn a_large_write_of_a_load_is_let_in_with_what_it_counts() -> Result<()> {
    let d = dir("ahead-counts");
    let load = testing::BulkLimits { workers: 2, text_bytes: 1 << 40, held_bytes: 1 << 30, heap_bytes: 256 << 20, start_bytes: 0, commit_text: 1 << 40, commit_facts: 1 << 40, pieces_bytes: 0, commit_log: 1 << 40, max_wait_ms: 10_000, slow_ms: 0, fail_group: 0 };
    testing::BULK.set(Some(load));
    let st = Store::open(&d, Options { pieces: true, ..opts(Durability::None) })?;
    testing::BULK.set(None);
    st.write(vec![sp("p", "s", 1, "ann", "hello")])?;
    testing::read_back(&st)?; // the load is on
    testing::FAIL_AHEAD.set(testing::SLOW_AHEAD); // half a second before the write: nothing of it is on the disk yet
    let large = sp("a", "s", 2, "ann", &"word ".repeat(1 << 18));
    // The least free space with which the store takes it, in steps of 32 KiB.
    let mut free = 4 * MIB;
    loop {
        testing::free_bytes(&st, Some(free));
        match st.write(vec![large.clone()]) {
            got if full(&got) => free += 32 << 10,
            got => break assert_eq!(got?, 1),
        }
    }
    testing::FAIL_AHEAD.set(0);
    assert_eq!(st.health(), Health::Ok, "with {free} bytes free, right after the write");
    assert!(free > 4 * MIB && free < 16 * MIB, "{free}");
    st.commit()?;
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The room of an open has the reserve of the store, not 5% of the volume (the review of 99dd8a2, M3). The owner
/// of a store that cannot write asks `open_room` before it opens the store again. It asked for 5% of the whole
/// volume with no upper limit: on a volume of 1 TiB a server waited for 51 GiB free, while a start of the same
/// server needs the reserve only (at most 1 GiB by default). A folder with no write log needs the reserve and
/// nothing more: the default one (5% of the volume, at least 16 MiB, at most 1 GiB), the one that was asked for,
/// and 1 MiB when it is off.
#[test]
fn the_reopen_reserve_must_keep_the_default_cap() -> Result<()> {
    let d = dir("reopen-cap");
    let (_, total) = testing::volume(&d).unwrap();
    let need = |min_free: Option<u64>| internals::open_room(&d, min_free).unwrap().1;
    println!("a volume of {total} bytes: by default the open needs {}, with a reserve of 1 MiB {}, with none {}", need(None), need(Some(MIB)), need(Some(0)));
    assert_eq!(need(None), (total / 20).clamp(16 << 20, 1 << 30), "the default reserve, with its upper limit (a volume of {total} bytes)");
    assert_eq!(need(Some(MIB)), MIB, "a reserve that was asked for is taken as it is (a volume of {total} bytes)");
    assert_eq!(need(Some(64 * MIB)), 64 * MIB);
    assert_eq!(need(Some(0)), MIB, "with no reserve: 1 MiB");
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// An open removes the segment files that no commit names FIRST: before it makes a reader or an index writer, and
/// without the locks of Tantivy (each is a file that must be made). On a volume with not one block free those files
/// are the room for the rest of the open, and no file can be made there before they go (seen on a disk image: the
/// open stopped at the lock file, with 11 MB of such files on a volume of 40 MB). A test cannot make that state of
/// a volume every time, so here the lock files cannot be made for another reason, on every system: each of their
/// names is a folder. The open fails, and the files of no commit are gone all the same. With the names free again
/// the store opens with what it had.
#[test]
fn an_open_removes_the_files_of_no_commit_before_it_makes_a_file() -> Result<()> {
    let d = dir("first");
    let st = Store::open(&d, opts(Durability::Os))?;
    st.write(vec![sp("a", "s", 4_000_000, "ann", "hello ann"), sp("b", "s", 4_000_001, "bob", "hello bob")])?;
    st.commit()?;
    st.close()?;
    let folders = [magpiedb::testing::live(&magpiedb::testing::live(&d)), magpiedb::testing::live(&d).join("traces")];
    // A segment file that no commit names, as a commit that did not end leaves it, in each index.
    let stray: Vec<PathBuf> = folders.iter().map(|f| magpiedb::testing::live(&f).join(format!("{:032x}.store", 0xfeed_u64))).collect();
    for s in &stray {
        std::fs::write(s, vec![7u8; 64 << 10])?;
    }
    let locks: Vec<PathBuf> = folders.iter().flat_map(|f| [f.join(".tantivy-meta.lock"), f.join(".tantivy-writer.lock")]).collect();
    for l in &locks {
        let _ = std::fs::remove_file(l);
        std::fs::create_dir(l)?;
    }
    let got = Store::open(&d, opts(Durability::Os));
    assert!(got.is_err(), "an open that cannot make the lock files of Tantivy must fail");
    drop(got);
    for s in &stray {
        assert!(!s.exists(), "{}: a file of no commit is still there after an open that could make no lock file", s.display());
    }
    for l in &locks {
        std::fs::remove_dir(l)?;
    }
    let st = Store::open(&d, opts(Durability::Os))?;
    assert_eq!((st.span_count(), ids(&st)), (2, vec!["a".to_string(), "b".to_string()]));
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The reserve of a store: off with 0 (also with no byte free), a given number of bytes, and by default 5% of the
/// volume and at most 1 GiB. And the other answers of `health`: a writer that failed, a read-only store.
#[test]
fn the_reserve_is_an_option_and_health_says_every_state() -> Result<()> {
    let d = dir("option");
    let off = Store::open(&d, Options { min_free_bytes: Some(0), ..opts(Durability::Os) })?;
    testing::free_bytes(&off, Some(0));
    assert_eq!((off.write(vec![sp("a", "s", 1, "ann", "hello")])?, off.health()), (1, Health::Ok));
    off.close()?;
    // The default: one byte under 5% of the volume (or under 1 GiB) is under the reserve.
    let st = Store::open(&d, Options { min_free_bytes: None, ..opts(Durability::Os) })?;
    let reserve = (testing::volume(&d).unwrap().1 / 20).clamp(16 << 20, 1 << 30);
    testing::free_bytes(&st, Some(reserve - 1));
    assert_eq!(st.health(), Health::LowSpace { free: reserve - 1, min: reserve });
    assert!(full(&st.write(vec![sp("b", "s", 2, "bob", "hello")])));
    testing::free_bytes(&st, Some(reserve + (64 << 10)));
    assert_eq!(st.write(vec![sp("b", "s", 2, "bob", "hello")])?, 1);
    // A read-only store.
    st.commit()?;
    let ro = Store::open(&d, Options { read_only: true, ..Default::default() })?;
    assert_eq!(ro.health(), Health::ReadOnly);
    drop(ro);
    // A writer that failed (here: the search of a delete fails, `testing::fail_deletes`): `Failed`, with the reason,
    // whatever the free space is.
    testing::fail_deletes(&st, 1);
    assert!(st.delete_traces(&DeleteTraces::UserId("ann".into())).is_err());
    assert!(matches!(st.health(), Health::Failed(why) if why.contains("testing::fail_deletes")), "{:?}", st.health());
    testing::free_bytes(&st, Some(0));
    assert!(matches!(st.health(), Health::Failed(_)));
    let _ = st.close();
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The flush of an index folder fails after the `meta.json` of a commit took its name: nobody knows if the commit is on
/// stable storage (F230). The commit is an error and the writer fails. The next open has every accepted span one
/// time and writes again, when the first index of the commit (traces) had the fault, and when the second (spans) had.
#[test]
fn a_commit_whose_folder_flush_fails_loses_and_repeats_nothing() -> Result<()> {
    for traces in [true, false] {
        let d = dir(if traces { "flush-traces" } else { "flush-spans" });
        let st = Store::open(&d, opts(Durability::Os))?;
        st.write(vec![sp("t1", "s1", 1, "u", "needle1")])?;
        st.commit()?;
        st.write(vec![sp("t2", "s2", 2, "u", "needle2")])?;
        let live = magpiedb::testing::live(&d);
        *testing::FAIL_FOLDER_FLUSH.lock().unwrap() = Some(if traces { live.join("traces") } else { live });
        assert!(st.commit().is_err(), "traces {traces}: the commit did not meet the flush that fails");
        assert!(matches!(st.health(), Health::Failed(_)), "{:?}", st.health());
        assert!(st.close().is_err());
        let st = Store::open(&d, opts(Durability::Os))?;
        assert_eq!((st.health(), st.span_count(), ids(&st)), (Health::Ok, 2, vec!["t1".to_string(), "t2".to_string()]), "traces {traces}");
        st.write(vec![sp("t3", "s3", 3, "u", "needle3")])?;
        st.commit()?;
        for n in 1..=3 {
            assert_eq!(st.count(&Filter { text: Some(Text::words(format!("needle{n}"))), ..Default::default() })?, 1, "traces {traces}, span {n}");
        }
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// The same fault at the end of a MERGE of a purge, whose error goes to no caller: the purge is an error and the
/// writer has failed. It said `Ok` with 0 segments left once, with the old files still in the folder.
#[test]
fn a_purge_whose_merge_cannot_flush_its_folder_is_an_error() -> Result<()> {
    let d = dir("flush-purge");
    let st = Store::open(&d, opts(Durability::Os))?;
    st.write((0..20).map(|n| sp(&format!("t{n}"), "s", n, "u", "hello")).collect::<Vec<_>>())?;
    st.commit()?;
    st.delete_trace("t0")?;
    st.commit()?;
    // The purge commits first. The hook runs at once (one), and then in that commit (two): the next save of the
    // traces index after it is the end of a merge of the purge.
    let (calls, traces) = (std::sync::atomic::AtomicUsize::new(0), magpiedb::testing::live(&d).join("traces"));
    st.on_commit(move |_| {
        if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1 {
            *testing::FAIL_FOLDER_FLUSH.lock().unwrap() = Some(traces.clone());
        }
    })?;
    let purge = st.purge_deleted();
    assert!(testing::FAIL_FOLDER_FLUSH.lock().unwrap().is_none(), "no save of the traces index met the flush that fails");
    assert!(purge.is_err(), "{purge:?}");
    assert!(matches!(st.health(), Health::Failed(_)), "{:?}", st.health());
    assert!(st.close().is_err());
    let st = Store::open(&d, opts(Durability::Os))?;
    assert_eq!((st.health(), st.span_count()), (Health::Ok, 19));
    assert_eq!(st.purge_deleted()?.segments_with_deleted, 0);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

#[cfg(target_os = "macos")]
#[path = "shared/disk_image.rs"]
mod disk_image;

#[cfg(target_os = "macos")]
mod real_disk {
    use std::io::Write;
    use std::process::{Command, Stdio};

    use super::disk_image::{helper, Disk};
    use super::*;

    impl Disk {
        fn new(tag: &str, mb: u32) -> Disk {
            Disk::at(dir(tag), mb)
        }

        fn free(&self) -> u64 {
            testing::volume(&self.mnt).unwrap().0
        }

        /// A file of `bytes` bytes that are not all the same.
        fn filler(&self, name: &str, bytes: usize) -> PathBuf {
            let p = magpiedb::testing::live(&self.mnt).join(name);
            let mut f = std::fs::File::create(&p).unwrap();
            let block: Vec<u8> = (0..65_536u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
            let mut left = bytes;
            while left > 0 {
                let n = left.min(block.len());
                f.write_all(&block[..n]).unwrap();
                left -= n;
            }
            f.sync_all().unwrap();
            p
        }
    }

    /// A span with a text of about `bytes` bytes of made-up words that do not repeat, and the word `needle<n>`.
    fn big(n: u32, bytes: usize) -> Span {
        let mut text = format!("needle{n}");
        let mut x = n.wrapping_mul(2_654_435_761) | 1;
        while text.len() < bytes {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            text.push_str(&format!(" w{x:08x}"));
        }
        sp(&format!("t{n}"), "s", 4_000_000 + i64::from(n), "ann", &text)
    }

    fn needle(n: u32) -> Filter {
        Filter { text: Some(Text::words(format!("needle{n}"))), ..Default::default() }
    }

    /// The reserve on a disk that really fills. A store on an image of 40 MB with a reserve of 4 MiB takes spans of
    /// 256 KB until it refuses one with `DISK_FULL`. At that moment the volume still has room, the writer is alive,
    /// and every accepted span is found after a commit. A delete of half of the traces and a purge run ON THE FULL
    /// DISK and give room back, and then the store takes spans again. Nothing was closed or opened in between.
    #[test]
    fn the_reserve_keeps_a_store_alive_on_a_disk_that_fills() -> Result<()> {
        let disk = Disk::new("fills", 40);
        let reserve = 4 * MIB;
        let o = Options { min_free_bytes: Some(reserve), durability: Durability::Disk, ..Default::default() };
        let st = Store::open(disk.mnt.join("store"), o.clone())?;
        let mut accepted = 0;
        let refused = loop {
            let got = st.write(vec![big(accepted + 1, 256 << 10)]);
            if got.is_err() {
                break got;
            }
            accepted += 1;
            assert!(accepted < 400, "400 spans of 256 KB were accepted: the disk did not get full");
        };
        assert!(full(&refused), "the first refused write must be DISK_FULL, got {refused:?} (free: {})", disk.free());
        assert!(accepted >= 20, "only {accepted} spans fit: the test needs more to delete");
        assert!(matches!(st.health(), Health::LowSpace { min, .. } if min == reserve), "{:?}", st.health());
        let (at_refusal, waiting) = (disk.free(), testing::pending_bytes(&st));
        let segments = |st: &Store| st.segments().map(|v| v.iter().map(|s| format!("{}:{}", s.index, s.docs)).collect::<Vec<_>>().join(" ")).unwrap_or_default();
        // The bytes of the files of the store by their ending, the largest first.
        let on_disk = || {
            let mut kinds: std::collections::BTreeMap<String, u64> = Default::default();
            for (p, bytes) in files(&disk.mnt.join("store")) {
                let name = p.to_string_lossy().to_string();
                let kind = format!("{}{}", if name.starts_with("wal") { "wal/" } else if name.starts_with("traces") { "traces/" } else { "" }, name.rsplit('.').next().unwrap_or(""));
                *kinds.entry(kind).or_default() += bytes.map_or(0, |b| b.len() as u64);
            }
            let mut v: Vec<(String, u64)> = kinds.into_iter().collect();
            v.sort_by_key(|k| std::cmp::Reverse(k.1));
            format!("{:?}", &v[..v.len().min(8)])
        };
        let before = on_disk();
        st.commit().unwrap_or_else(|e| {
            panic!("the commit of the {accepted} accepted spans failed: {e}. At the refusal: free {at_refusal}, waiting {waiting:?}, files {before}. Now: free {}, waiting {:?}, files {}; segments: {}", disk.free(), testing::pending_bytes(&st), on_disk(), segments(&st))
        });
        println!("accepted {accepted}; free at the refusal: {at_refusal}; after the commit: {}; segments: {}", disk.free(), segments(&st));
        assert_eq!(st.span_count(), u64::from(accepted));
        for n in 1..=accepted {
            assert_eq!(st.count(&needle(n))?, 1, "span {n} of {accepted} accepted");
        }
        // Make room on the full disk: delete the first half, purge.
        let store_bytes = || files(&disk.mnt.join("store")).iter().map(|(_, bytes)| bytes.as_ref().map_or(0, |b| b.len() as u64)).sum::<u64>();
        let (bytes_before, free_before) = (store_bytes(), disk.free());
        let gone: Vec<String> = (1..=accepted / 2).map(|n| format!("t{n}")).collect();
        let report = st.delete_traces(&DeleteTraces::TraceIds(gone)).unwrap_or_else(|e| panic!("the delete on the full disk failed: {e} (free {})", disk.free()));
        assert_eq!(report.traces_deleted, u64::from(accepted / 2));
        let purge = st.purge_deleted().unwrap_or_else(|e| panic!("the purge on the full disk failed: {e} (free {}; segments: {})", disk.free(), segments(&st)));
        println!("after the delete and the purge: free {}; segments: {}", disk.free(), segments(&st));
        assert_eq!(purge.segments_with_deleted, 0, "{purge:?}");
        // Room again: the files of the store are smaller and the store takes writes (a merge can still hold old
        // files for a moment). Which of the two gave the bytes back is not the same in every run: a segment whose
        // spans all go is dropped by the delete as whole files, and then the purge has little to write again (a
        // run with 16 of 32 spans in one segment: the purge wrote 17 summaries again and its own count of bytes
        // went up by 10 KB, while the volume had 11 MB more free).
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while st.health() != Health::Ok || store_bytes() >= bytes_before {
            assert!(std::time::Instant::now() < until, "after the delete and the purge the store is {:?} with {} bytes of files ({bytes_before} before) and {} bytes free ({free_before} before); {purge:?}", st.health(), store_bytes(), disk.free());
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        st.write(vec![big(10_000, 256 << 10)])?;
        st.commit()?;
        assert_eq!((st.span_count(), st.count(&needle(10_000))?), (u64::from(accepted - accepted / 2) + 1, 1));
        st.close()?;
        Ok(())
    }

    /// The hard case, with the reserve off: the disk is full in the middle of a write. The call gives an error, the
    /// writer fails (`Health::Failed`), and every later write is refused, also with room again: only an open goes on
    /// from a log whose last record may be cut. The close and the next open (with room) lose nothing: every span
    /// whose call returned `Ok` is there, and the store writes again. This is what an owner of a store does to
    /// recover (the server: `local.rs`).
    #[test]
    fn a_write_on_a_full_disk_fails_the_writer_and_the_next_open_has_every_accepted_span() -> Result<()> {
        let disk = Disk::new("hard", 64);
        let filler = disk.filler("filler", 38 << 20);
        let o = Options { min_free_bytes: Some(0), durability: Durability::Disk, ..Default::default() };
        let d = disk.mnt.join("store");
        let st = Store::open(&d, o.clone())?;
        let mut accepted = 0;
        let refused = loop {
            let got = st.write(vec![big(accepted + 1, 256 << 10)]);
            if got.is_err() {
                break got;
            }
            accepted += 1;
            assert!(accepted < 400, "400 spans of 256 KB were accepted: the disk did not get full");
            // A commit after every 8 spans, so that few accepted writes wait in the log: the open after the failure
            // applies them again, and that needs about two times their bytes. (With no reserve and no commit, a
            // run took 78 spans, 20 MB of log, and the open then had no room on this volume of 64 MB.)
            if accepted % 8 == 0 {
                if let Err(e) = st.commit() {
                    break Err(e); // the disk is full in the commit: the writes before it were accepted
                }
            }
        };
        assert!(!full(&refused) && refused.is_err(), "with the reserve off the disk itself refuses: {refused:?}");
        assert!(matches!(st.health(), Health::Failed(_)), "{:?}", st.health());
        let full_at = disk.free();
        std::fs::remove_file(&filler)?; // room again
        assert!(st.write(vec![big(9_999, 1_000)]).is_err(), "a failed writer must not take a write: its log may end in a cut record");
        let before_close = disk.free();
        assert!(st.close().is_err(), "the close of a failed store says so");
        // For F98: what the close of a failed writer does to the free space (its index writers end their files).
        println!("accepted {accepted}; free when the disk was full: {full_at}; with the filler gone: {before_close}; after the close of the failed store: {}", disk.free());
        let st = Store::open(&d, o).unwrap_or_else(|e| panic!("the open with {} bytes free: {e}", disk.free()));
        println!("free after the open (the log applied again and committed): {}", disk.free());
        assert_eq!((st.health(), st.span_count()), (Health::Ok, u64::from(accepted)));
        for n in 1..=accepted {
            assert_eq!(st.count(&needle(n))?, 1, "span {n} of {accepted} accepted");
        }
        st.write(vec![big(10_000, 1_000)])?;
        st.close()?;
        Ok(())
    }

    /// A full disk that a thread of the index meets first (here the store has no write log). The next write comes after
    /// that thread has ended, and its error still says that the disk is full, not only that a thread ended.
    #[test]
    fn a_full_disk_that_ends_a_thread_of_the_index_is_named() -> Result<()> {
        let disk = Disk::new("index-thread", 40);
        let o = Options { min_free_bytes: Some(0), durability: Durability::None, commit_interval: None, load_memory_bytes: Some(0), pieces: false, ..Default::default() };
        let st = Store::open(disk.mnt.join("store"), o)?;
        let mut filler = std::fs::File::create(disk.mnt.join("filler"))?;
        while filler.write_all(&[0x5a; 1 << 16]).is_ok() {}
        let mut n = 0;
        let e = loop {
            n += 1;
            assert!(n < 400, "400 spans of 256 KB were accepted on a full disk");
            if let Err(e) = st.write(vec![big(n, 256 << 10)]) {
                break e;
            }
            std::thread::sleep(std::time::Duration::from_millis(50)); // the thread of the index can end here
        };
        assert!(e.disk_full(), "write {n}: {e}");
        assert!(matches!(st.health(), Health::Failed(_)), "{:?}", st.health());
        Ok(())
    }

    /// A load of a store with pieces and no write log: the thread next to the caller meets the full disk, in the spool
    /// (store/ahead.rs), when the call has returned. The commit and the next write name the disk, and the next open has the
    /// last commit.
    #[test]
    fn a_full_disk_in_a_load_is_named_by_the_commit() -> Result<()> {
        let disk = Disk::new("load", 64);
        let o = Options { min_free_bytes: Some(0), durability: Durability::None, commit_interval: None, pieces: true, ..Default::default() };
        // One group, which stays in memory until the commit: only the spool writes.
        let load = testing::BulkLimits { workers: 2, text_bytes: 1 << 40, held_bytes: 1 << 30, heap_bytes: 256 << 20, start_bytes: 0, commit_text: 1 << 40, commit_facts: 1 << 40, pieces_bytes: 0, commit_log: 1 << 40, max_wait_ms: 10_000, slow_ms: 0, fail_group: 0 };
        testing::BULK.set(Some(load));
        let st = Store::open(disk.mnt.join("store"), o.clone())?;
        testing::BULK.set(None);
        let write = |st: &Store, w: u32| st.write((1..=4).map(|n| big(w * 4 + n, 256 << 10)));
        write(&st, 0)?;
        st.commit()?;
        for w in 1..=2 {
            write(&st, w)?;
            testing::read_back(&st)?; // asks the writer thread: the load is on after its first write
        }
        let made = testing::cuts_aside(&st)[1];
        assert!(made > 0, "the thread made no write");
        let path = disk.mnt.join("filler");
        let mut filler = std::fs::File::create(&path)?;
        while filler.write_all(&[0x5a; 1 << 16]).is_ok() {}
        // The volume keeps some room that the filler did not get. A call can return before its record meets the full disk:
        // nothing is promised before a commit.
        let mut taken = 0;
        let e = loop {
            match write(&st, 3 + taken) {
                Ok(_) => taken += 1,
                Err(e) => break e,
            }
            assert!(taken < 60, "60 writes of 1 MB were taken on a full disk");
            std::thread::sleep(std::time::Duration::from_millis(50)); // the thread writes the record
        };
        assert!(e.disk_full() && matches!(st.health(), Health::Failed(_)), "write {taken}: {e}; {:?}", st.health());
        assert!(testing::cuts_aside(&st)[1] < made + taken, "a write whose call returned `Ok` met the full disk");
        let e = st.commit().unwrap_err();
        assert!(e.disk_full(), "the commit: {e}");
        assert!(st.close().is_err(), "the close of a failed store says so");
        drop(filler);
        std::fs::remove_file(&path)?;
        let st = Store::open(disk.mnt.join("store"), o)?;
        assert_eq!((st.health(), st.span_count()), (Health::Ok, 4), "the last commit");
        write(&st, 4)?;
        st.close()
    }

    /// Every live process (not a zombie) as (pid, parent, process group).
    fn processes() -> Vec<(u32, u32, u32)> {
        let out = Command::new("ps").args(["-A", "-o", "pid=,ppid=,pgid=,stat="]).output().expect("ps");
        let row = |l: &str| {
            let p: Vec<&str> = l.split_whitespace().collect();
            match p[..] {
                [pid, parent, group, stat] if !stat.starts_with('Z') => Some((pid.parse().ok()?, parent.parse().ok()?, group.parse().ok()?)),
                _ => None,
            }
        };
        String::from_utf8_lossy(&out.stdout).lines().filter_map(row).collect()
    }

    /// A dropped `Disk` leaves no process behind. Its helper was `sh -c "sleep 900; hdiutil detach .."`: the drop
    /// ended the shell, and its `sleep` lived 15 more minutes in the process group of the test. The gate 6 runner
    /// then refused the test binary (`LEFTOVER_PROCESSES`, 2026-12-11).
    #[test]
    fn a_dropped_disk_leaves_no_process() {
        let disk = Disk::new("helper", 40);
        let helper = disk.helper.id();
        std::thread::sleep(std::time::Duration::from_millis(500)); // the helper starts what it starts
        let all = processes();
        let mut tree = vec![helper];
        let mut i = 0;
        while i < tree.len() {
            for &(pid, parent, _) in &all {
                if parent == tree[i] && !tree.contains(&pid) {
                    tree.push(pid);
                }
            }
            i += 1;
        }
        drop(disk);
        let left: Vec<u32> = processes().into_iter().filter(|&(pid, _, group)| tree.contains(&pid) || group == helper).map(|p| p.0).collect();
        for pid in &left {
            let _ = Command::new("kill").arg(pid.to_string()).status(); // processes of this test only
        }
        assert!(left.is_empty(), "the helper of a dropped disk left {left:?} (its tree {tree:?})");
    }

    /// When the test process ends without the drop (a kill, an abort, a time limit), the helper detaches the image.
    /// The child is this test binary again with `MAGPIE_DISK_CHILD` set: it makes a disk, says where, and forgets it.
    #[test]
    fn a_disk_goes_when_its_test_process_ends_without_the_drop() {
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "real_disk::a_child_that_forgets_its_disk", "--ignored", "--nocapture", "--test-threads=1"])
            .env("MAGPIE_DISK_CHILD", "1")
            .stdin(Stdio::null())
            .output()
            .expect("the child");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "the child: {text}");
        let field = |k: &str| text.lines().find_map(|l| l.split_once(k)).map(|(_, v)| PathBuf::from(v)).unwrap_or_else(|| panic!("no {k} in {text}"));
        let (root, mnt) = (field("DISK_ROOT="), field("DISK_MNT="));
        let mounted = || {
            use std::os::unix::fs::MetadataExt;
            matches!((std::fs::metadata(&mnt), std::fs::metadata(&root)), (Ok(m), Ok(r)) if m.dev() != r.dev())
        };
        let mut gone = false;
        for _ in 0..600 {
            if !mounted() {
                gone = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        if !gone {
            let _ = Command::new("hdiutil").args(["detach", mnt.to_str().unwrap(), "-force", "-quiet"]).status();
        }
        let _ = std::fs::remove_dir_all(&root);
        assert!(gone, "the image of a test process that ended was still mounted after 60 s");
    }

    /// The pid of a test process that ended can belong to another process soon (pids are used again). The helper
    /// must not wait for that process: it waits only while the test process is its parent. Here the pid is of a live
    /// process that is not its parent (a `sleep` of this test): the helper must run its command at once. (With
    /// `kill -0 <pid>` it waited as long as that other process lived: the review of 2026-12-11.)
    #[test]
    fn the_helper_does_not_wait_for_a_pid_that_is_not_its_parent() {
        let d = dir("helper-pid");
        let done = d.join("done");
        let mut other = Command::new("sleep").arg("30").spawn().expect("sleep");
        let mut h = helper(&other.id().to_string(), &["touch", done.to_str().unwrap()]).expect("the helper");
        let mut ran = false;
        for _ in 0..100 {
            if done.exists() {
                ran = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        unsafe { libc::killpg(h.id() as libc::pid_t, libc::SIGKILL) };
        let _ = h.wait();
        let _ = other.kill();
        let _ = other.wait();
        let _ = std::fs::remove_dir_all(&d);
        assert!(ran, "the helper waited 10 s for a live process that is not its parent");
    }

    #[test]
    #[ignore = "the child of a_disk_goes_when_its_test_process_ends_without_the_drop"]
    fn a_child_that_forgets_its_disk() {
        if std::env::var_os("MAGPIE_DISK_CHILD").is_none() {
            return;
        }
        let disk = Disk::new("child", 40);
        println!("DISK_ROOT={}\nDISK_MNT={}", disk.root.display(), disk.mnt.display());
        std::mem::forget(disk);
    }
    /// The upgrade in place (ANU-118 gate R): a disk that fills during the build of the new generation. The room
    /// check passed (the volume had the room), then another file takes the room. The rebuild fails with
    /// `DISK_FULL`, the new generation folder is removed, and the store is the source, with not one byte changed.
    /// With the room back, the rebuild finishes.
    #[test]
    fn a_disk_that_fills_in_the_build_leaves_the_source() -> Result<()> {
        let disk = Disk::new("upgrade-fills", 60);
        let reserve = MIB;
        let o = Options { min_free_bytes: Some(reserve), durability: Durability::Disk, ..Default::default() };
        let dir = disk.mnt.join("store");
        let st = Store::open(&dir, o.clone())?;
        let n = 40;
        for i in 1..=n {
            st.write(vec![big(i, 256 << 10)])?;
        }
        st.close()?;
        // (In a run in the generation layout with a decoy: the decoy is an old copy, and it goes first.)
        magpiedb::upgrade::finalize(&dir)?;
        let before = files(&dir);
        // The hook of the step `build`: the room is taken after the room check, before the first span is written.
        let (mnt, taken) = (disk.mnt.clone(), std::rc::Rc::new(std::cell::Cell::new(0u64)));
        let seen = taken.clone();
        testing::UPGRADE_HOOK.with_borrow_mut(|h| {
            *h = Some(std::rc::Rc::new(move |step: &str| {
                if step == "build" {
                    // In pieces of 1 MiB, to 3 MiB free or to the first refusal of the volume.
                    use std::io::Write;
                    let mut filler = std::fs::File::create(mnt.join("filler")).unwrap();
                    let mut bytes = 0;
                    while testing::volume(&mnt).unwrap().0 > 3 * MIB && filler.write_all(&vec![0x5au8; MIB as usize]).is_ok() {
                        bytes += MIB;
                    }
                    let _ = filler.sync_all();
                    seen.set(bytes);
                }
            }))
        });
        let res = magpiedb::upgrade::rebuild_same(&dir, &o);
        testing::UPGRADE_HOOK.with_borrow_mut(|h| *h = None);
        assert!(taken.get() > 10 * MIB, "the filler took {} bytes: the volume had no room for the test", taken.get());
        let e = res.expect_err("the rebuild on a disk that filled must fail");
        assert!(e.to_string().contains("DISK_FULL"), "{e}");
        let mut after = files(&dir);
        after.remove(Path::new(".magpie-writer.lock"));
        let mut want = before.clone();
        want.remove(Path::new(".magpie-writer.lock"));
        assert!(after == want, "after the failed rebuild the store folder is not the source: {:?}", after.keys().filter(|k| !want.contains_key(*k)).collect::<Vec<_>>());
        // The room is back: the rebuild finishes, and every span is there.
        std::fs::remove_file(disk.mnt.join("filler"))?;
        let report = magpiedb::upgrade::rebuild_same(&dir, &o)?;
        assert_eq!(report.spans, u64::from(n));
        let st = Store::open(&dir, Options { read_only: true, ..Default::default() })?;
        for i in 1..=n {
            assert_eq!(st.count(&needle(i))?, 1, "span {i}");
        }
        Ok(())
    }

    /// The room check of an upgrade reads the volume OF THE STORE: on a small volume with no room for a second
    /// copy, the rebuild is refused at its first step, before a byte is written (the volume of the system has room).
    #[test]
    fn the_room_check_of_an_upgrade_reads_the_volume_of_the_store() -> Result<()> {
        let disk = Disk::new("upgrade-room", 40);
        let o = Options { min_free_bytes: Some(MIB), durability: Durability::Disk, ..Default::default() };
        let dir = disk.mnt.join("store");
        let mut st = Store::open(&dir, o.clone())?;
        // The store grows until two more copies of it have no room on the volume (far from a full volume: the
        // writes and the commits of the store itself have room). Its size is read when it is closed: a merge that
        // runs makes it larger for a moment, and then two copies had room after all (seen once on a slow machine:
        // the loop ended at 24 spans, and the rebuild was not refused).
        let at_rest = || files(&dir).iter().map(|(_, bytes)| bytes.as_ref().map_or(0, |b| b.len() as u64)).sum::<u64>();
        let mut taken = 0;
        loop {
            for _ in 0..4 {
                taken += 1;
                st.write(vec![big(taken, 256 << 10)])?;
            }
            st.commit()?;
            assert!(taken < 400, "the store took {taken} spans");
            if 2 * st.disk_bytes()? > disk.free() {
                st.close()?;
                if 2 * at_rest() > disk.free() {
                    break;
                }
                st = Store::open(&dir, o.clone())?;
            }
        }
        assert!(taken >= 8, "the store took {taken} spans");
        magpiedb::upgrade::finalize(&dir)?;
        let before = files(&dir);
        testing::UPGRADE_STEPS.with_borrow_mut(|s| *s = Some(vec![]));
        let res = magpiedb::upgrade::rebuild_same(&dir, &o);
        let steps = testing::UPGRADE_STEPS.with_borrow_mut(|s| s.take().unwrap());
        let e = res.expect_err("no room for a second copy on this volume");
        assert!(e.to_string().contains("DISK_FULL: the upgrade of") && steps == ["inspect"], "{e}; {steps:?} (free: {})", disk.free());
        let mut after = files(&dir);
        after.remove(Path::new(".magpie-writer.lock"));
        let mut want = before;
        want.remove(Path::new(".magpie-writer.lock"));
        assert!(after == want, "a refused upgrade changed the store folder");
        Ok(())
    }

}
