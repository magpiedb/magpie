# A copy of the write log (Rust library)

Not in 0.1.0, it comes with the next release. Only in the Rust crate `magpiedb`: the server, Node and Python do not have it.

A store keeps every accepted write in its write log until a commit puts it in the indexes. If the disk or the machine of the store is lost, the writes after the last backup are lost with it. A **log sink** is your code that gets a copy of every record of the write log, and a write returns success only after your code has its record. Put the copy where the store's disk is not: a second disk, a volume in another zone, your own bucket. With the last backup and the copy, you get every accepted write back.

The copy is opaque bytes for a replay. The form of a record is not an API, and there is no public decoder. It is not a stream of changes.

## Turn it on

```rust
use std::{fs, io::Write, path::PathBuf, sync::Arc};
use magpiedb::{Durability, LogRecords, LogSink, Options, Store};

struct SecondDisk(PathBuf);

impl LogSink for SecondDisk {
    fn start(&self, _next_seq: u64) -> std::io::Result<()> {
        fs::create_dir_all(&self.0)
    }
    fn keep(&self, first: u64, _last: u64, records: &LogRecords<'_>) -> std::io::Result<()> {
        let (tmp, name) = (self.0.join(format!("{first:020}.tmp")), self.0.join(format!("{first:020}.log")));
        let mut f = fs::File::create(&tmp)?;
        for block in records.blocks() {
            f.write_all(block)?; // at most 1 MiB each: never one buffer per record
        }
        f.sync_all()?;
        fs::rename(&tmp, &name)?;
        fs::File::open(&self.0)?.sync_all() // the new name too
    }
}

let sink: Arc<dyn LogSink> = Arc::new(SecondDisk("/mnt/second-disk/log-copy".into()));
let store = Store::open("./store", Options { durability: Durability::Disk, log_sink: Some(sink), ..Default::default() })?;
```

This example is compiled by `cargo test -p magpiedb --doc` (the docs of `LogSink` in `crates/core/src/sink.rs`).

## What the store promises your sink

- `start(next_seq)` is called once, by `Store::open`, after the store applied its own log again. `next_seq` is the number of the first record that `keep` will get. A read-only open never calls it.
- `keep(first_seq, last_seq, records)` gets every record the store writes to its log: in order, with no gap, each record once, one call at a time. The bytes are the bytes of the log file. Written one after the other into a file named `<first_seq as 20 digits>.log`, they are a file of the write log.
- The bytes come in blocks of at most 1 MiB (`records.blocks()`, or `record.blocks()` for one record). A record can be tens of MB: do not copy it into one buffer.
- One call can hold the records of many callers: they share it, as they share one disk flush.

## What a write waits for

These calls return success only after `keep` returned `Ok` for their record, with `Durability::Os` and with `Durability::Disk`: `write`, `upsert`, `write_scores`, `delete_trace`, `delete_traces` and `drop_before` (the deletes and the drop: after their commit and after `keep`). The drop of the retention timer (`Options::retention`) goes to the sink in its place too, but no caller waits for it.

So a slow `keep` makes every write slow. A sink that wants to try again after an error does it inside `keep`.

- **An error fails the store.** An `Err` (or a panic) of `keep` puts the store in `Health::Failed`: the call that waits gets an error, no later write is accepted, and `close` returns the error. Open the store again to go on. The record of a call that got an error can still be in the local log: the next open applies the local log, as always.
- **Memory.** The records stay in memory until `keep` returns. `Options::max_sink_bytes` (default 256 MiB) is the limit: at the limit a new write waits. A record larger than the limit waits until the sink holds nothing, then goes in alone.
- **No sink without a log.** `Durability::None` has no write log: a sink with it is refused at open.

## Get the writes back

1. Take the last backup of the store (`Store::backup` or `magpiedb::backup`; `BackupReport::wal_seq` is the last record it holds). Or take the store folder as it is.
2. Put the files of the copy into its `wal/` folder, in place of the files there.
3. Open it with `Options { strict_log: true, .. }`.

The copy must hold every record after the commit of the folder (after `wal_seq` of the backup). So delete a file of the copy only when a backup holds all its records.

`strict_log` (off by default) makes the open refuse a log it would cut short: above the last commit, a record whose number is not the last number plus 1 (a gap or a step back, also from file to file), and any cut record or bad checksum. The error names the file, and the open changes nothing. Without it, the open works as before: a damaged record ends its file, and a number out of order ends the replay, in silence. That is right for the torn end of a crash, and wrong for a copy, where it would hide a lost file. A strict open cannot know of records after the last one of the copy.

Do not open a store with `strict_log` after a crash of its own process: the end of its local log can be cut, and the open then stops.

## Limits

- Rust only. The server, Node and Python have no sink.
- The store does not make your copy durable: your `keep` must (the example flushes each file and its folder).
- A record that `keep` got can be one that no caller was told about (the process died before the answer).
- Tested on one Mac (macOS, Apple silicon), with a sink that writes to a local folder: the tests of `crates/core/tests/log_sink.rs`, the case of `crates/core/tests/record_memory.rs` (a record of 40 MB, no allocation above 1 MiB), the model test (`crates/core/tests/model.rs`: crash copies opened from the sink's bytes) and the crash test `magpie-stress crash --sink` (`kill -9`, the store's log replaced by the copy). No test with a bucket or a network.
- Decisions: `H1-D-NEW-1` to `H1-D-NEW-8` in [`docs/PLAN.md`](../PLAN.md); what the tests prove: `H1-F-NEW-1` in [`docs/FINDINGS.md`](../FINDINGS.md).
