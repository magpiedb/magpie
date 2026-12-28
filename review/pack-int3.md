INTEGRATED 7b0debdc

# The third integration of the packs: gate 7 joins gate 8, and the points of the review of gate 6b

The branch `claude/pack-int3`, made from `claude/pack-base3`. All pack code is behind the cargo feature
`test-next-format`, as before. No time was measured: every number here is a count.

| mode | passed | failed | ignored |
|---|---|---|---|
| plain | 1,160 | 2 | 63 |
| `--features pieces-off-default` | 1,160 | 2 | 63 |
| `--features test-next-format` | 1,301 | 2 | 63 |
| both features | 1,301 | 2 | 63 |
| `magpie-server` | 540 | 0 | 108 |

- **The 2 failures** are the known ones of `tests/upgrade.rs` for the user root, the same in each mode.
- **Findings of the review of gate 6b:** 1 to 5 are repaired. Of finding 1 one case is left, and it is a refusal.
- **One fault of the join itself** was found and repaired: a pack that is made again held the lane of the searches.
- **main has moved** by 20 commits since the merge. They are not in this branch (see "What is NOT done").

## What is joined

| branch | head | what it holds |
|---|---|---|
| `claude/pack-base3` (the start) | `db674a23` | gates 4 and 5 with their fixes, gate 8, main of `803fddf5` |
| `origin/main` | `e40d0230` | the first load, step B. No pack file |
| `claude/pack-gate7` | `202041b4` | lists, the work limit, the memory account |
| `claude/pack-gate6b` | `fa20f2a3` | two commits that the second integration did not have: the report of gate 6b |

`claude/pack-gate9a` and `claude/pack-gate9b` are not merged. `crates/s3`, `backup.rs` and `store/upgrade.rs` have
no change but those of main.

## The conflicts (stage 1)

| file | both sides | how it is resolved |
|---|---|---|
| `crates/core/AGENTS.md` | each gate added its page to one list | both stay. Later the list moved into a table of `agent-pack.md` |
| `src/packs.rs`, `Open` | gate 7: the reader in a `slot`, memory of the account. Gate 8: `footer_facts` | both. `footer_facts` always reads the footer once and keeps it. It no longer asks the reader |

Git joined `pack/search.rs`, `store.rs` and `store/delete.rs` by itself. The old-tokenizer rule of gate 8 stands
before the lists of gate 7 in `part_sets`.

## What the join broke, and the repair (D-pack-int3-1)

**A pack that is made again held the lane.** `remake` of gate 8 took the reader of the searches. With no room in the
account it got that reader in the lane, and kept both while it wrote and checked the whole pack.

- **Who is hurt:** every search with no room waits for the lane. It would wait for a whole pack at zstd 19.
- **Not a deadlock and not a wrong answer.** The page of gate 7 says "never keep one over a wait".
- **The repair:** `Open::apart`, a reader for this work alone. It takes nothing of the account.
- **The price:** its memory is outside the account, as that of the writer and the check of a pack already is.

**The status opened every pack.** It asked the reader for the number of rows, so it pushed the readers of the searches
out. It reads the footers now.

**Checked and right:** a new generation is a new `Open` with a new reader, and an emptied row is a dead row. The kept
places of a segment hold pack ids and no file names.

## The new tests of the joint

`tests/pack_lists_again.rs`; the helpers for lists moved from `pack_lists.rs` into `pack_lists_support/lists.rs`.

| test | what it holds | one run |
|---|---|---|
| `packs_made_again_next_to_lists_and_counts` | (a) 3 readers walk every page of 5 questions while packs are made again: by a round, by a round with room in the lane only, by a purge. Each page is that of the control | 36 questions with all pages, 9 packs made again, 9 questions ran over the commit |
| `the_account_has_no_reader_of_an_old_file` | (a) an export holds the old snapshot: the old reader is paid for. When it ends, exactly those bytes go back | exact bytes |
| `the_work_limit_and_the_account_with_emptied_rows` | (b) a count runs with a limit of exactly its bytes and is refused with one less. The same in 5 settings of threads, order and memory. No empty row is looked at | 58,032 plain bytes with dead rows, 45,792 with emptied ones |
| `a_pack_made_again_and_a_status_do_not_take_the_lane` | D-pack-int3-1 | 0 times the lane |

**(c) The model test.** `model_packs` asks text conditions now, checks the needles at the cuts, and deletes by text
filters. Every answer was that of the reference. One run: 1,279 such queries, 12 deletes, 89,630 packs asked.

- The cases went from 24 to 36.
- At first the test had more deletes. Then few packs were left to make again, and in one whole run its own floor was
  missed (8 of 10). That is the one more failure in the table of stage 1. The share of deletes is as before now.

## The points of the review of gate 6b (stage 2)

### F1: a refusal that the control does not give. Repaired (D-pack-int3-2)

