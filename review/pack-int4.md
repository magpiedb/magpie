INTEGRATED 4d50e130

# The fourth integration of the packs: main, gate 9a and gate 9b

The branch `claude/pack-int4`, made from `claude/pack-int3`. All pack code is behind the cargo feature
`test-next-format`, as before. No time was measured: every number here is a count.

| mode, `magpiedb` | passed | failed | ignored |
|---|---|---|---|
| plain | 1,162 | 4 | 64 |
| `--features pieces-off-default` | 1,164 | 2 | 64 |
| `--features test-next-format` | 1,328 | 2 | 64 |
| both features | 1,327 | 3 | 64 |

- **2 failures of each mode** are the known ones of `tests/upgrade.rs` for the user root.
- **The other 3** are tests that lose a race with a busy machine: see "Test counts". Each passes alone.
- **Two faults of the join** were found and repaired, both in the upgrade in place (D-pack-int4-2 and 3).
- **The promise of gate 8 holds with the new wait of main**, and a test now meets that wait.
- **Not joined:** `claude/pack-fixes-78`, which ended while this work ended, and 6 new commits of main. Each has one
  conflict with this branch (see the end).

## What is joined

| branch | head | what it holds |
|---|---|---|
| `claude/pack-int3` (the start) | `fe069abc` | gates 4 to 8 |
| `origin/main` | `aab708ae`, later `f6c2bd99` | the purge that leaves no old file, the lease, the table of letters; a repair of one test |
| `claude/pack-gate9a` | `e71d4641` | the files of a commit, the backup, `disk_bytes`, the upgrade in place |
| `claude/pack-gate9b` | `15515fa9` | packs of a store in a bucket |

## The conflicts

| file | both sides | how it is resolved |
|---|---|---|
| `docs/PLAN.md` (main) | a new section at one place | both stay |
| `crates/core/AGENTS.md` (9a) | 9a added its page to the old list | the line of int3 stays. The table of `agent-pack.md` names the pages of 9a and 9b |

Git joined everything else by itself, `store/delete.rs` and `s3/src/writer.rs` too. Both were read.

## Stage 1: the purge of main and the purge of the packs

**The order in `purge_deleted`:** the turn of the pack work, the merges, the wait for a merge that lost
(`purge_end` gives None), then the packs, in one commit.

- **Why it holds.** After the wait no segment file has a text that was deleted before the call. Only then the packs
  are made again, from a snapshot with every delete. The turn is held to the end, so no job writes a file next to it.
- **The test at first said nothing.** With live spans next to the pack, 0 of 200 purges had to wait.
- **Now it meets the wait.** A store whose spans are all in the pack waits in about one purge of ten. The new count is
  `testing::PURGE_WAITED`, and the test fails when no purge waited.
- **One run:** 160 purges, 7 waited. No unnamed file, no removed file held open, no purged word in any file.

## Stage 2: what the join broke, and the repair

### D-pack-int4-1: one list of the files of a commit

9b had `CommitPoint::pack_files`, 9a has `CommitPoint::files` with the packs in it. The uploader takes `files` now, as
the backup does. `pack_files` is gone.

### D-pack-int4-2: an upgrade held the account and the lane of the searches

An upgrade that must read rows of a pack took the reader of the searches for each row. With no room in the account
it took the lane and opened the whole pack again, once for each row.

- **The repair:** `packs::Set::apart`. The source of an upgrade has readers of its own, at most 4.
- **The price:** their memory is outside of the account, as that of a pack that is made again.
- **A backup** never reads a pack through the account. The test holds both: 0 bytes, 0 times the lane.

### D-pack-int4-3: an upgrade was refused when no live span was left

A store that ever had a pack, with every span deleted, could not be upgraded. `verify` expected the id of the next
pack to be 0, and the new store names the real one.

- **Found by** the model test, which now rebuilds stores with packs in place. It is finding 1 (MUST FIX) of the review of
  gate 9a, which came to its end later.
