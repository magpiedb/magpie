VERDICT: GO ON

# Review of the purge repair (ANU-159)

Reviewed: `git diff e40d0230 origin/claude/fix-purge-leaves -- crates`. One Linux machine, 4 cores, 15 GB, as root. Made-up texts only. Milliseconds here are counts, not a benchmark: other work ran on the machine in some runs.

No MUST FIX was found. The promise held in every run: no file of a segment with deleted text was left after `Ok`. The one exception is a file that the system refuses to remove (finding 1).

## Findings

### 1. SHOULD: a file that cannot be removed is only logged, and the purge says `Ok`

- Where: `crates/core/src/store/delete.rs:660` (`settle`). It drops the `failed_to_delete_files` that the garbage collection gives back.
- How to see it: `REVIEW_IMMUTABLE=1 .. --test review_purge_leaves cannot_be_removed` (root, ext4: `chattr +i` on one file). The purge returns `Ok`, and the file with the deleted text is in the folder.
- Not new: the repair did not change `settle`. No normal user gets here, so it is no MUST FIX.
- Proposal: the last collection of `purge_end` gives an error when that list is not empty. Not on Windows, where a mapped file cannot be removed.

### 2. SHOULD: a purge waits for lost merges that are not its own

- Where: `crates/core/src/store/delete.rs:722` (`purge_end`), `crates/tantivy/src/indexer/segment_updater.rs:726` (`schedule_lost_merges`). The look finds every lost merge of the store, also one that began after this purge.
- How to see it: test `many_purges_at_once_on_a_larger_store`. With 8 callers the longest wait was 1,041 ms and 16 looks. With 1 caller there was no wait, and the longest whole purge took 104 ms.
- No purge starved: 32 callers, longest whole purge 1,914 ms (1,352 ms before the repair). But nothing in the code gives a limit.
- Proposal: take the lost merges of the first look, and wait only for those. Each of them ends, so the wait has an end by its design.

### 3. SHOULD: the proof in the comment is not true, though the code is right

- Where: `crates/core/src/store/delete.rs:715`: "The purge started every merge that can make one".
- A merge also loses at a COMMIT that deletes every document of one of its segments (`SegmentManager::remove_empty_segments`). No second merge is needed. A second purge makes them too.
- How to see it: `a_merge_that_loses_at_a_commit` (`crates/tantivy/tests/review_lost_merge.rs`), 10 of 10 rounds.
- The code handles both. No commit runs between the look and the last collection, because both are on the writer thread.
- By reading only: a merge of ANOTHER purge can end between the two. A file can then stay a moment longer. It is of a segment that the other purge writes again, and the other purge waits for it.
- Proposal: correct the comment. Say in the docs of `purge_deleted` (line 260) that the promise is about text deleted before the call.

### 4. SHOULD: three planted bugs pass the builder's tests

- R3, R4 and R7 below. The traces half of `lost_merges` is needed: without it a file of `traces/` was left (R7). The report of the builder says that no such file was ever seen.
- Proposal: take `two_purges_at_once` and the three tests of `review_lost_merge.rs`. `two_purges_at_once` finds R4 and R7 by chance only (1 of 353 and 1 of 211 purges), so a test that makes that order on purpose is better.

### 5. LATER

- A merge of the merge rule that fails while it writes still collects no garbage (`segment_updater.rs`, `start_merge`, the `Err` arm). Its part of a segment stays until the next commit, merge or purge. A purge removes it.
- Next to a writer at full speed a purge takes seconds, because each step waits behind the queue. The same before the repair: longest 5,556 ms with it, 6,244 ms without it. Each "ask again" goes to the end of that queue too.
- The texts still say F??? and D???.

## What was looked for and not found

| The question | The answer |
|---|---|
| Can the new collection remove a file that is needed? | No case found. A new segment has a living `SegmentMeta` from `new_segment` on: merges, the workers of a load, `.del` files |
| The save of `meta.json` fails at the end of a merge | Before, no collection ran then; now one does. The updater's active meta still holds the old segments, so their files stay. Tested |
| The meta that `end_merge` gives back | It lives through the collection, so its files are there. A caller holds a living meta |
| A false "ask again" for ever under steady traffic | No. Segments of no commit yet are in the look, both lists are read under one lock, and a commit moves them in one step |
| Two purges, a drop, commits next to a purge | Each returns; see the counts |
| A writer that dies, a full volume | The purge ends with an error and does not hang. After a full volume the store still answers right |
| `close` next to a purge | `close` takes the store by value, so it cannot run next to a purge |
| A read-only store | `purge_deleted` refuses at its start, as before (read, not run) |
| Backup, export | Both hold open files. No copy missed a text |

