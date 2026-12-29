# The tight pack, gate 8: purge, packs made again, drops (ANU-157)

Read `pack-design.md` first: 3.12, 3.14, sections 5, 6, 9, 11 and 13. Then `agent-pack-docs.md` (gate 3) and
`agent-pack-job.md` (gate 5). This page has what gate 8 builds, its decisions, the facts of its code, and at its
end the Report.

Gate 8 built all of it in the test format (the feature `test-next-format`). Since the format step (gate 10) it is
in every build, and packs are off by default.

## What gate 8 builds

| part | what | where |
|---|---|---|
| a run made again | the rows of an old file with their numbers; a dead row is empty (3.14) | `pack/write.rs` (`Writer::again_run`) |
| a pack made again | a new file of the next generation from the live rows, checked | `store/pack_again.rs` (`remake`) |
| the commit | one commit of the span index names the new generations | `store/pack_again.rs` (`Writer::pack_again`) |
| the rule of the background | more than a third of the rows dead, or an older tokenizer | `store/pack_again.rs` (`tick`, `chosen`) |
| the purge | every pack with a dead row, inside `purge_deleted` | `store/pack_again.rs` (`Store::purge_packs`), `store/delete.rs` |
| a drop | a pack with no live row leaves at the commit of the drop | `store/pack_again.rs` (`packs_without_rows`, `packs_gone`), `store.rs` (`drop_inner`) |
| an older tokenizer | read; no list and no block is used; made again | `pack/format.rs` (`Footer::old_words`), `pack/search.rs` (`part_sets`) |
| the count of emptied rows | in the commit, next to each pack | `packs.rs` (`Named::emptied`) |

## Words

- **Dead row:** a row that no live document names. Nobody writes it down (section 9).
- **Emptied row:** a row that a new generation holds empty. It has no document and no text.
- **Generation:** the number of a file of one pack id. A new generation is a new file with a new name.
- **The turn:** one lock for all pack work of a store (`Ctx::one`): a job, a round of packs made again, a purge.

## How a pack is made again

`remake`, on the thread of the jobs or on the thread of a purge. It never holds the writer.

1. **Snapshot.** It takes the searcher and the packs that the store shows.
2. **Live rows.** From the columns: for each row of the pack, the start of the span whose document names it.
3. **Runs.** It unpacks each frame of the old file once. Each run goes to `Writer::again_run` with its rows.
4. **File.** `Writer::finish` writes the new file. Its start text, lists, blocks, masks and times come from the
   live rows only. The file and the folder are flushed.
5. **Check.** `pack::check::check` opens the closed file again. Its source is the old file: a live row has its
   two texts, a dead row has none.

No document is read or written. No text passes through `owners::Texts`.

## A run made again, row by row

`Writer::again_run` keeps the order and the numbers of the rows. For each row of the old run:

- **Dead, first of its run:** the bytes `0, 0, 0`.
- **Dead, later:** `d = 1`, a cut of the whole input of the row before as the new file has it, no rest, no output.
- **Live, and the row it shared with lives:** the same link and the same rest.
- **Live, and that row is dead:** it shares with the nearest row that still has the text, and takes the rest itself.

**The nearest row** is a live row above the dead one in the old tree, or the STAND-IN of a dead row: the first
live row that took its text. So a text that two live rows shared with a dead row is written once.

**Why each new cut is right.** Two rows that share `a` and `b` bytes with one row share `min(a, b)` bytes with
each other. That place is a cut of the old file: after a plain sign, or the end of two equal inputs (3.5).

## The commit, step by step

`Writer::pack_again`, on the writer thread, for all packs of one round:

1. It commits what waits. So this commit holds the new list and nothing else.
2. A change holds only while the commit still names the pack as the round read it. A drop can have let it go.
3. `bulk.settle`. Then `Set::open` of the new list: each new file is open BEFORE the commit that names it.
4. One commit of the span index alone, at the write-log number of the last commit, with the new list.
5. The reader reloads, and the store shows the new snapshot.
6. The old files are removed, and the folder `packs/` is flushed.

An error before step 4 is an answer, and nothing changed. An error from step 4 on fails the writer (D68).

## The purge, step by step

`Store::purge_deleted`, on the thread of the caller (section 9):

