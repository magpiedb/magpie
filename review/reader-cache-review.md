REVIEW IN WORK

# Review of the reader cache repair (`claude/fix-reader-cache`, `7ff22905`)

Notes as the review goes. The verdict and the final order come at the end.

## Part 1: reading the code (no test run yet)

Read: the whole diff, `crates/s3/src/reader.rs` whole, `copy.rs` (`saw`, `store`, `leave`, the switch), the reader in `crates/server/src/main.rs` and `lib.rs`.

### What holds, by reading

- **A block written after `keep`.** `Cache::put` is only called from `S3File::read_bytes`, so the file is open and counted. Its last close removes the blocks if `named` does not have the file (`reader.rs:160`).
- **A file opened after the move, from the manifest before** (`Reader::at`, `f[1]`). It is counted at `get_file_handle`, and its blocks go at its close.
- **The count of open files.** `S3File` is not `Clone`; Tantivy shares it as `Arc<dyn FileHandle>`, so one `Drop` per open. Both sides hold the cache lock. Nothing can panic between the count and `Arc::new`.
- **The lock order.** The cache lock is taken last and for no request to the bucket. `show` drops the lock of the folders before it takes the cache.
- **The window in `show`** between the new folders and `keep`: a close in it still sees the old `named`, keeps the blocks, and `keep` removes them a moment later.

### Suspects to try for real

1. `Cache::remove` ignores the error of `remove_file`, takes the block out of the list and the bytes out of the count (`reader.rs:137`). A file that cannot be removed stays on disk, and no status and no log says so.
2. `keep` and `close` call `remove_file` under the cache lock, which every read of every query takes (`touch`, `put`). To count in part 4.
3. `close` makes one name and one lookup per block of the whole file, cached or not (`reader.rs:168`). A 10 GiB file with 8 KiB blocks is 1.3 million of them under the lock.
4. `Reader::store` calls `show` without the lock `refreshing` (`reader.rs:387`). Two `show` at once can leave `named` at the older manifest. The server calls `store` once, before the refresh loop starts, so no normal path takes it.
5. With a full copy: `keep(.., true)` returns early when the manifest number is the same and no stray block was written. Open files of a store whose `store.refresh()` failed before the copy took over keep their blocks while the copy answers.
6. With a full copy that is about to answer (`saw` is true, `store()` is None), a refresh by the timer returns before `show` and before `keep`. Old blocks stay for up to the copy's patience (a quarter of the grace time, at most 5 min).
7. Two readers in one cache dir: each has its own list. One can write a block again that the other let go of; that one never learns of it.
8. A `.tmp` file whose write failed (a full disk) is in no list and stays until the next start.

## Part 2: tries with a real MinIO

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
