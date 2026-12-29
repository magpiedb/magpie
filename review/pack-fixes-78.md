FIXES DONE dfb60e67

# The repairs of the reviews of gates 7 and 8 of the tight pack (ANU-157)

The branch `claude/pack-fixes-78`, made from `claude/pack-int3` (`fe069abc`). All pack code is behind the cargo
feature `test-next-format`, as before. One cloud machine, 4 CPUs, Linux, as root. Made-up text only. No time was
measured: every number here is a count.

| point | what | state |
|---|---|---|
| A | review 7, findings 1 and 3: the kept packs of a segment are of the store | repaired |
| B | review 7, finding 2: an answer that outlives the lane holds no byte of the floor | repaired, `D-pack-fix78-1` |
| C | review 7, findings 4 to 7: one work limit for a call, the thread stops, the read-only limit, tests | repaired |
| D | review 8, findings 2 to 5: the sweep of a purge, a round after a pack that fails, two tests | repaired |
| E | `openapi.json` and the five pack fields of `PurgeReport` | repaired |

- **Not merged:** `origin/main`, `claude/pack-gate9a`, `claude/pack-gate9b`. No file of `backup.rs`,
  `store/upgrade.rs`, `export.rs` or `crates/s3` is changed.
- **Not touched:** the LATER findings of both reviews, and finding 1 of the review of gate 8.

## Before: the reviewers' tests on the start commit

`tests/pack_review_gate7.rs` and `tests/pack_gate8_review.rs`, copied unchanged from the review branches, ran on
`fe069abc`. Raw lines: `results/pack-fixes-78/before-gate7.txt`, `before-gate8.txt`.

| test | on `fe069abc` | now |
|---|---|---|
| `finding_a_store_and_its_copy_in_one_process` | a count of 0 for 3, no row, 0 runs deleted | 3, three rows, 1 run deleted |
| `finding_a_store_put_back_from_a_copy` | failed: the count does not find run a | passes |
| `finding_the_kept_segments_fill_the_account` | 305,920 bytes held after the close | 0 |
| `finding_answers_of_the_lane_pass_the_limit` | 18,657,644 bytes held of 7,340,032; 68,772 forced | 1,928,828 at most; 0 forced |
| `finding_the_work_limit_is_of_one_condition_not_of_one_call` | 21,820 plain bytes read with a limit of 4,364 | 4,364 read, then refused |
| `finding_the_pack_thread_outlives_a_refused_call` | 707 frames opened after the return; reservations 3, then 713 | no frame; reservations 5, then 5 |
| `finding_a_read_only_open_ignores_the_work_limit` | the read-only store answered 1 | refused |
| `a_damaged_pack_does_not_keep_the_text_of_another_pack` | 36 and 27 places of the deleted text | 0 and 0 |
| `a_purge_that_is_done_again_after_a_file_that_could_not_be_removed` | the second purge said done, 24 places | the second purge is an error |

- **Gate 7:** 7 of its 8 `finding_*` tests failed, and all 12 tests of the file pass now.
- **Gate 8:** 2 of 5 failed (without the random schedules). All pass now, with one line changed (see D).
- **The server:** `every_route_answers_as_the_document_says` failed with the feature (5 unexpected properties).

## A. The kept packs of a segment are of the store (review 7, findings 1 and 3)

**Before.** `SEGMENTS` in `packs/ask.rs` was a table of the process with the key (segment id, delete number). A
copy of a store folder has the same segment ids and counts its own deletes, so one key named two sets of rows.

**What changed.** `packs/ask.rs` (`Kept`), `packs.rs` (`Set::kept`), `store.rs` (one test door).

- The table is a part of the packs of ONE store. `Set::open` carries it from set to set, as it does the counts.
- It goes when the last set of the store goes: its bytes are back in the account at the close.
- One entry for a segment. A later delete number takes the place of the one before.
- Segments that a merge took away leave the table once it has more than twice the segments of a snapshot.