1. It takes the turn: a job that runs is cancelled, and the purge waits for its end. The files of the job are gone.
2. The merges of before: no segment has a dead document. The copies that a swap left go here too. Then the wait for a
   merge that lost (D763, `Writer::purge_end`): until it ends, its files can hold a purged text. Only after it, step 3.
3. Every pack with a dead row is made again. A pack with no live row leaves, with no new file.
4. One commit names the new generations. The old files go.
5. Every name in `packs/` that the commit does not name is removed, as at an open (`clean_packs`). A name that
   cannot be removed is the error of the purge (D-pack-fix78-5).

The purge holds the turn to its end. No job and no other round runs next to it.

## A drop by time

`Writer::drop_inner` (`store.rs`). The documents go by the delete of before. New, for packs:

- Before the commit it counts, for each pack, the live documents that start at or after the cutoff.
- A pack with none leaves the payload of the drop commit.
- After the commit the snapshot loses those packs, and their files go.

A pack that keeps a row stays as it is. Its dead rows wait for a round or a purge.

## Decisions

Placeholder names. Each row says where the design allows two readings, or says nothing.

| id | the question | taken | why |
|---|---|---|---|
| D-pack-8-1 | Where do the texts of a pack that is made again come from? | From the frames of the old file | The rows keep their numbers and their texts. A read through the documents would be a second way to the same bytes |
| D-pack-8-2 | Does a pack that is made again need the touched rule? | No watch | A row that no document names is named by none later. A row that dies later keeps its text until the next round |
| D-pack-8-3 | How does a round know the rows that an earlier round emptied? | `Named::emptied` in the commit, left out when 0 | Else it must read every frame, or "a third dead" never ends (section 9) |
| D-pack-8-4 | A pack with no live row | It leaves the commit, with no new file: at a drop in the drop commit, else in the next round or purge | Section 9 says so for a drop. An empty pack file is of no use |
| D-pack-8-5 | The text that a live row shared with a dead row | The stand-in rule: written once | 3.14 says "gets that text itself". Two live rows would each write it, and a run could grow over a limit |
| D-pack-8-6 | The check of a new generation | Steps 1 to 5 of 5.3, against the rows of the old file. No step 6 | No document changes. A wrong list is seen by no reader (3.11) |
| D-pack-8-7 | How many commits for a round? | One, for all its packs | Section 9, step 4. Fewer commits, and a stop leaves all or nothing |
| D-pack-8-8 | When does the old file go? | Right after the commit, by the writer | A purge promises the bytes. A stop between: the open removes it (`clean_packs`) |
| D-pack-8-9 | A purge and a job | The purge cancels the job and WAITS for its end | "It cancels the pack job and removes its files." A cancel alone returns while the files are there |
| D-pack-8-10 | Which packs does a purge take? | Every pack with a dead row, not the rule of a third | The promise of `purge_deleted` is about every deleted text |
| D-pack-8-11 | A pack that cannot be made again in a purge | The purge fails with its error. The old file stays named. The other packs are made again first (D-pack-fix78-6) | A purge that says "done" with the text on disk would be a lie |
| D-pack-8-12 | Which tokenizer numbers are read? | A lower number is read, a higher one refused | 3.12: an old number. A higher one is of a later build |
| D-pack-8-13 | What "no list" means in the search | Every row inside is MAY, none is SURE: the text of each row says | The answer is exact. Only the work grows |
| D-pack-8-14 | Who makes an old pack again? | The rule of the background. A purge only when it has a dead row | 3.12: "in the background" |
| D-pack-8-15 | When does the background look? | After each job of the thread, one round for every pack that is due | One thread, one pack work at a time (5.2) |
| D-pack-8-16 | What the rule reads | The footer of each pack (rows, tokenizer) and the kept counts of live rows by segment | It must not load 200 packs or read every packed row each minute |
| D-pack-8-17 | `PurgeReport` and the status | At gate 8: new fields only in the test format. Since gate 10: in every build | No public API changes before gate 10 (D-pack-5-16) |
| D-pack-8-18 | A drop that an open finishes (`finish_drop`) | It lets no pack go. The next round or purge does | The repair knows the cutoff alone. A named pack with no live row is read by nobody |
| D-pack-8-19 | The test number of "an older tokenizer" | `TOKENIZER - 1`, written by a test switch of the pack writer | No build ever wrote another number. The reader's rule is "lower" |

