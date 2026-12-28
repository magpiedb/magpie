# The thread next to the caller of a load: `magpie-ahead` (D751, F221)

In a load of a store with pieces this thread makes the cuts and the documents of the large writes. With no log it writes them to the spool too. Read this page before you change it.

The code: `src/store/ahead.rs`, `Store::ahead` and `Store::add_ahead` in `src/store.rs`, `Wal::spool_room` in `src/wal.rs`.

## The three rules that must hold

A review checks these first. Each has its reasons in a section below, and its test in the table at the end.

1. **The order.** The writer thread gets every message in the order of the numbers of the writes: writes, deletes, drops, commits, the close. So a commit holds all the calls before it and none after it.
2. **An error, a panic or a full disk in the thread.** No commit holds a number after a write that was lost. The commit, the close and every later write give the error. No accepted write of a store with a log is lost: the next open has it.
3. **A stop or a crash in the middle.** With a log, the next open has every write whose call returned. With none, it has the last commit, and nothing of the spool.

## When it runs

- A write starts it when all of this is true: the store has pieces, a load is on, the write has 512 KiB of text or more (`CUT_ASIDE`), and no other call of `Store::add` runs.
- It stays until the store closes. A store with no pieces, and a store that never takes a load, has no such thread.
- `magpie-server` never has one: its stores take no loads (`store_options`: `load_memory_bytes` is 0), and `import` and the upgrade give prepared writes (`internals::prepare_upsert`, `put`).
- While the thread has a write that it has not made (`Shared::later`), it takes the next one too, whatever its size (`Store::ahead`).
- Every other small write, and each of several callers at once, makes its documents itself, as before. Its message goes through the thread too.
- When the system gives no thread, the caller does the work.

## The order

- From its start on, `Front::tx` leads to this thread, and the thread alone sends to the writer thread. So every message arrives in the order of the calls: writes, deletes, drops, commits, the close.
- `Store::ahead` changes the sender under the lock of `Front::tx`. What was sent before is in the queue of the writer thread already.
- The caller takes the number of its write under the lock of the log, as each write does. `Msg::Later` never comes to the writer thread.
- Never send to the writer thread past this thread.

### The order of the cuts

- `Seen` learns from each text that is cut, and that decides how the next one is cut. So with one caller a write is cut after every write before it.
- That is why a small write goes behind a large one.
- Calls that overlap have no order between them, and never had one. Each one after the first makes its documents itself, and waits for nobody. A wait there would put several callers one after the other.
- A write that is refused (`Span::rules`) can have been cut or not: it depends on where it was made. So it can change the pieces of a later write.
- No answer depends on this order. The pieces of a store do: two runs of the same calls of one caller, with none refused, make the same ones.

## What a caller was told

- Every check that can refuse a write runs before the call returns: depth, ids, `Span::rules`, the reserve of the disk. After them no step that makes a document can fail (`Fields::to_doc_as_it_is`).
- This matters most with a log. The record is in the log before the documents are made. A record that cannot be applied would stop the next open.
- With a log, `Ok` means what it always meant: the record is in the log, and on disk with `Durability::Disk`.
- With no log nothing is promised before a commit. `Ok` says that the write has a number.
- An error of a call that meets a failing store does not say that the write is gone. The record goes into the log before the message goes into the queue. When the thread ends in between, the call gives the error, and the next open has the write, whole. The writer thread has the same gap, and had it before D751.

## An error in the thread

- The thread puts the error in `Shared::failed` BEFORE it drops the write. The writer thread looks there before each write and each commit, so no commit can hold a number after the lost write.
- After an error the thread makes no more writes.
- The commit, the close and every later write give the error. `Store::health` says `Failed`.
- The next open has every accepted write when there is a log, and the last commit when there is none.

## A full disk

- With a log this thread writes nothing to the disk.
- With no log it writes the spool. When that fails, the rules of an error hold, and the error names the full disk (`Error::disk_full`).
- Before D751 the call itself gave that error. Every later write was refused then too.
- The reserve (`Options::min_free_bytes`) refuses a write in its call, before the disk is full. With no log the call counts the bytes of the record without making it (`wal::raw_bytes`), so a record that is too large is refused there too.
- The bytes that the thread still writes are not on the disk yet. The reserve counts them (`Shared::unspooled`) until the write is made.

## A stop or a crash in the middle

What the process had in its queues is gone. What the next open finds:

- **With a log:** the record of each accepted write is in the log before its call returns. The next open applies all records after the last commit, in order. It does not matter if this thread had made the documents.
- **A write whose call had not returned:** its record is in the log whole, or it is a torn end that the open leaves out. That is as before.
- **With no log:** the last commit. The load also commits by itself, and such a commit holds the calls up to one of them and none after it (rule 1).
- **The spool:** `open` never reads it. It removes its files first (`empty_spool`), also a record that is half written. So no text of a write that was lost stays on the disk.
- **A machine that stops:** as before D751. `Durability::Disk` waits for the flush of the log in the call, and this thread has no part in it.

