SEARCH FIXES DONE 1aaf65b8

# The fixes after the review of the pack search (ANU-157, gate 6a)

Branch `claude/pack-search-fixes`, from `claude/pack-int` (`0c8107fc`). The review: `review/pack-search.md` on the
branch `claude/review-pack-search`.

- All eight findings that had to be fixed were seen to fail first, then fixed. None was wrong.
- No answer changed: 0 wrong counts in the builder's random questions and in the reviewer's control.
- The reviewer's worst case held 1,517 MB. It holds 10 MB now.
- No byte of the format changed: `the_bytes_of_the_trial` passes. `pack-design.md` is not changed.
- Findings 4, 5, 6 and 12 are not built. One line each for gate 7 is at the end.
- **One kind of set is still under no limit:** a fact or a time range under an `or` or a `not` (D-pack-6a-fix-5).
- **All fixes are one commit of code** (`23cbba9b`): they change the same functions of one file. I did not split it.

One cloud machine, 4 CPUs, Linux, root, made-up text. No time on this page is a result.

## The findings

Each test is in `crates/core/tests/pack_search_review.rs`. "Seen to fail" is a run on the code of `claude/pack-int`.

| # | finding | seen to fail by | fixed in | proved by |
|---|---|---|---|---|
| 1 | `count` panics when no thread can be made | `damage::f1_no_thread_left` | ``23cbba9b`: `Question::count`, `spawn`` | the same test; the unit test `a_count_goes_on_when_no_thread_can_be_made` |
| 2 | the sets of rows are not under `Limits::sets` | `memory::f2_the_sets_of_a_long_question_are_under_the_limit`, `memory::f2_equal_parts_of_a_text_are_asked_once` | ``23cbba9b`: `Room`, `Chain`, `keep`, `parts`` | the same two tests; table B below |
| 3 | the kept states of a frame have no bound | `memory::f3_the_kept_states_of_a_frame_are_under_the_limit` | ``23cbba9b`: `Saved`, `State`, `scan`` | the same test; `memory::f3_a_row_with_no_kept_state_reads_its_input_again`; table A below |
| 7 | `Question::new` has no limit of levels | `damage::f7_the_levels_of_a_filter_have_the_limit_of_the_engine` | ``23cbba9b`: `Question::new`, `level`` | the same test |
| 8 | the refusal names the other text | `damage::f8_the_words_of_two_refusals_are_the_words_of_the_engine`, and both control tests | ``23cbba9b`: `Question::new`, `level`` | the same tests: 0 refusals with other words |
| 9 | every pack is asked after an error | `damage::f9_no_pack_is_asked_after_the_first_error` | ``23cbba9b`: `Question::count`, `spawn`` | the same test |
| 10 | `Limits::threads` has no upper bound | `memory::f10_the_threads_of_a_count_have_an_upper_bound` | ``23cbba9b`: `Question::count`, `spawn`` | the same test |
| 11 | two borders have no test | plants P13 and P14 of the review: `control::borders_of_the_refusals` fails with each | the test is in the crate | the same test passes on the right code |

### How each was seen to fail

The code before the fixes has no `Limits::states`, no `Work::read_again`, no `MAX_STATES` and no `MAX_THREADS`.
So the test file was copied with those four names replaced, and run on a work tree of `claude/pack-int`:

```sh
python3 old.py crates/core/tests/pack_search_review.rs <old tree>/crates/core/tests/pack_search_review.rs
cargo test --release -p magpiedb --test pack_search_review -- --nocapture --test-threads=4
```

`old.py` is four replacements. It is at the end of this page.

**The result on the old code: 11 of 14 tests fail.** The 3 that pass are the reviewer's tests that found no fault:
the damaged packs, the borders, the shared examples.

