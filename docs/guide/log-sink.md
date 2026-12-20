# A copy of the write log (Rust library)

Only in the Rust crate `magpiedb`: the server, Node and Python do not have it.

A store keeps every accepted write in its write log until a commit puts it in the indexes. If the disk or the machine of the store is lost, the writes after the last backup are lost with it.

A **log sink** is your code that gets a copy of every record of the write log. A write returns success only after your code has its record.

Put the copy where the store's disk is not: a second disk, a volume in another zone, your own bucket. With the last backup and the copy, you get every accepted write back.

The copy is opaque bytes for a replay. The form of a record is not an API, and there is no public decoder. It is not a stream of changes.

## Turn it on

```rust
use std::{fs, io::Write, path::{Path, PathBuf}, sync::Arc};
use magpiedb::{Durability, LogRecords, LogSink, Options, SinkHolds, Store};

struct SecondDisk(PathBuf);

/// A new file, whole or not at all: a temporary file, flushed, renamed, and the folder flushed.
fn write_new(dir: &Path, name: &str, fill: impl FnOnce(&mut fs::File) -> std::io::Result<()>) -> std::io::Result<()> {
    let tmp = dir.join(format!("{name}.tmp"));
    let mut f = fs::File::create(&tmp)?;
    fill(&mut f)?;
    f.sync_all()?;
    fs::rename(&tmp, dir.join(name))?;
    fs::File::open(dir)?.sync_all()
}

impl LogSink for SecondDisk {
    fn start(&self) -> std::io::Result<SinkHolds> {
        fs::create_dir_all(&self.0)?;
        match fs::read_to_string(self.0.join("last")) {
            Ok(n) => Ok(SinkHolds::UpTo(n.trim().parse().map_err(std::io::Error::other)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SinkHolds::Nothing),
            Err(e) => Err(e), // cannot tell what it holds: the open is refused
        }
    }
    fn keep(&self, first: u64, last: u64, records: &LogRecords<'_>) -> std::io::Result<()> {
        write_new(&self.0, &format!("{first:020}.log"), |f| {
            records.blocks().try_for_each(|block| f.write_all(block)) // at most 1 MiB each
        })?;
        write_new(&self.0, "last", |f| write!(f, "{last}"))
    }
}

let sink: Arc<dyn LogSink> = Arc::new(SecondDisk("/mnt/second-disk/log-copy".into()));
let store = Store::open("./store", Options { durability: Durability::Disk, log_sink: Some(sink), ..Default::default() })?;
```

This example is compiled by `cargo test -p magpiedb --doc` (the docs of `LogSink` in `crates/core/src/sink.rs`). It writes each call to a file `<first>.log`, then the number of the last record to the file `last`.

The file `last` is the true end of the copy. If the process dies between the two, the next open gives the sink those records again. The new `<first>.log` then takes the place of the old one.

## What the store promises your sink

**At the open:**

- `Store::open` calls `start()` once, before the store reads its write log. A read-only open never calls it.
- `start()` returns what the copy holds: `SinkHolds::Nothing` (a new copy) or `SinkHolds::UpTo(n)` (every record up to `n`, with no gap).
- Before the open returns, the store gives `keep` every record of its log after `n`. The copy lacks them because a `keep` failed, or because the process died while `keep` waited.
- For a new copy (`Nothing`), that is every record the log still has, from the oldest one. Then come the new records.

**For each call of `keep(first_seq, last_seq, records)`:**

- It gets every record: in order, with no gap, each record once, one call at a time.
- The bytes are the bytes of the log file. Written one after the other into a file named `<first_seq as 20 digits>.log`, they are a file of the write log.
- They come in blocks of at most 1 MiB (`records.blocks()`, or `record.blocks()` for one record). A record can be tens of MB: do not copy it into one buffer.
- One call can hold the records of many callers: they share it, as they share one disk flush.
- Before each call the store asks `ready_at()` when your sink can take it (the default: at once). See "A sink with a rate limit" below.

**On the disk of the store:** it keeps each file of its write log until the last commit AND the sink hold all its records. So a record that the sink did not get yet is never deleted.

## When the open is refused

The open checks the answer of `start` against its write log before it changes anything. If it is refused, the error says what to do, and the store and the copy stay as they were. There are three cases.

