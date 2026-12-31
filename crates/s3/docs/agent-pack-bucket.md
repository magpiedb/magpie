# The tight pack, gate 9b: a store with packs in a bucket (ANU-157)

Read `crates/core/docs/pack-design.md` first: 3.2, 4, 7, 9, 10. Then `agent-pack-purge.md` there, "What gate 9 must
know". This page has what gate 9b builds, the facts of its code, its decisions, and at its end the Report.

Gate 9b was built in the test format (`--features magpiedb/test-next-format`). Since the format step (gate 10) packs are
in every build, off by default, and every build takes a manifest that names a pack.

## What a pack is in a bucket

- **One more file of a commit.** Its name in a manifest is `packs/<id>-<generation>-<16 hex digits>.pack`. Its object is
  `seg/<writer id>/packs/<the same>`.
- **It goes the way of a segment file:** the uploader, a download, `sync`, the block cache and the cleanup treat it as one.
- **The list of the packs is in `spans_meta`,** in the commit payload. The manifest does not repeat it: `files` says only where
  each file is.

## Names (part 1)

- `packs::is_name` is the one rule: `packs/`, two numbers as they are written, 16 small hex digits, `.pack`. No leading zero,
  no sign, no number that is too large, no folder.
- `Bucket::manifest` asks it, through `file_of_a_store`. It is the one door for names (D671). A refused name stops the
  call before the first byte.
- **What goes up is what a commit names** (`writer::names`): never what stands in the folder. So a file in work and a
  generation that no commit names stay local.

## Upload and download (part 2)

- **The hook of the store opens each new file at the commit.** The writer removes an old generation right after the next
  commit. The open handle keeps its bytes until the upload has them.
- **A download makes `packs/`** when the manifest names a pack, and flushes that folder before a `meta.json` names its files.
- **`sync` keeps a pack** that is whole: the size, and the footer against its checksum. `check_bytes` reads every part of it.
- **The old packs stay until the switch is done.** `names` gives the files of the old state too, so a download that fails
  leaves a store that opens.
- **The sweep takes what a stopped pack job left** in the folder (`pack-*.tmp/`, `*.source.tmp`, a pack that nobody names).
  It holds text of users, and a folder that only reads is never opened by a writer.
- **Tantivy's list `.managed.json` never names a pack.** Tantivy deletes files of that list that no segment has.
- **An old state whose list of packs cannot be read** keeps every whole file until the switch (D-pack-int5-2). The door does
  not read that list, so such a folder comes to `switch`.

## The reader (part 3)

- **Opening a store reads no pack.** It opens the file by its name and size in the manifest.
- **The first use of a pack is one request for its end.** `FileAt::end` says how many bytes that is: the start text, the
  directory, the tables, the popular blocks and the footer.
- **`packs::end_of`** finds the number at the upload, in the footer of the file. A reader with an unknown `end` still works,
  with more requests.
- **A frame or a page of a list** is read by range, in whole blocks, through the cache. A block that is there is not
  asked again.
- **A block of a pack goes as any other** (F229): when the newest manifest does not name its object and no `S3File` of it
  is open. A pack that was made again has another object.
- **A small cache** (less than the end of a pack) can fetch blocks of the end again. The default is 1 GiB.

## The cleanup (part 4)

- No new code. An object under `seg/` goes when no kept manifest names it and it is older than the wait
  (`--s3-gc-grace`). A manifest is kept for the wait after the next one.
- **With `--s3-ack bucket`** the log objects hold the text of a write too. They go when every kept manifest holds their records.
- **A reader that is late** gets "not found", takes the newest manifest and asks once more (`Reader::query`).

## A pack made again during an upload (part 5)

- The files of a commit go up before its manifest, from handles that were opened at that commit.
- A newer commit takes the place of the one that waits, and opens its own files. A commit whose file could not be opened is
  not uploaded; the next one is.

## Decisions

| id | the question | taken | why |
|---|---|---|---|
| D-pack-9b-1 | Where are the objects of packs? | Under `seg/<writer id>/packs/` | The cleanup, the permissions and the lifecycle rules know `seg/` |
| D-pack-9b-2 | Does a normal build take the name of a pack? | At gate 9b: no. Since gate 10: yes, every build | "As before". Gate 10 took the condition out |
| D-pack-9b-3 | How is an open one request? | The manifest has the length of the end (`FileAt::end`) | The end can be larger than a block. Without the number, a reader needs a first request to learn it |
| D-pack-9b-4 | Is `end` written for other files? | No, it is left out | A manifest with no pack keeps its bytes |
| D-pack-9b-5 | Who lists the packs of a commit? | `CommitPoint::files` of gate 9a, since the fourth integration (D-pack-int4-1) | One list for the backup and the uploader. `CommitPoint::pack_files` is gone |
| D-pack-9b-6 | May `sync` delete in `packs/`? | Packs and files of a pack job, nothing else | The rule of `sync`: never a file that nobody here knows |
| D-pack-9b-7 | How does a test make a server pack? | `MAGPIE_TEST_PACK_EVERY=<ms>`. At gate 9b only in the test format. Since gate 10 only in a server built with its cargo feature `test-pack-thread` (D-pack-fs-10) | At gate 9b: the crates around the core cannot see its features. As `MAGPIE_UPGRADE_HOLD` |
| D-pack-int5-2 | `sync`: the files of an old state that cannot be read | All of them stay until the switch | An error of `CommitPoint::files` was taken as "the old state has no file": they went before the room was asked |
| D-pack-fixw-3 | Does a normal build look into `packs/`? | At that review: no, `ours` listed the folder only in the test format. Since gate 10: yes, the sync sweeps `packs/` in every build (there is no build with no packs) | The review of the whole, W2: a sweep of a normal build took names there that the build before the packs never touched |

