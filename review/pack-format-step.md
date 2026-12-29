STEP PARTLY 3cab1b85

# The format step of the packs (gate 10, ANU-157)

Branch `claude/pack-format-step`, from `claude/pack-fixes-whole` with `main` merged in. Work of 2026-12-29, on one Linux machine with 4 cores, as root. No timed run. Made-up text only.

**In short:** points 1, 2 and 3 are built and proved, and every whole suite of this machine ran. Of point 4 one thing is left: the shared helper module of the pack tests (W10). That is why the first line says PARTLY.

## The kind of the step: a relink

A store of format 14 (releases 0.1.0 to 0.4.0) becomes format 15 with no span copied.

- **What 15 adds:** two columns of a packed span, `pk_pack` and `pk_row`, and two lists of packs in the commit payload. No document of a store of 14 is packed, so nothing that such a store holds changes its meaning.
- **Where the fields are:** the LAST two of the schema (`crates/core/src/span.rs:696`). So every field of 14 keeps its number, and a segment of 14 can be read as it is.
- **What the step does** (`crates/core/src/store/upgrade.rs:1448`, `relink`): a hard link of every file that the two `meta.json` name, into `gen-0000000002/`, and a new `meta.json` for each index with the schema and the number of this build. Then the old machine: the write log is applied, the record moves in one rename.
- **Why not a rebuild:** a rebuild is right too, and it reads and writes every span. F163 has 5 minutes for 21 GB, with no reads and no writes meanwhile, and twice the disk.

**What I read in our Tantivy, and then ran.** `fast_fields().u64(name)` is an error for a segment that has no such column (`crates/tantivy/src/fastfield/readers.rs`, `column`). `column_opt` gives None. A new segment always has the column, also with no value. A merge writes it.

- So every read of the two columns goes through one helper, `packs::column` (`crates/core/src/packs.rs:570`): 17 places.
- The test `packs_deletes_and_merges_work_on_segments_of_format_14` failed on one place that I had missed (the check of rule I4). It is repaired.

**The test format stays.** `test-next-format` is format 16: the column `x_next` as the FIRST field, a rebuild. A build with it upgrades a store of 14 by a rebuild. So both kinds run in the suites.

## The points

| point | what | the test that proves it | where |
|---|---|---|---|
| 1 | the normal build is format 15; the step from 14 is in the table | `every_number_from_the_oldest_source_has_its_step`, `the_numbers_of_tantivy_and_of_the_store_change_together` | `crates/core/src/upgrade.rs:127`, `span.rs:851` |
| 1 | the 7 fixtures `v14-*` upgrade and give their expected answers; undo byte for byte; finalize | `a_later_build_keeps_the_more_fixtures`, `each_release_fixture_is_upgraded_in_place`, `a_later_build_keeps_the_release_fixtures` | `tests/fixtures_more.rs`, `tests/fixtures.rs` |
| 1 | `Never` gives `NeedsUpgrade` and changes no byte | `with_never_a_release_fixture_needs_an_upgrade_and_no_byte_changes` | `tests/fixtures_more.rs` |
| 1 | no segment file is written; copies where no link can be made | `a_relink_gives_each_file_a_second_name_and_writes_no_segment`, `a_volume_with_no_hard_links_gets_copies` | `tests/upgrade_relink.rs` |
| 1 | a kill after each of the 14 steps, 3 fixtures, also in the upgrade of an open | `a_kill_at_every_step_of_a_relink_leaves_a_store_that_opens` | `tests/upgrade_relink.rs` |
| 1 | packs, a purge, a merge of all segments, a rebuild on segments of 14 | `packs_deletes_and_merges_work_on_segments_of_format_14` | `tests/upgrade_relink.rs` |
| 1 | the check of a relink; its room; what it refuses | `a_generation_that_is_not_its_source_stops_the_upgrade`, `a_relink_asks_for_little_room`, `a_schema_that_is_not_the_start_of_ours_is_not_linked` | `store/upgrade.rs:1529`, `:1011` |
| 1 | fixtures of format 15 (D255) | `fixtures_are_what_their_seed_makes`, `fixtures_are_not_changed` | `testdata/stores/v15-*` |
| 1 | the schema list of a pack starts at 15 | `each_rule_of_the_format_has_a_file_that_breaks_it` ("schema 14") | `crates/core/src/pack/format.rs:26` |
| 1 | the released 0.4.0 server against this build | `scripts/upgrade-from-release.sh`: OK | `results/pack-format-step/from-release-0.4.0.txt` |
| 1 | the server: the command, `--upgrade auto`, tenants | `crates/server/tests/upgrade.rs`, 20 tests, now in the normal build | `crates/server/src/upgrade.rs`, `upgrading.rs` |
| 1 | S3, gate S, with the released 0.4.0 as the old server and MinIO | 9 `upgrade_*` tests of `tests/s3.rs` | `crates/server/tests/s3/upgrade.rs` |
| 2 | off by default: no thread, no folder, no word in a commit; on: it packs; off again: readable | `tests/pack_off.rs` (2 tests) | `store.rs:328`, `:7443` |
| 2 | `--pack-after`, `--pack-scan-mb`; `packs` in `GET /v1/storage`; openapi.json | `tests/openapi.rs` and the server suite | `crates/server/src/main.rs:836`, `api.rs:427` |
| 2 | `packAfterMs` (Node), `pack_after_ms` (Python) | one test in each package | `bindings/*/src/lib.rs` |
| 3 | the old text of packed spans leaves a quiet store | `tests/pack_dead_text.rs` (failed first: 10 live, 20 dead after 20 s) | `merge.rs:401`, `store/publish.rs:411` |
| 4, W1 | each of the six pack modules has a user outside the crate | read (`grep`) | `crates/core/src/lib.rs` |
| 4, W2 | a sync owns `packs/` in every build | `packs_tests`, 14 tests, in the normal build | `crates/s3/src/sync.rs:405` |
| 4, W3 | openapi.json: the purge fields are always sent; the storage answer has `packs` | `tests/openapi.rs` | `crates/server/openapi.json` |
| 4, W6 | the two test helpers are in `testing`; the server reads its test variable only with the feature `test-pack-thread` | the builds | `store.rs:1500`, `main.rs:1125` |
| 4, W9 | the package has no design page | `cargo package --list`: 0 files of `docs/` | `crates/core/Cargo.toml` |
| 4, W11 | `writer.py`, `spec.py`, `review3_writer.py` are in `testdata/packs/`; the fixtures were made again; `pack-trial/` is gone | `pack_read`, `pack_read_write`, `pack_write`, `pack_search` | `testdata/packs/` |
| 4 | 14 test files renamed; 3 plant scripts moved to `results/`; no `NOT RUN` guard of a pack test left | `cargo test --no-run` | `crates/core/tests/` |
| 4, W8 | the plan says where each `D-pack-` id is; stale and clashing rows repaired; `agent-pack.md` true | `check-walls.py`, `check-split.py`: OK | `docs/PLAN.md`, the last section |