### After the review: the repairs (`review/pack-fixes-78.md`)

| id | the question | taken | why |
|---|---|---|---|
| D-pack-fix78-5 | A file that an earlier purge or round could not remove | Each purge sweeps `packs/` at its end, with the turn held | Finding 2: the second purge found no dead row and said "done" with the old file there |
| D-pack-fix78-6 | One pack of a round fails | The round makes and commits the others, then fails with that error. Several: their ids and the first error | Finding 3: one damaged pack kept the deleted text of every other pack, at every purge |
| D-pack-fix78-7 | The thread after a round that failed | It waits a minute, then twice as long each time, to 64 minutes. A round that passes ends the wait | Finding 3: it read the damaged pack again after each job |
| D-pack-fix78-8 | The count of packs made again | `PackStatus::packs_again_rule`: those of a round of the rule. `packs_again` is all | Finding 4: the race test printed the packs of purges as "by the thread" |
| D-pack-int5-1 | The sweep of a purge after a commit of packs that ended in an error | No sweep (`Ctx::unsure`). The purge is an error, and the next open sweeps | A save of `meta.json` can half work (F230): the disk names the new pack, and the memory does not. The sweep removed that pack |

## Facts of the code, for whoever changes it

- **The sweep of a purge needs the turn.** Without it a job has files in `packs/` that no commit names yet. A
  purge from inside a job (a test) has no turn and does not sweep.
- **Never remove a file of `packs/` by the memory after a commit that failed.** Ask `Ctx::unsure`. The tests:
  `tests/pack_half_saved_commit.rs`, with `testing::FAIL_FOLDER_FLUSH`.
- **A new name in `packs/`** must be made under the turn (`Ctx::turn`, `Ctx::alone`), or a purge removes it.
- **The wait of the thread** is a thread-local of `tick` (`WAIT`): one thread of jobs for a store.
  `testing::PACK_AGAIN_WAIT_MS` sets its first length.

- **`remake` reads the old file with a reader of its own** (`Open::apart`, D-pack-int3-1). It takes nothing of the
  memory account of the searches and never its lane.
- **The status and the rule read footers only.** Neither loads a pack.
- **A new kind of pack work** takes the turn: `Ctx::turn` (after the job), or `Ctx::alone` (cancels the job and
  waits). Two rounds at once would make one pack twice.
- **A change of the pack list** goes through `Writer::pack_again`, or is made right before a commit that the
  writer makes anyway (the drop). The snapshot gets the new `Set` only AFTER that commit.
- **A file name is never used twice.** A new generation has a new random name. Memory maps are kept by name.
- **`Named::emptied`** is a part of the name of a pack: `Set::open` takes an open file over only when all of
  `Named` is the same.
- **The rule reads `Open::footer_facts`**, never `Open::pack`: that one loads the start text, up to 4 MiB a pack.
- **`again_run` makes no trace.** It must not be mixed with `row` and `end_trace` in one writer.
- **A dead row of the search** (`Rows::dead`, gate 6b) is "no live document names it". An emptied row is dead
  there too: nothing changed for the search.
