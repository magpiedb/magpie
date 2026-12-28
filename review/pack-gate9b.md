VERDICT: GO ON

# Review of gate 9b of the tight pack (ANU-157): packs of a store in a bucket

Reviewed: `git diff origin/claude/pack-base3 origin/claude/pack-gate9b`, at 15515fa9. No product code was changed.

**In short:** no MUST FIX. Every promise of the gate held in every run. Two SHOULD: seven pack tests pass without
running in a normal build, and the disk cache of a reader keeps a purged text. Seven LATER.

**The machine:** one cloud container, 4 CPUs, Linux, as root. MinIO `RELEASE.2025-10-15T17-29-55Z`, built with
`go install`. No Amazon S3. Counts only, no times.

## Findings

### 1. SHOULD: seven pack tests pass in a normal build without running

- **Where:** `crates/s3/src/packs_tests.rs:22` (`no_packs`), `.github/workflows/ci.yml:207`.
- **What:** in a normal build each of them prints NOT RUN, returns, and counts as passed.
- **Why it matters:** the one CI step with the feature is the only real run. If it goes, no job is red.
- **See it:** `cargo test --release -p magpie-s3 --lib -- packs_tests --nocapture` says "8 passed" with 7 lines NOT RUN.
- **Proposal:** a variable in that CI step (as `S3_TESTS=require`) that makes `no_packs` fail the test.

The guard of the MinIO tests (`.github/s3-results.py`) holds: see "The CI guard" below.

### 2. SHOULD: the disk cache of a reader keeps a purged text

- **Where:** `crates/s3/src/reader.rs:113` (`Cache::evict`): a block leaves only when the cache is full.
- **What:** blocks of a file that no manifest names any more stay in `--cache-dir`. The default cache is 1 GiB.
- **Seen:** after delete, purge, the wait and a refresh, the cache dir holds the planted word in a pack block.
- **Not new:** a block of a segment file (`.store`) of the traces index held it too. Packs add one more kind of file.
- **Not a promise of this gate:** the gate names the objects of the bucket, and those were clean in every run.
- **See it:** the ignored test `the_cache_of_a_reader_holds_no_purged_text_after_the_wait` of the patch. It fails.
- **Proposal:** when a reader shows a new manifest, remove the blocks of keys that the manifest no longer names.

### 3. LATER: a download checks the length of a pack, not its checksum

- **Where:** `crates/s3/src/sync.rs:572`; `crates/s3/src/packs.rs:59` (`file_ok`).
- **What:** a downloaded file is taken when its length fits. `file_ok` asks the pack only if it agrees with itself.
- **Effect:** wrong bytes are an error at the first read (the core compares the footer with the commit), never a wrong text.
- **Proposal:** compare length and footer checksum with the pack list of `spans_meta` after a download and in `have`.

### 4. LATER: `FileAt::end` of a manifest is taken as it is

- **Where:** `crates/s3/src/reader.rs:596`.
- **What:** an `end` larger than the file makes the first read fetch the whole pack in one request, into memory.
- **Effect:** no text changes (test `a_wrong_end_in_a_manifest_changes_no_text`: 0, 1, 17, the size, more than the size).
- **Proposal:** `Bucket::manifest` refuses `end > size`; the reader caps the one request.

### 5. LATER: a pack list that cannot be read is treated as "no files"

- **Where:** `crates/s3/src/sync.rs:687` (`unwrap_or_default`), `crates/s3/src/writer.rs:1115` (`else { return }`).
- **What, in `switch`:** the old state then has no names, and the sweep deletes its files before the download.
- **What, in the hook:** the commit is not handed over and nothing is printed. A wait for the upload ends by its time limit.
- **Needs:** a damaged `meta.json` in the folder. No run made one.
- **Proposal:** on an error, `switch` deletes nothing, and the hook puts the error into the status.

### 6. LATER: three test functions are in the public API of the core

- **Where:** `crates/core/src/packs.rs:92`, `:118`, `:139`.
- **Read:** in a normal build `pack_files` returns an empty list, `packs_for_a_test` changes nothing, `pack_for_a_test` is an error. No door.
- **Also:** `sync.rs:403` sweeps a folder `packs/` in a normal build too. A normal store has none.
- **Proposal:** move the two `_for_a_test` functions under `magpiedb::testing` before gate 10.

### 7. LATER: seven of my twelve planted bugs are caught by no test of the gate

The list is in "Planted bugs". The patch has tests for four of them. Three have no test anywhere:

- **R6:** the end of a pack is fetched again. No test counts bytes with a cache that holds part of the end.
- **R8:** every file of a manifest gets `"end": null`. No test compares the bytes of a manifest with no pack.
- **R11, R12:** a download writes a pack under its final name, or does not compare its length. No test stops inside a file.

