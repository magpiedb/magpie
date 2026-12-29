INTEGRATED daaf33c7

# The fifth integration of the packs: main, the repairs of gates 7 and 8, the repairs of gate 9a

The branch `claude/pack-int5`, made from `claude/pack-int4` (`27edc755`). All pack code is behind the cargo feature
`test-next-format`, as before. Made-up texts only. No time was measured: every number here is a count.

| mode, `magpiedb` | passed | failed | ignored |
|---|---|---|---|
| plain | 1,168 | 2 | 64 |
| `--features pieces-off-default` | 1,168 | 2 | 64 |
| `--features test-next-format` | 1,379 | 2 | 64 |
| both features | 1,379 | 2 | 64 |

- **The 2 failures** are the known ones for the user root, the same in each mode (see "Test counts").
- **The join broke one thing that loses data**, and it is repaired: a purge could remove a pack that the store names
  (D-pack-int5-1). No branch had it alone.
- **One fault of `magpie-s3`** is repaired: a `sync` removed old files too early (D-pack-int5-2).

## What is joined

| branch | head | what it holds |
|---|---|---|
| `claude/pack-int4` (the start) | `27edc755` | gates 4 to 9b |
| `origin/main` | `0f580131` | F229, the cache of a reader; F230, a save that half worked |
| `claude/pack-fixes-78` | `2ac1bff7` | the repairs of the reviews of gates 7 and 8 |
| `claude/pack-fixes-9a` | `9f50bba5` | the repairs of the review of gate 9a |

## The conflicts

| file | both sides | how it is resolved |
|---|---|---|
| `crates/s3/src/reader.rs` (main) | main counts each open file of the cache; gate 9b gives a file the start of its end (`end_from`) | both, in one `S3File` |
| `crates/core/src/packs.rs` (fixes-78) | `Set` got `apart` in int4 and `kept` in fixes-78 | both fields, in each of the 3 constructors |
| `crates/core/src/store/upgrade.rs` (fixes-9a) | the same repair of `verify` two times | one copy of the line, with both comments. `Set::apart` stays for the source |
| `crates/core/docs/agent-pack-copies.md` (fixes-9a) | the list of the test doors | the facts of both: seven counts, `UPGRADE_CHANGE` 4, `BACKUP_FLUSHED` |

- **`kept` of a set that is apart** is a table of its own. `Set::apart` opens its packs after no set, and that makes a new
  table. So a copy never shares the kept segments of the store that it was made from.
- **Not a conflict of git, but of a limit:** `crates/s3/AGENTS.md` got a line from both sides, and `check-split.py` failed
  (100 bytes over). The two lines are shorter now.
- **`review/`** holds only this page. The reports of the earlier branches are on their branches. Some pages of
  `crates/core/docs` still name them, for example `review/pack-int3.md`.

## What the join broke, and the repairs

### D-pack-int5-1: a purge removed a pack that `meta.json` names

- **main (F230):** a save of `meta.json` can half work. The caller gets an error, the memory has the old commit, and the
  disk has the new one.
- **fixes-78 (point D):** a purge sweeps `packs/` at its end by the list in memory, also after a round that failed.
- **Together:** the round makes pack 0 again and its commit half works. The disk names the new file. The sweep removes it,
  and its texts are lost.
- **Seen:** `a_purge_that_half_saved_its_packs_loses_no_pack` failed on the joined code: the disk named 2 packs, and 1 was
  there.
- **The repair:** after a commit of packs that ended in an error no sweep runs (`Ctx::unsure`). The purge is an error, and
  the next open sweeps by what the disk says.

### D-pack-int5-2: a `sync` took an unreadable old state as empty (point 5 of fixes-9a)

- **Can it happen?** Yes. The door reads the format number and the place in the log, not the list of packs. So a folder with
  a damaged list comes to `switch`.
- **Before:** every old file that the new state does not have went before the room was asked and before the download.
- **The repair:** every whole file stays until the switch. Files that an earlier call left half written still go at once.
- **As before:** a store with no `traces/meta.json` counts as a state with no file. It does not open.
- **How it was seen:** the repair was written while the first run of the test was built, so that run proves nothing. Planted bug 15 puts the old code back, and the test fails.

## Part B: the joints

One run of each, `--test-threads=2`. New tests: `crates/core/tests/pack_int5.rs` (5) and 2 in `crates/s3/src/packs_tests.rs`.

