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