## What a relink costs, and what the rewrite after a swap costs

- **The relink writes** two `meta.json`, two lists of managed files and one small file. It asks for 1 MiB, three times the write log, and the reserve.
- **The old copy** is the old names of the same files. It takes no room of its own until the store writes those files again.
- **In a bucket** the new manifests name the objects of the old store for the files that stayed. In the test, 33 objects were shared, and the old reader went on right.
- **The rewrite after a swap** writes only the live documents of a segment that the swap left more than 30% dead. So at most 7 documents are written for 3 removed. Bytes and time: not measured.

## The planted bugs

19 bugs, one at a time, in a scratch worktree with its own target folder (`results/pack-format-step/plant.py`, `planted.json`).

| # | bug | caught by |
|---|---|---|
| 1 | the relink keeps the schema of the source | 13 tests, among them `a_later_build_keeps_the_release_fixtures` |
| 2 | the relink leaves 14 in the payload | 14 tests |
| 3 | the relink writes an empty list of managed files | `the_old_copy_and_the_new_generation_share_files_safely` |
| 4 | the relink does not link the files of deletes | 14 tests (deleted spans come back) |
| 5 | the relink names one segment less | 14 tests |
| 6 | the check takes every file as right | `a_copy_that_is_not_its_source_stops_the_upgrade` (now part of `a_generation_that_is_not_its_source..`) |
| 7 | the check does not compare the segments | NOT CAUGHT at first. New test: `a_generation_that_is_not_its_source_stops_the_upgrade`; caught in the second run |
| 8 | a schema that is not the start of ours is taken | `a_schema_that_is_not_the_start_of_ours_is_not_linked` |
| 9 | the pack columns are before the fields of pieces | 20 tests |
| 10 | a pack column is read with the strict call | 10 tests |
| 11 | the step from 14 is a rebuild | 11 tests |
| 12 | the room of a relink is that of a rebuild | `a_relink_asks_for_little_room` |
| 13 | no room is asked for the copies | `a_volume_with_no_hard_links_gets_copies` |
| 14 | `Never` upgrades | 6 tests |
| 15 | the schema list of a pack starts at 14 | `each_rule_of_the_format_has_a_file_that_breaks_it` |
| 16 | no segment is written again after a swap | `a_segment_that_packing_left_mostly_dead_..` |
| 17 | every touched segment with a dead document is written again | `a_segment_under_the_line_is_not_written_again` |
| 18 | the readers do not follow the rewrite | `a_segment_that_packing_left_mostly_dead_..` |
| 19 | the pack thread starts with the option off | `off_by_default_and_then_nothing_of_the_packs_is_there` |

Two faults of my own that tests of this work found before the plant run: `upgrade --check` named the room of a rebuild for a relink, and one strict read of a pack column was left.

## What a user of 0.4.0 must do