| joint | test | one run |
|---|---|---|
| 1. F230: a commit | `a_commit_that_half_saved_loses_no_span_and_no_pack` | 4 cases: each index, pieces on and off |
| 1. F230: a publish (gate 5) | `a_publish_that_half_saved_loses_no_span_and_no_pack` | 6 cases: the swap commit, or the commit of a waiting write before it |
| 1. F230: a purge and a round (gate 8) | `a_purge_that_half_saved_its_packs_loses_no_pack` | 4 cases |
| 1. F230: a drop | `a_drop_that_half_saved_loses_no_pack_that_is_named` | 2 cases |
| 2. F229 and packs | `a_reader_lets_go_of_the_blocks_of_a_pack_that_was_made_again` | blocks of 1 KiB and 256 KiB; no old block left |
| 3. `apart` and `kept` | `a_store_its_copy_and_an_upgrade_of_a_copy_do_not_share_segments` | 188 rounds of questions, 4 upgrades that read every row |
| 3. the reviewer's | `finding_a_store_and_its_copy_in_one_process`, `finding_a_store_put_back_from_a_copy` | both pass |
| 3. D-pack-int4-2 | `an_upgrade_and_a_backup_take_nothing_of_the_account` | passes |
| 4. the purge with the sweep | `a_purge_with_packs_leaves_no_old_file_and_no_purged_text_at_once` | 160 purges, 5 waited, 0 left something, 5,520 files read |
| point 5 of fixes-9a | `a_folder_whose_list_of_packs_cannot_be_read_loses_no_file_before_the_switch` | passes |

- **After each fault of joint 1** the tests look at the disk before the open: each pack that it names is there. After the
  open every read is that of a control with no packs, and the store then writes, packs and purges.
- **After a publish or a pack made again** the pack of the failed commit is there after the open: the disk had it.
- **Joint 2** has three packs: one is made again, one leaves, one stays. It has a reader that runs, one that starts again on an
  old cache, and an export that was open meanwhile.

## The planted bugs

`python3 results/pack-int5/plant.py <scratch folder>`, one bug at a time in a worktree. Raw:
`results/pack-int5/planted.json`. **16 of 16 caught.**

| # | the bug | caught by |
|---|---|---|
| 1 | a purge sweeps after its commit of packs failed | `a_purge_that_half_saved..` |
| 2 | a round removes its new files after a commit that failed | the same |
| 3 | a job removes its pack after a publish that failed | `a_publish_that_half_saved..` |
| 4 | a commit whose flush failed is told as good | the four tests of joint 1 |
| 5 | the failed flush does not fail the writer | two tests of main, not mine |
| 6 | the cache keeps the blocks of a pack that nobody names | the test of joint 2 |
| 7 | a pack that is closed late keeps its blocks | the same |
| 8 | a reader that starts does not look at old blocks | the same |
| 9 | an open pack is counted two times | the same |
| 10 | one table of kept segments for the process | the test of joint 3 and the reviewer's two |
| 11 | an upgrade reads its packs through the account | the test of D-pack-int4-2 |
| 12 | the sweep passes over the names of new generations | the purge test of int4, and one of fixes-78 |
| 13 | no sweep | two tests of fixes-78 and gate 8 |
| 14 | a purge does not wait for a merge that lost | the purge test of int4 |
| 15 | an old state that cannot be read has no file | the test of point 5 |
| 16 | the half written files of such a state stay | the same |

- **Bug 5** passes `pack_int5.rs`. `a_purge_whose_merge_cannot_flush_its_folder_is_an_error` and
  `a_save_that_may_or_may_not_be_there..` catch it.
- **Bug 10** first passed my own test: the store and its copy counted their deletes from other numbers. Both open again now
  before the deletes. Then the bug ran again and was caught.
- **Bug 13** is not seen by the purge test of int4. No purge of that test leaves an old file.

## Test counts

One cloud machine, 4 CPUs, as root, Linux. Two modes ran at one time, next to the planted bugs and other builds.

`cargo test --release --no-fail-fast -p magpiedb [--features ..] -- --test-threads=4`: the table at the top, 138 test programs in
each mode, the doc tests too.

- **The 2 failures**, in `tests/upgrade.rs`: `a_cleanup_that_fails_does_not_hide_the_cause` and
  `check_only_reads_and_every_command_removes_a_leftover`. They make a folder read-only, and root can write there. Not
  repaired, as asked.
- **No test failed for a busy machine**, so none ran 20 times alone.
- **On which commit:** the product code is the same in all four. After the build of plain and of `test-next-format` one test of
  `pack_int5.rs` changed. That file ran again with `test-next-format`: 5 of 5.

