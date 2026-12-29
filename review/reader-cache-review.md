VERDICT: GO ON

# Review of the reader cache repair (`claude/fix-reader-cache`, `7ff22905`)

No product code is changed on this branch: only tests and this report. The tests: `review/reader-cache-tests.patch`.

## The three promises

| promise | result | proof |
|---|---|---|
| 1. No block of an unnamed key after the move, and the count is right | holds in every run | 60 s stress twice, 50 kills, 30 runs of the server test |
| 2. No wrong byte, no new error | holds in every run | 21.2 million answers checked, 0 wrong, 0 errors with the repair |
| 3. Hits and a restart still work | holds | the builder's unit tests; the kill test restarts 50 times |

Limits: a local MinIO from `go install`, one Linux machine with 4 cores, a small store (a cache of 0.1 to 30 MB), made-up texts. A full copy was tried for 30 s only.

## Findings

No finding is a MUST FIX, so the repair can go on. Findings 1 to 4 are worth a change before the release text promises the removal. Lines are of `crates/s3/src/reader.rs` at `7ff22905`.

### 1. SHOULD: a block file that is not removed stays, and nothing says so

- **Where:** `Cache::remove`, line 140. The error of `remove_file` is dropped; the block leaves the list and the count.
- **How to see it:** `a_block_that_cannot_be_removed` (`chattr +i` on a block with a planted word). The file is there after a start, a refresh and a second start. `/v1/storage` counts 65 blocks; the folder has 66.
- **Why not MUST:** it needs a file that the system refuses to delete. No normal path does that.
- **Proposal:** count the failures and keep the bytes in the count. Show `removeFailed` and the last error in `cache` of the status, and one line through `Trouble`.

### 2. SHOULD: the docs promise the removal with no limit

- **Where:** `docs-site/operations/deletes.mdx` line 90, and the cache row of `docs-site/reference/server-s3.mdx`.
- **What is missing:** when a block does NOT go. A user who deletes for privacy reads this line as "gone".
- **Proposal:** a short list under the line: a query that still runs; a server that is stopped or cannot reach the bucket; the bytes are unlinked, not overwritten; with `--copy-dir`, up to 5 min later (finding 7).

### 3. SHOULD: `keep` removes the files under the lock that every read takes

- **Where:** `Cache::keep`, lines 153 to 155, called with the lock held (lines 371 and 426).
- **How to see it:** `review_how_long_keep_holds_the_lock`. With 100,000 blocks in the list, a read waited 435 ms (half to let go) and 839 ms (all).
- **Who meets it:** small blocks. `--cache-block-kb 8` with the default 1 GiB is up to 131,072 blocks. With 1 GiB of 1 MiB blocks the wait was 25 to 62 ms.
- **Proposal:** take the names out of the list under the lock, and remove the files after it is released.

### 4. SHOULD: no test sees a cache that lets go of blocks it should keep

- **How to see it:** planted bug B below. `named` held only the files of the spans index, so every block of the traces index went at each move and each close. Every unit test and the server test pass.
- **Proposal:** a unit test that moves to a manifest that names the same files, reads a file of `traces/` again, and expects no GET.

### 5. LATER: the last close of a large file walks every block number

- **Where:** `Cache::close`, line 168: one name and one lookup for each block of the file, cached or not.
- **How to see it:** the same test. A 10 GiB file with 8 KiB blocks: 109 ms under the lock. 100 GiB: 1.2 s. With 256 KiB blocks: 3.5 ms.
- **Proposal:** keep the cached block numbers of each file, and walk those.

### 6. LATER: with a full copy, open files of the idle store can keep their blocks

- **Where:** `Cache::keep`, line 148. With the same manifest number and no stray block it returns before it looks at open files.
- **When:** the store of the bucket showed the manifest, its `store.refresh()` failed, and then the copy took over. By reading only: not run.
- **Proposal:** remember whether the last `keep` of this manifest took open files too.

### 7. LATER: with a copy that is about to answer, nothing goes for up to 5 min

