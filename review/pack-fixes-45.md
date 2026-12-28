FIXES DONE 7a1070e6

# The repairs after the reviews of pack gates 4 and 5

Branch `claude/pack-fixes-45`, from `claude/pack-int2` at `b9e128e4`. The reviews: `review/pack-gate5.md` on
`claude/review-pack-gate5`, `review/pack-gate4.md` on `claude/review-pack-gate4`.

**How the failures were seen.** Commit `b4d6cd29` has the tests and no repair: only switches and counts that the tests
need. On it 12 of the 20 tests of `pack_job_fixes`, `pack_job_memory` and `pack_job_check` failed: every test of a
finding but one. (Its message says 11: that is a wrong count.) Commit `31c4a136` has the repairs.

## Gate 5, the findings

| finding | the test that failed first | state |
|---|---|---|
| F1 a store with enough quiet text is never packed | `review_a_store_with_enough_quiet_text_is_never_packed` (the probe), `a_replaced_span_counts_with_its_new_text` | repaired in `31c4a136` |
| F2 a job that does not publish leaves its segment | `a_job_that_does_not_publish_leaves_no_file_in_the_index_folder`, `a_job_whose_check_fails_publishes_nothing` (now counts the files) | repaired in `31c4a136` |
| F3 `Packer::recent` grows for ever | `a_store_with_no_pack_after_keeps_no_times_of_writes`, `the_times_of_writes_go_when_they_are_old` | repaired in `31c4a136` |
| F4 the list of candidates holds every old document | `the_list_of_candidates_does_not_grow_with_the_store`, `a_pack_is_closed_when_its_facts_take_too_much_memory` | repaired in `31c4a136` |
| F5 the free disk is asked once | `a_job_stops_when_the_volume_gets_full_under_it` | repaired in `31c4a136` |
| F7 old spans with little text are never packed | `review_spans_with_little_text_are_read_and_never_packed` (the probe), `a_full_list_of_small_traces_is_packed`, `a_job_does_not_read_again_what_was_too_little` | repaired in `31c4a136` |
| F6, F8 | none: LATER | a limit line each in `agent-pack-job.md` |

Two tests were not red first. `a_short_list_of_candidates_packs_everything_in_the_same_order` holds the order of the
new choice, which the old code had too. `a_job_asks_for_room_while_it_reads` came with the repair: its planted bug
shows that it can fail.

### What changed

- **F1, F7.** A job with too little text keeps the new text of each trace that it read, with a print of its documents.
  The next job reads only the traces that are not known, and packs when all together is enough.
- **F7.** A pack under the least size is made when it cannot get larger: it is full of rows or of facts, or the list of
  candidates is full.
- **F2.** `Leftovers` removes the files of the segment too.
- **F3.** Only a store with `pack_after` keeps the times of writes, for one hour, also when no job asks.
- **F4.** At most 65,536 traces and 2,097,152 documents, the oldest traces. A pack is closed when its facts take 256 MiB.
- **F5.** A job asks for room after each 8 MiB of its temporary file, before the pack file and after it.

The decisions are D-pack-5-21 to D-pack-5-26 in `crates/core/docs/agent-pack-job.md`, with their limits.

**The memory of the list** (one run, `pack_job_memory`, the bytes of the thread of the job, a list of 50 traces):

| | the first job, 60,000 documents | the second job, 240,000 less what was packed |
|---|---|---|
| before | 1,858,801 | 5,557,680 |
| after | 43,905 | 46,773 |

## Gate 5, the planted bugs that no test caught

All tests are in `tests/pack_job_fixes.rs`. They pass on the code with no bug.

| bug | the test |
|---|---|
| B1 the folder `packs/` is not flushed | `b1_the_folder_of_the_packs_is_flushed_before_the_publish`: it counts the flushes, for no stop of a test can show one |
| B4 a trace after the close of the pack stays watched | `b4_a_touch_of_a_trace_after_the_close_of_the_pack_cancels_nothing` |
| B5 a span exactly at the cutoff | `b5_a_trace_with_a_span_exactly_at_the_cutoff_is_no_candidate` |
| B6 a trace over a limit is never a candidate again | `b6_a_trace_over_a_limit_is_a_candidate_again_after_a_change` |
| B7 the publish does not settle the groups | `b7_each_publish_settles_the_groups_of_a_load`: it counts the calls |
| B8 the watch does not ask for a later snapshot | `b8_a_snapshot_that_is_not_the_last_of_the_writer_is_refused` |
| B10 the thread ignores `pack_after` | `b10_the_thread_packs_only_what_is_older_than_pack_after` |

