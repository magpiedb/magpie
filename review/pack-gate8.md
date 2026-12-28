VERDICT: FIX FIRST

# Review of gate 8 of the tight pack (ANU-157)

Reviewed: `origin/claude/pack-int2..origin/claude/pack-gate8`, read whole. No product code is changed on this branch.

**In short.** The one MUST FIX is not in the new code. `purge_deleted` leaves files of old segments behind, on `main` and
in release 0.4.0 too, with no pack at all. Gate 8 promises "in no file of the store folder", so it cannot hold
until that is fixed.

**The new code itself held.** 2,600 random schedules found no lost or changed live text, no wrong answer and no
deleted text in a pack. For those runs finding 1 was closed in a scratch copy.

## Findings

| # | class | in one line | from gate 8? |
|---|---|---|---|
| 1 | MUST FIX | a purge returns while deleted text is still in the files of an old segment | no: `main` and v0.4.0 have it |
| 2 | SHOULD | a purge that is done again says "done" with the old pack file still there | yes |
| 3 | SHOULD | one damaged pack stops the purge, and the thread, for every other pack | yes |
| 4 | SHOULD | no test sees the thread make a pack again, and the report has a wrong number for it | yes |
| 5 | SHOULD | no test holds the cutoff of a drop: one sign wrong loses a live text | yes |
| 6 | LATER | a drop that cannot remove a pack file fails the writer | yes |
| 7 | LATER | the error of a pack that is not made again does not say which pack | yes |
| 8 | LATER | a purge waits for a whole round of the thread and cannot cancel it | yes |

### 1. MUST FIX: a purge leaves the files of an old segment

**Where:** `crates/core/src/store/delete.rs:735` (`purge_end`) and `crates/tantivy/src/indexer/segment_updater.rs:693`
(`end_merge`).

**See it:** `PURGE_LEAVES=150 cargo test --release -p magpiedb --test purge_leaves_review -- --nocapture`. A normal
build, no feature, no pack. It writes 40 spans, deletes half of them and purges, in 8 threads.

| code | purges | with files of an old segment left |
|---|---|---|
| `main` (803fddf5) | 1,200 | 185 |
| tag v0.4.0 | 480 | 72 |
| `main`, one span in eight deleted | 2,400 | 0 |

- `segments_with_deleted` was 0 each time. The files were still there 500 ms later, and 3.5 s later in the schedules.
- The schedules read the deleted words in the left `.store` file, in both stores of a pair: the control never has a pack.
- This machine was busy: 8 threads on 4 CPUs. The rate on a quiet machine is not measured.

**The cause, as the code reads.** With more than a third of a segment dead, the merge rule starts a merge of it next to the
merge of the purge. One of the two loses. While the loser runs it holds the old segment, so the clean-up of
`purge_end` keeps those files.

When the loser ends, `end_merge` returns its error at line 693, before its own clean-up. The next clean-up comes
with the next commit, or an open removes the files. A store with no traffic keeps them.

**The proof of that cause.** In a scratch copy `purge_end` waited until no segment file was left that no commit names.
Then 0 of 1,200 purges left a file.

**Proposal.** `purge_end` waits until the files of the segments that this purge replaced are gone, and returns an error
after a limit. Do not wait for "no unnamed file": a busy store always has a merge at work. Also clean up in `end_merge` when
a merge has lost.

### 2. SHOULD: a purge that is done again says "done"

**Where:** `pack_again.rs:406` and `:299` (the error after the commit), `chosen`.

**See it:** test `a_purge_that_is_done_again_after_a_file_that_could_not_be_removed` (fails; it needs root and `chattr +i`).

- The new generation is committed, and the old file cannot be removed. The first purge gives an error: right.
- The second purge finds no dead row and returns Ok. The deleted text is still in the old file (24 places).
- The same after a round of the thread that could not remove a file: its error is in the status alone.

**Proposal.** At its end, with the turn held, a purge removes every name in `packs/` that the commit does not name, as
`clean_packs` does at an open. An error there is the error of the purge.