### 8. LATER: two threads that open one pack at once both fetch its end

- **Where:** `crates/s3/src/reader.rs` (`S3File::read_bytes`): no note of a request that is on its way.
- **Read, not measured.** It is the same for every file of a store, before this gate.

### 9. LATER: the flush of `packs/` has no test

The builder says so too. Removing `flush_packs` fails no test. A loss of power was not tried here either.

## What held

| promise of the gate | how it was tried | result |
|---|---|---|
| a lost disk loses no text, `--s3-ack disk` | 56 kills of a real server on MinIO, 39 with a new disk; 191 kills in memory | held |
| the same, `--s3-ack bucket` | 56 kills on MinIO, 40 with a new disk: no answered write lost | held |
| no manifest names a missing pack | 3,673 newest manifests looked at in memory, with refused PUTs | held |
| a name never leaves `packs/` | 400,000 random names, checked in a second way | held |
| an old generation leaves after the wait, with its text | 176 purges in memory, 1,100 on MinIO; every object unpacked after the last purge of each run (68 and 4 looks) | held |
| a reader with an old manifest reads | the builder's tests; a reader with a warm cache over two generations | held |
| a normal build is as before | read: every new path asks `NEXT_FORMAT`. 95 tests pass. Bytes of a manifest: not compared (R8) | held, one gap |

## Part 1: the diff, read line by line

