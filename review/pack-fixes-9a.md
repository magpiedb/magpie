FIXES DONE 18fa9aab

# The repairs after the review of pack gate 9a

Branch `claude/pack-fixes-9a`, from `claude/pack-gate9a` at `e71d4641`. The review: `review/pack-gate9a.md` on
`claude/review-pack-gate9a`. One machine: a cloud container, 4 CPUs, Linux, as root. Made-up texts only. No timed run.

| point | before | after | commit |
|---|---|---|---|
| 1. MUST FIX: packs before, no live span | 8 of 8 upgrades refused; 6 of 6 for a source between two commits | 0 refused | `39558385` |
| 2. SHOULD: three copies of one span id | refused (1 of the 8 cases of the new test) | 0 refused | `18a99da0` |
| 3. SHOULD: a test that failed by chance | 3 of 126 runs failed | 0 of 200 | `b1f12ad1` |
| 4. SHOULD: planted bugs that no test caught | 7 | all 7 caught | `0ff89747` |
| 5. LATER: a payload that cannot be read | "no packs" | an error in a build with packs | `18fa9aab` |

New tests: `crates/core/tests/pack_copies_fixes.rs` (10 and a child) and `tests/pack_copies_normal.rs` (1, only in a
normal build). Line numbers below are of `4b3e7bec`.

## 1. MUST FIX: a store with packs and no live span

- **Before.** The reviewer's `r5_a_store_with_packs_and_no_live_span` on `e71d4641`: 8 of 16 cases refused, all 8 with
  packs.
- **Changed.** `store/upgrade.rs:1386` (`verify`): the source's list and next id in every case. It is the reviewer's
  proposal.
- **After.** 0 of 16 refused. `a_store_that_had_packs_and_has_no_live_span_upgrades`.

**Is the proposal right in every case?**

| source | what goes over | test |
|---|---|---|
| never had a pack | no pack, next id 0 | 8 cases of the test above |
| packs and spans | the carried packs, the source's next id | `an_upgrade_in_place_carries_the_packs` |
| packs, no live span | no pack, the source's next id | 8 cases of the test above |
| between its two commits, no span left | see below | `a_store_with_packs_that_stopped_between_two_commits_with_no_live_span_upgrades` |

- **The last row was not in the review.** It was refused too, 6 of 6: a stop in the drop of all, in the delete of all
  and in the first commit after it, with pieces on and off. The same line repairs it.
- **What stays there.** After a drop or a delete the new store names a pack with no live row. The purge of the test
  removes it.

## 2. SHOULD: three copies of one span id

- **Before.** The reviewer's `r5_three_copies_of_one_span_id` on `e71d4641`: refused. In the new test, with 0 to 3
  packed copies and both orders of the texts, 1 of 8 was refused.
- **Changed.** `store/upgrade.rs:580` counts the live copies of the span id of each preview. `:766`: with more than
  one, a carried copy of that id gets the first characters of its own row.
- **After.** 0 of 8 refused, and all reads are those of the control. `an_upgrade_with_three_copies_of_one_span_id`.

**Two old tests changed.** `an_upgrade_in_place_carries_the_packs` and `an_upgrade_whose_build_commits_often_has_every_preview`
asked for 0 rows read. Their store has a second copy of a packed span, and the upgrade now reads that one row. They now
ask that only copies of an id with several are read. The stop test still asks for 0 frames.

**The page:** "Why the span id is enough" is now "Where the span id is enough" and "Where it is not".

## 3. SHOULD: a test that failed by chance

- **Before.** `an_upgrade_refuses_a_carried_span_that_names_another_row` on `e71d4641`: 3 of 126 runs failed, each with
  segment files of the source that changed.
- **Changed.** `tests/pack_copies.rs`: both stores are closed before the first look at the files, and open after the
  second.
- **After.** 0 of 200, four runs side by side.

## 4. SHOULD: planted bugs that no test caught

| the reviewer's bug | the test that catches it now |
|---|---|
| 2 the copy of a pack is not flushed | `an_upgrade_flushes_the_copied_packs_and_their_folder` |
| 3 the new `packs/` is not flushed | the same |
| 4 the room for copies is not asked | `an_upgrade_asks_for_the_room_of_the_packs_that_it_copies` |
| 5 the backup does not flush `packs/` | `a_backup_flushes_the_packs_and_their_folder` |
| 8 the check of the kept texts sees the input alone | `an_upgrade_refuses_a_wrong_kept_output` |
| 10 the footer is not read before the upgrade | `an_upgrade_stops_at_a_damaged_footer_before_it_writes` |
| 12 a backup passes over a pack that it cannot open | `a_backup_stops_at_a_pack_that_it_cannot_open` |

- **New switches for tests:** `testing::UPGRADE_CHANGE` 4 (a wrong kept output) and `testing::BACKUP_FLUSHED` (what a
  backup flushed). The backup tells a flush only after it was made.