SHOULD and not MUST: it needs a file system that refuses to remove a file.

### 3. SHOULD: one damaged pack stops all the others

**Where:** `pack_again.rs:259` (`round`, the arm `Err(e)`).

**See it:** test `a_damaged_pack_does_not_keep_the_text_of_another_pack` (fails).

- One byte of one pack is changed. The purge gives an error, which is right.
- The deleted text of the OTHER, whole pack stays too, at every purge: 36 and 27 places.
- With the damaged pack second, the whole one is made again, checked, and thrown away. The thread does that after
  each job, for ever (`tick`). The cost is not measured.

**Proposal.** A round goes on after a pack that fails, commits the others, and then returns the error with the ids. `tick`
waits longer after a failure.

### 4. SHOULD: the thread has no test, and a number is wrong

**Where:** `tests/pack_purge_race.rs:203`, `agent-pack-purge.md:198`, `pack_again.rs:296`.

- With `tick` turned off (my bug R9) every test of the four files of the gate passes, also with all 12 seeds.
- `PackStatus::packs_again` counts the packs of purges too. With the thread off the race test still printed "packs made
  again by the thread 154".
- So "209 packs made again by the thread, 257 let go" in the report is not what was counted.

**Proposal.** Take the test `the_thread_makes_a_pack_again_with_no_purge` (passes; fails with R9). Correct the sentence, or
count the two apart.

### 5. SHOULD: the cutoff of a drop has no test

**Where:** `pack_again.rs:446` (`packs_without_rows`). The code is right.

With `t > cutoff` for `t >= cutoff` (my bug R12) a drop removes a pack whose live row starts at the cutoff. That loses
an accepted text, and no test of the gate sees it.

**Proposal.** Take the test `a_drop_keeps_a_pack_whose_only_live_row_starts_at_the_cutoff` (passes; fails with R12).

### 6 to 8. LATER

- **6.** `packs_gone` (`pack_again.rs:463`) returns the error of a file that cannot be removed, and `store.rs:4882` then
  fails the writer. A round only reports the same error. Read, not run. Proposal: treat both alike, with the sweep of finding 2.
- **7.** The error says "the pack was not published: a block of a pack is damaged". It has no pack id, and nothing was being
  published. Proposal: `remake` puts the id and the file name in front.
- **8.** `Ctx::alone` cancels a job, not a round. A round makes every due pack before its commit, so a purge can wait for
  all of them. Proposal: a round looks between two frames if a purge waits.

## What I looked for and did not find

| asked | answer |
|---|---|
| a live row that loses its text | no. The stand-in rule holds by reading and in the schedules |
| a row number that moves | no. The check compares every row with the old file |
| a commit that names a missing file | no. `Set::open` comes before the commit |
| a file removed under a reader | no. A snapshot has its files open; a read-only store tries again (`Follow::open`, `reload`) |
| a wait that never ends | none found. The writer never takes the turn; a purge holds it and asks the writer |
| a drop that lets a live pack go | no |
| `emptied` wrong after several rounds | no. Up to generation 4, and a second round never had work |
| bug 18 of the builder | the code is right, and it has a test now |

**The test for bug 18:** `a_drop_between_the_snapshot_of_a_round_and_its_commit`. The drop is held between its two commits
(`testing::hold_between_commits`) while a round makes both packs. It passes, and it fails with bug 18 planted. The race
test of the builder caught bug 18 too in my run with 12 seeds; their run had 4.

## The random schedules

`tests/pack_gate8_review.rs`, `random_schedules_against_the_control`. Seeds with `GATE8_SEEDS=a..b`.

- Steps in random order: writes, replaces, deletes, drops, jobs, rounds, purges, opens, and a round next to a delete, a
  drop or a commit of another thread. Pieces on in half of the seeds.
- Each run is a tree of inputs: any earlier step can be the start, cut at any place, or be the same.
- After each purge every file is read and unpacked for every deleted word.