**The copy is ahead of the store.** The copy holds a record that the store's log does not have.

- It happens with `Durability::Os` after the machine stopped: the copy got records that the store's disk then lost.
- With `Durability::Disk` it can happen too, when `keep` returned before the store's disk flush and the power went.
- Do not open the store on its own disk. Restore it from the copy, with the same sink ([Get the writes back](#get-the-writes-back), with the store folder as it is in step 1).

**The copy has a gap.** The copy ends before the oldest record that the store's log still has.

- For example, the store was opened without the sink for a while, and a commit deleted records that the copy never got.
- Nothing can fill that gap. Make a new backup of the store and start a new, empty copy (`start` returns `Nothing`).

**The sink cannot say what it holds.** `start` returned an `Err` or panicked, and the open is refused with that error.

- There is no "I do not know": the store never guesses.
- Never return `Nothing` for a copy that holds records. The store would give it records again from the oldest one in its log, and the copy would be wrong.

## Purge and the sink

`purge_deleted` commits first, so the write log holds nothing deleted from before the call.

With a sink, one log file can stay longer: a file whose later records the sink has not kept yet. It stays until the sink has them, at the next commit or `close`. If that file holds a span that was deleted, its text stays on the store's disk until then.

- **After a purge for privacy:** wait for the writes in flight, then `commit` or `close`.
- **Your copy holds the deleted record too:** it is a copy of the write log. Delete or replace old copy files by your own rule.

## An upgrade in place and the sink

Since 0.2.0 (`magpiedb::upgrade`). A later build can upgrade a store in place for a new file format. It writes every span and score again into new files, copies the write log, and opens the new files once.

- **Give the upgrade your sink.** Call `magpiedb::upgrade::run` with the same `Options` as your normal open, with your sink. `Options::upgrade: Auto` runs inside your open, so it has the sink of that open.
  - The open of the upgrade gives the sink every record that the copy lacks, as every open does. So the copy has no gap.
- **Do not use the command `magpie-server upgrade`** on a store with a sink: the command has no sink.
- **A bad state of the sink stops the upgrade in its first step**, before a byte is written. The errors are those of [the open](#when-the-open-is-refused).
  - Bad states: a copy that is ahead of the store, a copy with a gap, `Durability::None`, a `start` that fails.
- **An upgrade without the sink is an open without the sink** ("The copy has a gap", above): the next open with the sink is refused and says so.
  - Before the old files are removed (`finalize`), an `undo` puts the store back with its log. An open with the sink then gives it the records.

### An upgrade that changes what a query means

Such an upgrade does not carry the deletes of the write log that run a query. The report counts them (`deletes_not_run`).

- **Send those deletes again** after the upgrade, and after a restore. The copy keeps the old bytes of those records, and a restore from the copy would run them.
- **It is refused when your copy lacks a record of the write log**, for example after a crash. So the copy never gets a record that the upgrade changed. Open the store once with the sink in the old build, close it, then run the upgrade.

### After an undo that lost writes

An `undo` after new writes loses them in the store (`undo(path, true)`). The copy has them. The store then gives their numbers to new writes. So the numbers of the copy and of the log can be equal again while their records are not.

The undo leaves a mark in the store folder: `.magpie-undo.json`, with the numbers of the lost records. **Every open with a copy that holds a lost record is refused**, also after the store ran without the sink for a while. The error names the ways out:

| the undo went back to | to leave the writes lost | to get the writes back |
|---|---|---|
| the same file format | Make a new backup of the store and start a new, empty copy (`start` returns `Nothing`). The open takes it and removes the mark. | Restore from the copy ([Get the writes back](#get-the-writes-back)), then open with the sink. |
| an older file format | The same: a new backup and a new, empty copy. **This is the only way.** | **Not possible.** The lost records were written in the newer format, and they must never go into the store of the older format. |

- **With an older file format**, the error says "Do NOT restore the store from the copy". An open of that store with `strict_log` (the open of a restore) is refused while the mark is there.
- **Never delete the mark by hand** to open with the old copy: the copy would hold the lost records under the numbers of new ones.
- **A limit:** the mark is in the store folder. A build of the older release does not read it, and a backup made before the upgrade does not have it. When you restore such a backup with the older release, use only the files of the copy that were written before the upgrade.

## What a write waits for

These calls return success only after `keep` returned `Ok` for their record, with `Durability::Os` and with `Durability::Disk`:

- `write`, `upsert`, `write_scores`
- `delete_trace`, `delete_traces` and `drop_before`: after their commit and after `keep`

The drop of the retention timer (`Options::retention`) goes to the sink in its place too, but no caller waits for it.

So a slow `keep` makes every write slow. A sink that wants to try again after an error does it inside `keep`.

- **No time limit.** The store has no time limit for `keep`. A `keep` that never returns holds every write, and `close`, for good. If you need a limit, put it inside `keep` and return an `Err` when it runs out.
- **An error fails the store.** An `Err` (or a panic) of `keep` puts the store in `Health::Failed`: the call that waits gets an error, no later write is accepted, and `close` returns the error.
  - To go on, open the store again with the same sink: the open gives the sink the records it lacks.
- **Memory.** The records stay in memory until `keep` returns. `Options::max_sink_bytes` (default 256 MiB) is the limit: at the limit a new write waits.
  - A record larger than the limit waits until the sink holds nothing, then goes in alone.
  - The open gives the records the copy lacks with the same limit.
- **No sink without a log.** `Durability::None` has no write log: a sink with it is refused at open.

## A sink with a rate limit (`ready_at`)

Some sinks must not take calls too often: for example at most one object in a bucket every 250 ms, for the cost of the requests.

If such a sink waits inside `keep`, a write under steady load waits about two of those waits. The store gives the first record alone, and the sink waits with it. The records that come meanwhile wait for the next call.

Tell the store when your sink can take its next call:

```rust
fn ready_at(&self) -> Option<std::time::Instant> {
    // The start of the last call plus 250 ms (None before the first call: at once).
    self.last_call.lock().unwrap().map(|t| t + std::time::Duration::from_millis(250))
}
```

When records wait, the store asks `ready_at` once, then waits until that moment BEFORE it takes the records. The records that come meanwhile go in the same `keep` call. So a write waits about one wait, not two.

A test shows it, on a clock that the test moves: 8 writes came during one wait of 250 ms.

| | `keep` calls | wait of each write |
|---|---|---|
| with `ready_at` | 1 | 250 ms |
| before | 2 | 500 ms for 7 of the 8 |

(The test: `records_that_come_while_the_store_waits_for_the_sink_go_in_one_call`.)

- **The default changes nothing.** `None` means at once. A sink with no `ready_at` works as before.
- **A bound of 1 s.** A moment more than 1 s after the ask counts as 1 s after it (`magpiedb::MAX_SINK_READY_WAIT`). A moment that has passed means at once.
  - The store asks once for each call, so a moment that moves later at each ask does not make a wait longer.
- **`keep` can come early.** At `close`, and when the store is dropped, the store does not ask and does not wait: no record can come any more. After the bound of 1 s it calls too. If your limit must always hold, wait inside `keep` for the rest of it.
- **Return at once.** The store calls `ready_at` from the thread of the sink, with no lock of the store held. It does not limit the time of this call. A panic of `ready_at` fails the store, as a panic of `keep` does.
- **The writes wait too.** A write returns only after `keep` returned for its record, as always. With a moment 250 ms away, a write waits up to 250 ms more.
- **What stays the same:** every record, in order, with no gap, each once; `start` and the open; `strict_log`; an error of `keep` fails the store; the memory limit (`max_sink_bytes`).

## Get the writes back

1. Take the last backup of the store (`Store::backup` or `magpiedb::backup`; `BackupReport::wal_seq` is the last record it holds). Or take the store folder as it is.
2. Put the `*.log` files of the copy into its `wal/` folder, in place of the files there. Only the `*.log` files (the example's file `last` stays out).
3. Open it with `Options { strict_log: true, .. }` and the same sink. The copy then goes on from its last record.

**One sink, one folder.** The open of a restore can write: the outcome of a delete that had none (below). So:

- To go on with the sink, give it to the open of step 3, not to a later one. Before 0.3.0 a later open worked too.
- A later open with the old sink is refused when the restore wrote such an outcome: the copy lacks that record. Then make a new backup and start a new copy. No write is lost.
- After a restore took the sink, never open the old folder with that sink again. The copy would hold records of two stores.
- For a test of your restore, give no sink, or a copy of the copy.

**Which files of the copy you need.** The copy must hold every record after the commit of the folder (after `wal_seq` of the backup). So delete a file of the copy only when a backup holds all its records.

**A new copy** starts with the oldest record that the store's log still has. Take a backup after you start a new copy, and use that backup or a later one with it.

**Deletes by a text filter.** The copy holds the outcome of each delete too: a restore gives the answer that the caller got.

- A delete by a filter with `contains` or `prefix` is refused when the filter matches too many words in one part of the store. The parts are not the same after a restore.
- So after the record of a delete, the store writes a record with its outcome: refused or ran. The caller gets the answer only when the sink has both.
- A restore skips a delete that was refused. It runs one that ran with no word limit, so it finds the same traces.
- **A stop before the outcome:** no caller had an answer. The next open decides the delete and writes its outcome, before it takes a new write. The sink gets it with the records that it lacks.
- A copy that ends before such an outcome holds no write after it. A restore from it decides that delete itself.
- **A copy that an older build made has no outcomes.** A restore from it decides each delete again on its own parts. It can keep traces that the first store deleted, or delete traces that it kept, also spans written later. After you update, make a new backup and use the copy from there on.
- **An older build (0.2.1) cannot read the outcome record.** Its open for writing refuses a folder whose log has one after the last commit. It applies no record and does not change the log first. It can still delete files that no commit uses, and make its lock files.
- After a cut record it reads no more of that file, and after a gap in the numbers it reads no more records, as after a crash. A store that the new build closed has no outcome after its last commit: open and close it once with the new build before you go back.
- A delete that ran searches with no word limit at a restore, so that one search can take more memory than a normal call. Not measured.

### What `strict_log` does

`strict_log` (off by default) makes the open refuse a log it would cut short. The error names the file, and the open changes nothing. It refuses:

- above the last commit, a record whose number is not the last number plus 1 (a gap or a step back, also from file to file)
- any cut record or bad checksum

Without it, the open works as before, in silence: a damaged record ends its file, and a number out of order ends the replay. That is right for the torn end of a crash. It is wrong for a copy, where it would hide a lost file.

- **A strict open cannot know** of records after the last one of the copy.
- **Not after a crash of the store's own process:** the end of its local log can be cut, and the strict open then stops. Open the store the normal way, with the same sink.

## Limits

- Rust only. The server, Node and Python have no sink.
- The store does not make your copy durable: your `keep` must (the example flushes each file and its folder).
- A record that `keep` got can be one that no caller was told about: the process died before the answer, or `keep` died before it returned. A restore from the copy can then hold a write that got no success.
- No time limit for `keep` (above). The wait for `ready_at` is at most 1 s for each call; the call of `ready_at` itself has no time limit.
- **Not tested:** a bucket or a network, and a machine that stops (a copy ahead of the store is made by hand in the tests). No timed run.

### What is tested

On one Mac (macOS, Apple silicon), with a sink that writes to a local folder:

| test | what it does |
|---|---|
| `crates/core/tests/log_sink.rs` | A sink error, and a kill while `keep` waits. After each: a normal open, a new write, and a restore from an older backup and the copy. Also a copy ahead of the log, a copy with a gap, and an error of `start`. |
| `crates/core/tests/record_memory.rs` | A record of 40 MB, with no allocation above 1 MiB. |
| `crates/core/tests/model.rs` | The model test: crash copies opened from the sink's bytes, and a sink that stops with records it does not have. |
| `magpie-stress crash --sink` | `kill -9`. Then the store is opened the normal way with the same copy, or its log is replaced by the copy. After each kill, a restore from the first backup and the copy alone must equal the store. |

`ready_at` is tested in two ways:

- The tests count the calls and the wait of each write on a clock that the test moves.
- The model test (one seed in three) and the crash test (kills 0 and 1 of every 4) run a sink with a rate limit on the clock of the machine.

Decisions: `D489` to `D504` in [`docs/PLAN.md`](../PLAN.md). What the tests prove: `F132`, `F133` and `F134` in [`docs/FINDINGS.md`](../FINDINGS.md).