The proposal of the review holds with the code of gate 7: a condition on facts is still a leaf that the caller
answers, now for one pack at a time.

- **`errorText` is a leaf of its own**, after the time range, the facts, the nested conditions and the texts.
- **`not` comes last.** The review did not name this one: a `not` around an `errorText` was refused in the same way.
- **`Rows::fact` gets the rows that are still inside.** A segment with none of them is not asked.
- **One place** makes the cut of a level (`facts_of_level`). Before, two places had to agree.

**One case is left.** The lists say "maybe" for a phrase over 8 words, or with its words in another order. The error
text is asked before those texts are read. So packs can refuse where the control says 0. The test
`a_refusal_that_only_packs_give_is_left` holds this state.

### F2: the empty report. Done

The builder had written it, in two commits after the second integration took the gate. They are merged. A new
section, "After this gate", says which of its points are no longer so. D-pack-6b-9 is corrected.

### F3: the seven planted bugs that no test of the builder caught

`tests/pack_store_search_review.rs` has the reviewer's eight tests. Its patch is not copied: the file is the same.
New: `costAbove` alone (`the_cost_of_a_contract_counts_packed_spans`), two documents that name one row
(`pack_rule.rs`), and a seek of the live part (a unit test in `ask.rs`).

### F4: a step asked the same packs twice. Repaired (D-pack-int3-3)

Gate 7 had not repaired it. `Pattern` keeps the query of a step, with its answer, from the index part to the check.

- **The count:** one step on 5 packs asks 5 packs. The review saw 10. The frames open once, not twice.
- **Where it holds:** `find_traces`, `find_trace_ids`, `anyOf`, the groups of `why`.
- **The price:** the bytes of the answer stay reserved until the check has run.
- **Not changed:** a delete by a filter asks at the call and at its turn. It must: the two are two snapshots.

### F5: a condition on facts read the whole index before the time range. Repaired

It is the change of F1. The time range goes first, and only the documents from the first to the last row inside are
read. **The count:** 30 packs, a text, a kind and a range with 6 rows: 6 documents of 1 segment, not 180 of 30.

## The planted bugs

`python3 review/pack-int3-plant.py <scratch folder>`, one bug at a time in a worktree. Raw:
`review/pack-int3-planted.json`. It runs `pack_lists_again`, `pack_store_search_review` (4 seeds), `pack_rule` and the
unit tests of `packs`.

**18 of 19 caught**, on `7b0debdc`.

| # | the bug | tests that fail |
|---|---|---|
| 1 | a pack is made again through the account of the searches | lane |
| 2 | the status opens every pack | lane |
| 3 | the reader of an old file is never given back | old reader |
| 4 | every row of a pack counts as live, also a dead and an emptied one | made again, work limit |
| 5 | the error text is asked before the texts of its level | F1 |
| 6 | the error text is asked first of its level | F1 |
| 7 | `not` is asked before the texts of its level | F1 |
| 8 | the facts are asked before the time range | facts |
| 9 | a condition on facts is asked of a segment with no document inside | facts |
| 10 | a condition on facts leaves out the last document that is inside | facts, random |
| 11 | a step asks the packs again at its check | steps |
| 12 | the check of every step takes the query of the first | steps, random, one trace |
| 13 | review 3: a seek of the live part can stop on a packed document | seek |
| 14 | review 5: of several packs that fail, the error is the one of the last | damage |
| 15 | review 6: a refusal inside a condition on facts comes back as a damaged pack | F1, refusal, the case that is left |
| 16 | review 7: two live documents that name one row are no error of a search | rule I4 |
| 17 | review 8: no limit on the threads that a search asks for | **none** |
| 18 | review 9: the first door of a delete by a filter asks no pack | damage |
| 19 | review 11: the cost of a contract is of the live spans only | cost, random, no text |

- **Short names, `pack_lists_again.rs`:** lane, old reader, made again, work limit, steps, facts: its six tests.
- **Short names, `pack_store_search_review.rs`:** F1 `a_filter_that_the_control..`, damage `a_store_goes_on..`, random
  `a_store_with_packs_answers..`, cost, refusal, one trace, no text.
- **Bug 17 is caught by no test and does no harm since gate 7.** A call takes helpers from 8 for the whole process,
  whatever number it asks for. That is my reading of `Helpers::take`.
- **The findings themselves:** bugs 5 to 7 are F1, 8 and 9 are F5, 11 is F4, 1 and 2 are D-pack-int3-1. Each planted
  back fails a test.

## Test counts

One cloud machine, 4 CPUs, as root, Linux. Two whole runs and the planted bugs ran next to each other.

### The end, on `7b0debdc`

The table at the top. The commits after it change this page and result files only.

```sh
cargo test --release --no-fail-fast -p magpiedb [--features ..] -- --test-threads=4
cargo test --release --no-fail-fast -p magpie-server -- --skip the_flags_of_the_login_are_checked
```

