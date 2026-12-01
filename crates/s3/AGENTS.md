# crates/s3: `magpie-s3`

Read the root `AGENTS.md` first. The design: `docs/S3.md`.

```
crates/s3/          magpie-s3: the library `magpie_s3` (writer with uploads, lease and cleanup; reader with a block cache) that `magpie-server --s3` uses, and the old prototype commands. docs/S3.md; F44
```

## The bucket

- `magpie_s3::Bucket` has its own tokio runtime: never call it from async code (use `spawn_blocking`).
- Segment delete files (`<segment>.<opstamp>.del`) can repeat across two writers that start from one commit. Never key an object or a cache block by file name alone (D62).
- A store folder filled from outside needs Tantivy's `.managed.json`, or files of merged-away segments stay until the next open.
- A `meta.json` holds the schema (about 24 KB), so each manifest is large for what it does.
- A status route must report what the store has loaded, not what was just read from the bucket (the reader said "manifest N" a few ms before its store showed it).

## MinIO and tests

- MinIO takes a folder in its data dir as a bucket: `mkdir <data>/<bucket>` before start, no request needed.
- A PUT that a killed process had sent can still land in MinIO after the kill. Do not read "what was uploaded" from the bucket right after `kill -9`; read it from the next writer's start.

S3 tests against a local MinIO: `MINIO_BIN=<minio> S3_TESTS=require cargo test --release -p magpie-server --test s3` (checked 2026-11-30; without `MINIO_BIN` each test prints SKIPPED, which is not a pass). `crates/server/tests/s3-planted.sh <out>` plants 12 bugs (feature `planted-bugs`; never in a normal build). The prototype commands: `docs/S3.md` section 4 (checked 2026-11-29). dl.min.io no longer serves MinIO binaries (410 Gone, the project is archived). Use the Homebrew bottle without installing it: `brew fetch --force-bottle minio`, then extract `bin/minio`. Its bucket PUT can fail just after `/minio/health/ready` says ready: retry it.
