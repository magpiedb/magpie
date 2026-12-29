FIXES DONE 45f4a2d1

# Repairs after the review of the whole tight pack branch (ANU-157)

The branch `claude/pack-fixes-whole`, made from `claude/pack-int5` (`f0359c07`). The review: `review/pack-whole.md` on
`claude/review-pack-whole`. All pack code is behind the cargo feature `test-next-format`, as before.

**In short:** M1 and W2 failed in a test and are repaired. W16 and W17 have a test in memory each, and each catches the
planted bug of the review. W18 is true now. Of W15 one sentence was stale and one was not. The S3 reader needed no
repair.

## The points

| point | the test that failed before | the repair | tests run |
|---|---|---|---|
| M1 | `a_reader_over_a_switch_answers_from_the_packs_of_the_new_state` (`crates/core/tests/pack_switch.rs`): count 24 for 27, trace `t0` missing | `crates/core/src/store.rs:6099` (`Follow::load`; the flag at `:6058`): after a switch the set of packs is opened from `Set::none()` | `pack_switch` 1, `switch` 5, `pack_whole_way` 2: pass. The full runs are below |
| M1, the S3 reader | none: no test could fail | no change (D-pack-fixw-2) | see "The S3 reader" |
| W2 | `a_build_with_no_packs_leaves_the_folder_packs_alone` (`crates/s3/src/packs_tests.rs`), normal build: after a switch only `packs/notes.txt` of 7 files was left | `crates/s3/src/sync.rs:405` (`ours`): `packs/` is listed only in the test format | `magpie-s3 --lib`, normal build: 111 pass |
| W16 | no bug in the code. With S-P1 planted: `a_file_that_is_here_and_not_whole_waits_for_the_switch_when_the_old_list_cannot_be_read` fails ("was replaced before the switch"), 14 others pass | a test only | `packs_tests` with the feature: 15 pass |
| W17 | no bug in the code. With S-P2 planted: `a_download_into_a_folder_that_lost_its_list_leaves_no_file_of_before` fails ("files of the state before stay"), 14 others pass | a test only | the same |
| W18 | - | `crates/s3/docs/agent-pack-bucket.md`: 15 tests, each in the table; the line "No test had both" is replaced | `check-walls.py`: OK |
| W15 | - | `crates/core/src/lib.rs:140`: "No store uses it yet" is gone | - |
| 5 | - | `review/tests/pack_whole.rs` is `crates/core/tests/pack_whole_way.rs` | 2 pass, pieces on and off |

Both planted bugs are out again: `git diff` of `crates/s3/src/sync.rs` against the commit is empty.

## M1: the repair that was chosen

- **The proposal of the review holds.** A switch is seen in `Follow::reload` by its token. The same place already
  forgets the open files of the folder (`Follow::forget`).
- **Why a new set and not a cleared table.** A query that began before the switch still holds the old set, with its
  table. A cleared shared table would be filled again by that query, with rows of the old state.
- **What else goes.** The open pack files and the test counts of the set. A pack file has the name of the manifest, so
  it is opened again from the folder, as every other file after a switch.
- **The cases of `tests/switch.rs`.** A switch in the middle of an open already began from no set. A load that a
  second switch overtakes is thrown away, and the next one is still marked as switched. All 5 tests pass.

## The S3 reader (`Store::open_on`)

**Does it carry `kept` on from manifest to manifest?** Yes. `Follow::load` is the same code, and a store on a bucket
has no switch token.

**Can it be shown manifests of two writer lines?** I found no way, by reading:

- A writer makes manifest `n + 1` from manifest `n`, with a create that fails when the object is there
  (`crates/s3/src/writer.rs:588`, `:617`, `:1472`, `:1506`).
- A writer that finds its number taken by another writer stops (`Up::put`, `fenced_by`). A writer that starts reads
  the newest manifest and claims the next number (`prepare`).
- A reader takes the highest number after its own (`Bucket::newest_after`, `crates/s3/src/lib.rs:754`).
- A full copy of a reader is a folder: it goes through the switch, which is repaired.

So each manifest that a reader shows comes from the one before. I wrote no test, because I could make none fail on a
path that the writer takes. The code is not changed.

**The limit.** A bucket that a person puts back to an older state while a reader stays open was not tested. It is on
the page `agent-pack-lists.md` (D-pack-fixw-2). It is not in Linear ANU-81: the Linear tool did not connect.

## Tests run

All on this machine (Linux, 4 cores, as root), release builds, at commit `45f4a2d1`. The merge after it brought one
report file of `claude/pack-int5` (`9ef4de55`) and no code.

| run | targets | passed | failed | ignored |
|---|---|---|---|---|
| `magpiedb --features test-next-format`: the lib, the 39 targets `pack_*`, `switch` | 41 | 548 | 0 | 33 |
| the same with `test-next-format,pieces-off-default` | 41 | 548 | 0 | 33 |
| `--test packed`, in each of the two modes | 1 | 7 | 0 | 0 |
| `magpie-s3 --features magpiedb/test-next-format`, `PACK_TESTS=require` | 1 (the lib) | 111 | 0 | 0 |
| `magpie-s3 --lib`, normal build | 1 | 111 | 0 | 0 |

- **In the normal build** the pack tests of `magpie-s3` print NOT RUN, and the test of W2 runs. With the feature it
  is the other way round.
- **`python3 docs/agents/check-split.py`:** OK (305 old lines checked, 0 missing), after `git fetch --unshallow`.
- **`python3 docs/agents/check-walls.py`:** 128 pages, no new wall of text.
- **Not run:** the other suites of the workspace, the MinIO tests, any timed run. GitHub runs the suites.

## What I did not do, and why

- **W15, "73 files, 1.2 MB".** Not changed. `testdata/packs/cases/` has 73 files with 1,157,971 bytes. `du` says more
  because it counts blocks of the disk.
- **W15, "No store uses it" in the row of gate 1** of `pack-design.md` section 13. Not changed: the row says what
  gate 1 built.
- **`is_ours` and `in_work`** have no test of the format of their own. `ours` is their one caller, and it is gated.
- **W16 and W17 in a normal build.** The two tests need a pack. A normal build prints NOT RUN for them.
- **W1, W3, W6, W8 to W14, W19, W20:** not asked now.
- **W4, W5, W7:** not in the list of this task. Not touched.
- **No whole suite, no MinIO, no timed run,** as told.
- **Linear:** not updated. The tool did not connect in this run.