- **Where:** `Reader::move_on`, lines 422 to 428. `saw` is true and `store()` is None: the refresh returns before `show` and before `keep`.
- **How long:** the copy's patience, a quarter of the grace time, at most 5 min (`copy.rs:268`). By reading only: not run.
- **Proposal:** say it in the docs (finding 2), or call `keep(&newest, false)` there: open files are safe by their count.

### 8. LATER: two readers in one cache dir are still not refused

- **Is it worse than before?** Not in the run: 30 s with readers 0 and 1 in one folder gave 0 wrong answers and 0 errors, with the repair and on main.
- **By reading:** one reader removes a block, the other fetches it again. Never a wrong byte: a block is written whole and renamed.
- **What stays open:** a block that one reader wrote after the other let it go is in the folder until that reader's next start. The run left 0 such blocks.
- **Proposal:** a lock file in the cache dir at `Reader::open`.

### 9. LATER: `Reader::store` calls `show` without the lock of the refresh

- **Where:** line 387. Two `show` at once can leave `named` of the cache at the older manifest.
- **How to see it:** `review_two_shows_at_once` did not hit it in 300 rounds. The server calls `store` once, before its refresh loop.
- **Proposal:** take `refreshing` there.

### 10. LATER: small things

- **`docs/S3.md` line 121** still says that every fetched block is in the cache after a refresh.
- **The status** has no count of the blocks that were let go. An operator cannot see that the repair ran.
- **An export** that began on the bucket before a copy took over can end early (the builder's report says so). It did not before the repair.
- **A `.tmp` file** of a write that failed stays until the next start, as before.

## My planted bugs, each alone

| bug | unit tests of the builder that fail | the builder's server test | my stress, 20 s |
|---|---|---|---|
| A. the last close leaves block 0 | 3 | passes | passes |
| B. `named` holds only the spans index | **0** | passes | passes |
| C. `keep` returns early also with a stray block | 1 | passes | passes |
| D. the last close lets go only after a stray block | 2 | passes | passes |
| E. `show` keeps the files of the manifest before | 3 | passes | passes |
| F. the last close leaves the last part block | 3 | passes | passes |
| G. the last close lets go of named files too | 3 | passes | passes |
| H. a close of a named file is not counted | 1 | fails | fails |

- **Caught by no test of the builder: B** (finding 4). My kill and stuck tests stop on it, but only in a check of their own setup.
- The unit tests carry the proof. The server test caught 1 of my 8.
- My stress run is weak for a bug of the close: the next manifest sweeps what a close left. It passed A, D, E and F.

## Test counts

| what | result |
|---|---|
| the builder's server test, 30 runs | 30 pass |
| `cargo test --release -p magpie-s3` | 96 passed, 0 failed, 2 ignored (my two counts); my 4 MinIO tests pass |
| `cargo test --release -p magpie-server` | 637 passed, 0 failed, 3 ignored; in it `--test s3`: 97 passed, 0 failed, 11 NOT RUN |
| `cargo check --workspace --all-targets` | passes |

`the_flags_of_the_login_are_checked` was skipped: it hangs as root, as the builder said. I did not run it.

The 11 NOT RUN: 9 upgrade tests (they need a build with `magpiedb/test-next-format`) and 2 that need a server of 0.4.0.

## What I did not check

- Amazon S3, macOS, the MinIO of CI, the older servers, the 11 tests that were NOT RUN, `s3-planted.sh`.
- Findings 6 and 7: by reading only.
- A full disk, and a short block file after a crash of the machine (no flush before the rename; so before the repair too).
- A large store. The files here have a few blocks each.
- The default cache (4,096 blocks of 256 KiB): its wait under `keep` was not counted.
- The lock times are one run on one machine, with other tests idle.

A flaw of my tests: a run leaves its MinIO process and its folder in the temp dir. I stopped mine by hand.

## The tries with a real MinIO

MinIO is `go install github.com/minio/minio@latest`, not the one of CI. One machine (4 cores, Linux), made-up texts. The tests: `crates/s3/tests/reader_cache_review.rs`.

### (b) One writer and 3 readers, 60 s

The writer writes a round of 6 traces, deletes the round of two before, purges, and waits for the bucket each time. Each reader runs queries on 4 threads and refreshes every 15 ms. Reader 2 has a cache of 48 KiB, so it evicts all the time.

Each answer is checked against the writer's states between the manifest the store had loaded before the query and the one the folders showed after it.

| run | grace | answers | wrong | errors of a query or a refresh | blocks of no named key at the end | files with planted bytes at the end |
|---|---|---|---|---|---|---|
| the repair | 1 s | 10,896,341 | 0 | 0 | 0, 0, 0 | 0, 0, 0 |
| the repair | 250 ms | 10,274,025 | 0 | 0 | 0, 0, 0 | 0, 0, 0 |
| `reader.rs` of `origin/main` | 1 s | 11,005,698 | 0 | 0 | 10,288, 8,878, 2 | 469, 469, 0 |
| `reader.rs` of `origin/main` | 250 ms | 9,604,421 | 0 | 1 refresh ("deleted object") | 11,416, 9,828, 0 | 521, 521, 0 |

- With the repair the cache's count of bytes and blocks was the folder's, for all three readers, in both runs.
- GETs that met a deleted object (`notFound`), reader 2, grace 250 ms: 97 with the repair, 8,608 on main. `Reader::query` answered each with the newest manifest. One run each: not a comparison of rates.
- During the runs a cache dir held planted bytes at 49 and 53 of the checks, so the end check is not empty.
- About a third of the answers had one possible state only. The others had two or more (a refresh during the query).

### (c) A reader killed while it lets go, 50 times

A cache dir of 731 blocks of 1 KiB, 515 of them of files that the newest manifest does not name. A child process opens a reader on a copy of it and is killed at a random moment of the open (about 7 ms).

| killed | times |
|---|---|
| before the first removal | 20 |
| in the middle (some old blocks gone, some there) | 15 |
| after the last | 15 |

After each kill the next reader on the folder opened, gave the right counts and spans, held no block of an unnamed file, and its count was the folder's: 50 of 50.

### (d) A block file that cannot be removed

| case | panic | answers | the file | the count of the cache | the status |
|---|---|---|---|---|---|
| `chattr +i` on a block with a planted word | no | right | stays, after a start, a refresh and a second start | 65 blocks, 326,298 bytes; the folder: 66 files, 330,387 bytes | says nothing |
| a folder with the name of a block | no | right | stays | 65 blocks; the folder has 65 files and the folder | says nothing |

The count is that of the list, so the folder holds more than the cache says, by the files that did not go. Each start takes the file into the list again and fails again, in silence.

### How long `keep` holds the lock of the cache

A count, one machine, not a benchmark. A thread that asks the list every 200 µs (as each block of each read does) waited as long as `keep` ran.

| blocks in the list | to let go | `keep` holds the lock |
|---|---|---|
| 1,000 of 64 bytes | 500 | 2.7 ms |
| 1,000 of 64 bytes | 1,000 | 4.8 ms |
| 100,000 of 64 bytes | 50,000 | 435 ms |
| 100,000 of 64 bytes | 100,000 | 839 ms |
| 1,024 of 1 MiB (1 GiB) | 512 | 25 ms |
| 1,024 of 1 MiB (1 GiB) | 1,024 | 62 ms |
| 50,000, a new manifest, nothing to let go | 0 | 12 ms |

The last close of a file that the manifest does not name, with none of its blocks cached:

| file | block | the close holds the lock |
|---|---|---|
| 10 GiB | 256 KiB | 3.5 ms |
| 10 GiB | 8 KiB | 109 ms |
| 100 GiB | 8 KiB | 1,232 ms |

Source: `review_how_long_keep_holds_the_lock` in `reader.rs` (ignored test). ext4 on a virtual disk; another file system removes at another speed.