1. Stop the server. Run `magpie-server upgrade --check --dir <folder>`, then `magpie-server upgrade --dir <folder>`. Or start the new server with `--upgrade auto` (no way back then).
2. Start the new server. Until `magpie-server upgrade --finalize`, `--undo` goes back to 0.4.0.
3. With a bucket: update the writer first, then every read-only server. An older reader refuses the newer state.
4. Nothing else changes. The tight pack is off until `--pack-after` is set.

## Test counts

All on this machine (Linux, 4 cores, as root), release builds but where said. The code of the runs is the last code commit, `3cab1b85`, but for three test files that changed after their run began; each was run again (the last table).

| suite | targets | passed | failed | ignored |
|---|---|---|---|---|
| `magpiedb`, plain (format 15) | 142 | 1396 | 2 | 64 |
| `magpiedb`, `pieces-off-default` | 142 | 1396 | 2 | 64 |
| `magpiedb`, `test-next-format` (format 16) | 142 | 1386 | 2 | 64 |
| `magpiedb`, `test-next-format,pieces-off-default` | 142 | 1386 | 2 | 64 |
| `magpiedb-tantivy`, as its own script runs it (a debug build) | 4 | 1430 | 0 | 10 |
| `magpie-s3`, normal build | 3 | 110 | 0 | 0 |
| `magpie-s3`, `magpiedb/test-next-format` | 3 | 110 | 0 | 0 |
| `magpie-server`, normal build, whole | 60 | 540 | 1 | 3 |
| `magpie-server --test upgrade`, test format | 1 | 20 | 0 | 0 |
| `magpie-server --test s3 -- upgrade pack_`, MinIO, the released 0.4.0 as the old server, normal build | 1 | 16 | 0 | 0 |
| the same with the test format | 1 | 16 | 0 | 0 |
| Node package (`npm run build && npm test`) | - | 338 | 0 | 0 |
| Python package (`maturin develop`, `unittest`) | - | 38 | 0 | 0 |

**The failures, each for a reason of this machine:**

- **The 2 of each `magpiedb` run** are `a_cleanup_that_fails_does_not_hide_the_cause` and `check_only_reads_and_every_command_removes_a_leftover` (`tests/upgrade.rs`): they make a folder read-only, and root can write it. The same binary passes both under `setpriv --reuid=65534` (run here).
- **The 1 of `magpie-server`** is `the_flags_of_the_login_are_checked` (`tests/oauth.rs`): it gives the server a read-only folder and expects a refusal. As root the server started and ran; I stopped that one child process after 27 minutes. The branch does not change `oauth.rs` or its test.
- **`magpiedb-tantivy` in a release build** fails two `should_panic` tests of Tantivy that need debug checks. The branch does not change `crates/tantivy`.

**What ran again after its run:**

| test | why | again |
|---|---|---|
| `a_rebuild_gives_the_same_store` (`tests/upgrade.rs`) | it named 14 as the format of the format-15 fixture | passes in the plain and the test-format build; the counts above have it as passed |
| `disk_bytes_is_the_sum_of_the_files_with_the_named_packs` (`tests/pack_copies.rs`) | it measured the folder while the new rewrite after a swap ran; it waits now | 14 of 14 pass |
| `word::tests::thousands_of_words` | a ratio of two times, failed once in the fourth mode while two suites ran at once; not my code | 3 of 3 pass alone |
| the two tests of `tests/pack_off.rs` | two races of the test itself (the name of a new thread; the count of a job) | 60 runs in a row pass under load |

**Checks:** `.github/release-check.sh --manifests` and `--self-test`: pass. `.github/package-check.sh`: pass. `docs/agents/check-split.py`: OK (after `git fetch --unshallow`; three instruction files were at their size limit and had to stay short). `docs/agents/check-walls.py`: 127 pages, no wall. Every `uses:` of the workflows is pinned. `cargo check --workspace --all-targets`: no error.

**Not run:** `bench/magpie/run.sh` (no data set on this machine), macOS, Windows, `mint validate` and `vale` of the docs site, any timed run.

## Not done, and why

- **W10, one shared helper module for the pack tests.** Not started. It changes 14 or more test files, and I did not want to change tests while the last whole runs ran. Left as the review counted it: `struct Rng` 14 copies, `struct Dir` 13, `fn seeds` 12, `fn words` 9, `pack_files` 5.
- **Sizes and times.** None was measured. The user page and F231 say NUMBER FROM THE MAIN SESSION where they belong. `pack_scan_bytes` (2 GiB) and the thresholds of the pack thread are still the start values (D-pack-fs-11).
- **An environment variable for `--pack-after`.** No flag of the server has one, so this one has none.
- **A status call in Node and Python.** Only the option is there. The status is in Rust (`Store::pack_status`) and in `GET /v1/storage`.
- **A stop between a swap and the end of its rewrite** leaves the dead text until the next merge or purge. No pass at the open looks for it.
- **W4** (one more read of `meta.json` at each open of a writer): not changed.
- **Linear and the project picture.** The Linear tool did not connect in this run. `docs/img/architecture.py` ran here and `engine.svg` has the box; the PNG copies and the project page are not updated.
- **macOS and Windows:** not run here.
