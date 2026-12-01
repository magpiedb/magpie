# Storage: writes, commits, merges, drops, deletes, masking

Read the root `AGENTS.md` and `crates/core/AGENTS.md` first.

## Write path and write log

- Writes go: caller -> write log (`wal.rs`) -> queue -> one writer thread -> index. `commit()` waits for that thread. There is no `rollback`.
- `write` appends and does not look for an old version. `upsert` replaces by trace id + span id.
- The write log is JSON. `serde_json` needs the `float_roundtrip` feature or numbers change by one bit on recovery. Do not remove it.
- `Wal::open`: a record that is cut or has a bad checksum ends ITS FILE: the rest of that file is dropped. Later files are still read, and their records are taken when they go on exactly at the next record number (after such a crash the store wrote on in a new file); a gap in the numbers stops all replay. This is point-in-time recovery (the model test's `tear_log` is the contract: a cut at any byte or one flipped bit in the last record, and the store opens as a prefix of the accepted writes). Do not make `open` fail when whole records follow a damaged one: after a power loss with `Durability::Os` the unsynced tail can look like that, and a store must come back after a power cut. Damage that the RUNNING writer finds in a record it wrote is another case (it needs a durable mark, see `docs/DESIGN-PIECES.md`).
- One writer per store folder is kept by `WriterLock` (`store.rs`): a lock of the operating system on `.magpie-writer.lock`, taken as the first thing of a writer `open` (after the check of the mask policy), before it reads or changes an index or the write log, and held until the store is gone (`Store::stop` has joined the writer thread before). Tantivy's two writer locks come too late: before them an open makes the indexes of a new folder and reads the commit numbers, and `Wal::open` deletes log files that the last commit covers and starts a new one. `tests/second_writer.rs` has the ways an accepted write was lost, each seen to fail without its fix: a refused second writer deleted the live store's log file after it saw a gap (`gap`); it cut the live store's empty log file (`truncate`); a writer took a store that had just closed with a commit number that was old by then (`stale`); a second writer put the empty `meta.json` of a new index over the one of a commit (`create`); a store closed after a panic of its writer thread while a merge still ran, and that merge later put its `meta.json` over the one of the next store (`panic`).
- Two things keep a store that is gone from the folder of the store that comes after it. (1) Every index writer of a store is a `Drained` (`new_index_writer`): it waits for its merges when it goes away, also in a panic of the writer thread and on an error in `open`. Never hold a raw `IndexWriter` in the store: Tantivy's own drop does not wait (F24). (2) The wait is not enough: Tantivy's `wait_merging_threads` returns EARLY, with merges still running, when an indexing thread failed (a disk that cannot be written). So every change of a file through `IndexDir` (`delete`, `open_write`, `atomic_write`) goes through the `Fence` of its store, and `WriterLock` closes the fence before it frees the folder: a thread of the old store that goes on later is refused. `tests/second_writer.rs`, the cases `panic` (the wait) and `disk-error` (the fence; it fails without the fence: the old merge put its `meta.json` over the one of the next store). What the fence does not stop: an old thread that has a file OPEN can still write into that file; such a file is in no `meta.json`, and the next open deletes it (`remove_unfinished`).
- Code of this repo that changes files of a store folder with no store open takes the writer lock through `internals::writer_lock`: the S3 writer in `prepare` (while it decides and downloads; `Store::open` takes it again after), and `magpie_s3::restore`, which does its whole work under it (the look "is the folder empty or a download that did not finish", the download, the end of the download). `is_empty` of the S3 writer does not count the lock file. Test: `a_download_needs_the_folder` (`crates/server/tests/s3.rs`).
- What the lock does NOT cover: a file system where `flock` does not exclude (some network file systems); a child process that inherits the open file. Windows is not built or tested.
- The switches of `tests/second_writer.rs` are for the whole process, so the test has its own file: `testing::HOLD_AT` (per thread: where the next open of that thread waits), `HOLD_MERGE_END` (the next save of the span index's `meta.json` that is not a commit's waits: `COMMITTING` says when a commit runs), `MERGES_STARTED`, `HOLD_WAITING` / `HOLD_RELEASE`, `PANIC_WRITER_NOW`, `FENCED`. Hold a merge of the SPAN index only: a commit after it would wait for ever behind a held merge of the traces index (both use one thread of Tantivy for their saves).
- A batch whose JSON does not fit the `u32` length of a log record is refused in `Wal::encode`, before it is appended (`record_len`). Any new length field of the log must use the same check: a length that wraps reads as damage at the next open.
- With `commit_interval: None` the store still commits on its own when `max_queued_bytes` are waiting. That count is span text plus 512 bytes per span (`FACT_BYTES`), not the 4 KB per span of the write queue: with 4 KB, bulk loads of 1 KB spans committed five times too often (F21, D22).
- `open` applies the write log again and commits: after a crash, the commit of the replayed writes is on disk when `open` returns.
- Tantivy keeps every delete in memory while a merge runs. Many `upsert`s of stored spans cost memory; an `upsert` of a span of a trace that is new in this commit asks for no delete (`PendingTrace::new`, D55).

## Commits and recovery

- Each store commit commits `traces/` first, then the spans. The commit record says what the traces commit changed; if the process stops between the two, `open` takes that commit back in `traces/` (`Writer::repair`). Test: `crash_between_the_two_commits` (a child process aborts in that window).
- The writer keeps one summary per trace and one saved-sum row per (hour, kind, model), both rebuilt at each commit from the spans it touched. If you change how spans are written, the model test must still show "summary == summary computed from the live spans" and exact sums after every commit.
- The traces index also has one session row per session id (D31, `session.rs`). At each commit the writer rebuilds the row of every session that a touched trace was in before or is in after: the summaries in the last commit, minus the touched traces (by trace number), plus their new summaries. The commit record names them for `repair`. A trace's session before a commit is the one of the summary made at the last commit (`Facts::last`), or of the summary made from its committed facts when the trace is not in the cache. If you change how summaries are written, the model test must still show "session row == row computed from the live traces".
- Every trace has a number (`trace_num`, on spans and summaries), given by the writer. Joins in `find_traces` compare numbers through a bit set, not id strings. A span and its trace's summary must always carry the same number.
- A read-only store never uses Tantivy's `OnCommitWithDelay` reload: it goes through `Follow`/`Pinned` (D26), which take both indexes at one `wal_seq`. After a writer stops between its two commits, read-only opens fail (after 10 s) until a writer opens the store and repairs it.
- `Store::on_commit` runs inside Tantivy's commit: keep the hook short, never call the store from it, never panic. Copy or open the files in the hook: a merge can delete them soon after.
- Both indexes are opened through `IndexDir` (`crates/core/src/dir.rs`), never `Index::open_in_dir` or `MmapDirectory` directly. It flushes the drive once per commit point instead of once per file (macOS `F_FULLFSYNC`); that made commits 3 to 4x faster.
- A writer deletes leftover segment files of an unfinished commit when it opens (`remove_unfinished`). Without it, a later commit can fail with "file already exists" after a crash.

## Index writers

- Never drop an `IndexWriter` without `wait_merging_threads` if the folder can be opened again in this process: Tantivy frees the lock at once and still runs queued tasks (the end of a merge writes `meta.json` and deletes files). The writer thread waits on `close` and on drop (F24).
- Every new `IndexWriter` must go through `new_index_writer` in `store.rs`. It uses up one operation number to avoid a Tantivy 0.27 bug that brings back deleted documents (FINDINGS F17, bug 6). Do not create an index writer any other way.

## Trace summaries and big traces

- The rules of a trace summary are in `trace::Running` only (D67). `tests/model.rs` has its own copy (`summarize`). Change them together.
- A trace with 256 spans or more (`BIG_TRACE_SPANS`) has a table of span places and a running summary in the writer (`Facts` in `store.rs`). The running summary must always be the summary of exactly the spans in the list. Spans leave it by span id, all spans of one id at once.
- Sums in `Running` are 128 bits. A sum cut at the 64-bit maximum cannot give a span back.
- `Facts::forget_texts` relies on the new spans being the tail of `slots`.
- The cache of span facts holds about 450 bytes per span (`cache_memory` test), not 200.
- `testing::BIG_TRACE_SPANS` and `testing::PANIC_IN_WRITER` are per thread: a store takes them from the thread that opens it. The model tests set big traces from 1, 6 or 256 spans by seed; `magpie-stress --big-from N` does it for the crash test.
- The planted bugs of ANU-64 are in `results/planted-bugs-anu64.jsonl`. After a change of `Facts`, `Running` or the model generator, plant them again. `model_big_traces` fails when the generator makes a shape fewer than 12 times.
- A panic of the writer thread marks the store as failed and wakes the callers (D68). Never let a caller wait on something only the writer thread can give without a look at `Shared::failed`.

## Merges and segments

- Both indexes merge with our own rule (`merge.rs`, `CappedMerges`), never Tantivy's `LogMergePolicy`: its merges have no size limit (one `traces/` segment once held 86% of the summaries, F21, D23) and it ignores time. Our rule merges only neighbours in time, so no two segments cover the same time (D35). Lists that stop early (D36) and cheap retention depend on that. Before you change the rule, run `magpie-scale segments` on a 10 M store: "segments that cover one moment" must stay 1.0. Three versions were needed (F29): a merge rule is not done until that report and a back-to-back timed run say so.
- Tantivy gives a merge rule only the segments that no running merge holds. Without the others, the segments on both sides of a running merge look like neighbours. Our rule reads all committed segments (`committed_of`) and treats the missing ones as walls.
- Two neighbours alone do not merge; a pair merges only when a third one waits behind it.
- The merge limit comes from the span sizes in the commit payload (D42), never from the spans written since the open. A store drops only while it is open: the server opens every tenant store once per hour for this.
- A finished span segment stays finished until a third of it is dead (`Seg::open`, D56). The traces index (`Cap::Share`) counts live documents only. If you change either: run `magpie-scale delete --user user_0` on a 10 M store and `bench/magpie/run.sh small zstd live`, and read the segment counts.
- `meta.json` on disk is behind Tantivy's list of segments for a moment after each merge (the list changes first, the file is saved after). Code that reads `searchable_segment_metas` and then acts on a segment must wait for the updater thread first (`Writer::settle`), or it sees a segment that is gone (F43). `testing::META_SAVE_PAUSE_MS` makes the gap wide for a test.
- `Store::segments()` lists both indexes; `segment_count()` is the span index only.
- See `bench/AGENTS.md`: bench data is not in time order.

## Drops (retention)

- A drop (`Store::drop_before`, D40) is a commit of its own, and its commit record holds only the cutoff. Never put other work in that commit: `repair` finishes a half-done drop from the cutoff alone (`finish_drop`).
- Everything made from spans must be handled in `Writer::drop_inner`, and in the two references: `State::drop_before` in `tests/model.rs` and `Op::Drop` in `stress/src/main.rs`.
- The drop finds its traces as "summaries that start before the cutoff". That holds only while a summary's start is its earliest live span. The cutoff is a whole hour because the saved sums are per hour: if the row size changes, the cutoff rule changes too.
- The retention timer sends the drop through the callers' queue. The writer thread must never hold a sender of its own: the thread ends when the queue closes.
- A segment that crosses the retention cutoff keeps its dead documents (D41). The cutoff for that rule (`retire_before`) is in memory only.

## Deletes and purge

- A delete (`Store::delete_traces`, `store/delete.rs`, D46) is a commit of its own, and its commit record holds only `delete: true`. Never put other work in that commit: `finish_delete` removes every span whose trace has no summary.
- Everything made from spans must be handled in `Writer::delete_inner`, and in the two references: `State::delete_traces` in `tests/model.rs` and `Op::DeleteTraces` in `stress/src/main.rs`. Validate a delete before it goes into the log: a record that fails on replay stops `open`.
- A test for deleted spans must delete in the last commit and assert that `Store::segments` shows `deleted_docs > 0`. With an early delete, a merge removes the dead spans and the test proves nothing.
- A test secret with a repeat inside it is not stored as it is by LZ4, so a raw search of the files does not find it. Use fixed letters with no four letters twice, and search for the middle (`unique`, `holding` in `tests/delete.rs`). Never make a secret from the process id: 13.6% of the ids gave a repeat, and the test failed by chance (F41).
- `purge_deleted` (D47) uses `IndexWriter::merge` on one segment. Tantivy does not check that a segment is already in a merge: the second merge to end fails, which is not fatal. The purge handles it with a second round.
- The purge's groups come from `CappedMerges::purge_plan`, which runs the rule's own code. Never write a second ordering. Round 2 is each segment alone: the proof in `Store::purge_deleted` needs that.
- The cascade of session scores is in `delete_inner` and in `commit_inner` (drop only). The references are `State::delete_traces`, `State::drop_before`, `Model::empty_sessions`.

## Doc store

- The doc store settings are not part of the file format (D69). A writer applies `compression` and `docstore_block_bytes` at each open. A merge with no deletes copies whole blocks, so old data keeps its block size.
- The reader's block cache is bounded in bytes (`doc_cache_blocks`, D70). If the default block size changes, read that function.
- The default doc store settings of the span index are zstd 9 and blocks of 1 MB (D74, F50). A read of one stored span unpacks its whole block: a whole trace takes 0.3 to 0.5 ms, a page of 50 search results with previews 2.9 to 6.2 ms (one stored span per row). Lists of traces and sessions read no stored span (D71). Never add a read of a stored span to a list without a count of the blocks it unpacks.
- The traces index always has doc store blocks of 16,384 bytes and zstd 3 (`doc_store(opts, i)` in `store.rs`, D72). Never give it the span index's block size: a list of traces would unpack big blocks again.

## Masking

- Masking of private data (D77, `crates/core/src/mask.rs`) runs in ONE place: `Store::add` and `Store::write_scores`, before `self.record(..)` makes the log record. Never mask later, and never add a write path that does not go through these two: the log, both indexes, the summaries, the previews and the exports must only ever see masked text. Replay never masks (the records are masked), so a store opens with any policy or none. (also in the root file)
- What is masked: `input`, `output`, `error`, string values in `attributes` and `events`, and a score's `label` and `comment`. What is not: ids, `name`, `kind`, `model`, `service`, `environment`, `tags`, attribute keys, numbers, a score's `name`, `source`, `authorId`, `evalId`. A new text field of `Span` or `Score` must be put on one of the two lists: in `Mask::span` or `Mask::score`, in `ids_names_and_labels_are_not_masked` (`tests/mask.rs`), and in the docs (`crates/server/README.md` "Masking", the Node and Python READMEs, `index.d.ts`, the `.pyi`).
- The built-in mask rules have one reference: the table `TABLE` in the tests of `mask.rs` (text in, masked text out; a text that must not change is there with itself). Change a rule and its rows together, and the table of `crates/server/README.md`. A built-in regex has `BEFORE` in front of it and no `\b` at its start: `\b` does not see the `n` of a JSON `\n` as an escape, and a key right after one was then missed.
- A mask check may only refuse matches of a bounded length (the search goes on one character after a refused match). A rule with a check and an unbounded match makes the search quadratic on text made for it.
- All mask rules match on the ORIGINAL text (`Mask::masked`): never run one rule on the output of another. After a change there, plant the bugs of `results/planted-bugs-anu46.jsonl` again.
- The mask counts go up only after `submit` took the write (`Mask::count`): a refused batch counts nothing. They are in memory only and start at 0 at each open (in the server: also when a tenant's store was closed and opened again).
