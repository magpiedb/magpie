//! What the making of one record of the write log asks of the allocator (ANU-80, FINDINGS F64).
//!
//! A record was one buffer that grew by doubling: a batch of 37 MB asked for blocks of 1, 2, 4 .. 64 MiB, each one
//! copied into and given back, for every batch. The allocator of macOS keeps big blocks that a program gave back
//! (they stay in the memory of the process, up to about 2 GiB), so a load of big texts with a write log peaked at
//! 2.7 GiB with under 300 MiB in use. Now a record is in blocks of at most 1 MiB (`wal::Bytes`).
//!
//! The test counts what the thread of the caller asks for, with an allocator of its own: a count, not the memory of
//! the process (that one depends on the system, and on what the other tests of a run do). The counts are of one
//! thread each: the thread that writes, and (with a log sink, ANU-122) the thread that calls the sink.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use magpiedb::*;

thread_local! {
    /// Of this thread, since they were set to 0: the bytes it asked for, and the largest block it asked for.
    static ASKED: Cell<usize> = const { Cell::new(0) };
    static LARGEST: Cell<usize> = const { Cell::new(0) };
    /// Of this thread: how many blocks of exactly 64 bytes, and of exactly 1 MiB (`MIB`), it asked for.
    static EXACT: [Cell<usize>; 2] = const { [Cell::new(0), Cell::new(0)] };
}

