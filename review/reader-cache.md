FIX DONE 7ff22905

# The cache of an S3 reader let go of nothing until it was full

A read-only server on S3 kept blocks of purged files in `--cache-dir`. Now a block stays only while the newest manifest names its key, or while a running query has the file open. The repair is `0cb3a1d8`; `7ff22905` adds one check to a test.

## Before and after

| run | result | source |
|---|---|---|
| server test on main (`1a806ef`) | 20 of 20 fail | `a_reader_lets_go_of_purged_files`, `crates/server/tests/s3.rs` |
| the same test with the repair | 50 of 50 pass | the same |
| the 7 fast reader unit tests | 50 of 50 runs pass | `cargo test --release -p magpie-s3 --lib reader:: -- --skip cold` |

The server test checks three read-only servers: one that runs all the time, one that was stopped before the delete and starts after the cleanup, and one that answers from a full copy. On main it stops at the first one.

## Which files held the text

- On main, 36 to 45 cached blocks belonged to files that the newest manifest did not name: `.store`, `.term`, `.fast`, `.idx`, `.pos`, `.fieldnorm` and `.del`, of both indexes.
- The planted word was there as plain bytes in a `.fast` block of the traces index, in all 20 runs (it is in the name of a score).
- The `.store` blocks were found by their keys. The word was not found in them as plain bytes in this test.

## The repair

- `Cache::keep` runs at `open` and when the folders show a new manifest. It deletes the blocks of files that the manifest does not name, and their bytes from the count.
- The blocks of an open file stay until its last `S3File` is dropped. The object can be gone from the bucket, so a running query must not lose them.
- While a full copy answers, the idle store of the bucket keeps its files open for ever. There the open files go too.
- It looks at the list in memory, never at the folder, and only when the manifest is new.

## Planted bugs, each alone

| bug | unit test that fails | server test |
|---|---|---|
| 1. a refresh lets go of nothing | 4, one is `a_query_of_the_old_manifest_keeps_its_blocks_until_it_ends` | fails |
| 2. a start lets go of nothing | `a_start_lets_go_of_what_the_newest_manifest_does_not_name` | passes |
| 3. open files lose their blocks too | `a_query_of_the_old_manifest_keeps_its_blocks_until_it_ends` | passes |
| 4. the last close lets go of nothing | 3, one is `a_block_that_is_fetched_after_the_move_goes_with_its_query` | passes |
| 5. nothing goes while a copy answers | `the_cache_lets_go_of_open_files_while_a_copy_answers` | fails |
| 6. the size is not counted down | 5, one is `a_start_lets_go_of_what_the_newest_manifest_does_not_name` | fails |
| 7. every refresh walks the list | `the_cache_lets_go_of_open_files_while_a_copy_answers` | passes |
| 8. the first close counts as the last | the test process stops with a panic, so no test is named | fails |

Bug 7 first passed every test. The check that finds it came after that, in `7ff22905`. The run with no bug passes.

## Test counts

| what | result |
|---|---|
| `magpie-s3` | 96 passed, 0 failed |
| `magpie-s3-fault` | 8 passed, 0 failed |
| `magpie-server`, all but `s3` | 541 passed, 0 failed, 3 ignored |
| `magpie-server --test s3`, normal build, in two parts | 99 passed, 0 failed, 9 upgrade tests not run |
| the 9 upgrade tests, build with `magpiedb/test-next-format`, old server 0.4.0 | 9 passed, 0 failed |
| `cargo check --workspace --all-targets` | passes |
| `check-walls.py`, `check-split.py` | OK |

- The server and upgrade suites ran on `0cb3a1d8`. After it only a unit test changed; `magpie-s3` and the check ran again.
- **MinIO is not the one of CI.** The Homebrew file could not be downloaded here (403), so it is `go install github.com/minio/minio@latest` (v0.0.0-20260212201848).
- **One test hangs as root**, with no link to this change: `the_flags_of_the_login_are_checked` (`oauth.rs`) needs a folder that it cannot write, and root can. Half of the server tests ran without that right of root, and pass.

## Text for docs/FINDINGS.md

> **F??? A reader on S3 kept purged files in its cache.** After a delete, a purge and the cleanup of the bucket, the cache dir of a read-only server held 36 to 45 blocks of files that no manifest named, one with the deleted word as plain bytes (20 of 20 runs).
>
> With the repair: none, in 50 of 50 runs, for a server that runs, one that starts again and one with a full copy. Limits: a local MinIO, a store of 60 made-up traces; no time was measured.

## Text for docs/PLAN.md

> **D??? A cached block lives as long as its name.** A block of the reader's cache stays while the newest manifest names its key, or while a query has the file open. Not at once for open files: their objects can be gone, and the query would fail. While a full copy answers, open files go too.

## Text for CHANGELOG.md, under "### Fixed"

> - **A read-only server on S3 no longer keeps purged data in its cache.** From 0.1.0 to 0.4.0, blocks of deleted and purged traces stayed in `--cache-dir` until the cache was full. Now they go when the server moves to the newer manifest, or starts. Update every read-only server.

The releases come from the code: `reader.rs` of the tags v0.1.0, v0.2.0, v0.2.1, v0.3.0 and v0.4.0 deletes a block only when the cache is full. The old servers were not run.

## NOT done

- **Two readers in one cache dir are not refused**, against the text of the task. `Reader::open` compares only the bucket and the block size of `cache.json`. By reading the code: one can delete blocks of the other, which then fetches them again. Not changed, not tested.
- **A stopped reader keeps its blocks** until its next start, and a reader that cannot reach the bucket until it can.
- **A long query keeps the blocks of its files** until it ends.
- **With a full copy:** a query that began on the bucket before the copy took over may have to fetch a block again. If the object is gone by then, it gets the "deleted object" error, which `Reader::query` answers with the newest manifest. An export would end early.
- **A block file that the system does not delete** (an error of the disk) stays until the next start. The same for a half-written `.tmp` file on a full disk. Both were so before.
- The deleted bytes are not overwritten on the disk: the files are only removed.
- Not run on Amazon S3. The new bugs are not in `s3-planted.sh`. No timed benchmark.
- `docs/S3.md` is not changed: it was not in the list of the task.
