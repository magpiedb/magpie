# An answer after the bucket: `--s3-ack bucket`

`docs/FINDINGS.md` F212. macOS, one laptop, MinIO (RELEASE.2025-10-15T17-29-55Z) on localhost, the fault proxy of `crates/s3-fault`, made-up spans. The machine was shared with other work: counts only, no times.

- `kills-bucket.json`: a server with the option, killed at random moments, mostly with its whole folder deleted. Made by `ack_lost_disks_lose_no_answered_write`.
- `kills-disk.json`: the control. The same clients and kills, a server without the option. Made by `ack_the_same_kills_with_the_option_off_lose_writes`.
- `requests.json`: requests to the bucket under load and with no traffic, with the option on and off. Made by `ack_requests_per_second`.
- `tests.txt`: the last line of each test run of this change, and the commit it ran on.
- `planted.jsonl`: each planted bug of the new code, and the tests that failed with it. The lines with `"bug": ""` are the control with no bug. Made before the merge of 0.4.0.
- `planted-again.jsonl`: the two bugs that the first run did not catch (`failure-is-silent`, `cleanup-by-the-newest-commit`), after their tests were made stronger.
- `planted-before.jsonl`: the 18 planted bugs that were there before.
- `planted-review.jsonl`: the nine planted bugs of the repairs and of the new tests after a review.

The kills and the requests ran on commit 5f1eb0af. Later commits did not change how a write is answered. In these crates they changed the reader, some log lines, and the starts that a review found. The S3 tests, with their shorter kill runs, passed again after them.

Three lines need a word:

- `sink-gives-up` passes the unit tests and is caught by the server test. It is now only in the server list.
- `no-strict-log` could not fail: another check stops the same case first. It is gone from the code.
- The unit control in `planted-before.jsonl` failed: a new test waited for an exact count that can jump past. The test was corrected, and the control in `planted-again.jsonl` passes.

Run them again:

```sh
export MINIO_BIN=<minio> S3_TESTS=require MAGPIE_RELEASE_BIN=<magpie-server of 0.4.0>
S3_ACK_KILLS=150 S3_ACK_SEED=212 S3_ACK_OFF_KILLS=30 S3_ACK_RESULT=<file> S3_ACK_OFF_RESULT=<file> \
  cargo test --release -p magpie-server --test s3 -- ack_lost_disks ack_the_same_kills
S3_ACK_COUNT_SECONDS=30 S3_ACK_COUNT_RESULT=<file> cargo test --release -p magpie-server --test s3 -- ack_requests
ROW_SCHEDULES=4000 ROW_SEED=11 cargo test --release -p magpie-s3 --lib -- random_schedules --nocapture
crates/server/tests/s3-planted.sh <out.jsonl>
```