## A panic

- `Panicked` marks the store as failed and wakes the callers that wait for room. Then the rules of an error hold.
- It does that before the queue of the callers goes (`for msg in &rx`). So nobody sees a closed queue of a store that says it is well.
- It is dropped before the sender of the thread. So the writer thread sees the mark before it sees the end of its queue, and does not commit.

## The close

- `Store::stop` takes the sender, joins this thread, and then the writer thread. This thread first makes every write that is in its queue.
- `Store::close` and `Store::commit` give the error of a write that failed here. A drop gives none. With no log, a load that ends with a drop alone does not know if its last writes are stored.

## The memory

- A write counts in the queue (`Shared::queued`) from its call until the writer thread has it.
- It counts room for its cuts too, before it is let in (`cuts_room`): a quarter of its texts. What the cuts do not need goes back when they are made. So the queue stays under `max_queued_bytes`.
- One case can pass it by a little: many spans, each with a text of about 256 bytes that is cut. The list of the pieces of such a text is larger than a quarter of it.
- The reserve asks for the same number that the queue counts then.
- The writes that go through this thread may have less in the queue than `max_queued_bytes`: a quarter of it, or three writes of the size of the new one (`queue_limit`). Three writes keep the thread and the writer thread at work.
- Only these writes count there (`Shared::ahead`). Never count other work: scores that come without end kept a write out for as long as they came.
- Before that limit the queue filled up to 256 MiB of texts, because the caller has no other work now (F221). More than three writes only wait.
- A write that does not go to this thread has the whole `max_queued_bytes`, as before.

## The spool file

- A span is in the spool with its input and output as they are: two lengths, the JSON of the span with both texts empty, the two texts (`wal::write_raw`, D759). The write log keeps its JSON. The JSON of long texts was most of the work of this thread on `real-lmcache`.
- The spool has this one layout, also for the small writes that their caller makes (`Wal::raw`). Only `Writer::read_span` reads it, by the reference of one span (`wal::read_raw`), and the checksum of the reference covers the lengths and the texts.
- The record is written while the texts are cut (`record_next_to_cuts`), with no copy of it in memory. When that write fails, the store fails before the documents are made.
- The thread has a file of its own (`Wal::ahead`) and writes it with no lock held. With the lock, the caller waited a quarter of its time for its next number.
- A commit leaves the file, and the thread starts a new one. The old file goes when a commit holds every number that was taken before it was left.
- Two files must never have one name: `Wal::name`.
- So the place of a span (file, first byte) is not the order of the writes. `Writer::rebuild` takes the order of the facts of the trace, which is that of the queue.

## Tests

| Rule | Test |
|---|---|
| when it runs, and the same answers | `a_thread_next_to_the_caller_prepares_the_large_writes_of_a_load` |
| the order of the cuts | `a_small_write_behind_a_large_one_is_cut_after_it` |
| the order in a rebuild, with two spool files | `a_rebuild_keeps_the_order_of_the_writes_of_a_load_with_two_spool_files` |
| the order | `the_calls_after_a_write_that_is_prepared_keep_their_order` |
| several callers | `several_callers_of_a_load_write_what_one_does`, `a_caller_next_to_another_one_does_not_wait_for_its_write` |
| an error, a panic, and the next open | `a_write_that_fails_next_to_the_caller_fails_the_commit` |
| a hard stop with writes in the thread, and a torn record in the spool | `a_hard_stop_with_writes_in_the_thread_next_to_the_caller` |
| a full disk | `a_full_disk_in_a_load_is_named_by_the_commit` (`tests/disk_space.rs`, macOS) |
| the queue | `the_queue_of_a_load_has_room_for_the_cuts_and_holds_three_writes`, `other_work_in_the_queue_does_not_keep_a_write_of_a_load_out` |
| the reserve | `a_large_write_of_a_load_asks_for_the_room_of_the_records_that_wait`, `a_large_write_of_a_load_is_let_in_with_what_it_counts` (`tests/disk_space.rs`) |
| the spool file | `the_mark_and_the_spool` (`src/wal.rs`) |
| a span of the spool, a changed byte, a full disk at any byte | `a_span_of_the_spool_has_its_texts_as_they_are` (`src/wal.rs`) |
| a rebuild that reads both spool files, and a changed byte in each | `a_rebuild_reads_its_spans_from_the_spool` |

A thread-local test switch of the caller does not reach this thread. `testing::FAIL_AHEAD` is handed over at its start: an error, a panic, half a record in the spool, or a wait before each write.