## Facts for whoever changes it

- **Two functions for tests only**, in `magpiedb::testing` since gate 10 (D-pack-fs-10):
  `testing::packs_for_a_test(opts, after, every)` and `testing::pack_for_a_test(&store, &traces)`. They work in every build.
- **The pack tests of this crate run in every build** (`cargo test --release -p magpie-s3 --lib packs_tests`). The
  variable `PACK_TESTS=require` and the "NOT RUN" of a pack test are gone.
- **The server reads `MAGPIE_TEST_PACK_EVERY`** only with its feature `test-pack-thread`:
  `cargo test --release -p magpie-server --features test-pack-thread --test s3 -- pack_`.
- **The S3 upgrade tests of the server** have a released server of format 14 (0.4.0) as the old side (`MAGPIE_OLD_BIN`),
  and the normal build as the new side.
- **The joint tests** have one body, `tests/support/pack_bucket_joint.rs`: in memory here, on MinIO in `magpie-server`.
- **A new part of a pack that an open reads** must be in the list of `packs::end_of`
  (`the_end_of_a_pack_is_what_its_open_reads`).
- **The look for a planted text** is the one of gate 8 (`crates/core/tests/pack_purge_support/scan.rs`, included). It takes
  a dump of the bucket.
- **`magpie_s3::testing::read`** gives the bytes of an object to a test.

## Report

The report is of gate 9b, before the format step (gate 10). Then "the test format" was format 15, the feature
`test-next-format`, and a normal build (format 14) had no packs. Since the format step the normal build is format 15
and has the packs, and every pack test runs in every build.

GATE 9B DONE 8cb40ebf

The first line names the last commit of code and tests. This page came after it.

- **DONE means:** the S3 rows of section 10 are built, each has its test, and the tests ran on a real MinIO.
- **It does not mean** reviewed, measured in time, or run on Amazon S3.

### What is built

| part | where | state |
|---|---|---|
| 1. Names | `packs.rs` (`is_name`), `lib.rs` (`file_of_a_store`) | built |
| 2. Upload and download | `writer.rs` (`names`), `sync.rs` | built |
| 3. Reader | `reader.rs` (`S3File`), `packs.rs` (`end_of`), `FileAt::end` | built |
| 4. Clean-up | no new code: the rule of segment files | tested |
| 5. A pack made again during an upload | no new code: the hook opens each file at its commit | tested |

### The tests

In memory, `crates/s3/src/packs_tests.rs` (15 tests at the report: 8 of the gate, 4 of the integrations, 3 after the review of the whole; 14 since the format
step, which took the last row out):

| test | part |
|---|---|
| `a_manifest_names_a_pack_by_its_exact_form_alone` | 1 |
| `packs_go_up_and_come_down_and_files_in_work_do_not` | 1, 2 |
| `a_folder_with_packs_follows_the_bucket` | 2 |
| `a_question_reads_a_pack_with_the_same_requests_in_every_run`, `the_end_of_a_pack_is_what_its_open_reads` | 3 |
| `the_cleanup_takes_an_old_generation_after_the_wait`, `a_reader_whose_pack_is_gone_takes_the_newest_manifest` | 4 |
| `a_pack_made_again_during_an_upload_leaves_no_manifest_without_its_files` | 5 |
| `a_reader_lets_go_of_the_blocks_of_a_pack_that_was_made_again` | 3, the cache after a purge |
| `traffic_with_packs_a_reader_backups_and_a_purge`, `a_bucket_with_200_packs_and_a_large_one` | the joints of the fourth integration |
| `a_folder_whose_list_of_packs_cannot_be_read_loses_no_file_before_the_switch` | 2, D-pack-int5-2 |
| `a_file_that_is_here_and_not_whole_waits_for_the_switch_when_the_old_list_cannot_be_read` | 2, D-pack-int5-2 (W16) |
| `a_download_into_a_folder_that_lost_its_list_leaves_no_file_of_before` | 2, the last sweep of a download (W17) |
| `a_build_with_no_packs_leaves_the_folder_packs_alone` (was ONLY in a normal build; deleted at the format step: no build is without packs) | D-pack-fixw-3 (W2) |