| test | what the old code did |
|---|---|
| `f1_no_thread_left` | limit of 20 threads: an answer, 6,144. Limit of 3: a panic, `failed to spawn thread: Os { code: 11, kind: WouldBlock }` |
| `f2_the_sets_..` | 1,000 words, room for 1 MiB of sets: the call held 25,127,076 bytes |
| `f2_equal_parts_..` | `the the the`: 3 reads of pages, where `the` alone has 1 |
| `f3_the_kept_states_..` | 300 log parts, 2,000 rows: the call held 100,648,287 bytes |
| `f3_a_row_with_no_kept_state_..` | a test of the new way. The old code has no row that reads again, so it fails there |
| `f7_..` | 34 levels: the engine refuses, the search takes it |
| `f8_..` | the engine names `++`, the search names `--` |
| the two control tests | 0 wrong counts. Refusals with other words: 227 of 2,747, and 22 of 217 |
| `f9_..` | 1 thread: 200 of 200 packs asked after the error of pack 3 |
| `f10_..` | `threads: 4`: 4 new threads, and the caller waits. The test allows 3 and the caller. The reviewer saw 287 threads |

**Finding 11** is a test that was missing, so there was no fault to see. Its proof is the two plants: the planted
bugs 9 and 10 below.

## The fixes

### 1, 9, 10: the threads of a count (`Question::count`)

- **The caller takes packs too.** So a count always has one thread.
- **A new thread is asked with `Builder::spawn_scoped`.** When the system refuses, no more threads are asked. The
  threads that are there take every pack.
- **At most `MAX_THREADS` (8) threads**, with the caller, whatever `Limits::threads` says.
- **After the first pack that fails no pack is taken.** A panic of the caller's `Rows` does the same.
- **The error is still the one of the first pack, in every run.** The packs are taken in their order. So when a
  pack fails, every pack before it was taken, and each taken pack gives its answer.
- **A test switch** (`THREADS_LEFT`, only in a test build of the crate) refuses threads. The unit test uses it:
  the test with the limit of the system needs Linux, root, `setpriv` and `prlimit`.

### 2: the sets of rows

**The root.** Three kinds of sets had no count: `all` and `rare` of each chain of words, SURE and MAY of each leaf
(kept for `look`), and every equal part of a text again.

**The fix.**

- **One room for a question on one pack** (`Room`, `Limits::sets`). Before, each part had the whole room.
- **A chain holds no `all`.** `part_rows` cuts MAY by the rows of a chain when the chain is made. From then on only
  rows of MAY count, and for those the old `rare` and the new one are the same set. So no answer and no work changes.
- **`rare` of a chain has its room, or is not there** (no row: no set). With no room the chain is not made, and
  the text says. The room of a chain is free again when the next list is done.
- **A leaf keeps what `look` needs** (`Kept`): no set for an exact leaf on the trunk, one set for a part on the
  trunk or an exact leaf elsewhere, two sets for a part elsewhere. With no room a part keeps nothing: the text says.
- **The trunk** is the path from the top through `and`s only. Every open row came through each leaf there.
- **Equal parts of a text are one condition** (`parts`).
- **The rows to ask and the rows found** of `look` are bit sets now. They were one byte for each row and part.

**What is not under the room**, and is written at `Limits::sets`: under 20 working sets, 3 sets for each level of
the filter (at most 33 levels), and one set for each fact or time range under an `or` or a `not`.

### 3: the kept states of a frame

**The root.** A kept state was a full copy of the matchers of every open part: a ring of all positions of each.

**The fix.**

- **A kept state is small** (`Saved`): one bit for each part that is found, and for the others only the first
  positions that a later word can still add to. Most parts have none at a place.
- **The same state comes back** (`State::load`). The words of the last position are counted before the state is
  kept. The next word is at a later position, so the matcher would count them before it too.
- **The kept states of a frame have a bound:** `Limits::states`, start value `MAX_STATES` (8 MiB).
- **A row whose state had no room** reads the shared start of its input again (`Unpacked::input`).
  `Work::read_again` counts those rows.
- **One pair of matchers for a frame.** Before, each row made new ones.

### 7, 8: the levels and the words of a refusal

- `Question::new` calls `Filter::check_depth` first. So it refuses what the engine refuses, with its words, before
  it calls itself for each level.