- **A fault that the test of the room found.** With no hard links and no room for the copies, the error said that
  "another program wrote to this volume". The true reason was lost.
- **Its repair:** `store/upgrade.rs:1211`. The error now says how much must be copied and what lacks. The test failed
  on this first.

## 5. LATER: a payload that cannot be read

- **Before.** `a_commit_whose_payload_cannot_be_read_gives_no_list` failed: a cut payload gave `Ok([])`.
- **Changed.** `store.rs:5579` (`CommitPoint::packs`, so `files` too): an error in a build with packs. A normal build
  does as before.
- **After.** Four broken payloads are errors. `a_payload_that_cannot_be_read_is_no_error_of_the_files` holds the normal
  build.
- **For gate 9b.** `crates/s3/src/sync.rs:662` (`switch`) takes an error of `files` as "the old state has no file". So
  for an old state with such a payload it removes the old files earlier. Read from the code, not run, not changed.

## Planted bugs in the repairs

`python3 results/pack-fixes-9a/plant.py <scratch folder>`, result `results/pack-fixes-9a/planted.json`. Each bug alone, on
`18fa9aab`. The unchanged copy passes. Tests run: `pack_copies_fixes` and `pack_copies`. **16 of 16 caught:** the 7
above and these 9.

| bug | caught by |
|---|---|
| 1a the old check is back | the two tests of point 1 |
| 1b with no carried pack the ids begin at 0, and `verify` does not see it | the same two, and `a_pack_that_is_not_carried_becomes_live_spans` |
| 2a an id never has several copies | `an_upgrade_with_three_copies_of_one_span_id` |
| 2b copies are counted over all traces | the same |
| 2c too many carried spans are read from their rows | the same, and the two old tests that changed |
| 4a the room is asked for the first copy alone | `an_upgrade_asks_for_the_room_of_the_packs_that_it_copies` |
| 4b the wrong reason for "no room" | the same |
| 5a a payload that cannot be read gives no pack | `a_commit_whose_payload_cannot_be_read_gives_no_list` |
| 5b the error comes in a normal build too | `a_payload_that_cannot_be_read_is_no_error_of_the_files` |

## The four modes

`cargo test --release --no-fail-fast -p magpiedb [--features ..] -- --test-threads=4`, on `4b3e7bec`. Two modes ran side by side.

| mode | passed | failed | ignored | the review, before |
|---|---|---|---|---|
| normal | 1,157 | 2 | 63 | 1,156 |
| `--features pieces-off-default` | 1,157 | 2 | 63 | 1,156 |
| `--features test-next-format` | 1,300 | 2 | 63 | 1,289 |
| `--features test-next-format,pieces-off-default` | 1,300 | 2 | 63 | 1,289 |

- **The 2 failures** are the known ones for root, in `tests/upgrade.rs`: `a_cleanup_that_fails_does_not_hide_the_cause`
  and `check_only_reads_and_every_command_removes_a_leftover`.
- **The difference** is the new tests: 1 in a normal build, 11 (10 and the child) in the test format.

## The reviewer's tests, all of them

`review/pack-gate9a-tests.patch`, built with the code of `18fa9aab`, in the test format with pieces on by default. The
file is not on this branch. Tests ran side by side, next to builds.

| test | result |
|---|---|
| `r1` backups next to work | 300 backups equal to the control, 224 of them with packs |
| `r2` kills at a random moment | 300 children, 170 killed before their end, all stores right |
| `r3` random stores, seeds 1 to 300 | 0 refused, 0 wrong. The review had 3 refused, all of point 1 |
| `r4` a hard link that fails for real, a full disk | both pass |
| `r5` single cases | 3 of 3 pass; on `e71d4641` the two of points 1 and 2 failed |

## The bytes of a normal build

`results/pack-gate3/bytes.sh`, against `claude/pack-gate9a` and against `claude/pack-base3`: **OK, both.** With pieces on
and off, 27 segment files of the span index are the same byte for byte, and so are both payloads, the 58 names and
all answers. Result: `results/pack-fixes-9a/bytes.txt`. `cargo check --workspace --all-targets` passes.

## What is NOT done

- **LATER 6 and 7** of the review: not touched, they are in the backlog.
- **No review** of these repairs.
- **`crates/s3`, the server, the Node and Python packages** were not run with these changes. `sync.rs:662` (point 5) is
  for gate 9b.
- **The reviewer's tests with `pieces-off-default`:** not run. Many of them ask both kinds of store by themselves.
- **A loss of power.** The tests ask that a flush is made, not what a drive holds after.
- **The cost of point 2** (one look in the span index for each preview of a trace with carried spans): not timed.
- **Rows read for several copies:** every packed copy of the id is read, also where its facts decide without a text.
- **`bench/magpie/run.sh`, the crash test, a debug build of the tests, macOS:** not run.
- **`docs/agents/check-split.py`** says FAIL. The page of the gate says the same of its base. Not looked into.
- **Linear, `docs/FINDINGS.md`, `docs/PLAN.md`:** not written.