fn asked(bytes: usize) {
    // `try_with`: a thread that ends still frees and asks.
    let _ = ASKED.try_with(|a| a.set(a.get() + bytes));
    let _ = LARGEST.try_with(|l| l.set(l.get().max(bytes)));
    let _ = EXACT.try_with(|e| match bytes {
        64 => e[0].set(e[0].get() + 1),
        MIB => e[1].set(e[1].get() + 1),
        _ => {}
    });
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        asked(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        asked(l.size());
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    /// A block that grows: the new size is asked for (the allocator can grow it in place or not).
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        asked(new);
        unsafe { System.realloc(p, l, new) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

const MIB: usize = 1 << 20;

/// 100 spans with a text of 100 KB each: a record of 10 MB.
fn batch() -> Vec<Span> {
    (0..100)
        .map(|i| {
            let mut s = Span::new(format!("t{i}"), "s", "model_generation", i);
            s.input = (0..14_300).map(|w| format!("w{w}x{i} ")).collect();
            s
        })
        .collect()
}

/// One `write` of the batch to a new store. What the thread asked for in the call (bytes, the largest block), and
/// the bytes of the record: of the files of the write log and of the spool (nothing commits here).
fn one_write(tag: &str, durability: Durability, cut: bool) -> Result<(usize, usize, u64)> {
    let (asked, largest, _, record) = one_write_counted(tag, durability, cut)?;
    Ok((asked, largest, record))
}

/// `one_write`, and also how many blocks of exactly 64 bytes and of exactly 1 MiB the call asked for.
fn one_write_counted(tag: &str, durability: Durability, cut: bool) -> Result<(usize, usize, [usize; 2], u64)> {
    let dir = std::env::temp_dir().join(format!("magpie-record-memory-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::open(&dir, Options { commit_interval: None, durability, pieces: cut, ..Default::default() })?;
    let spans = batch();
    ASKED.set(0);
    LARGEST.set(0);
    EXACT.with(|e| e.iter().for_each(|c| c.set(0)));
    store.write(spans)?;
    let seen = (ASKED.get(), LARGEST.get(), EXACT.with(|e| [e[0].get(), e[1].get()]));
    let files = |sub: &str| std::fs::read_dir(magpiedb::testing::live(&dir).join(sub)).map_or(0, |d| d.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum::<u64>());
    let record = files("wal") + files("spool");
    store.close()?;
    let _ = std::fs::remove_dir_all(&dir);
    Ok((seen.0, seen.1, seen.2, record))
}

/// The record of a batch of 10 MB asks for no block over 1 MiB, and in all for little more than its bytes: with a
/// write log, and with the spool (a store that cuts its texts and has no log). Before: blocks of up to 16 MiB,
/// and 32 MiB in all.
#[test]
fn a_record_asks_for_blocks_of_one_size_and_not_for_one_buffer() -> Result<()> {
    // The blocks of the product, also in a run with the test feature and MAGPIE_TESTING_RECORD_BLOCK (small blocks).
    testing::RECORD_BLOCK.set(0);
    // No record: what the rest of a `write` asks for. The measure of the two others.
    let (asked_none, largest_none, record_none) = one_write("none", Durability::None, false)?;
    assert_eq!(record_none, 0, "a store with no log and no pieces wrote a record");
    assert!(largest_none < MIB, "the test is wrong: a write with no record asks for a block of {largest_none} bytes");

    let (asked_log, largest_log, record) = one_write("log", Durability::Os, false)?;
    assert!(record > 9 * MIB as u64, "the test is wrong: the record has {record} bytes");
    assert!(largest_log <= MIB, "a write with a log asked for a block of {largest_log} bytes: the record of {record} bytes is not in blocks of 1 MiB");
    // Its bytes, the room of the last block, and the first block as it grew from 16 bytes to 1 MiB (1 MiB more).
    let for_record = asked_log.saturating_sub(asked_none);
    assert!(for_record >= record as usize, "the test is wrong: {for_record} bytes asked for a record of {record}");
    assert!(for_record <= record as usize + 3 * MIB, "the record of {record} bytes asked for {for_record} bytes in all: it is copied as it grows");

    // The spool: the texts as they are, in the same blocks.
    let (_, largest_spool, record_spool) = one_write("spool", Durability::None, true)?;
    assert!(record_spool > 9 * MIB as u64, "the test is wrong: the record of the spool has {record_spool} bytes");
    assert!(largest_spool <= MIB, "a write with the spool asked for a block of {largest_spool} bytes");
    Ok(())
}

/// The size of the blocks of a log record is set by `testing::RECORD_BLOCK` and by MAGPIE_TESTING_RECORD_BLOCK only in
/// a build with the test feature `test-record-blocks` (`testing::RECORD_BLOCK_SWITCH`). An ordinary build of the
/// library makes every record in blocks of 1 MiB, whatever they say (review of ANU-80, finding 1: they worked in
/// every build). Checked both ways, by the asks of the write: blocks of exactly 1 MiB, or of exactly 64 bytes. The
/// switch here; the variable in a child process of this test that starts with it set (a thread reads it at its
/// first record).
#[test]
fn the_block_size_is_set_only_in_a_build_with_the_test_feature() -> Result<()> {
    const CHILD: &str = "MAGPIE_RECORD_MEMORY_CHILD";
    let child = std::env::var_os(CHILD).is_some();
    let by = if child { "MAGPIE_TESTING_RECORD_BLOCK=64" } else { "testing::RECORD_BLOCK.set(64)" };
    if !child {
        testing::RECORD_BLOCK.set(64);
    }
    let result = one_write_counted(if child { "switch-child" } else { "switch" }, Durability::Os, false);
    testing::RECORD_BLOCK.set(0);
    let (_, _, [of_64, of_mib], record) = result?;
    assert!(record > 9 * MIB as u64, "the test is wrong: the record has {record} bytes");
    if testing::RECORD_BLOCK_SWITCH {
        assert!(of_64 as u64 >= record / 64, "a build with the test feature, {by}: {of_64} blocks of 64 bytes for a record of {record} bytes");
    } else {
        assert!(of_mib as u64 >= record / MIB as u64, "an ordinary build, {by}: {of_mib} blocks of 1 MiB for a record of {record} bytes: the size was set");
        assert!((of_64 as u64) < record / 640, "an ordinary build, {by}: {of_64} blocks of 64 bytes for a record of {record} bytes: the size was set");
    }
    if !child {
        let out = std::process::Command::new(std::env::current_exe()?)
            .args(["the_block_size_is_set_only_in_a_build_with_the_test_feature", "--exact", "--test-threads=1", "--nocapture"])
            .env("MAGPIE_TESTING_RECORD_BLOCK", "64")
            .env(CHILD, "1")
            .output()?;
        assert!(out.status.success(), "the child process (the variable):\n{}", String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr));
    }
    Ok(())
}

/// A sink that walks the blocks of each record and keeps their sizes and a checksum, never a copy: what the thread of
/// the sink asked of the allocator up to each call is read in the call (the counts are of that thread only).
struct Blocks {
    /// (bytes of the call, the largest block given, the largest block that the thread of the sink asked for so far)
    seen: std::sync::Mutex<Vec<(u64, usize, usize)>>,
}

impl LogSink for Blocks {
    fn start(&self) -> std::io::Result<SinkHolds> {
        Ok(SinkHolds::Nothing)
    }
    fn keep(&self, _: u64, _: u64, records: &LogRecords<'_>) -> std::io::Result<()> {
        let (mut bytes, mut largest) = (0u64, 0usize);
        for r in records.iter() {
            for b in r.blocks() {
                bytes += b.len() as u64;
                largest = largest.max(b.len());
            }
        }
        let thread = LARGEST.get();
        self.seen.lock().unwrap().push((bytes, largest, thread));
        Ok(())
    }
}

/// A record of 40 MB reaches a log sink (`Options::log_sink`, ANU-122) in the blocks of the log: no block over 1 MiB
/// is given, the thread of the sink asks for none, and the caller's thread asks for none (with the sink it holds the
/// record until the sink has it, never in one buffer).
#[test]
fn a_record_of_40_mb_reaches_the_sink_in_blocks_of_at_most_one_mib() -> Result<()> {
    testing::RECORD_BLOCK.set(0);
    let dir = std::env::temp_dir().join(format!("magpie-record-memory-sink-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let sink = std::sync::Arc::new(Blocks { seen: Default::default() });
    let store = Store::open(&dir, Options { commit_interval: None, durability: Durability::Os, log_sink: Some(sink.clone()), ..Default::default() })?;
    let spans: Vec<Span> = (0..4).flat_map(|_| batch()).enumerate().map(|(i, mut s)| {
        s.span_id = format!("s{i}");
        s
    }).collect();
    ASKED.set(0);
    LARGEST.set(0);
    store.write(spans)?;
    let caller = LARGEST.get();
    let seen = sink.seen.lock().unwrap().clone();
    store.close()?;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(seen.len(), 1, "the test is wrong: {} calls", seen.len());
    let (bytes, largest, thread) = seen[0];
    assert!(bytes > 40 * MIB as u64, "the test is wrong: the record has {bytes} bytes");
    assert!(largest <= MIB, "the sink was given a block of {largest} bytes");
    assert!(thread <= MIB, "the thread of the sink asked for a block of {thread} bytes for a record of {bytes}");
    assert!(caller <= MIB, "the caller asked for a block of {caller} bytes for a record of {bytes} with a sink");
    Ok(())
}