- `level` reads the text of a level before its nested conditions, as `Store::build` does. The ORDER OF THE WORK
  is not changed: the facts and the time range, then the nested conditions, then the texts.

## Memory, counted again

The reviewer's two tables, measured the same way: the most bytes that all threads of the process held during the
call, over what they held before it (an allocator that counts).

```sh
cargo test --release -p magpiedb --test pack_search_review -- --ignored --nocapture --test-threads=1 table
```

**Table B: the sets of rows.** A pack of 524,288 small rows, one row with the text.

| question | packs, threads | peak in the review | peak now |
|---|---|---|---|
| words, 100 | 1, 1 | 13.4 MB | 0.4 MB |
| words, 1,000 | 1, 1 | 131.4 MB | 0.4 MB |
| words, 2,000 | 1, 1 | 262.6 MB | 0.5 MB |
| words, 1,000 | 8, 4 | 481.6 MB | 1.7 MB |
| phrase, 1,000 words | 1, 1 | 263.7 MB | 50.9 MB |
| phrase, 1,000 words, `sets: 0` | 1, 1 | 262.7 MB | 0.8 MB |

**Table A: the kept states.** One trace where each input is the one before it, a little shorter.

| question | rows of the frame | peak in the review | peak now |
|---|---|---|---|
| words, 300 log pieces | 2,000 | 100.6 MB | 1.3 MB |
| words, 1,000 log pieces | 2,000 | 334.0 MB | 2.1 MB |
| words, 300 log pieces | 8,000 | 401.7 MB | 4.0 MB |
| words, 1,000 log pieces | 8,000 | 1,334.4 MB | 6.4 MB |
| words, 300 log pieces, 4 packs on 4 threads | 8,000 | 1,516.8 MB | 10.0 MB |
| phrase, 3,000 words | 8,000 | 410.9 MB | 7.1 MB |

- **A phrase of 1,000 words on a full pack holds 50.9 MB with the start value of `Limits::sets`.** That is the
  room (48 MiB, 50.3 MB): 1,000 common words have a set each, and 861 sets had no room. With `sets: 0`: 0.8 MB.
- **No row read its input again in table A:** every kept state had room in 8 MiB.
- **With room for 64 KiB of states** (`f3_the_kept_states_..`): 1,369 of 2,000 rows read their start again,
  73 MB of text for a frame of 84 KB, the same 2,000 rows found. That is the price of no room: text, not memory.
- The reviewer's growing chat (table A2), a phrase of 3,000 words on 2,000 rows: 6.0 MB in the review, 2.7 MB now.

## No answer changed

| run | command | result |
|---|---|---|
| the builder's tests | `cargo test --release -p magpiedb --test pack_search -- --nocapture` | 9 of 9 pass. 2,640 random questions on 12 worlds, 450 against a real store, 1,162 on files of the second writer: 0 wrong |
| the builder's random questions, more worlds | the same with `PACK_SEARCH_SEEDS=12..160` and `random_questions` | 148 worlds, 49,390 rows, 32,560 questions: 0 wrong |
| the reviewer's control, small packs | `REVIEW_SEEDS=0..72 cargo test --release -p magpiedb --test pack_search_review -- --nocapture the_engine_and_the_packs` | 72 worlds, 21,600 questions, 5,451 refused by both, 6,993 with a row: 0 wrong |
| the reviewer's control, larger packs | `REVIEW_BIG=1000..1006 REVIEW_ASK=500` and `larger_packs` | 6 worlds, 3,000 questions, 763 refused by both, 1,190 with a row: 0 wrong |
| the shared examples | in the run of the whole file | 112 filters with a text, 98 with a row: all equal to the engine |
| damaged packs | in the run of the whole file | 73 crafted files and 4,500 changed files: 0 panics, 0 calls over 20 seconds |

- The builder's random questions now also run with little or no room for states. In that way 3,294 rows read
  their start again, and 17,838 sets had no room. The test fails when either number is 0.