**Finding 3: yes, it is answered.** The reviewer's test passes (0 bytes after the close, 305,920 before). My test
makes 200 commits that each replace a packed span: at most 14 segments were kept while the commit had 9.

| test | what it holds |
|---|---|
| `finding_a_store_and_its_copy_in_one_process`, `finding_a_store_put_back_from_a_copy` (the reviewer's) | finding 1 |
| `finding_the_kept_segments_fill_the_account` (the reviewer's) | finding 3 |
| `the_kept_segments_of_a_store_are_one_for_each_segment` (`tests/pack_fixes78.rs`) | the bound of the table, 0 bytes after the close |
| `a_pack_that_lost_its_last_row_is_not_asked_after_the_delete` | the delete number (the reviewer's planted bug 1) |

## B. An answer that outlives the lane (review 7, finding 2, `D-pack-fix78-1`)

**Before.** `Found`, the answer of a call, lives as long as its query. An export keeps its query while a client
reads. A call that took the lane paid its answer from the floor and kept it after the lane was free.

**The decision.** Before the lane is free, such an answer is turned into the documents of each segment (the
sets that every query of the index has) and its bytes go back. No call is refused. About 40 lines.

**What changed.** `packs/ask.rs` (`Found::docs_of`, `Found::into_docs`, the end of `ask`), `packs/account.rs`
(`State::floor_held`). The lane now stands before the answer, so a failed call gives the bytes back first.

**After.** `open_exports_hold_no_byte_of_the_floor`: 1,500 exports open, a limit of 7,340,032 bytes.

| | before | after |
|---|---|---|
| forced reservations | 68,772 | 0 |
| the most held | 18,657,644 | 1,938,768 |
| bytes of the floor held between two calls | not counted | 0, after each of the 1,500 |
| answers turned into document sets | none | 1,412 |

- An export whose answer was turned has the 20,400 lines of one whose answer was not.
- **What it costs:** one bit for each document of a segment with packed documents, outside the account.
- **A limit that stays:** answers paid from the wide part stay there. When they fill it (here after 88 exports),
  every later call works alone in the lane until an export closes.

## C. Review 7, findings 4 to 7

### 4. The work limit is of one call

**Before.** Each condition of a trace filter is a `PackRows` with the whole limit: 21,820 bytes read with 4,364.

**What changed.** `packs/ask.rs`: `Turn`, `Told`, `At::turn`, and the sums in `all` and `groups`.

- A condition takes its place when it begins, on the thread of the call.
- Before it takes anything it waits for the first round of the conditions before it, and has what they left.
- The words name the bytes of the conditions up to the first one that is over.

**After.** `the_conditions_of_one_call_share_the_work_limit`: 4 limits, each with 4 settings of threads and order.
A call never read more than its limit. Room for 3 of 3: all answers. Room for less: one refusal text for each
limit ("must read 13356 bytes .. over the limit of 13355 bytes").

**What it costs.** The first rounds of the conditions of one call run one after the other. Not timed.

### 5. The thread that asks stops with its call

**Before.** The live part refused a call, and the thread went on: 707 frames, 67 MB, after the return.

**What changed.** `packs/ask.rs`: `Hold`, `Call::stop`, `Call::go_on`. The last holder of the query sets a flag and
WAITS for the thread. The thread looks before each pack and each frame.

**After.** `a_refused_call_stops_the_search_of_the_packs`: 0 frames opened of the 400 that the whole search
opens, one search counted as stopped, and no count and no byte of the account changes after the return.

**A side effect.** The moment after a call in which its thread still held bytes (`review/pack-int3.md`, "What is NOT
done") is gone: the call waits for it.

### 6. A read-only open takes `pack_scan_bytes`

`store.rs`: `Store::open` with `read_only` passes the option on. `open_on` takes no options and keeps the start
value (D-pack-7-16, corrected in the page). Test: the reviewer's `finding_a_read_only_open_ignores_the_work_limit`.

### 7. The nine planted bugs of the reviewer that no test caught

| # | the reviewer's bug | the test now |
|---|---|---|
| 1 | the key of the kept packs has no delete number | `a_pack_that_lost_its_last_row_is_not_asked_after_the_delete` |
| 3 | of several errors the one of the last pack | `the_error_of_a_call_is_the_one_of_the_first_damaged_pack` |
| 6 | a panic of the thread that asks gives no answer | `a_panic_of_the_search_of_the_packs_is_an_error_of_the_call`, with a new test door |
| 7 | the work limit stays lifted after a replay | a new part of `a_delete_by_a_filter_over_the_work_limit_live_and_at_a_replay` (`pack_lists.rs`) |
| 8 | the times of a pack are of its last run in a segment | `the_runs_of_a_pack_in_one_segment_are_one_place` (unit test, `ask.rs`) |
| 9 | the rows of a pack are of its last segment | `a_pack_in_two_segments_has_a_range_in_each` (unit test, `ask.rs`) |
| 10 | a page of more than 8,192 rows keeps the best 8,192 | `a_page_of_more_than_8192_rows_has_every_row` |
| 12 | the working sets of a question are not reserved | `the_working_sets_of_a_question_are_reserved` |
| 13 | a read-only store has no work limit | the reviewer's test of finding 6 |

- **Bugs 8 and 9 have unit tests, not a store.** One job writes one segment in the order of the rows, and a merge
  only joins: no door of today makes a pack in two runs or two segments. The two folds are functions of their own
  now (`Fold`, `Place::add`), and the tests give them such documents.
- **Bug 10:** 10,500 rows whose text must be read from frames, pages of 9,000, 8,193 and 8,192, both orders.

## D. Review 8, findings 2 to 5

### 2. A purge sweeps `packs/`

**Before.** The first purge failed (the old file could not be removed). The second found no dead row and said
done, with the deleted text in 24 places.

**What changed.** `store/pack_again.rs` (`purge_packs`), `store/delete.rs` (one argument), `store/publish.rs`
(`clean_packs` takes a name that went meanwhile as gone). With the turn held, a purge removes at its end every
name in `packs/` that the commit does not name. A name that stays is its error.

**After.** The reviewer's test: the second purge is an error too. `a_purge_removes_every_name_that_no_commit_names`:
a stray pack file and a stray folder go, with a purge that makes a pack again and with one that has none to make.

### 3. One damaged pack does not stop the others

**Before.** A round returned at the first pack that failed: 36 and 27 places of the deleted text of the WHOLE pack.

**What changed.** `store/pack_again.rs` (`round`, `tick`), one test door in `store.rs`.

- A round makes and commits the other packs, then fails: with the error of the one pack, or with the ids of all.
- The thread waits after a round that failed: a minute, then twice as long each time, to 64 minutes.

**After.** 0 and 0 places. `a_round_with_two_damaged_packs_makes_the_third_again`: the error names packs 0 and 1.
`the_thread_waits_after_a_round_that_failed`: 191 jobs of the thread between the first two rounds that failed.

**One line of the reviewer's test is changed.** It said that a failed round changes nothing. That was the code
it reviewed. It now says: the damaged pack stays, the whole one has generation 1, the folder has the named files.

### 4. The thread has its test, and its own count

- The reviewer's `the_thread_makes_a_pack_again_with_no_purge` is taken, with one more check of the status.
- `PackStatus::packs_again_rule` counts the packs of a round of the rule. `packs_again` is all, as before.
- The page of gate 8 said "209 packs made again by the thread". Corrected there, with a run of this branch:
  214 made again, 127 of them by a round of the rule.

### 5. The cutoff of a drop

The reviewer's `a_drop_keeps_a_pack_whose_only_live_row_starts_at_the_cutoff` is taken. No code changed.

## E. `openapi.json`

**Before.** With the feature, `POST /v1/purge` answered five properties that the document did not allow.

**What changed.** `crates/server/openapi.json`: `packsMadeAgain`, `packsRemoved`, `packRowsEmptied`,
`packBytesBefore`, `packBytesAfter`, as optional properties of `PurgeReport`. A normal build does not send them.

**After.** `cargo test --release -p magpie-server --features magpiedb/test-next-format --test openapi`: 7 of 7.

## The planted bugs

`python3 review/pack-fixes-78-plant.py <scratch folder>`: one bug at a time in a worktree with a target folder of
its own. It runs `pack_fixes78`, the `finding_*` tests of `pack_review_gate7`, `pack_gate8_review` without the
random schedules, one test of `pack_lists`, and the unit tests of `packs`. Raw: `review/pack-fixes-78-planted.json`.

**24 of 24 caught.** Bugs 1 to 15 break one of my repairs each. Bugs 16 to 24 are the reviewers' own.

| # | the bug | file | tests that fail |
|---|---|---|---|
| 1 | the kept packs of a segment are taken for any delete number | `ask` | `a_pack_that_lost_its_last_row_is_not_asked_after_the_delete` |
| 2 | one table of kept segments for all stores of the process | `packs` | `finding_a_store_and_its_copy_in_one_process`, `finding_a_store_put_back_from_a_copy`, `open_exports_hold_no_byte_of_the_floor`, `the_kept_segments_of_a_store_are_one_for_each_segment` |
| 3 | a segment that a merge took away stays in the table | `ask` | `the_kept_segments_of_a_store_are_one_for_each_segment` |
| 4 | the answer of a call in the lane keeps its bytes of the floor | `ask` | `finding_answers_of_the_lane_pass_the_limit`, `open_exports_hold_no_byte_of_the_floor` |
| 5 | an answer that was turned into document sets has no document | `ask` | `finding_answers_of_the_lane_pass_the_limit`, `finding_large_pages_at_the_start_values`, `open_exports_hold_no_byte_of_the_floor` |
| 6 | a condition does not say what it needs after its first round | `ask` | `finding_the_work_limit_is_of_one_condition_not_of_one_call`, `the_conditions_of_one_call_share_the_work_limit` |
| 7 | the need of the earlier conditions is not added | `ask` | `finding_the_work_limit_is_of_one_condition_not_of_one_call`, `the_conditions_of_one_call_share_the_work_limit` |
| 8 | nobody tells the thread that asks to stop | `ask` | `a_refused_call_stops_the_search_of_the_packs` |
| 9 | the last holder does not wait for the thread that asks | `ask` | `a_refused_call_stops_the_search_of_the_packs`, `finding_the_pack_thread_outlives_a_refused_call` |
| 10 | a read-only open has the start value of the work limit | `store` | `finding_a_read_only_open_ignores_the_work_limit` |
| 11 | a purge does not sweep the folder of the packs | `pack_again` | `a_purge_removes_every_name_that_no_commit_names`, `a_purge_that_is_done_again_after_a_file_that_could_not_be_removed` |
| 12 | a round stops at the first pack that fails | `pack_again` | `a_damaged_pack_does_not_keep_the_text_of_another_pack`, `a_round_with_two_damaged_packs_makes_the_third_again`, `the_thread_waits_after_a_round_that_failed` |
| 13 | a round that committed the other packs forgets the pack that failed | `pack_again` | `a_damaged_pack_does_not_keep_the_text_of_another_pack`, `a_round_with_two_damaged_packs_makes_the_third_again` |
| 14 | the thread does not wait after a round that failed | `pack_again` | `the_thread_waits_after_a_round_that_failed` |
| 15 | the packs of a purge count as packs of a round of the rule | `pack_again` | `a_purge_removes_every_name_that_no_commit_names` |
| 16 | review 7, bug 3: of several errors the one of the last pack is given | `ask` | `the_error_of_a_call_is_the_one_of_the_first_damaged_pack` |
| 17 | review 7, bug 6: a panic of the thread that asks gives no answer | `ask` | `a_panic_of_the_search_of_the_packs_is_an_error_of_the_call` |
| 18 | review 7, bug 7: the work limit stays lifted after a replay | `delete` | `a_delete_by_a_filter_over_the_work_limit_live_and_at_a_replay` |
| 19 | review 7, bug 8: the times of a pack are those of its last run in a segment | `ask` | `the_runs_of_a_pack_in_one_segment_are_one_place` |
| 20 | review 7, bug 9: the rows of a pack are those of its last segment | `ask` | `a_pack_in_two_segments_has_a_range_in_each` |
| 21 | review 7, bug 10: a page of more than 8,192 rows keeps the best 8,192 | `ask` | `a_page_of_more_than_8192_rows_has_every_row` |
| 22 | review 7, bug 12: the working sets of a question are not reserved | `ask` | `the_working_sets_of_a_question_are_reserved` |
| 23 | review 8, R9: the thread never makes a pack again | `pack_again` | `the_thread_makes_a_pack_again_with_no_purge`, `the_thread_waits_after_a_round_that_failed` |
| 24 | review 8, R12: a drop lets a pack go whose live row starts at the cutoff | `pack_again` | `a_drop_keeps_a_pack_whose_only_live_row_starts_at_the_cutoff` |

- **The first run caught 22 of 24** (`results/pack-fixes-78/planted-first-run.json`, on `d8db2b17`). Bugs 18 and 21
  passed tests that I had written for them. Both tests were made sharper, and the two bugs ran again on `dfb60e67`.
- **Bug 18, the lesson:** a delete is checked at the call with the limit of the store, before the writer sees it.
  A delete after the replay could not show a limit that stayed lifted. Two deletes in ONE replay show it.
- **Bug 21, the lesson:** with three packs in one group no list ever kept 8,192 rows. Six packs of 2,100 rows do.
- **Bugs caught by one test only** are in the table: each such test is the only guard of its rule.
- **Not planted again:** the reviewer's R5 (a failed round leaves the new files of its earlier packs). A round
  now commits those files, and the sweep of a purge takes what is left.

## Test counts

`cargo test --release --no-fail-fast -p magpiedb [--features ..] -- --test-threads=4`. The two rows of the test
format have `--target-dir target/test-feature-test-next-format`. Raw counts: `results/pack-fixes-78/modes.txt`.

| mode | passed | failed | ignored | on |
|---|---|---|---|---|
| normal | 1,160 | 2 | 63 | `d8db2b17` |
| `--features pieces-off-default` | 1,160 | 2 | 63 | `dfb60e67` |
| `--features test-next-format` | 1,333 | 2 | 63 | `d8db2b17` |
| `--features test-next-format,pieces-off-default` | 1,333 | 2 | 63 | `dfb60e67` |
| `magpie-server` | 540 | 0 | 3 | `dfb60e67` |
| `magpie-server --features magpiedb/test-next-format` | 540 | 0 | 3 | `dfb60e67` |

- **The 2 failures** are the known ones of `tests/upgrade.rs` for the user root, the same in each mode.
- **Against `claude/pack-int3`** (1,160 and 1,301): 32 tests more in the test format. 12 of the review of gate 7, 9
  in `pack_gate8_review.rs`, 9 in `pack_fixes78.rs`, 2 unit tests.
- **`d8db2b17` and `dfb60e67` have the same engine code.** The commit between them changes two test files. Those
  two (`pack_lists`, `pack_fixes78`) ran again with `test-next-format` on `dfb60e67`: 17 passed, 0 failed.
- **The server:** `--skip the_flags_of_the_login_are_checked` (it waits for ever as root, known). 106 lines say
  SKIPPED: the S3 tests, no MinIO here. That is not a pass.
- **Next to each other:** the planted bugs ran next to the first mode, and two modes ran at one time.
- `cargo check --workspace --all-targets`: passes. With `--features magpiedb/test-next-format` it passes without
  the two bindings, as before.
- `docs/agents/check-split.py` and `check-walls.py`: pass.

## With the feature off, the bytes of the base

`results/pack-gate3/bytes.sh <scratch folder> e40d0230`, on `dfb60e67`: **the same**
(`results/pack-fixes-78/bytes.txt`).

- 27 of 27 segment files of the span index, both payloads and the names of all 58 files, with pieces on and off.
- 2,137,398 bytes of answers are the same.
- **The limit**, as before: one input, one machine; the files of `traces/` are compared by kind and count only.
- **What a normal build has of this work:** the table of kept segments as an empty part of the one empty set, and
  one more argument of the read-only open. No store of a normal build has a pack.

## Which files changed

| file | of | change |
|---|---|---|
| `src/packs/ask.rs` | gates 6b, 7 | `Kept`, `Fold`, `Place::add`, `Found::docs_of` and `into_docs`, `Turn`, `Hold`, a test switch, two unit tests |
| `src/packs/account.rs` | gate 7 | `State::floor_held` |
| `src/packs.rs` | gate 3 | `Set::kept` |
| `src/store/pack_again.rs` | gate 8 | `round` goes on after a failure, the wait of `tick`, the sweep in `purge_packs` |
| `src/store/delete.rs` | gate 8 | one argument of `purge_packs` |
| `src/store/publish.rs` | gate 5 | `PackStatus::packs_again_rule`; `clean_packs` and a name that went meanwhile |
| `src/store.rs` | all | the limit of a read-only open, four test doors |
| `crates/server/openapi.json` | the server | five optional properties |
| `tests/pack_review_gate7.rs`, `tests/pack_gate8_review.rs` | the reviews | taken as they were; one line changed and three tests added in the second |
| `tests/pack_fixes78.rs`, `tests/pack_lists.rs`, `tests/pack_purge_race.rs` | this work | new; a new part of one test; one printed count |
| `docs/agent-pack-lists.md`, `docs/agent-pack-purge.md` | gates 7, 8 | the decisions D-pack-fix78-1 to 8, the facts that changed |

## What is NOT done

- **The LATER findings** of both reviews (review 7: 8 and 9; review 8: 6 to 8), and finding 1 of the review of
  gate 8. That one is repaired on `main`, which is not merged here.
- **The random schedules of the review of gate 8** can fail on this branch for that finding 1, as the review says.
  The 40 seeds of the start setting passed in both modes of the test format.
- **`main`, gate 9a and gate 9b are not merged.** The join will meet `packs.rs` (`Set` has one more field) and
  `ask.rs`. A new `Set { .. }` elsewhere needs `kept`.
- **No time is measured.** Two things cost time and have no number: the first rounds of the conditions of one
  call run one after the other, and a call that ends early waits for its thread.
- **The order of the conditions** is the order in which they begin on the thread of the call. With no thread to
  have, a condition begins where its answer is first asked, and that can be a thread of the search pool.
- **Open exports can still fill the wide part** with answers that were paid from it. Then every call works in the
  lane, one at a time. Nothing is over the limit, but calls wait.
- **The document sets of an answer made in the lane** are outside the account, and their bytes are not counted.
- **A return can wait for the lane.** The last holder waits for its thread, and that thread can wait for the lane
  of another call.
- **A pack in two segments or in several runs** is held by unit tests only: no door makes such a store.
- **The wait of the thread after a failed round** is in memory: a store that opens again starts with no wait.
- **The model test** got no new case. It ran in every mode.
- **Not run:** Node, Python, `bench/magpie/run.sh`, the crash test, any Mac, any timed run, any real data set.
- **Linear, `docs/PLAN.md`, `docs/FINDINGS.md`** are not written: Linear did not connect from here, and no number
  of the product changed. The decisions stand on the pages of gates 7 and 8.
- **No review by somebody else yet.**
