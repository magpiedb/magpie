# crates/s3: `magpie-s3`

Read the root `AGENTS.md` first. The design: `docs/S3.md`.

```
crates/s3/          magpie-s3: the library `magpie_s3` (writer with uploads, lease and cleanup; reader with a block cache) that `magpie-server --s3` uses, and the old prototype commands. docs/S3.md; F44
crates/s3-fault/    magpie-s3-fault: TEST code only. A proxy between Magpie and MinIO that makes the faults of real S3 on purpose (a 503, a delay, an answer lost after the write). docs/S3.md section 6; F88
```

## The bucket

- `magpie_s3::Bucket` has its own tokio runtime: never call it from async code (use `spawn_blocking`).
- Segment delete files (`<segment>.<opstamp>.del`) can repeat across two writers that start from one commit. Never key an object or a cache block by file name alone (D62).
- A file name in a manifest becomes a path on this machine: `Bucket::manifest` refuses a name that no store has (D671). Read a manifest only through it.
- A store folder filled from outside needs Tantivy's `.managed.json`, or files of merged-away segments stay until the next open.
- A `meta.json` holds the schema (about 24 KB), so each manifest is large for what it does.
- A loop that tries again for ever prints through `trouble::Trouble`, never one line per try. A fence and the last tries of a stop are always printed. A new number in an error that moves on while the trouble stays: `kind` in `trouble.rs`.
- A status route must report what the store has loaded, not what was just read from the bucket (the reader said "manifest N" a few ms before its store showed it).

## The door (gate D, D251, D254, F76)

- `prepare` asks the local door first (`internals::door(dir, true)`: a folder with the mark of a download is taken, a record of another number is not), then the door on the manifest of EVERY round (`Manifest::check`), before its download and its claim; the probe comes after the first manifest passed. A refused start writes no note, no probe, no manifest.
- `restore` asks the door on its manifest before it makes the folder. Its flush order (D254): the mark and the folder before the first byte; each file and `.managed.json`; both `meta.json`; `traces/` and the folder; the record (`internals::write_record`); then the mark goes and the folder is flushed. Without the record the core refuses the downloaded folder ("files and no store.json").
- An older store (ANU-118 gate S, D629 to D632, F162): `prepare` NEVER upgrades. It refuses what needs no upgrade first, changes nothing in the bucket, returns `NeedsUpgrade`, and the caller upgrades the folder and calls again. The claim after an upgrade keeps the content of the older manifest; the first upload is the one step to the new format. The note field `download_of` says whose manifest a download is: without it a stop in the upgrade leaves a folder that nobody owns. A reader never takes an older manifest.
- An upload renews the lease every half lease (`Up::renew` in the wait for the files): a new long step of the uploader must do it too (`a_long_upload_keeps_the_lease`).
- `Reader::open` asks the door before it makes its cache dir; `Reader::look` before `show`: a refused manifest is never shown, the reader keeps its manifest, and `json()` has `refused`.
- `WriterOptions::before_claim` (ANU-130) is asked in EVERY round of `prepare`, after the download and before the note. A refusal is a plain `return Err`: never take the mark `s3-restoring` away and never write the note before it. `magpie-server` passes `refuse_a_newer_epoch()`. To make two claims race in a test: a `Fault::Delay` rule on `PUT /manifest/`, wait for `fired_for >= 2` (two bodies: one held claim is sent again after 2 s, and `fired` counts that), then `remove` it (`two_takeovers_at_once` in `tests/s3.rs`).
- `magpie_s3::testing` (not an API): `STEPS` notes the steps of a restore, `BEFORE_CLAIM` runs once before the claim of `prepare` (a second round). `Bucket::put_manifest` is public for the tests (a manifest of a later build).

## A folder that follows the bucket (ANU-145, `sync.rs`, `copy.rs`)

- `docs/S3.md` has the rules. `sync` is the only code that puts files of a manifest into a folder (`restore` and `prepare` use it). Local writes: `not_in_the_bucket` says why a folder may NOT be replaced; every new doubt is a reason there, never a guess. A folder that nobody wrote in is `only_a_copy`.
- Files first, `begin_switch`, metas (traces first), note, `end_switch`, old files last. A new step calls `testing::step`: the child of `sync_killed_at_each_step` stops after each one.
- Only `Reader::refresh` looks at the bucket; the copy's thread only downloads and switches, under `refreshing`, never to an older state than `shown`. Lock order: `refreshing`, `work`, `answers` or `error`.
- A question reads through `Reader::serving` or `Reader::query`, never the store of `Reader::store` alone.
- The first wait of a small request is twice the second slowest of the last eight answers, 2 s to 30 s (`wire.rs` `Answers`).

