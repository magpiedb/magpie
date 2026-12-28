# A live writer on S3 keeps its lease

`docs/FINDINGS.md` F227. macOS, one laptop, MinIO (RELEASE.2025-10-15T17-29-55Z) on localhost, the fault proxy of `crates/s3-fault`, made-up spans. The machine was shared with other work.

`old` is `crates/s3/src/writer.rs` of commit 803fddf5, `new` is the one of the repair. Every other file is the same.

- `default-lease.jsonl`: real servers with the default flags (lease 60 s). One line for each run. `ageOfTheNewestManifest` is in seconds, by the time of the bucket, just before the second server starts.
- `default-lease.rs`: what those runs did.
- `one-late-renewal.jsonl`: a renewal that comes 1.9 s late, with a lease of 2 s and of 6 s, 10 runs each.
- `one-late-renewal.patch.txt`: what those runs changed in the test.
- `repeats.jsonl`: 100 runs of the four tests with `lease`, `renewal` or `idle` in the name.

The cases of `default-lease.jsonl`:

| `case` | what happens |
|---|---|
| `upload` | An upload begins 28.8 s after the newest manifest and takes long. One renewal comes 1.9 s late. |
| `late` | Every renewal is cut until the newest manifest is 55 s old. |
| `never` | Every renewal is cut. A second server starts again and again, until it takes the store. |

Run them again:

```sh
export MINIO_BIN=<minio> S3_TESTS=require
git checkout 803fddf5 -- crates/s3/src/writer.rs   # only for `old`
LEASE_CASE=upload cargo test --release -p magpie-server --test s3 -- a_long_upload   # after the change that default-lease.rs names
MAGPIE_S3_PLANT= cargo test --release -p magpie-server --features planted-bugs --test s3 -- lease renewal idle
```