- **The server:** one test waits for ever as root and is left out (known). 106 lines say SKIPPED: the S3 tests, no
  MinIO here. That is not a pass.
- `cargo check --workspace --all-targets`: passes. With `--features magpiedb/test-next-format` it passes without the
  two bindings, as before.
- `docs/agents/check-split.py` and `check-walls.py`: pass.

### Stage 1, on `faf962f9`

| mode | passed | failed | ignored |
|---|---|---|---|
| plain | 1,160 | 2 | 63 |
| `--features test-next-format` | 1,287 | 3 | 63 |
| `--features pieces-off-default` | 1,140 | 2 | 62, not whole: 122 of 126 test files |
| both features | 640 | 0 | 36, not whole: 54 of 126 test files |

- **Not whole:** the time limit of the tool that started them (2 hours) stopped the last two. No test had failed there
  but the known two.
- **The third failure** of `test-next-format` is the floor of `model_packs` (above). No answer was wrong.
- **The 2 known failures** are `a_cleanup_that_fails_does_not_hide_the_cause` and
  `check_only_reads_and_every_command_removes_a_leftover` of `tests/upgrade.rs`. They fail for root.

## With the feature off, the bytes of `origin/main`

`results/pack-gate3/bytes.sh <scratch folder> e40d0230`, on `7b0debdc`: **the same**
(`results/pack-int3/bytes.txt`).

- 27 of 27 segment files of the span index, both payloads and the names of all 58 files, with pieces on and off.
- 2,137,398 bytes of answers are the same.
- **The limit**, as before: one input, one machine; the files of `traces/` are compared by kind and count only.

## Which files of which gate changed

| file | of | change |
|---|---|---|
| `src/packs.rs` | gates 3, 7, 8 | the join of `Open`; `Open::apart` |
| `src/store/pack_again.rs` | gate 8 | `remake` reads with `Open::apart` |
| `src/store/pack_job.rs` | gate 5 | the status reads footers |
| `src/pack/search.rs` | gate 6a | the order of a level, `facts_of_level`, `inside` for `Rows::fact` |
| `src/packs/ask.rs` | gates 6b, 7 | `within`, `facts_of` cut to the rows inside, two counts, a unit test |
| `src/query.rs` | gate 6b | `pack_facts` takes `facts_of_level` |
| `src/steps.rs` | main, gate 6b | `Pattern::built`, `plan_step`. With no pack nothing is kept |
| `src/store.rs` | all | one test door, `pack_fact_counts` |
| `tests/pack_search.rs`, `pack_search_review.rs`, `pack_lists.rs` | gates 6a, 7 | one more argument of `Rows::fact`; helpers moved |
| `tests/pack_rule.rs`, `tests/model.rs` | gates 3, 5, 8 | a search of a store against rule I4; the text conditions |

## What is NOT done

- **main of today is not merged.** 20 commits came during this work (`aab708ae`): a purge that leaves no old segment
  file, changes of the tokenizer, the lease. They touch `store/delete.rs`, `store.rs` and `tokenizer.rs`. A trial
  merge has one conflict, in `docs/PLAN.md`. Its result was not built.
- **The two whole runs of stage 1 that were stopped** were not made again: the runs of the end are whole.
- **The refusal that is left** (F1, above). To close it, the error text must wait until the texts of the rows are read.
- **The work limit counts each condition alone.** 8.4 says "ONE call". A trace list with two texts may read twice
  the limit. Found while reading F4, not run, not repaired.
- **The memory of a pack that is made again** is in no account and not counted. The disk room for a round neither.
- **The thread that asks the packs** holds the bytes of an answer for a moment after the call has ended. A test
  that reads the account must wait for it. `pack_lists_memory.rs` reads it right after a close: it never failed here.
- **Planted bug 18 of gate 8** (a drop between the snapshot of a round and its commit) still has no test.
- **The planted bugs of gates 6b, 7 and 8 were not run again** on the joined code. Their scripts name lines that moved.
- **The two bindings** do not compile with the test format, as since gate 5. Nothing was done about it.
- **Not run:** Node, Python, `bench/magpie/run.sh`, the crash test, any Mac, any timed run, any real data set.
- **Linear, `docs/PLAN.md`, `docs/FINDINGS.md`** are not written: Linear is not reachable from here, and no number of
  the product changed. The decisions D-pack-int3-1 to 3 stand on this page and on the pages of the gates.
- **No review by somebody else yet.**

## What the next builders must know

- **Gates 9a and 9b** will meet `crates/core/AGENTS.md`: put a new pack page into the table of `agent-pack.md`. The
  line in `AGENTS.md` has no list any more. `check-split.py` had failed since gate 8 for its size.
- **A reader of a pack for work that is not a search** is `Open::apart`, never `Open::pack`.
- **A new kind of condition that can be refused while it runs** goes behind the texts in `level`, as in `build_live`.
- **An implementation of `Rows`** gets `inside` in `fact`, and may leave out every other row.