- **The repair:** one line, the same as the reviewer proposes. The test has four forms: purged or not, a score or none.

### The tests that knew an older state

- **No test expected a refusal of `Store::backup` with packs.** The model test passed over three things for it: the rebuild
  of a closed store, the rebuild of a crash copy, and the copy of a commit point. All three run with packs now.
- **`a_question_reads_a_pack_with_the_same_requests..`** and its twin on MinIO compared the number of requests. Since gate
  7 the packs are asked on threads next to the live part. Two threads can ask for one block of a column at once.
- **They compare the blocks now,** and for packs the exact requests. On MinIO a count made 19 or 20 requests.
- **Each run forgets what the process keeps of a segment** (gate 7). Without it the first run made two requests more.

### A hang in a test of main

`a_renewal_that_fails_does_not_end_the_upload` never ended in one run on the busy machine: 25 minutes, then I stopped it.

- **The cause is the test double**, `Faulty` in `crates/s3/src/lib.rs`. A refused manifest waits until a slow file has
  begun. The uploader sends no file while it waits for that manifest.
- **The product is not hurt:** its HTTP client gives up after 2 s. The double does the same now.
- **main has the same double.** Its CI can hang there. This repair is worth taking to main alone.

## Stage 3: the new tests of the joint

`crates/core/tests/pack_int4.rs`, 5 tests:

| test | what it holds | one run |
|---|---|---|
| `a_purge_with_packs_leaves_no_old_file..` | stage 1 | above |
| `everything_at_once_against_a_control..` | (a) | below |
| `an_upgrade_and_a_backup_take_nothing_of_the_account` | D-pack-int4-2 | 3 packs, every row read, 0 bytes |
| `an_upgrade_of_a_store_with_no_live_span..` | D-pack-int4-3 | 4 forms |
| `a_store_with_200_packs_and_a_large_one..` | (c): a backup, its upgrade by links, the undo, a purge | 201 packs, one of 13,215,675 bytes |

**(a), one run:** 79 publishes, 31 packs changed by rounds, 78 purges that changed 8 packs.

- **Reads:** 246 rounds of questions next to the control, and 1,074 of runs that nobody changes, with no lock.
- **Copies:** 32 backups, each one state of the control that is not older than the call. 11 were upgraded and undone.
- **A second store** was upgraded and undone 44 times, half of them with every row read.
- **The account** had room for about one pack: the lane was taken 83,980 times. At the end nobody held a byte.
- **Each purge** was followed by a look into every file, with packs being published meanwhile.

The body for a bucket is `crates/s3/tests/support/pack_int4.rs`. It runs twice: in memory (`crates/s3`) and on a real
MinIO (`magpie-server`, `tests/s3.rs`, two new `pack_` tests).

| test | what it holds | one run |
|---|---|---|
| `traffic..a_reader..and_a_purge` | (b), with both kinds of ack | 15 publishes, 48 backups, 92 answers of a warm reader, 33 catch-ups of a folder with a cold reader each |
| `..200_packs_and_a_large_one` | (c), then a purge, a catch-up, an upgrade in place of the writer that goes on with its bucket | 201 packs, one of 13,087,895 bytes, 201 requests for a cold count |

- **(b):** every answer is one state of the control. The purged word was in no object 5 s after the purge, with a wait
  of 4 s. Then the reader, a cold reader, the folder and a restore answer as the control.
- **After an upgrade in place no pack is sent again:** a carried pack keeps its name.

### SHOULD 1 of the review of gate 9b: done

`PACK_TESTS=require` makes `no_packs` fail the test. Only the CI step with the feature sets it. **Tried in a normal
build:** the 9 pack tests fail with it. The CI itself did not run on this branch.

## The planted bugs

`python3 review/pack-int4-plant.py <scratch folder>`, one bug at a time in a worktree. Raw:
`review/pack-int4-planted.json`. **13 of 13 caught.**

