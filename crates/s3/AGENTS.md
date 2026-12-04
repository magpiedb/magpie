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

## The door (gate D, D251, D254, F76)

- `prepare` asks the local door first (`internals::door(dir, true)`: a folder with the mark of a download is taken, a record of another number is not), then the door on the manifest of EVERY round (`Manifest::check`), before its download and its claim; the probe comes after the first manifest passed. A refused start writes no note, no probe, no manifest.
- `restore` asks the door on its manifest before it makes the folder. Its flush order (D254): the mark and the folder before the first byte; each file and `.managed.json`; both `meta.json`; `traces/` and the folder; the record (`internals::write_record`); then the mark goes and the folder is flushed. Without the record the core refuses the downloaded folder ("files and no store.json").
- `Reader::open` asks the door before it makes its cache dir; `Reader::update` before `show`: a refused manifest is never shown, the reader keeps its manifest, and `json()` has `refused`.
- `magpie_s3::testing` (not an API): `STEPS` notes the steps of a restore, `BEFORE_CLAIM` runs once before the claim of `prepare` (a second round). `Bucket::put_manifest` is public for the tests (a manifest of a later build).

## Packed index files (schema 14, D-s2-5)

- The bucket holds the `.idx` and `.pos` files as the writer made them (packed); the uploader and `restore` copy bytes, as before. The reader unpacks them in the core (`Store::open_on` wraps `S3Dir` in `packed::Packed`): the sizes of the manifest are the lengths on disk, `FileHandle::len` of a packed file is its logical length. The open of a packed file reads its end only (one request; `prefetch_tails` makes them all at once); the first read of block 0 also reads the head.

## MinIO and tests

- MinIO takes a folder in its data dir as a bucket: `mkdir <data>/<bucket>` before start, no request needed.
- A PUT that a killed process had sent can still land in MinIO after the kill. Do not read "what was uploaded" from the bucket right after `kill -9`; read it from the next writer's start.

S3 tests against a local MinIO: `MINIO_BIN=<minio> S3_TESTS=require cargo test --release -p magpie-server --test s3` (checked 2026-11-30; without `MINIO_BIN` each test prints SKIPPED, which is not a pass). `crates/server/tests/s3-planted.sh <out>` plants 12 bugs (feature `planted-bugs`; never in a normal build). The prototype commands: `docs/S3.md` section 4 (checked 2026-11-29). dl.min.io no longer serves MinIO binaries (410 Gone, the project is archived). Use the Homebrew bottle without installing it: `brew fetch --force-bottle minio`, then extract `bin/minio`. Its bucket PUT can fail just after `/minio/health/ready` says ready: retry it.