| what | count |
|---|---|
| schedules | 2,600, all passed |
| steps | 50,668 |
| packs made: by jobs, again by rounds, again by purges | 4,439; 1,211; 2,057 |
| packs let go; rows emptied | 1,264; 21,227 |
| purges, each with a look at every file | 7,156 |
| rounds next to another thread | 2,251 |
| deleted words found in pack rows BEFORE a purge (the look works) | 22,048 |

- **These ran in a scratch copy** with a wait in `purge_end`, or finding 1 stops them. On this branch the same test fails
  now and then for finding 1 alone.
- 100 more schedules with `test-next-format,pieces-off-default`: passed.
- The race test of the builder with 40 more seeds (12..52), not in the scratch copy: passed.

## My planted bugs

14, each alone in a scratch copy. "The gate": the four test files of gate 8 (the race with 4 seeds) and `pack_job`. The bugs
marked * ran again on the four files with all 12 seeds.

| # | the bug | caught by the gate | caught by my tests |
|---|---|---|---|
| R1 | a stand-in counts too many bytes for a row further up | yes, 5 tests | yes |
| R2 | a later row with more of a dead row does not become its stand-in | **no** | no |
| R3 | the times of a run are those of its first live row | yes | yes |
| R4 | the mask of a run does not count its outputs | yes, 2 tests | yes |
| R5* | a round that fails leaves the new files of its earlier packs | **no** | yes |
| R6 | the new file of a pack that a drop took away stays | **no** | yes |
| R7 | what waits is not committed before the commit of the packs | yes, 1 test | yes |
| R8 | live rows in a segment whose last pack is this one are not seen | yes, the race only | no |
| R9* | the thread never makes a pack again | **no** | yes |
| R10 | a purge waits for the job and does not cancel it | yes, 1 test | no |
| R11 | the snapshot after a drop still names the packs that left | yes, 3 tests | yes |
| R12* | a drop lets a pack go whose live row starts at the cutoff | **no** | yes |
| R13 | the kept counts ignore the delete number of a segment | yes, 1 test | no |
| R14 | a purge that could not make a pack again says "done" | yes, 1 test | no |

- **9 of 14 caught by the gate.** R2 costs only size: the texts stay right.
- R5 and R6 leave a file with user text that no purge removes. The sweep of finding 2 covers both.
- R8 loses live text, and only the race test sees it. The check cannot: it asks the same `live_rows`.

## Test counts

`cargo test --release -p magpiedb --features .. --test pack_again --test pack_purge --test pack_purge_stops --test
pack_purge_race --test pack_job -- --test-threads=4`, on this branch, Linux, 4 CPUs, as root.

| features | pack_again | pack_purge | stops | race | pack_job | failed |
|---|---|---|---|---|---|---|
| `test-next-format` | 3 | 8 | 2 | 2 | 28 | 0 |
| `test-next-format,pieces-off-default` | 3 | 8 | 2 | 2 | 28 | 0 |

My file `pack_gate8_review`: 6 tests. Findings 2 and 3 fail on purpose. `purge_leaves_review`: 1 test, fails on purpose
(finding 1).

## A normal build has no pack work

- **By reading:** `pack_again`, `pack_job` and `publish` are modules behind `test-next-format`. So is every line that gate 8
  adds to `store.rs` and `delete.rs`.
- **In the binary:** `nm -C target/release/magpie-server`, built with no feature, has 0 symbols of `pack_again`,
  `pack_job`, `publish` and `again_run`. A test binary with the feature has 43 of `pack_again`.
- **What is there:** the reader code (`packs::Set`), as before gate 8, and 7 growth helpers of vectors of the writer and the
  check. `pack::write` is compiled in every build, and no store calls it.

## What I did not check

- Times and memory: none measured. A pack of the product size (64 MiB, zstd 19) was never made; every pack was small.
- A loss of power, a full disk in the middle of a round, macOS.
- Stops of the process in the random schedules: only the 17 steps of the builder's test.
- The model test, the server, S3, the Node and Python packages, `bench/magpie/run.sh`, the whole suite.
- Which release first had finding 1: only v0.4.0 and `main` were run. Nothing is written in Linear.
