VERDICT: (open, the review is running)

# Review of `--s3-ack bucket` (ANU-119)

Change: `git diff origin/main...origin/t3/safe-cloud-saving-in-the-open-server-anu`, head `56c53dad`.
This file is written part by part. The verdict line is set at the end.

## Part 1: the read of the diff (notes, not yet tested)

Read whole: `row.rs`, `sink.rs`, `start.rs`, `wal.rs`, `lifecycle.rs`, the diffs of `writer.rs`, `lib.rs`, `wire.rs`, `main.rs` of `crates/s3`, and of `crates/server/src`.

What I followed by hand and found held, each to be tried in part 3 and 4:

- A crash, a timeout, a 5xx and a cut connection at a log object: `Row::put` believes only a plain success or the same bytes read back. A retry keeps number and bytes (`Writer::pending`).
- Two servers: the close fence goes at the top of the row, the start fence at exactly the close fence plus 1. An old writer that still runs is refused at its next create.
- The cleanup of an old writer cannot take an object that a new start reads: it deletes only below an object that covers its own oldest kept manifest, and the new start stops at an object at or above that one.
- A folder whose own log differs from the row: `prepare` refuses it before the start (`sync::not_in_the_bucket`), because the folder holds writes after its last upload.
- `disk` mode: no new request and no new object on its path. Two new fields in the JSON of `GET /v1/storage` (`ack`, `log`).

Open candidates from the read:

- The start that turns the option off calls `Row::cleanup` once. That call reads at most 4,000 heads that the process does not know (`HEADS_PER_CLEANUP`), and no later cleanup runs with the option off. With the default grace time the row can hold more records objects than that.
- A folder of a server that was replaced does not start again without an empty `--dir`. Is that on the user pages?

## Part 3, so far: what ran (Linux, 4 cores, MinIO built from source at commit 7aac2a2c, the fault proxy)

- `cargo test --release -p magpie-s3`: 72 passed, 0 failed (before my tests).
- `MINIO_BIN=.. S3_TESTS=require cargo test --release -p magpie-server --test s3 -- ack_`: the 14 `ack_` tests that need no older server passed.
- With a `magpie-server` built from the tag `v0.4.0`: `ack_an_older_server_is_refused` and `ack_off_is_as_the_release_before` passed.
- My tests: `review/s3-ack-tests.patch` (14 unit tests, 2 server tests). 5 unit tests fail. Each is a finding; the list comes with the last part.