- **The steps** where a test stops the process: `pack_again::STEPS` (21 to 43), with `testing::PACK_ABORT_AT`.
- **The test doors:** `testing::pack_again` (one round on the caller's thread), `PACK_AGAIN_STEPS`,
  `PackWhich`. The purge takes the small frames of `testing::PACK_THREAD[3]`.
- **`pack::write::testing::plant`:** 40 writes "tokenizer 0" in the footer, 41 keeps the text of dead rows, 42
  turns the stand-ins off. Only with the test feature `test-pieces-by-hand`.
- **A purge from inside a job** (only the look of a test) does not wait: the job is on its own thread
  (`pack_job.rs`, `INSIDE`).

## Report

The report is of gate 8, before the format step (gate 10). Then "the test format" was format 15, the feature
`test-next-format`, and a normal build (format 14) had no packs. Since the format step the normal build is format 15
and has the packs, and every pack test runs in every build.

GATE 8 DONE 9ffe65eb

Gate 8 is built on the branch `claude/pack-gate8`, in the test format only. Its stop rule is the planted text in
any file: no test found it. The first line names the last commit of code and tests; this page came after it.

- **DONE means:** each part of row 8 of section 13 is built and has its test, and the four whole modes ran.
- **It does not mean** measured or reviewed. See "What is NOT done": no time, one planted bug with no test.
- **The base:** `origin/claude/pack-int2` at `2c94bb2b` is merged in. It holds `main` as of `b33b601a`, since the start
  of this branch; its two later commits change pages only. `main` has 48 commits more by now: not merged here.

### What is built

| what | where | state |
|---|---|---|
| A run made again: the same rows, dead rows empty, the stand-in (3.14) | `pack/write.rs` (`again_run`) | built |
| A pack made again from the frames of its old file, with the check | `store/pack_again.rs` (`remake`) | built |
| One commit for the new generations, then the old files go | `store/pack_again.rs` (`Writer::pack_again`) | built |
| The rule of the background: more than a third dead; an older tokenizer | `store/pack_again.rs` (`tick`, `chosen`) | built |
| The purge of packs in `purge_deleted`; it waits for the job | `store/delete.rs`, `store/pack_again.rs` (`purge_packs`) | built |
| A drop lets a pack with no live row go at its commit | `store.rs` (`drop_inner`), `store/pack_again.rs` | built |
| A pack of an older tokenizer: read, searched by its texts | `pack/format.rs`, `pack/search.rs` (`part_sets`) | built |
| The count of emptied rows in the commit; the status | `packs.rs` (`Named::emptied`), `pack_job.rs` (`status`) | built |
| The answers of the control at once after a delete, a replace, a drop | gates 3, 5 and 6b gave them | tested, no new code |

### The tests

| file | tests | what they hold |
|---|---|---|
| `tests/pack_again.rs` | 3 | one pack FILE made again with no store, 60 seeds and 3 generations each; the bytes of a dead row; the stand-in, byte for byte. It runs in every build |
| `tests/pack_purge.rs` | 8 | the stop rule after a delete and a replace; a drop; the rule of a third; an older tokenizer; readers over a purge; a purge next to a job at 5 steps; a wrong writer that the check refuses; a drop next to a deleted document |
| `tests/pack_purge_stops.rs` | 2 | a child ends itself at each of 17 steps, with pieces and without; then an open and the purge again |
| `tests/pack_purge_race.rs` | 2 | purges, deletes and drops next to the thread of the jobs, 12 stores; the retention timer next to the thread |
| `tests/model.rs` | `model_packs` | a round of packs made again after its commits; no dead row and rule I4 after each purge |
| `tests/pack_job.rs` | `step_11_..` | changed: after the purge the dead rows are emptied and the pack has generation 1 |

**The look of the stop rule** (`tests/pack_purge_support/scan.rs`) reads every file under the store folder:

- the bytes as they are;
- every zstd frame that starts anywhere in a file, unpacked;
- every pack file through the reader: each row of each frame, the start text, every word, every block;
- both indexes through Tantivy: every word of every list, every stored document (a dead one too), the text columns.

**It searches** the middle of each planted word, in any case of letters. Each test first sees the look FIND the
words in the pack (the rows and the words) before the purge. So a look that reads nothing would fail.

**Where the text is planted:** in an input that every step of the run sends again, in outputs, in an attribute
and in an error. The attribute and the error are facts: they are in the index and in the segment of a job.

**The stops.** The child has two packs, a deleted planted trace, 16 dead rows of 42 in pack 0, and a write that
waits. It stops at each step of `pack_again::STEPS`. At each step the parent sees:

- the store opens, and every read is the read of the control: every accepted write once;
- the commit names the new generation from the step "the commit is made" on, and never before;
- `packs/` has the named files and no other after the open;
- after the purge is done again, no file has the planted text, also after one more open.

**The races, one run** (the test prints them): 72 looks at 12 stores; 32 purges next to the jobs; 641 jobs
published, 100 cancelled; 214 packs made again, 127 of them by a round of the rule (the thread); 253 let go.

**Corrected.** This page said "209 packs made again by the thread". That count held the packs of the purges
too (the review of gate 8, finding 4). The run above is of `claude/pack-fixes-78`, which counts the two apart.

**The model test, one run:** 23 packs made again by a round of the test, 7 let go, 54 rows emptied; 9 purges of a
store with packs, which made again or removed 6 packs.

### Test counts, in each mode

One machine: a cloud container with 4 CPUs, as root, Linux. Counts, no times.

`cargo test --release --no-fail-fast -p magpiedb [--features ..] -- --test-threads=4`. The two rows of the test
format have `--target-dir target/test-feature-test-next-format`.

| mode | passed | failed | ignored |
|---|---|---|---|
| normal build, pieces on | 1,143 | 2 | 63 |
| normal build, `--features pieces-off-default` | 1,143 | 2 | 63 |
| `--features test-next-format`, pieces on | 1,234 | 2 | 63 |
| `--features test-next-format,pieces-off-default` | 1,235 | 2 | 63 |

- **The 2 failures** are the same in every mode: `a_cleanup_that_fails_does_not_hide_the_cause` and
  `check_only_reads_and_every_command_removes_a_leftover` of `tests/upgrade.rs`. They fail for root (known).
- **Against the base** (`review/pack-int2.md`: 1,140 and 1,222): 3 tests more in a normal build
  (`tests/pack_again.rs`), and the tests of the gate in the test format.
- **Which code.** No code of the product changed after `e55bcbf0`, where the runs began. Tests came later, so
  the rows differ: the two rows of the test format ran while three tests were added.
- **The normal modes** ran on `7ee9c6ae`, a second time: the first try was stopped by a time limit of this
  machine while it compiled.
- **On the last commit of tests** the four files of the gate ran again in the test format, pieces on: 3, 8, 2
  and 2 tests, 0 failed. So that mode has 1,237 tests now. The four whole runs were NOT made again.
- **Other things ran next to the runs:** the planted bugs and builds of this gate. A run is slower then, and
  no count changes.
- `cargo check --workspace --all-targets` passes. With `--features test-next-format` it passes without the two
  packages (`--exclude magpie-node --exclude magpie-python`), which do not build there since gate 5.

### The planted bugs

`python3 results/pack-gate8/plant.py <scratch folder>` plants each bug alone in a worktree of its own and runs the
four test files of the gate (the race test with 4 seeds). Result: `results/pack-gate8/planted.json`.
**25 of 26 caught.**

| # | the bug | in | tests that fail |
|---|---|---|---|
| 1 | a dead row keeps its text in the new file | `write.rs` | 9 tests, with `a_dead_row_has_the_bytes_of_the_design` |
| 2 | a text that a dead row and two live rows shared is written twice | `write.rs` | `a_text_that_two_live_rows_shared_with_a_dead_row_is_written_once` |
| 3 | a dead row cuts one byte too many of the input before it | `write.rs` | 8 tests, with `a_dead_row_has_the_bytes_of_the_design` |
| 4 | a live row above a dead row shares as many bytes as it shared with the dead one | `write.rs` | 6 tests, with `a_dead_row_has_the_bytes_of_the_design` |
| 5 | the row before a dead row counts as empty for the cut | `write.rs` | 4 tests, with `a_dead_row_has_the_bytes_of_the_design` |
| 6 | a row that an earlier round emptied counts as dead | `pack_again.rs` | 3 tests, with `a_pack_with_more_than_a_third_of_its_rows_dead_is_made_again` |
| 7 | a pack with exactly a third of its rows dead is made again | `pack_again.rs` | `a_pack_with_more_than_a_third_of_its_rows_dead_is_made_again` |
| 8 | a pack of an older tokenizer is not made again | `pack_again.rs` | `a_pack_of_an_older_tokenizer_is_read_and_made_again` |
| 9 | a pack with no live row is made again, not let go | `pack_again.rs` | `a_pack_with_more_than_a_third_of_its_rows_dead_is_made_again` |
| 10 | the purge makes again only the packs of the rule of the background | `pack_again.rs` | 2 tests, with `a_reader_over_a_purge_has_the_packs_of_its_commit` |
| 11 | a deleted document counts as a live row of its pack | `pack_again.rs` | 2 tests, with `a_pack_with_more_than_a_third_of_its_rows_dead_is_made_again` |
| 12 | the check of a pack that is made again is left out | `pack_again.rs` | `a_wrong_pack_that_is_made_again_is_refused_by_the_check` |
| 13 | the commit does not keep the count of the emptied rows | `pack_again.rs` | 3 tests, with `a_pack_with_more_than_a_third_of_its_rows_dead_is_made_again` |
| 14 | the commit of a pack that is made again does not name the new generation | `pack_again.rs` | 6 tests, with `a_drop_lets_a_pack_with_no_live_row_go_at_its_commit` |
| 15 | the old file of a pack stays after the commit that does not name it | `pack_again.rs` | 6 tests, with `a_drop_lets_a_pack_with_no_live_row_go_at_its_commit` |
| 16 | the old file of a pack goes before the commit that does not name it | `pack_again.rs` | `a_stop_of_the_process_at_each_step_of_a_pack_made_again_of_a_purge_and_of_a_drop` |
| 17 | the snapshot after the commit has the files of before | `pack_again.rs` | 6 tests, with `a_drop_lets_a_pack_with_no_live_row_go_at_its_commit` |
| 18 | a pack that a drop let go is put back by the round that made it again | `pack_again.rs` | **none** |
| 19 | a drop lets no pack go | `store.rs` | 2 tests, with `a_drop_lets_a_pack_with_no_live_row_go_at_its_commit` |
| 20 | a drop lets every pack go | `pack_again.rs` | 4 tests, with `a_drop_lets_a_pack_with_no_live_row_go_at_its_commit` |
| 21 | a drop leaves the file of a pack that it let go | `pack_again.rs` | 4 tests, with `a_drop_lets_a_pack_with_no_live_row_go_at_its_commit` |
| 22 | a pack with a deleted document after the cutoff stays for it | `pack_again.rs` | `a_drop_does_not_keep_a_pack_for_a_deleted_document` |
| 23 | a purge does not wait for the job that runs | `pack_job.rs` | `a_purge_next_to_a_job_that_writes_the_planted_text` |
| 24 | a purge does not make the packs again | `delete.rs` | 4 tests, with `a_drop_lets_a_pack_with_no_live_row_go_at_its_commit` |
| 25 | the lists of a pack of an older tokenizer are used | `format.rs` | `a_pack_of_an_older_tokenizer_is_read_and_made_again` |
| 26 | the status counts an emptied row as dead | `pack_job.rs` | 3 tests, with `a_pack_with_more_than_a_third_of_its_rows_dead_is_made_again` |

- **Bug 18 is not caught.** A drop must let a pack go between the snapshot of a round and its commit. No test
  makes that moment: it needs a hold inside a round. The look at the list in `Writer::pack_again` has no test.
- **Three bugs were not caught at first:** 2, 12 and 22. Three tests came from them: the stand-in byte for
  byte, a wrong writer that the check refuses, and a drop next to a deleted document.
- **Bug 2 passed a property test** that asked only "no more new text than before". Dead rows take text away,
  so the sum fell anyway. A lesson for a size rule: test the bytes of a made case.
- **Runs.** 24 bugs ran on `78ecdf65`. Bugs 12 and 22 ran again on the commit with their tests.
- **Not in these runs:** the model test and the tests of gate 5. Their binaries take long to build for each bug.
- **Bugs caught by one test only:** see the table. Each such test is the only guard of its rule.

### Changes in the files of other builders

| file | change | why |
|---|---|---|
| `src/pack/write.rs` (gate 2) | `again_run`; the footer number behind the test switch 40 | a run made again; an older tokenizer for a test |
| `src/pack/format.rs` (gate 1) | a lower tokenizer number is read; `Footer::old_words` | 3.12 |
| `src/pack/search.rs` (gates 6a, 7) | 4 lines at the top of `part_sets` | no list and no block of an old pack is used |
| `src/packs.rs` (gate 3) | `Named::emptied`; `Open::footer_facts` | the count of emptied rows; the rule reads footers |
| `src/store/pack_job.rs` (gate 5, the fixes builder) | `Ctx::alone`, `turn`, `closing`, `ask_writer`, `live_counts`; `INSIDE`; one call of `tick`; the status; `emptied: 0` in one `Named` | the turn of the pack work, the rule of the background |
| `src/store/publish.rs` (gate 5) | four fields of `PackStatus` | the status |
| `src/store/delete.rs` | the turn and `purge_packs` in `purge_deleted`; five fields of `PurgeReport` | the purge |
| `src/store.rs` | `Msg::PackAgain` and its arm; 10 lines in `drop_inner`; `testing::pack_again` | the commit, the drop |
| `tests/pack_job.rs`, `tests/model.rs` | one test, one case | above |

**How candidates are chosen is not changed.** No line of `candidates`, of `Writer::pack_watch` or of the limits.

**A place where a merge can break the build:** a new `Named { .. }` in another branch needs `emptied: 0`.

### What is NOT done

- **One planted bug has no test** (bug 18): a drop between the snapshot of a round and its commit.
- **Times and memory.** Not measured: a pack made again (zstd 19 in the product shape), its check, a purge with
  many packs. The memory of `remake` is not counted: one frame, the writer, the open old pack.
- **One round makes every due pack before its one commit.** The disk needs room for all new files at once. A
  round asks for the reserve only.
- **A close** waits for the file and the check of the pack that is in work. Between two frames it stops.
- **`pack_after: None`** starts no thread. Then nothing makes packs again but a purge.
- **A drop** reads the pack column of every segment with a packed document. Not kept, not measured.
- **A drop that an open finishes** lets no pack go (D-pack-8-18).
- **A pack that cannot be made again** fails the purge with an error, after the others are made again. Tests:
  `a_damaged_pack_does_not_keep_the_text_of_another_pack`, `a_round_with_two_damaged_packs_makes_the_third_again`.
- **An old snapshot** keeps the old file open after it is removed. The promise is about the files of the folder.
- **Copies** (gate 9): a backup, a bucket or the old copy of an upgrade made before a purge holds the text.
- **A real older tokenizer** does not exist: the test file has right lists and the number 0. The mask of a frame
  is read by no search today.
- **A loss of power.** Every stop is `abort`: the page cache lives on. The flush of the folder has no test.
- **The model test** asked no text condition in a case with packs. It does since the third integration
  (`review/pack-int3.md`).
- **`Store::disk_bytes`** counts the named packs since gate 9a. `PurgeReport` has the bytes of the packs apart too.
- **Not run here:** the server suite, the S3 tests, the Node and Python packages, `bench/magpie/run.sh`, the
  crash test, a debug build. The two packages do not build with the feature (known since gate 5).
- **`docs/agents/check-split.py`** says FAIL on this branch and on its base alike. Not looked into.
- **Linear, `docs/FINDINGS.md`, `docs/PLAN.md`.** Not written: the tool did not connect, and no number of the
  product changed.

### What gate 9 must know

- **A pack id can have a new file.** A commit names (id, generation, file, length, checksum, emptied rows). Copy
  the named files, never "the file of pack 3".
- **Two more commits change `meta.json` of the span index alone** at the write-log number of the commit before:
  a round of packs made again, as the swap of gate 5 does.
- **A file goes right after the commit that does not name it.** A copy must open every file of a commit before
  it copies a byte, as the backup does for segments, and read `meta.json` again when one is gone.
- **`packs/` holds more than packs** while work runs: `pack-*.tmp/`, `pack-check-*.tmp/`, `*.source.tmp`, and a
  new generation that no commit names yet. All hold text of users.
- **A copy is not purged.** A backup or a bucket from before a purge has the old generation with the deleted
  text. The clean-up of a bucket must take old generations as it takes old segments.
- **The upgrade** must carry `Named::emptied`, or the next round counts emptied rows as dead and makes every
  such pack again once.
- **A hard link of a pack into a new folder** is safe: a pack file never changes, and a purge there makes a
  new file. `purge_deleted` removes the old copy first, before its pack step.
- **An undo** brings the old folder back, with the packs and generations of then. A text purged since is back.
- **An older tokenizer number** is read now. A step that changes the tokenizer needs no rewrite of packs at
  the upgrade: the thread makes them again. Until then a search of them reads every row inside.
- **`Open::footer_facts`** gives rows and "old words" with one small read: enough for `disk_bytes` and a status.