- The reviewer's control runs its third way with room for 0, 300 or 5,000 bytes of states, or the start value.
- **The work is the same in every order and on every number of threads**, as before (both tests ask it).
- **The work is not the work of before** when the room is small: `Limits::sets` is one room for the question now.

## Planted bugs

`crates/core/tests/pack_search_review_plant.py` plants 24 bugs, one at a time, in a scratch copy of the fixed code.
It runs the unit tests of the search, `pack_search` and `pack_search_review` (with `REVIEW_SEEDS=0..8`,
`REVIEW_BIG=1000..1001`, `REVIEW_CHANGES=300`). The unchanged copy passed first.

| # | the bug | its test | tests that fail |
|---|---|---|---|
| 1 | finding 1 again: a thread that the system refuses stops the count | `a_count_goes_on_when_no_thread_can_be_made` | 2 |
| 2 | finding 2 again: a set of rows always has room | `f2_the_sets_of_a_long_question_are_under_the_limit` | 2 |
| 3 | finding 2 again: equal parts of a text are asked each | `f2_equal_parts_of_a_text_are_asked_once` | 1 |
| 4 | finding 3 again: a kept state always has room | `f3_the_kept_states_of_a_frame_are_under_the_limit` | 3 |
| 5 | finding 7 again: the levels of a filter are not counted | `f7_the_levels_of_a_filter_have_the_limit_of_the_engine` | 1 |
| 6 | finding 8 again: the text of a level is read after its `and` | `f8_the_words_of_two_refusals_are_the_words_of_the_engine` | 3 |
| 7 | finding 9 again: packs are taken after a pack failed | `f9_no_pack_is_asked_after_the_first_error` | 1 |
| 8 | finding 10 again: the threads of a count have no upper bound | `f10_the_threads_of_a_count_have_an_upper_bound` | 2 |
| 9 | finding 11, plant P13 of the review: 63 long words in a row are refused as 64 are | `borders_of_the_refusals` | 2 |
| 10 | finding 11, plant P14 of the review: a phrase of 4,096 positions is not refused | `borders_of_the_refusals` | 3 |
| 11 | a leaf under an `or` counts as a leaf of the trunk | `random_questions_have_the_count_of_the_control` | 5 |
| 12 | a leaf under a `not` counts as a leaf of the trunk | `random_questions_have_the_count_of_the_control` | 4 |
| 13 | a part of the trunk that is not exact holds for every open row | `random_questions_have_the_count_of_the_control` | 8 |
| 14 | the kept sure rows of a part of the trunk are its MAY rows | `random_questions_have_the_count_of_the_control` | 5 |
| 15 | a part whose sets had no room is not looked at in the text | `random_questions_have_the_count_of_the_control` | 11 |
| 16 | a chain whose `rare` has no room goes on with no rare row | `random_questions_have_the_count_of_the_control` | 8 |
| 17 | the rare rows of the second chain are forgotten in a longer list | `random_questions_have_the_count_of_the_control` | 6 |
| 18 | a kept state leaves out a first position that the next word can add to | `random_questions_have_the_count_of_the_control` | 5 |
| 19 | a kept state forgets the parts that are found | `random_questions_have_the_count_of_the_control` | 7 |
| 20 | a state that is taken up starts at position 0 | `random_questions_have_the_count_of_the_control` | 5 |
| 21 | a kept state does not count the words of its last position | `random_questions_have_the_count_of_the_control` | 6 |
| 22 | a row with no kept state reads the whole input of the earlier row | `random_questions_have_the_count_of_the_control` | 5 |
| 23 | a row that shares nothing goes on from the state of the row before | `random_questions_have_the_count_of_the_control` | 6 |
| 24 | the first positions of a state stay when it is made new | `random_questions_have_the_count_of_the_control` | 7 |