| # | the bug | caught by |
|---|---|---|
| 1 | the end of a purge does not wait for a merge that lost | the purge test, and `purge_leaves` of main |
| 2 | a purge that had to wait forgets the packs | the purge test |
| 3 | a purge gives the turn of the pack work back at its start | (a) |
| 4 | the old file of a pack stays after a purge | the purge test, (a), (c) |
| 5 | an upgrade reads its packs through the account | the account test, (a) |
| 6 | an upgrade opens a pack for each row | the account test |
| 7 | an upgrade gets the reader of another pack | (a) |
| 8 | a backup passes over a pack that was made again | `pack_copies` of gate 9a |
| 9 | the id of the next pack is expected to be 0 | the test of D-pack-int4-3 |
| 10 | the uploader leaves the packs out of a manifest | 8 tests, with (b) and (c) |
| 11 | a catch-up deletes the packs of the old state before the switch | `a_folder_with_packs_follows_the_bucket` |
| 12 | the cache of a reader does not tell two generations apart | (b) alone. No test of gate 9b saw it |
| 13 | the commit hook does not open a pack of generation 1 | 5 tests, with (b) and (c) |

**Bug 2 was not caught at first**, because no purge of the test waited. That is why the test of stage 1 was changed.

## Test counts

One cloud machine, 4 CPUs, as root, Linux. Several runs and builds went next to each other (load over 40).

**How the modes ran:** the test programs of `cargo test --release --no-fail-fast -p magpiedb [--features ..]`, each with
`--test-threads=4`, 3 or 4 programs at a time and not one after the other. Then the doc tests.

### The end

The table at the top. The code of the product is the same in all four. They ran on `ccbcda86` (plain and both features),
`144f21c3` (`test-next-format`) and `5e8a8920` (`pieces-off-default`). Between these and `4d50e130` only tests changed.

| the 3 more failures | in | why |
|---|---|---|
| `word::tests::thousands_of_words` | plain | compares two times (known). Passes alone |
| `a_short_time_limit_gives_a_sample` (`tests/why.rs`, main) | plain | asks for a third of a time that it measured. Passes alone |
| `a_reader_over_a_purge_has_the_packs_of_its_commit` (gate 8) | both features | the reader moves on by itself. Repaired after the run: the test begins again. 18 of 18 then |

The two test files that changed after their mode (`pack_purge.rs`, `pack_int4.rs`) ran again: 8 of 8 and 5 of 5, in both
modes with the feature.

| the crates around | passed | failed |
|---|---|---|
| `magpie-s3`, normal | 100 (9 of them say NOT RUN) | 0 |
| `magpie-s3`, the feature, `PACK_TESTS=require` | 100 | 0 |
| `magpie-server`, normal, without `tests/s3.rs` | 540 | 0 |
| `magpie-server`, the feature, without `tests/s3.rs` | 538 | 2 |
| `tests/s3.rs` on MinIO, normal | 98 (16 not run: they need the feature) | 0 |
| `tests/s3.rs` on MinIO, the feature, `-- upgrade pack_`, as the CI | 16 | 0 |

- **The 2 failures:** `every_route_answers_as_the_document_says` is known (`openapi.json`, the other job). The other one,
  `the_files_of_an_upgrade_belong_to_the_owner_of_the_store`, starts the server as another user, who may not enter the
  scratch folder of that build. In the folder of the
  repository that file passed: 20 of 20.
- **One test is left out of the server runs:** `the_flags_of_the_login_are_checked` does not end as root (known).
- **MinIO** was built with `go install github.com/minio/minio@latest`. The server of release 0.4.0 has the SHA-256 of `ci.yml`.
- `cargo check --workspace --all-targets`: passes. With `--features magpiedb/test-next-format` it passes without the two bindings, as before.
- `.github/s3-results.py` on the two result files: OK, all 114 S3 tests passed.
- `docs/agents/check-split.py` and `check-walls.py`: pass.

