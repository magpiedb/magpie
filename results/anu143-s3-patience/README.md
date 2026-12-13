# One lost answer of a bucket (ANU-143)

`docs/FINDINGS.md` F-P-1. A shared Linux machine, MinIO, the fault proxy of `crates/s3-fault`. Seconds are waits, not a benchmark.

- `before.txt`: the tests of this change on the S3 code of `d9b3ac45`.
- `after.txt`: the same tests on the new code.
- `planted.txt`: each planted bug and the test that caught it. `plant.py` puts the bugs in (`python3 plant.py <name>` in a scratch copy of the repo).
- `rounds-20.txt`: 20 runs of each new test.

Run them: `MINIO_BIN=<minio> S3_TESTS=require cargo test --release -p magpie-server --test s3`.