- **24 of 24 are caught, each by the test that the script names for it.** The result: `results/pack-search-fixes/planted.json`.
- Bugs 1 to 8 are the findings again. Bugs 9 and 10 are the reviewer's P13 and P14: finding 11.
- Bugs 11 to 24 are wrong forms of the new ways: the trunk, the kept leaf, a chain with no room, the small state.
- **Bugs caught by one test only:** 3, 5 and 7. Each of those tests is the only guard of its rule.
- Bug 2 also fails the test of the damaged packs. I did not look why.

## Decisions

| id | the question | taken | why |
|---|---|---|---|
| D-pack-6a-fix-1 | Who does the work when no thread can be made? | The caller takes packs as every thread does | One thread is always there. No pool is needed for it |
| D-pack-6a-fix-2 | The most threads of a call | `MAX_THREADS` = 8 | The number of the one search pool of the process (`crates/core/AGENTS.md`) |
| D-pack-6a-fix-3 | Which packs are asked after an error? | None that is not taken yet | The first error in the order of the packs is still sure: packs are taken in order |
| D-pack-6a-fix-4 | The room of `Limits::sets`: for a part, or for a question? | For one question on one pack | A question can have 2,000 parts. A room for each part is no bound |
| D-pack-6a-fix-5 | A fact or a time range under `or` or `not`, with no room | Its set is kept all the same | The text cannot say it, and `look` has no `Rows`. Gate 6b: see "What is NOT done" |
| D-pack-6a-fix-6 | A part with no room for its sets | The text says, for every open row | The truth of a part is always in the text. More text is read, never another answer |
| D-pack-6a-fix-7 | The form of a kept state | The found parts and the live first positions | A full copy had 16 bytes for each position of each part: 48 KB for a phrase of 3,000 words (by the code) |
| D-pack-6a-fix-8 | The room of the kept states | `Limits::states`, 8 MiB for one frame | 8 threads hold 64 MiB at most. The design (8.6) proposes 128 MiB for the process |
| D-pack-6a-fix-9 | A row whose state had no room | It reads its shared start again | The reviewer's way. It needs no second structure, and the answer is the same |
| D-pack-6a-fix-10 | Where is the limit of levels? | In `Question::new`, by the engine's own `check_depth` | One rule, one text. A copy could differ |
| D-pack-6a-fix-11 | `the the the` | One condition | An `and` of equal conditions is one of them |
| D-pack-6a-fix-12 | A new number in `Work` | `read_again` | A test must see that the way with no room was taken. Gate 7 can count it |
| D-pack-6a-fix-13 | The test of "no thread": the system, or a switch? | Both | The limit of the system needs root on Linux. The switch runs in every test run |

## Findings 4, 5, 6 and 12: what gate 7 must do

Not built here, as the task says.

| # | finding | what gate 7 must do |
|---|---|---|
| 4 | the work limit cannot sit where 8.4 puts it | Make a count in two rounds: `lists` for every pack, the sum of `Asked::work`, the limit, then `look`. Write in 8.7 what is held between the rounds: one `Asked` for each pack (under `Limits::sets`) |
| 5 | 8.7 is not exact enough | Say in 8.7, before the code: the size of a group and the time that sorts packs that overlap; "each pack uses the worst kept row of the start of its group"; that low memory keeps the groups; if the live part gives rows while packs run; one limit of threads for the process |
| 6 | a long phrase reads the same pages again | In `part_sets`: read each page of a list once for all chains, and find the next chain by its offset, not by two loops. Or count pages in the work limit and stop: the text says. The reviewer's `c_pages` tests measure it |
| 12 | small things in revision 4 | In the next revision: "family" or "cell" in section 13; a line that the new limits were chosen after the run; which number holds for a page of previews (gate 4) |

## Test counts

`--release -- --test-threads=4`, `--no-fail-fast`, each mode with a target folder of its own. Counts, no times.

| mode | passed | failed | ignored |
|---|---|---|---|
| normal build, pieces on | 1,124 | 2 | 62 |
| normal build, pieces off (`--features pieces-off-default`) | 1,124 | 2 | 62 |
| test format, pieces on (`--features test-next-format`) | 1,140 | 2 | 62 |
| test format, pieces off (`--features test-next-format,pieces-off-default`) | 1,139 | 3 | 62 |