| looked for | result |
|---|---|
| a name that passes `is_name` and is a path | none: `..`, `/`, `\`, an empty part, NUL, a long number, capitals, `pack-*.tmp`, `*.source.tmp` are refused |
| a manifest before its pack files | not found. The files go first (`Up::upload`), from handles of the commit hook |
| a failed PUT, a retry | a file that an earlier try sent is listed again before the manifest (`not_there`) |
| a pack made again between the list and the upload | the handle of the commit keeps the bytes; the next commit replaces the one that waits |
| a half file under the final name | not found: `<name>.restoring`, flushed, then renamed |
| a download with no check | the length is checked, the checksum is not: finding 3 |
| a restore with a wrong generation | the core compares id, generation and footer checksum with the commit at the first read |
| a generation deleted while a kept manifest names it | not found: the rule of segment files, with the wait |
| a generation that is never deleted | not in the bucket. On the disk of a reader: finding 2 |
| the reader: a range past the end | the range is cut at the length that the manifest gives |
| the reader: a block of another generation | the cache key holds the object key: writer id, generation, random part |
| the reader: the end read twice | not by one thread. Two threads: finding 8 |
| `--s3-ack bucket`: an answered write lost | not found. A delete and a purge wait for their manifest |
| the three new `pub` functions | no door for a normal build: finding 6 |
| a pack test skipped with a green job | MinIO tests: the guard holds. Tests in memory: finding 1 |

## Part 2: tries to break it

### In memory (the bucket of the tests, `Faulty`)

`random_schedules_lose_no_text_and_leave_no_purged_text`, 68 seeds (0..68), half with each kind of ack:

| what | count |
|---|---|
| writes of new runs | 764 |
| pack jobs | 372 |
| deletes | 390 |
| purges, each with its manifest | 176 |
| times with refused PUTs (packs, manifests, or all of `seg/`) | 198 |
| kills with a lost disk, then a new writer on an empty folder | 191 |
| restores into an empty folder, compared with the control | 177 |
| readers with a cache of 3 KiB, compared with the control | 173 |
| newest manifests whose every file was looked up | 3,673 |

Every comparison was equal. After the last purge and the wait, no object held a planted word of a deleted run.

Five more tests of the review passed:

- **A pack of 35.6 MB** went up in parts and came back whole. A cold reader read one run of it with 3 requests and 2.1 MB.
- **A wrong `end`** in a manifest changed no text.
- **`sync` in `packs/`** left four files that nobody knows and took two half downloads.
- **A warm reader** read generation 1 and 2 of a pack after it had cached generation 0.
- **400,000 random names:** 207 passed, all of the one form.

### On MinIO, with real servers

`pack_review_kills_disk` and `pack_review_kills_bucket` (in the patch). The server packs every 60 ms. One thread
writes, deletes and scores. Another purges every 300 ms. The kill comes at a random moment.

| | `--s3-ack disk` | `--s3-ack bucket` |
|---|---|---|
| kills (`kill -9`) | 16 | 16 |
| of them with a new, empty folder | 12 | 14 |
| of them on the same folder | 4 | 2 |
| writes at the end | 3,403 | 548 |
| answered writes lost with a disk | 226 (in no manifest: the rule of this ack) | 0 |
| purges answered | 14 | 274 |
| packs made again, seen in the bucket | 46 | 124 |
| the store after each start | equal to the writes up to its manifest | equal to every answered write |
| the planted text after the last purge and the wait | in no object, in no file of a restore | the same |

The two tests sent 46,467 billed requests.

A second run with 40 kills each sent 124,625:

| | `--s3-ack disk` | `--s3-ack bucket` |
|---|---|---|
| kills, of them with a new folder | 40, 27 | 40, 26 |
| writes at the end | 11,894 | 1,456 |
| answered writes lost with a disk | 465 (in no manifest) | 0 |
| purges answered | 19 | 793 |
| packs made again, seen in the bucket | 101 | 320 |
| every start, and the look after the last purge | as above | as above |

**Seen on the side:** with `--s3-ack bucket` the store had 752 packs for 2,793 packed spans at the end. That is the
test switch (a pack job every 60 ms), not this gate. Many small packs are in the builder's list "not done".

### The CI guard of the MinIO tests

`.github/s3-results.py` on made-up result files, from the real result of this run:

| case | exit |
|---|---|
| as the CI has it | 0 (OK, 110 tests) |
| `pack_` is taken out of `ci.yml` | 1 |
| one pack test is NOT RUN in the run with the test format | 1 |
| one pack test is in no result file | 1 |
| one pack test failed | 1 |

## Part 3: planted bugs

Twelve of my own, each alone, in a scratch tree: `review/pack-gate9b-plant.py`. The tests in memory only
(`packs_tests`). **The eight tests of the gate catch 3 of 12.** Not run against the five MinIO tests.

| bug | the gate's tests | the tests of the patch |
|---|---|---|
| R1 a pack name may have a fourth part (`packs/1-0-<hex>-/../x.pack` passes) | NOT CAUGHT | caught |
| R2 every `*.tmp` in `packs/` is deleted as a file of a pack job | NOT CAUGHT | caught |
| R3 a folder that a pack job left stays | caught | |
| R4 a half download of a pack (`.restoring`) stays in `packs/` | NOT CAUGHT | caught |
| R5 the cache of a reader names blocks without the generation | NOT CAUGHT | caught |
| R6 the end of a pack is fetched again though a block of it is cached | NOT CAUGHT | not caught |
| R7 a pack is opened at its upload, not at its commit | NOT CAUGHT | not caught |
| R8 every file of a manifest has `"end": null` | NOT CAUGHT | not caught |
| R9 a pack that is in the bucket loses its `end` in the next manifest | caught | |
| R10 a folder "has" a pack when it has any generation of its id | caught | |
| R11 a download writes a pack under its final name | NOT CAUGHT | not caught |
| R12 a download does not compare the length of a pack | NOT CAUGHT | not caught |

- **R1 is the one that matters most.** The check `parts.next().is_none()` is what keeps a path out. No name of the gate's list `BAD` has a fourth part.
- **R7 does no harm, by reading.** The file of a skipped commit is gone only after a next commit, and that one is uploaded.

## Part 4: test counts

| run | passed | failed |
|---|---|---|
| `cargo test --release -p magpie-s3` | 95 (7 of them NOT RUN inside: finding 1) | 0 |
| the same with `--features magpiedb/test-next-format` | 95 | 0 |
| `magpie-server`, the feature, `--test s3 -- pack_ upgrade`, MinIO, `MAGPIE_OLD_BIN` = the normal build | 14 | 0 |
| the same without `MAGPIE_OLD_BIN` (the first try) | 5 pack tests, then it ends: the upgrade tests need the old server | |
| `cargo check --workspace --all-targets` | passes | |
| the six tests of the review, in memory | 6 | 0 |
| the ignored test of finding 2 | 0 | 1, as the finding says |
| `pack_review_kills_disk`, `pack_review_kills_bucket`, 16 kills each | 2 | 0 |
| the same with 40 kills each | 2 | 0 |

The requests of a cold reader on MinIO are those of the builder's table: one run 3, a count of a word 19, the
newest 20 spans 14.

## What I did not check

- **Amazon S3**, and any time. Only MinIO and the bucket in memory.
- **A loss of power:** the flushes of a download.
- **Many packs** (200) and a pack over 36 MB.
- **An upgrade in place** of a store with packs in a bucket (gate 9a with 9b).
- **The whole S3 suite of the normal build on MinIO** (96 tests) and the two tests with the release 0.4.0.
- **The whole server suite with the feature.** The builder names two open failures there; I did not run it.
- **The planted bugs against the MinIO tests.**
- **A bucket with versioning**, and unfinished uploads in parts: `docs/S3.md` names both as the user's to clean.
- **macOS.**

## The files of this review

- `review/pack-gate9b-tests.patch`: the tests, on 15515fa9 (`git apply`). It adds two tests to `const TESTS`.
- `review/pack-gate9b-plant.py`: the twelve bugs (`<tree with the patch> <target folder> <out.json>`).
