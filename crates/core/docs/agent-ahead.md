# The thread next to the caller of a load: `magpie-ahead` (D751, F221)

In a load of a store with pieces this thread makes the cuts and the documents of the large writes. With no log it makes their spool record too. Read this page before you change it.

The code: `src/store/ahead.rs`, `Store::ahead` and `Store::add_ahead` in `src/store.rs`, `Wal::spool_room` in `src/wal.rs`.

## When it runs

- A write starts it when all of this is true: the store has pieces, a load is on, the write has 512 KiB of text or more (`CUT_ASIDE`), and no other call of `Store::add` runs.
- It stays until the store closes. A store with no pieces, and a store that never takes a load, has no such thread.
- A small write, and each of several callers at once, makes its documents itself, as before. Its message goes through the thread too.
- When the system gives no thread, the caller does the work.

## The order

- From its start on, `Front::tx` leads to this thread, and the thread alone sends to the writer thread. So every message arrives in the order of the calls: writes, deletes, drops, commits, the close.
- `Store::ahead` changes the sender under the lock of `Front::tx`. What was sent before is in the queue of the writer thread already.
- The caller takes the number of its write under the lock of the log, as each write does. `Msg::Later` never comes to the writer thread.
- Never send to the writer thread past this thread.

## What a caller was told

- Every check that can refuse a write runs before the call returns: depth, ids, `Span::rules`, the reserve of the disk. After them no step that makes a document can fail (`Fields::to_doc_as_it_is`).
- This matters most with a log. The record is in the log before the documents are made. A record that cannot be applied would stop the next open.
- With a log, `Ok` means what it always meant: the record is in the log, and on disk with `Durability::Disk`.
- With no log nothing is promised before a commit. `Ok` says that the write has a number.

## An error in the thread

- The thread puts the error in `Shared::failed` BEFORE it drops the write. The writer thread looks there before each write and each commit, so no commit can hold a number after the lost write.
- After an error the thread makes no more writes.
- The commit, the close and every later write give the error. `Store::health` says `Failed`.
- The next open has every accepted write when there is a log, and the last commit when there is none.

## A full disk

- With a log this thread writes nothing to the disk.
- With no log it writes the spool. When that fails, the rules of an error hold, and the error names the full disk (`Error::disk_full`).
- Before D751 the call itself gave that error. Every later write was refused then too.
- The reserve (`Options::min_free_bytes`) refuses a write in its call, before the disk is full.

## A panic

- `Panicked` marks the store as failed and wakes the callers that wait for room. Then the rules of an error hold.
- It is dropped before the sender of the thread. So the writer thread sees the mark before it sees the end of its queue, and does not commit.

## The close

- `Store::stop` takes the sender, joins this thread, and then the writer thread. This thread first makes every write that is in its queue.

## The memory

- A write counts in the queue (`Shared::queued`) from its call until the writer thread has it. What its cuts hold is added when they are made.
- One write at a time is in the hands of the thread.

## The spool file

- The thread has a file of its own (`Wal::ahead`) and writes it with no lock held. With the lock, the caller waited a quarter of its time for its next number.
- A commit leaves the file, and the thread starts a new one. The old file goes when a commit holds every number that was taken before it was left.
- Two files must never have one name: `Wal::name`.

## Tests

| Rule | Test |
|---|---|
| when it runs, and the same answers | `a_thread_next_to_the_caller_prepares_the_large_writes_of_a_load` |
| the order | `the_calls_after_a_write_that_is_prepared_keep_their_order` |
| several callers | `several_callers_of_a_load_write_what_one_does` |
| an error, a panic, and the next open | `a_write_that_fails_next_to_the_caller_fails_the_commit` |
| a full disk | `a_full_disk_in_a_load_is_named_by_the_commit` (`tests/disk_space.rs`, macOS) |
| the spool file | `the_mark_and_the_spool` (`src/wal.rs`) |

A thread-local test switch of the caller does not reach this thread. `testing::FAIL_AHEAD` is handed over at its start.