- **The 2 failures** are the same in every mode: `a_cleanup_that_fails_does_not_hide_the_cause` and
  `check_only_reads_and_every_command_removes_a_leftover` of `tests/upgrade.rs`. They fail for root (known).
- **Against `claude/pack-int`** (`review/pack-int.md`): 15 more tests pass in each mode. They are the 14 tests of
  `pack_search_review.rs` and the new unit test. 2 more are ignored: the two tables.
- **The third failure of the last mode** is `word::tests::thousands_of_words` (`src/word.rs:1657`). It asks that
  one measured time is under 25 times another: "5,000 words 549 µs, 40,000 words 16.7 ms".
- **It is not of this work.** `src/word.rs` is the file of `origin/main`. The same test binary passes alone, 6 runs
  of 6. It passed in the three other modes. When it failed, two test runs and a debug build worked on the 4 CPUs.
- **`the_bytes_of_the_trial` passes** in every mode.
- **Which code.** The four modes ran on `23cbba9b`. The commit `1aaf65b8` after it changes one assertion of
  `damaged_packs_that_open_give_no_panic_and_an_end`; that test ran again alone, in both builds, and passes.
- **`cargo check --workspace --all-targets`:** no error, and no warning from the files of this work.
- **A debug build** (overflow checks on), once: the unit tests of the search (4), `pack_search` (9), and
  `pack_search_review` with fewer random questions (`REVIEW_SEEDS=0..6`, `REVIEW_BIG=1000..1001`, `REVIEW_ASK=150`,
  `REVIEW_CHANGES=100`). No overflow and no panic.
- **In that debug run 13 of 14 passed.** The 14th, the damaged packs, asked for 100 errors, and a run of 100
  changed files has fewer. The test now asks that of a normal run only (`1aaf65b8`).
- **The server tests were not run on this branch.** They ran on `claude/pack-int`, and no file of the server or
  of a query shape changed here.

## What is NOT done

- **Findings 4, 5, 6, 12** (above).
- **A hard bound for the sets of facts** (D-pack-6a-fix-5). A filter with 1,000 `kind` conditions under one `or`
  keeps 1,000 sets: 65 MB on a full pack (by the code, not run). Gate 6b must bound such leaves, or give `look` the caller's `Rows`.
- **The memory account of 8.6.** The two rooms are for one pack and one frame of one call. 8 threads can hold
  8 times 48 MiB of sets. Nothing counts the calls of a process.
- **The time of a row that reads again.** A hostile pack and little room make a frame cost its text once for each
  row. `Work::text_bytes` counts it. The work limit (8.4, gate 7) must count it too, or it sees nothing.
- **The two old plant scripts** (`results/pack-search/plant.py`, the reviewer's `plant.py`) do not find all their
  lines in the fixed code. They were not run again. The new script has the reviewer's P13 and P14 and 22 more.
- **The reviewer's `c_pages` tests and `d_a_thousand_packs`** are not in the crate: the first two belong to
  finding 6, the third is `f10_..` with 200 packs.
- **Not run:** the Node and Python packages, `bench/magpie/run.sh`, the thread sanitizer, macOS, Windows, a real
  data set. No query shape changed.
- **`docs/FINDINGS.md`, `docs/PLAN.md`, Linear:** not touched. The numbers are on this page only.

## `old.py`

```python
import re, sys
s = open(sys.argv[1]).read()
s = s.replace("Limits { threads, sets, states }", "{ let _ = states; Limits { threads, sets } }")
s = s.replace(", MAX_STATES, MAX_THREADS};", "};\n    const MAX_STATES: usize = 8 << 20;\n    const MAX_THREADS: usize = 8;")
s = s.replace(", MAX_STATES};", "};\n    const MAX_STATES: usize = 8 << 20;")
s = re.sub(r"\bw\.read_again\b", "0u64", s)
open(sys.argv[2], "w").write(s)
```