**Planted again:** `results/pack-fixes-45/plant.py`, the result `results/pack-fixes-45/planted.json`.

**25 of 25 are caught:** B1, B4 to B8, B10, R3 and R9 of the reviews, and 16 that break a repair. Three of the 16 were not caught
at first (the two bounds of the list, the first question for room). Their tests are sharper since `7a1070e6`. These three
rows ran on that commit, the others on `31c4a136`.

## Gate 4

| finding | what was done |
|---|---|
| 6 no preview over 1,000 characters | `pages_over_packed_and_live_spans_are_those_of_the_control` asks 1,001, 5,000 and every character |
| 7 the bound of 4 MiB | `the_reads_of_a_call_keep_4_mib_of_frames`: `map_spans`, `get_trace` and the diff, with the allocator |
| 10 placeholders in the report | There are none on this base: gate 4 put its counts in with `669c194a`, after the reviewed commit |
| 1, 2, 3, 8, 9, 11 | a limit line each in `agent-pack-pages.md`, with the measured counts of the review |
| 5 the timed run of a page | OPEN: no timed benchmark in this task. It needs a quiet machine |

Tests 6 and 7 pass on the code as it is: the review found no fault there, only a missing test. The planted bugs R9 and
R3 show that they can fail.

## From the join

- **Step 12.** The test says the new rule already, on this base: `step_12_a_text_condition_reads_a_packed_span`, commit
  `5ccb0366` of `claude/pack-int2`. It passes. Nothing to change here.
- **The bindings** build with and without the feature (`961584f1`). They take every field that they do not name from the
  defaults, where `pack_after` is off. A forwarding feature is not possible: `.github/release-check.sh` refuses it.
- **No public option makes a pack.** `packAfter` (Node) and `pack_after` (Python) are unknown fields: a line in the
  test of wrong calls of each package. The Node tests (337)
  and the Python tests (37) pass.

## Not in the list, seen on the way

- A trace over a limit is asked again only when the COUNT of its documents changes. A large span that is replaced by
  a small one does not change it, so the trace stays live. It is the class of F1. A limit line, no code.

## Tests

One cloud machine, 4 CPUs, as root. Counts, no times. `cargo check --workspace --all-targets` passes with and without
`--features test-next-format`.

`cargo test --release --no-fail-fast -p magpiedb [--features ..] -- --test-threads=4`, a target folder for each mode:

| mode | passed | failed | ignored |
|---|---|---|---|
| normal | 1,139 | 3 | 63 |
| `--features pieces-off-default` | 1,140 | 2 | 63 |
| `--features test-next-format` | 1,243 | 2 | 63 |
| `--features test-next-format,pieces-off-default` | 1,243 | 2 | 63 |

- **Two failures in every mode** are the known ones as root: `a_cleanup_that_fails_does_not_hide_the_cause` and
  `check_only_reads_and_every_command_removes_a_leftover` of `tests/upgrade.rs`. Both pass as another user (the normal
  binary under `setpriv`).
- **The third failure of the normal mode** is `word::tests::thousands_of_words`. It compares two measured times, and
  other builds ran next to it. The same binary passed 5 times of 5 after that, and the test passed in the other modes.
- **Which code.** The product code of all four modes is `31c4a136`. The mode `test-next-format` ran two test files as they were before
  `7a1070e6` (sharper tests only): these two ran again after it, and pass.
- **The feature off.** By reading the diff: every changed line of the engine is behind the feature. The comparison of
  the written bytes (`results/pack-gate3/bytes.sh`) was not run again.

## The merge at the end

`origin/claude/pack-int2` is merged again at `2c94bb2b` (its stage 2 is done), with no conflict. It brings pages only since
`b9e128e4`, no code: the runs above are of the code of this branch. 1,222 tests there in the test format, 21 more here.

## Not done

- No timed run, no real data set, no Mac, no loss of power, no server tests, no `bench/magpie/run.sh`.
- The time of a job on a large store: it goes over the columns up to four times, before it was two.