| the crates around | passed | failed | ignored |
|---|---|---|---|
| `magpiedb-tantivy`, `lost_merge` and `magpie_changes` | 18 | 0 | 0 |
| `magpie-s3`, normal | 108 (11 of them say NOT RUN: they need the feature) | 0 | 0 |
| `magpie-s3`, the feature, `PACK_TESTS=require` | 108 | 0 | 0 |
| `magpie-server`, normal, without `tests/s3.rs` | 540 | 0 | 3 |
| `magpie-server`, the feature, without `tests/s3.rs` and the doc test | 539 | 0 | 3 |
| `tests/s3.rs` on MinIO, normal | 99 (16 not run: they need the feature) | 0 | |
| `tests/s3.rs` on MinIO, the feature, `-- upgrade pack_`, as the CI | 16 | 0 | |

- **`.github/s3-results.py`** on the two result files: OK, all 115 S3 tests passed.
- **MinIO is not the binary of the CI.** The host of that bottle is blocked here. It was built with
  `go install github.com/minio/minio@latest`. The server of release 0.4.0 has the SHA-256 of `ci.yml`.
- **One test is left out of the server runs:** `the_flags_of_the_login_are_checked` does not end as root (known).
- `cargo check --workspace --all-targets`: passes.
- `docs/agents/check-split.py` and `check-walls.py`: pass.
- **The bytes of a normal build** are those of `origin/main` (`0f580131`): `results/pack-gate3/bytes.sh`, raw in
  `results/pack-int5/bytes.txt`. One input, one machine; `traces/` by kind and count only.

## What is NOT done

- **main of today is not merged.** One commit came during this work (`7f3e88ab`): the test double of `crates/s3/src/lib.rs`
  waits at most 2 s. int4 has the same repair, so a trial merge has one conflict there.
- **The fault is a test switch** (`testing::FAIL_FOLDER_FLUSH`), not a real disk. A save that fails before the new name (a
  full disk) was not run with packs.
- **A panic of the writer thread** between the commit of packs and its answer also stops the sweep. Read in the code, no test.
- **The planted bugs of the earlier branches** were not run again, but those in the table above.
- **The LATER findings** of the reviews of gates 7, 8 and 9a, and SHOULD 2 of the review of gate 9b beyond joint 2.
- **The CI did not run.** Not run: Node, Python, `bench/magpie/run.sh`, the crash test, any Mac, Amazon S3, any timed run, any
  real data set.
- **`docs/PLAN.md`, `docs/FINDINGS.md`, Linear:** no new text of this join.
- **No review by somebody else yet.**

## The placeholders `D-pack-*`

| placeholder | where it is written |
|---|---|
| `D-pack-1` to `D-pack-10` | `docs/PLAN.md` |
| `D-pack-j`, `D-pack-j-1` to `-8` | `docs/PLAN.md` |
| `D-pack-2-1` to `-9` | `docs/PLAN.md` |
| `D-pack-3-1` to `-17` | `agent-pack-docs.md` |
| `D-pack-4-1` to `-6` | `agent-pack-pages.md` |
| `D-pack-5-1` to `-26` | `agent-pack-job.md` |
| `D-pack-6-1` to `-10` | `agent-pack-search.md` |
| `D-pack-6a`, `D-pack-6b-1` to `-12` | `agent-pack-store-search.md` |
| `D-pack-7-1` to `-16` | `agent-pack-lists.md` |
| `D-pack-8-1` to `-19` | `agent-pack-purge.md` |
| `D-pack-9a-1` to `-18` | `agent-pack-copies.md` |
| `D-pack-9b-1` to `-7` | `agent-pack-bucket.md` of `crates/s3` |
| `D-pack-fix78-1` to `-4`, `-5` to `-8` | `agent-pack-lists.md`, `agent-pack-purge.md` |
| `D-pack-int3-1` to `-3` | used in five pages, defined only in `review/pack-int3.md` of `claude/pack-int3` |
| `D-pack-int4-1`, `-2` | used in two pages, defined only in `review/pack-int4.md` of `claude/pack-int4` |
| `D-pack-int4-3` | only in code; defined in the same report |
| `D-pack-int5-1`, `-2` | `agent-pack-purge.md`, `agent-pack-bucket.md` |

**D-pack-int3-\* and D-pack-int4-\* need a line in a docs page** when they get real numbers: their reports are not on this branch.