## The runs

The builder's test, `PURGE_LEAVES=520`:

| Build | Purges that left or held a file |
|---|---|
| normal | 0 of 4,160 |
| `pieces-off-default` | 0 of 4,160 |

My tests (`crates/core/tests/review_purge_leaves.rs`), `REVIEW_SECS=30`, `REVIEW_KILLS=200`, one after the other:

| Test | normal | `pieces-off-default` |
|---|---|---|
| (b) 8 stores with writers that never stop | 249 purges, longest 869 ms | 292 purges, longest 867 ms |
| Merges that lose at commits | 656 purges, longest 347 ms | 672 purges, longest 317 ms |
| Two purges at once, 4 stores | 1,392 purges, longest 280 ms | 1,556 purges, longest 236 ms |
| 8 callers purge one store | 415 purges, longest 1,450 ms | 449 purges, longest 1,297 ms |
| A writer at full speed | 6 purges, longest 7,017 ms | 6 purges, longest 6,818 ms |
| (c) Backups and exports next to purges | 641 backups, 1,691 exports | 595 backups, 1,713 exports |
| (d) Kills in the middle of a purge | 200, all fine | 200, all fine |

In (b) the commit timer was 3 ms. The machine was the limit: each store made about 6 commits a second by a call, and those of the timer were not counted.

After each purge of test (b) the store was compared with a store that is never purged: counts, users, text, and the whole export. No span was lost or came back, no count was wrong, and no purge came near 60 s.

**The longest wait** (a copy of the code with a counter in the loop, 25 s per test, normal build):

| Test | Merges that lost | Purges that waited | Longest wait |
|---|---|---|---|
| (b) 8 stores, writers that never stop | 271 | 0 of 242 | 0 ms |
| Merges that lose at commits | 375 | 0 of 501 | 0 ms (76 ms in an earlier run) |
| Two purges at once | 573 | 132 of 1,223 | 130 ms |
| 8 callers purge one store (20 s) | 1,006 | 203 of 308 | 1,041 ms |

In (b) a lost merge had always ended before the first look. The whole purge took at most 846 ms there.

## My planted bugs

Each alone. "Builder" is `purge_leaves` (480 purges), `purge`, `delete` and `magpie_changes`. "Mine" is the two review files.

| # | The bug | Builder | Mine |
|---|---|---|---|
| R1 | `end_merge` collects only after a merge that lost | passes | passes |
| R2 | `end_merge` collects before the step, not after | fails | fails |
| R3 | `lost_merges` knows only the committed segments | passes | fails |
| R4 | `lost_merges` says yes only when every segment in a merge is gone | passes | fails |
| R5 | `purge_end` collects first, then looks for lost merges | passes | passes |
| R6 | `purge_deleted` gives up after five looks | fails, 12 of 480 | passes |
| R7 | `lost_merges` asks the span index only | passes | fails |
| R8 | `end_merge` gives back no meta | fails | passes |

- R1 is found by Tantivy's own test `garbage_collect_works_as_intended`.
- R5 is found by no test. It is hardly a bug: `end_merge` has collected already, so the order matters only if that collection failed.

## Test counts

| Command | Result |
|---|---|
| `cargo test --release -p magpiedb-tantivy` | 1,357 + 14 + 2 + 53 passed, 2 failed |
| The fail-point tests of Tantivy (debug build) | 5 passed |
| `cargo test --release --no-fail-fast -p magpiedb -- --test-threads=4` | 1,080 passed, 2 failed |
| The same with `pieces-off-default` | 1,080 passed, 2 failed |

- The 2 of Tantivy are `test_arg_check1` and `test_arg_check2`. They wait for a `debug_assert!`, which a `--release` build does not have. The repair does not touch that file.
- The third test of `review_lost_merge.rs` was written after the Tantivy run. It passes alone.
- The 2 of `magpiedb` are the two of `tests/upgrade.rs` that are known to fail for root. The counts hold my 11 tests; two of them (the full volume, the file that cannot be removed) do nothing without their variable, and ran apart.

## Not checked

- macOS and Windows. A crash of the machine (only kills of the process).
- A large store: the longest merges here took about a second. A lost merge of minutes was not made.
- A reader in another process next to purges, S3, the server.
- `drop_before` next to a purge has no test of its own here. Its effect, a commit that empties segments, has one.
- The removed files that the process holds open: only by the builder's test.
- `bench/magpie/run.sh`: no timed run was asked for.

My tests are also in `review/purge-leaves-tests.patch`.