### Stage 1, on `ddbd7844`

| mode | passed | failed | ignored |
|---|---|---|---|
| plain | 1,164 | 2 | 64 |
| `--features pieces-off-default` | 1,164 | 2 | 64 |
| `--features test-next-format` | 1,304 | 4 | 64 |
| both features | 1,301, without the 3 doc tests | 4 | 64 |

- **The 2 more failures** of the last two rows are `thousands_of_words` and `a_reader_over_a_purge..`, as above.
- **The last row** was stopped by a time limit of 2 hours. The programs that had not ended ran again after it.

## With the feature off, the bytes of `origin/main`

`results/pack-gate3/bytes.sh <scratch folder> origin/main`, on `ccbcda86`: **the same** as `f6c2bd99`
(`results/pack-int4/bytes.txt`).

- 27 of 27 segment files of the span index, both payloads and the names of all 58 files, with pieces on and off.
- **The limit**, as before: one input, one machine; the files of `traces/` are compared by kind and count only.

## Which files of which gate changed

| file | of | change |
|---|---|---|
| `src/packs.rs` | gates 3, 7, 9b | `Set::apart`, `RowReader`; `pack_files` is gone |
| `src/store/upgrade.rs` | gate 9a | the source reads apart; the id of the next pack; one more count |
| `src/store/delete.rs`, `src/store.rs` | main | the count `PURGE_WAITED`, nothing else |
| `crates/s3/src/writer.rs` | gate 9b | `names` takes the one list |
| `crates/s3/src/lib.rs` | main | the test double |
| `tests/model.rs`, `tests/pack_purge.rs`, `pack_purge_support/scan.rs` | gates 5, 8 | above; a look without the indexes, for a store at work |

Of the files of the other job only `store/delete.rs` changed (the count). `openapi.json` was not touched.

## What is NOT done

- **`claude/pack-fixes-78` is not joined.** A trial merge at `2ac1bff7` has one conflict, `src/packs.rs`: both sides add a
  field to `Set`. Both stay. `Set::apart` must then give its set a table of kept segments of its own.
- **main of today is not merged.** 6 commits came during this work (`0f580131`): the cache of a reader lets go of purged
  files, and a save that half worked. A trial merge has one conflict, `crates/s3/src/reader.rs`. Its result was not built.
- **The review of gate 9a says FIX FIRST.** Its finding 1 is repaired here. Open: finding 2 (three copies of one span id, an
  upgrade is refused), 3 (a test of `pack_copies.rs` that fails by chance) and 4 (planted bugs that no test catches).
- **Of the review of gate 9b only SHOULD 1 is done.** SHOULD 2, the disk cache of a reader, is repaired on main for other
  files. Whether it holds for packs was not looked at.
- **The planted bugs of gates 6b to 9b** were not run again on the joined code.
- **`PACK_TESTS` in the CI:** set, but the CI did not run.
- **Not run:** Node, Python, `bench/magpie/run.sh`, the crash test, any Mac, Amazon S3, any timed run, any real data set.
  The two bindings do not compile with the test format, as since gate 5.
- **Packs of the product size** (64 MiB) in a store or a bucket. The largest here is 13 MB.
- **Linear, `docs/PLAN.md`, `docs/FINDINGS.md`** have no new decision of this join: D-pack-int4-1 to 3 stand here.
- **No review by somebody else yet.**

## What the next builders must know

- **A new kind of file of a commit** goes into `CommitPoint::files`. The backup and the uploader both copy that list.
- **A copy that reads rows of packs** opens its set with `Set::apart`, never `Set::open`.
- **A test about the wait of a purge** must look at `testing::PURGE_WAITED`. Many shapes of a store never wait.
- **A count of requests of a reader** can be a few more in a run. Compare blocks.