## Packed index files (schema 14, D-s2-5)

- The bucket holds the `.idx` and `.pos` files as the writer made them (packed); the uploader and `restore` copy bytes, as before. The reader unpacks them in the core (`Store::open_on` wraps `S3Dir` in `packed::Packed`): the sizes of the manifest are the lengths on disk, `FileHandle::len` of a packed file is its logical length. The open of a packed file reads its end only (one request; `prefetch_tails` makes them all at once); the first read of block 0 also reads the head.

## Requests of a cold text search (F2xx-S3, D7xx-S3)

- Tantivy opens a word list whole, with one read. `fast::open_lists` in the core joins the lists that a text search needs in a segment (`SegmentReader::open_inverted_indexes`).
- `S3File` knows no fields: never read ahead there. A question by trace id must not fetch the words of the texts.
- A new search that opens several word lists of a segment names them in one call first. Name only lists it reads: each open also reads 8 bytes of the `.idx` file, which can be a block.
- `Faulty::take_gets` gives the key and the range of each GET. `a_cold_text_count_reads_the_word_lists_of_a_segment_with_one_request` holds the counts. A block of 8 KB in a test shows what a large store does.

## Real S3 (F88, docs/S3.md sections 6 to 8)

- **A lost answer is not an upload.** A PUT can be done by the service and still end in an error (a timeout, a reset, a 500). `Status::manifest` and `wal_seq` change only in `Up::done`, and `done` is called only with a manifest that the service answered for or that was READ BACK (`Up::put`). A number taken by this writer's own id says nothing about what is under it: compare with `Manifest::same_publication` (everything but the number and the time). Never report from the id alone.
- **A wait is answered only by `Up::done`** (`Status::wait_uploaded`, ANU-126, `docs/S3.md` "Wait until a commit is in the bucket"). Every path that publishes a manifest passes `done` the number of the commit point the manifest was made from (`Opened.2`; a renewal: `last_point`). A manifest found under a taken number counts for ITS point (`Up::unsure`, `last`), never for the point that is being sent; one it cannot place counts for no new point. The commit hook numbers a point before anything else. A record number never answers a wait: a merge or a purge has the record number of the point before it.
- **A create that worked is no proof that the store is ours** (D643): the cleanup makes old manifest numbers free. Look at the newest number AFTER the create (`Up::still_the_newest`, the claim of `prepare`), never before it.
- `object_store` 0.14.2: a create (`If-None-Match: *`) gets `AlreadyExists` for a 412 and for a 409. It sends a request again by itself after a 5xx and after a connection that ended cleanly; after a reset or a timeout only when the request is idempotent, and a create is not. So `Fault::Lose` (a reset) reaches Magpie's own code, and `Fault::AnswerLost` (a 500) ends in `object_store`'s own second try. Read `client/retry.rs` before you write a fault test.
- **How long a request waits** (ANU-143, `wire.rs` `WAITS`, the table in `docs/S3.md` "A small request waits 2 s"): a new request goes through `Bucket::small`, `Bucket::until_clear` (a create or a delete: `object_store` does not send it again) or `wire::sized` (bytes of a file). Plain `block` waits 30 s for one lost answer. It must be safe when it is done twice and when the first try lands last. Five sends that all break at once take 1.5 s before `lastError` shows it: a test waits for `lastError`, not for a time. The wait is a task-local: a spawned task (the parts of a `BufWriter`) is not in it.
- **A key is exactly the prefix and the name.** `Bucket::key` joins onto the prefix as it was given (`Key::parse`, checked in `root_of`). `Key::from("a%b")` writes `a%25b`: never make a key of the prefix with it, and never cut a listed key by a length (`list` strips the prefix as text and fails if it is not there).
- **A file that an earlier try sent** (`Up::taken`, F192) is skipped only after the clear answer of the service, for the same file (`Same`), younger than half the grace time, and after `not_there` saw it in the list. The cleanup and a manifest that worked empty the memory. Never skip by a name alone. Unit tests: `testing::Faulty`, a bucket in memory.
- **No text of an `object_store` error leaves this crate.** It holds the request URL and the body of the service's answer (AWS puts the access key id into some). Turn each one into `redact::s3("<VERB> <manifest|seg|probe>", &e)` where it comes in (`redact::on` for a `?`, `redact::io` for a copy). A new call of `bucket.s3()` needs it too. `an_error_of_the_service_shows_no_url_and_no_key_id` searches the status, the logs and an API answer.
- `wire` also counts the requests for a role's keys (EC2: 1 PUT for the IMDSv2 token and 2 GET per fetch): `object_store` 0.14.2 builds its metadata client with the same connector (`aws/builder.rs`, `http.connect`). Compare a reader's `requests` (bucket only) with its `wire` before you call a request extra (F at merge, the EC2 run).
- Only the newest commit waits for the uploader (`Waiting`): a queue of commits holds every file of every commit open while the bucket is slow.
- The fault tests see a planted bug only in a SERVER process (the test process takes `MAGPIE_S3_PLANT` out of its own environment): a new planted bug needs a test that starts `magpie-server`.
- In a rule of the proxy, name a manifest by its top-level write number (`seq(n)` in `tests/s3.rs`): the two `meta.json` inside a manifest hold the same words with backslashes.
- After a fault that passes its request on, wait for `Proxy::done(rule)` before you read the bucket; `fired` counts when the rule is chosen, before the service has the request (`fired` in `tests/s3.rs` waits for `done`). `object_store` deletes with `POST ?delete` (the key is in the body), never with DELETE: name a delete in a rule that way.
- `scripts/s3-real-run.sh` runs with real keys against a bucket that costs money (F88, the review of d8ecfe9). Keep these, and run `crates/server/tests/s3-real-run-check.sh` after any change of it: `set +x` is its first command and a variable of a key is only tested as `${NAME:+x}` (a trace prints what a test expands); `trap '' PIPE` and a `say` that cannot fail (with `| tee`, Ctrl-C ends tee too, and the next line into the dead pipe ended the script before its cleanup); the tests and the dry run's MinIO each in a process group of their own (`set -m`), so a Ctrl-C at the terminal reaches only the script; the check before the tests runs the real cleanup. A proof of "Ctrl-C cleans up" sends the signal to the whole process group, with the output in a pipe.
- A cleanup that deletes "everything under the prefix" refuses an empty prefix in the code that deletes (`testing::delete_all_under`), not only where the prefix is read: `S3_TEST_PREFIX=/` was trimmed to nothing and the test run emptied the bucket.
- A test of a bug that a later upload repairs (S01: the next manifest holds the missing commit) must stop that later upload in the proxy (a rule with `skip(1)`), or it passes on the broken code by luck.