On MinIO with real servers, `crates/server/tests/s3/packs.rs` (5 tests):

| test | what it holds |
|---|---|
| `pack_a_lost_disk_loses_no_text` | three kills, each with an empty folder after it, with `--s3-ack disk` and `bucket`; every trace equal to the control |
| `pack_a_question_makes_the_same_requests` | the requests of three questions, three runs each |
| `pack_a_purge_leaves_no_text_in_the_bucket` | every object unpacked and searched, with both kinds of ack; a reader with the old manifest |
| `pack_made_again_during_an_upload` | slow PUTs of packs, purges, and a look at each new manifest |
| `pack_a_catch_up_killed_at_each_step` | a stop after each of the 35 steps of a `sync`; the full copy of a reader |

### The MinIO of these runs

The CI takes the binary of a Homebrew bottle. This machine may not reach the host that serves it. So the same release
(`RELEASE.2025-10-15T17-29-55Z`) was built from its source with `go install` from the Go module proxy.

**In the CI** the MinIO tests run in the job `s3` (build `upgrade`), the tests in memory in `s3_crates`. The CI did not run
on this branch. The command: `gh workflow run ci.yml --ref claude/pack-gate9b -f only=linux`.

### Test counts

A cloud container with 4 CPUs, Linux, as root. Counts, no times. `F` is `--features magpiedb/test-next-format`.

| run | passed | failed |
|---|---|---|
| `cargo test --release -p magpie-s3` | 95 | 0 |
| the same with `F` | 95 | 0 |
| `cargo test --release -p magpie-server`, without `tests/s3.rs` | 540 | 0 |
| `tests/s3.rs` in it, on MinIO | 96 (14 not run: they need `F`) | 0 |
| `tests/s3.rs` with `F`, `-- upgrade pack_`, as the CI | 14 | 0 |
| `cargo check --workspace --all-targets` | passes | |

`.github/s3-results.py` on the two result files says: OK, all 110 S3 tests passed.

**The whole server suite with `F`** had 3 failures. One is repaired, two are open:

- `pack_a_lost_disk_loses_no_text`: the test did not wait for the last score of the control. Repaired. It then passed in
  5 runs of the `pack_` tests, 4 of them at the same time. The whole suite did not run again.
- `every_route_answers_as_the_document_says`: `openapi.json` does not have the five new fields of `PurgeReport` (gate 8).
  They are in the base. Not repaired here.
- `ack_an_older_server_is_refused`: it needs a store of format 14. It passes in the normal build, where the CI runs it.

**One test was left out** of the server runs: `the_flags_of_the_login_are_checked` does not end as root (known).

### Counts of requests

`results/pack-gate9b/requests-memory.json` and `requests-minio.json`, the same in every run of one store. Since gate 7
a run can have a few requests more: two threads that need one block of a column at once both ask for it. On MinIO, 6
packs, blocks of 4 KiB, an empty cache:

| question | requests | packs opened | frames |
|---|---|---|---|
| one trace | 3 | 1 | 4 |
| a count of a word | 19 | 6 | 0 |
| the newest 20 spans with previews | 14 | 1 | 16 |

### The planted bugs

`python3 results/pack-gate9b/plant.py <scratch folder>`: **24 of 24 caught**, each alone, by the tests in memory. The bug
and its tests: `results/pack-gate9b/planted.json`. 19 of them are caught by one test only.

### Changes outside of `crates/s3`

| file | change |
|---|---|
| `crates/core/src/packs.rs` | three new functions (see "Facts"), nothing else |
| `crates/server/src/main.rs` | `pack_tests`: the variable of D-pack-9b-7 |
| `crates/server/tests/s3.rs` | the five tests, `Needs::Packs` |
| `.github/workflows/ci.yml` | one step in `s3_crates`; `pack_` in the build `upgrade` of `s3` |

### What is NOT done

- **Many packs.** A cold text search opens each pack with a request of its own. Nothing opens them side by side at the
  start, as `prefetch_tails` does for segments. Not measured with 200 packs.
- **Packs of the product size.** The tests have small frames and packs of some KB. A pack over 10 MB (an upload in parts) did
  not run.
- **Amazon S3.** Only MinIO on this machine. No time was measured.
- **A loss of power.** The flush of `packs/` in a download has no test. A stop of the process has one.
- **An upgrade in place** of a store with packs in a bucket: gate 9a carries the packs. The two gates did not run together.
- **After the merge with 9a:** `names` works when `CommitPoint::files` names packs too. Every upload of the tests in
  memory goes through both since the fourth integration (D-pack-9b-5).
- **Pages for users**, `docs/S3.md`, `docs/FINDINGS.md`, Linear: not written. No user can have packs yet.