## MinIO and tests

- MinIO takes a folder in its data dir as a bucket: `mkdir <data>/<bucket>` before start, no request needed.
- A PUT that a killed process had sent can still land in MinIO after the kill. Do not read "what was uploaded" from the bucket right after `kill -9`; read it from the next writer's start.
- `walSeq` is a log record, not a count of writes: a delete takes two (its outcome, D699). The S3 tests count with `records(ops)` and map a record back with `writes_at` (`tests/s3.rs`), never with `ops.len()`.
- A server of 0.2.1 takes ONE record for a delete. The upgrade tests ask the older server once (`upgrade::old_delete_records`), and each server's writes carry the rule of its build (`Srv::write`): never guess it from `--version` (this build also says 0.2.1).

The tests of an upgrade (`crates/server/tests/s3/upgrade.rs`) need the test format and a server of format 14 (the normal build, or the release 0.2.1: run both before a release; `gh release download v0.2.1 -R magpiedb/magpie -p 'magpie-server-0.2.1-macos-arm64.tar.gz' -p SHA256SUMS`, check the SHA-256): `MAGPIE_OLD_BIN=$PWD/target/release/magpie-server MINIO_BIN=<minio> S3_TESTS=require cargo test --release -p magpie-server --features magpiedb/test-next-format --target-dir target/test-feature-test-next-format --test s3 -- upgrade` (`S3_UPGRADE_KILLS=300` for a long kill run). In the normal build they print NOT RUN.

S3 tests against a local MinIO: `MINIO_BIN=<minio> S3_TESTS=require cargo test --release -p magpie-server --test s3` (checked 2026-12-04; without `MINIO_BIN` each test prints SKIPPED, which is not a pass). The unit tests of this crate and of the proxy need no MinIO: `cargo test --release -p magpie-s3 -p magpie-s3-fault`. `crates/server/tests/s3-planted.sh <out>` plants 15 bugs (feature `planted-bugs`; never in a normal build; `ONLY="<bug> <bug>"` for some of them). Against a bucket that is there already (AWS too): `S3_TEST_BUCKET=<bucket>` with the AWS variables of the caller, or the whole run with limits and cleanup: `scripts/s3-real-run.sh` (`--minio <binary>` is its dry run; it needs the AWS CLI and jq). The prototype commands: `docs/S3.md` section 4 (checked 2026-11-29). dl.min.io no longer serves MinIO binaries (410 Gone, the project is archived). Use the Homebrew bottle without installing it: `brew fetch --force-bottle minio`, then extract `bin/minio`. Its bucket PUT can fail just after `/minio/health/ready` says ready: retry it.
