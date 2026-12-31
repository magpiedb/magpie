# The tight pack, gate 5: the job and the publish (ANU-157)

Read `pack-design.md` first: sections 5, 6, 9, 11 and 13. Then `agent-pack-docs.md` (gate 3) and `pack-join-fixes.md`.
This page has what gate 5 builds, its decisions, the facts of its code, and at its end the Report.

Gate 5 built all of it in the test format (the feature `test-next-format`). Since the format step (gate 10) it is
in every build. The option is off by default.

## What gate 5 builds

| part | what | where |
|---|---|---|
| candidates | the traces that a job may pack (5.1) | `store/pack_job.rs` (`candidates`), `store/publish.rs` (`Writer::pack_watch`) |
| the job | one pack from one snapshot, on a thread of its own (5.2) | `store/pack_job.rs` (`run`, `job`, `thread`) |
| the touched rule | a touch of a candidate cancels the job (5.2) | `store/publish.rs` (`Watch`, `Writer::pack_touch` and its sisters) |
| the check | steps 1 to 5 of 5.3 against the texts that the job read, and step 6 | `pack/check.rs` (gate 2), `store/pack_job.rs` (`check_segment`, `Facts`) |
| the swap | one delete, one ready segment, one commit of the span index (5.4) | `store/publish.rs` (`Writer::pack_publish`), `bulk.rs` (`add_ready`) |
| the clean-up | at the open of a writer, each file of `packs/` that no commit names goes (5.5) | `store/publish.rs` (`clean_packs`) |
| the status | packs, bytes, rows, jobs, the last error (section 11) | `store/pack_job.rs` (`Ctx::status`), `testing::pack_status`; since gate 10 `Store::pack_status()` |
| the option | `Options::pack_after`, default off | `store.rs` |

## How one job runs

The job thread does steps 1 to 6. The writer thread does the watch of step 2 and step 7. The job never holds
the writer.

1. **Snapshot.** The job takes the snapshot that the store shows: the span searcher and its packs.
2. **Candidates and watch.** It finds the candidates in the columns. It gives the writer their numbers and ids
   (`Msg::PackWatch`). The writer watches them from then on.
3. **Read.** It reads each document of each candidate ONCE: the whole texts through `owners::Texts`, the facts from
   the stored document and the columns.
4. **Write.** The texts go to the pack writer of gate 2, and to a temporary file for the check. The facts go into a
   new segment of the span index, with `pk_pack` and `pk_row`.
5. **File.** It writes the pack file, and flushes the file and the folder `packs/` (the store folder too, the
   first time).
6. **Check.** `pack::check::check` opens the closed file again and compares it with the temporary file.
   `check_segment` compares the documents of the new segment with their sources.
7. **Swap.** The writer does 5.4 (`Msg::PackPublish`): the next section.

A job that does not publish removes its pack file, its temporary files and the files of its segment (`Leftovers`).
After a stop of the process an open removes them (`clean_packs`, `remove_unfinished`).

## The swap, step by step (5.4)

`Writer::pack_publish`, on the writer thread:

1. It commits what waits (`Writer::commit`). So the swap commit holds the swap and nothing else.
2. It looks at the watch. A candidate was touched: the answer is "cancelled", and nothing changed.
3. `bulk.settle`. Then `Set::open` of the old packs and the new one: the pack is open as a file BEFORE the commit
   that names it.
4. One delete: `Unpacked(ByNum(the numbers of the packed traces))`, given through `Bulk::delete_before_ready`.
5. `Bulk::add_ready` with the segment of the job.
6. One commit of the span index alone, at the write-log number of the last commit, with the pack in its payload.
7. `FactCache::forget_nums`, then `Writer::show`.

An error before step 4 is an answer: the job failed, the store goes on. An error from step 4 on fails the writer
(D68): the next open applies the log again and removes the file.

## Decisions

The numbers are of this branch. Each row says where the design allows two readings, or says nothing.

| id | the question | taken | why |
|---|---|---|---|
| D-pack-5-1 | Where is `Options::pack_after`? | At gate 5: a field that only a build with `test-next-format` had. Since gate 10: a public option of every build, default None (D-pack-fs-7) | A normal build must not change. Gate 10 makes the public option |
| D-pack-5-2 | Who finds the candidates? | The job, in its own snapshot. The writer confirms: "this is the snapshot I show, and I have no later one" (`SearcherGeneration::generation_id`) | The job never holds the writer (5.2). A stale snapshot is taken again, up to 8 times |
| D-pack-5-3 | What does the writer watch? | The numbers AND the ids of the candidates | `delete_trace` knows only the id. Writes and deletes by a filter know the number |
| D-pack-5-4 | "No write for one hour" (5.1) | The writer keeps the time of the last write of each trace number, in memory (changed: D-pack-5-23). A write that waits for a commit is seen in `pending` | The design says "this process saw". A new process knows no write: a trace is a candidate at once |
| D-pack-5-5 | The job reads with which mode of `Texts`? | `Texts::new` with the cache of a rebuild (32 MiB), not `of_trace` | `of_trace` holds every document of a trace until all are read. With pieces off, a trace can have 1 GiB. The bytes are the same (test of step 1) |
| D-pack-5-6 | How are the texts read once? | The job writes them to `packs/<name>.source.tmp`. The check reads its source from there | Gate 3 read each text three times. The file goes when the job ends |
| D-pack-5-7 | The form of step 6 | A 128-bit hash of the facts of each source document, made at the read. The same walk over each document of the new segment | No second read of the sources. The walk reads the schema by itself and does not use `facts_document` |
| D-pack-5-8 | What step 6 asks | One document for each row and one row for each document; the pack id; the facts; no word of a text field; no value in a column of pieces | "Each document names its own row" alone does not see a stray word or a stray piece |
| D-pack-5-9 | The order of the documents in the segment | The order of the rows. The check asks for a one-to-one match, not for the order | A store with `cluster_by_trace` sorts a segment at its end |
| D-pack-5-10 | The old delete (5.4, the trap) | Both guards: the commit of step 1, and the proposal: the segment is a group of its own in `born`, and in a format with packs EVERY delete of the span index is a `Before` | The commit rule is a detail of Tantivy. The second guard does not need it (unit test in `bulk.rs`) |
| D-pack-5-11 | The id of a pack | Given at the watch: `next_pack`. A job that does not publish gives it back | The file holds its id. No commit ever named the id of a job that did not publish |
| D-pack-5-12 | A trace over a limit, or with a text that cannot be read | It stays live. The job keeps (number, count of its documents that are not packed) in memory. It is no candidate again until that count changes | Else every job reads it again |
| D-pack-5-13 | Too little text for a pack | No pack. REPLACED by D-pack-5-21: the count alone stopped the jobs for ever | Else a small store reads all its old texts every minute |
| D-pack-5-14 | The order of the candidates | By the start of the first document that is not packed, then by number. At most 65,536 in one job, and a bound for their documents (D-pack-5-24) | "The oldest come first" (5.1). The limit bounds the list that the writer watches |
| D-pack-5-15 | The clean-up at the open | Every file AND folder of `packs/` that the commit does not name. A name that cannot be removed is an error of the open | The pack writer and the check make folders there. Such a file holds text of users (as D106 for the spool) |
| D-pack-5-16 | The status | At gate 5: `testing::pack_status` only, no public call, no server route. Since gate 10: `Store::pack_status()`, and `packs` in `GET /v1/storage` | No public API changes before gate 10 |
| D-pack-5-17 | A drop, a purge | A drop that drops a span cancels. A purge cancels at its first round. A delete of traces cancels when it takes a candidate | 5.2 and section 9, step 1 |
| D-pack-5-18 | The thread | One thread `magpie-pack` for a store with the option. A job every 60 s. No priority is set | The standard library has no thread priority. "Low priority" is not built |
| D-pack-5-19 | Free disk before a job (section 11) | The job asks `Space::low`: the reserve and what waits. Not the size of its own files. It asks again while it writes (D-pack-5-25) | That size is not known before the read |
| D-pack-5-20 | `testing::publish_packs` of gate 3 | Kept, as one job of chosen traces with no cutoff, no quiet time and no least size. It commits first | The tests of gate 3 run on the real job now |

### After the review (2026-12-28)

The review is `review/pack-gate5.md`, the repairs are `review/pack-fixes-45.md`. The tests: `tests/pack_job_edges.rs`
and `tests/pack_job_memory.rs`.

| id | the question | taken | why |
|---|---|---|---|
| D-pack-5-21 | What does a job with too little text leave for the next one? (F1) | The new text of each trace that it read, with a print of its documents (`Ctx::known`) | A trace that was not quiet then is not known, so it is read later. The known ones are not read again |
| D-pack-5-22 | A pack under the least size (F7) | It is made when it cannot get larger: it is full of rows or of facts, or the list of candidates is full | 524,288 rows with under 32 bytes each never have 16 MiB |
| D-pack-5-23 | Who keeps the times of writes? (F3) | Only a store with `pack_after`. An entry goes after one hour, also with no job that asks | It grew with every trace of the process |
| D-pack-5-24 | The bound of the candidates (F4) | 65,536 traces and 2,097,152 documents, the oldest traces. The job goes over the columns up to four times | It held 16 bytes for each old document of the store |
| D-pack-5-25 | The free disk during a job (F5) | Asked after each 8 MiB of the temporary file, before the pack file and after it. A job that stops says what it had; the next one starts when there is room for that | The temporary file has the whole texts: many times the pack |
| D-pack-5-26 | The memory of the facts (F4) | A pack is closed when its segment takes 256 MiB (`SegmentWriter::mem_usage`) | Nothing asked it before |

**How the next job uses what is known.** It adds the known sizes. Only the candidates that are not known are read, with
a pack writer that is thrown away (`weigh`). When all together is enough for a pack, the normal job runs.

**The print** is the segment and the place of each document. A replaced span has a new place. A merge gives new
places too: then the trace is read once more.

**A list that is cut** (`candidates` says so) is full when at least half of it is left after the writer refused the
traces with a late write.

**Limits:**

- **F6.** A job that makes `packs/` and does not publish leaves the store folder unflushed, and the next job does not
  flush it. The swap commit does it today (Tantivy, `segment_updater.rs`). No test can see it.
- **F8.** The compatibility number 15 names two formats: the test format of `main` with no packs, and this one. No
  release has it. At gate 10 the packs need a number of their own. Done: 15 is the format with packs, the test
  format is 16.
- **The memory of the facts** is asked after each trace. One trace of 65,536 rows can go over it. On spans of real
  agents it was not measured.
- **A trace over a limit** is asked again only when the count of its documents changes (D-pack-5-12). A replace with
  a smaller span does not change it.
- **A volume that never has room** for what the last job wrote gets no pack, also when a smaller one would fit.
- **Names of files that are gone** stay in Tantivy's list (`.managed.json`) until the next commit: six for a job that
  did not publish.
- **An old trace with a new write each hour** can hold a place in the full list. When more than half of 65,536 are
  such traces, a pack of the others waits for the least size.

## Facts of the code, for whoever changes it

- **A new way to change a span document** calls a touch: `pack_touch` (a write, a replace, a rebuild: number and
  id), `pack_touch_id` (a delete by id), `pack_touch_nums` (a delete by numbers), `pack_cancel` (the whole store).
  Without it a job can delete a document that it did not read.
- **The watch is shared** (`publish::Watch`). The writer cancels. The job lets go of each trace that it does not
  pack (`let_go`), so a touch of such a trace cancels nothing.
- **The writer forgets a watch** when the job set `done`. The job sets it in a `Drop` (`Leftovers`), also in a
  panic. A watch that is never done would stop every later job ("another pack job runs").
- **`Bulk::add_ready`** makes the ready segment a group of its own. In a format with packs `Bulk::wrap_always` is
  on: every delete of the span index is a `Before`. Never give the index writer a plain delete there.
- **The swap commit** has the write-log number of the commit before. It changes no summary, no saved sum, no
  `next_piece`, no `text_bytes`. It is not in the write log.
- **A job reads the snapshot, not the writer.** A document that is written after the snapshot is not in the pack.
  The watch is what keeps the delete of step 4 from taking it.
- **The temporary files** of a job are in `packs/`: `<name>.source.tmp`, `pack-*.tmp/`, `pack-check-*.tmp/`. Only a
  file that a commit names is a pack. A copy of a store must copy the named files only.
- **The test switches** are in `testing`: `pack_now` (one job on the caller's thread, with a look at its steps),
  `PACK_ABORT_AT` and `PACK_STEPS` (the process ends itself at a step), `PACK_PERIOD_MS` and `PACK_THREAD` (the
  thread), `publish_wrong` (wrong documents), `pack_status`, `pack_swaps`, `pack_text_left`.
- **`PACK_THREAD`, `PACK_PERIOD_MS`, `PACK_ABORT_AT` and `publish_wrong` are for the whole process.** A test that
  sets one has a file of its own, or sets it for every test of its file.

## Report

The report is of gate 5, before the format step (gate 10). Then "the test format" was format 15, the feature
`test-next-format`, and a normal build (format 14) had no packs. Since the format step the normal build is format 15
and has the packs, and every pack test runs in every build.

GATE 5 PARTLY 9d650c69

Gate 5 is built on the branch `claude/pack-gate5`, in the test format only. Its first stop rule is one lost
text: no test found one. It is PARTLY and not DONE for four reasons:

- **The base came late.** `claude/pack-int` was not there after two hours. It is merged in now (`c8deb018`). The
  whole runs on the merged code are in work: the counts below are of the code before the merge.
- **A text condition** does not find a packed span (gate 6b). With the option on, a count with a text is wrong.
- **The second stop rule** (p99 of writes during a publish) was not run: no times on this machine.
- **The third stop rule** (text left after the merges, 10% as a proposal): 13.3% on one made-up store. Not run on
  the agent sets.

### The base

- **At the start:** `claude/pack-int` was not there after two hours. The task names a base for that case:
  `claude/pack-gate3` with `claude/pack-join-fixes` merged in. That is commit `462126e2`. No conflict.
- **The caller.** The join fixes changed one caller (`check::check` takes the rows), in `store/publish.rs`. The
  first commit of gate 5 writes that file again. So `462126e2` alone does not build in the test format.
- **Later:** `claude/pack-int` came (`INTEGRATED 7017dd8e`). It is the same two branches and the search inside
  packs (gate 6a). It is merged into this branch: commit `c8deb018`.
- **Two conflicts** in that merge. `store/publish.rs`: the file of gate 5 is kept. `crates/core/AGENTS.md`: the
  list of pages has both new pages.
- **What the merge adds:** `src/pack/search.rs`, its tests, its pages. No store uses the search yet. No line of
  gate 5 changed in the merge.

### What is built

| what | where | state |
|---|---|---|
| Candidates: every span old, a document that is not packed, no write lately or waiting, under the limits | `pack_job.rs` (`candidates`), `publish.rs` (`pack_watch`), the pack writer | built |
| The job on a thread, one pack at a time | `pack_job.rs` (`thread`, `run`, `job`) | built. No thread priority |
| The touched rule | `publish.rs` (`Watch`, the four touches), calls in `store.rs` and `store/delete.rs` | built |
| The texts read once, the facts in a ready segment | `pack_job.rs` (`Spill`, `SegmentWriter`) | built |
| The check: steps 1 to 5 against the texts of the job, and step 6 | `pack/check.rs`, `pack_job.rs` (`check_segment`) | built |
| The swap of 5.4, with both guards of the old delete | `publish.rs` (`pack_publish`), `bulk.rs` (`add_ready`) | built |
| The clean-up of `packs/` at the open | `publish.rs` (`clean_packs`) | built |
| The status | `pack_job.rs` (`Ctx::status`), `testing::pack_status` | built, for tests only. Rows emptied: always 0 |
| `Options::pack_after` | `store.rs` | at gate 5 only in the test format; every build since the format step. Default off |

**Kept from the test publish of gate 3:** the texts through `Texts::whole`; the check before the first change;
`Set::open` before the commit that names the pack; the commit at the number of the last commit; `forget_nums`,
then `show`.

**Replaced:** documents added one by one (now a ready segment); the delete by trace id (now by trace number); the
three reads of the texts (now one, and a temporary file); the missing clean-up.

### The tests

| file | tests | what they hold |
|---|---|---|
| `tests/pack_job.rs` | 28 | the table of 6.2 (`step_01_` to `step_15_`, step 12 as the state of today); the touched rule; the cutoff, the quiet time, the sizes, the limits; the old delete; the clean-up; the status; the count of text left |
| `tests/pack_job_check.rs` | 1 | 9 kinds of wrong documents and 4 wrong pack writers: the job fails, nothing is published, no file is left |
| `tests/pack_job_stops.rs` | 2 | a child process ends itself at each of 12 steps, with pieces and without; then an open |
| `tests/pack_job_race.rs` | 1 | writes, replaces, deletes, purges and reopens next to the thread of the jobs, 12 stores |
| `tests/model.rs` | 1 (`model_packs`) | the model test with pack jobs between its commits, 24 seeds |
| `src/bulk.rs` | 1 | the guard of the old delete, with and without it |
| `tests/pack_docs.rs`, `tests/pack_rule.rs` (gate 3) | 16 | they run on the real job now, not changed |

**The table of 6.2, test by test** (all in `tests/pack_job.rs`):

| step | test | note |
|---|---|---|
| 1 | `step_01_a_store_with_pieces_and_one_without_make_the_same_pack` | the two pack FILES are the same bytes |
| 2 | `step_02_a_trace_with_a_piece_that_has_no_live_owner_stays_live` | the fault is made by hand |
| 3 | `step_03_every_document_of_a_trace_goes_in_one_commit` | the stops: `pack_job_stops.rs` |
| 4 | `step_04_a_write_after_the_snapshot_cancels_the_job` | at four moments of the job |
| 5 | `step_05_a_span_with_the_old_prompt_right_after_the_swap_owns_its_text` | |
| 6 | `step_06_a_late_span_after_a_reopen_owns_its_pieces_and_the_next_one_points_to_it` | |
| 7 | `step_07_a_packed_span_that_is_replaced` | then a second pack of the live spans |
| 8 | `step_08_a_rebuild_of_an_hour_leaves_its_packed_spans` | |
| 9 | `step_09_a_publish_rebuilds_no_hour` | the count of rebuilds over a publish is 0 |
| 10 | `step_10_a_delete_and_a_drop_take_packed_and_live_documents`, `model_packs` | |
| 11 | `step_11_a_purge_removes_the_copies_that_a_swap_left_in_the_segments` | only the part of gate 5: the dead rows stay in the pack (gate 8) |
| 12 | `step_12_a_text_condition_reads_a_packed_span` | the counts of the control, inside `not` too. Changed in the join with gate 6b (`review/pack-int2.md`); before, it held the wrong count of gate 5 alone |
| 13 | `step_13_a_late_span_that_changes_which_span_gives_the_preview` | |
| 14 | `step_14_a_stop_after_the_swap_with_late_spans_in_the_log` | a copy of the folder, then an open |
| 15 | `step_15_pieces_off_and_on_between_two_opens` | |

**The stops.** The child ends itself (`abort`) at each step of `testing::PACK_STEPS`: before the watch, after the
watch, after the file, after the check, before the publish, and after each of the 7 steps of 5.4. The store has a
write log. At each step, the parent sees:

- the store opens; every text is the text of the control; every span is there once;
- the commit names the pack from the step "the commit is made" on, and never before;
- `packs/` has the named files and no other after the open;
- the next job packs what is live.

### Test counts, in each mode

One machine: a cloud container with 4 CPUs, as root. Counts, no times.

`cargo test --release --no-fail-fast -p magpiedb [--features ..] -- --test-threads=4`. The two rows of the test
format have `--target-dir target/test-feature-test-next-format`.

| mode | passed | failed | ignored |
|---|---|---|---|
| normal build, pieces on | 1,097 | 2 | 60 |
| normal build, `--features pieces-off-default` | 1,097 | 2 | 60 |
| `--features test-next-format`, pieces on | 1,147 | 2 | 60 |
| `--features test-next-format,pieces-off-default` | 1,147 | 2 | 60 |
| the server: `cargo test --release --no-fail-fast -p magpie-server -- --skip the_flags_of_the_login_are_checked` | 538 | 0 | 88 |

- **The 2 failures** are the same in every core mode: `a_cleanup_that_fails_does_not_hide_the_cause` and
  `check_only_reads_and_every_command_removes_a_leftover` of `tests/upgrade.rs`. They fail for root (known).
- **The server:** the one test that waits for ever as root was left out with `--skip`. The S3 tests did not run:
  no MinIO here. They print SKIPPED (86 lines), which is not a pass.
- `cargo check --workspace --all-targets` passes.
- **Which code.** The five rows ran on `6cf77a6e`. After them came two small changes: two more wrong documents
  for the test of step 6 (a test switch, `e72fdb68`), and one `cfg` line in `tests/model.rs` (`9d650c69`).
- **After those changes** these ran again, on `e72fdb68`: the pack tests in both modes of the test format (215
  tests each, 0 failed). On `9d650c69`: `cargo check -p magpiedb --all-targets` in both builds, `model_small` and
  `model_deletes` in the normal build, `model_packs` and `pack_job_check` in the test format. The four whole
  runs were NOT made again.
- **One failure that did not come back.** In a first whole run, next to the run of the planted bugs,
  `the_words_of_a_load_are_made_side_by_side` (`tests/bulk_pieces.rs`) failed once. It has no pack and no delete.
  It passed alone 4 times of 4, and in all four whole runs of the table.

**Counts that the tests print** (one run, the test format, pieces on, `e72fdb68`):

- The races: 72 looks at 12 stores; 887 jobs published, 95 cancelled, 15,580 with nothing to pack, 0 failed.
- `model_packs`: 75 packs published by a job of the test; rule I4 saw 1,545 packed documents (a sum over its checks).
- The property test of gate 3, on the real job: 1,587 packed documents at the end, 47 packs, 59 dead rows.

### Packs off changes nothing

- **The files.** `results/pack-gate3/bytes.sh <scratch folder> origin/claude/pack-gate3` writes one fixed input
  with a build of the base and with this branch. Result: `results/pack-gate5/bytes.txt`.
- **Both pieces on and pieces off:** 27 of 27 segment files of the span index the same by SHA-256; both commit
  payloads the same; the names of all 58 files the same; 2,137,398 bytes of answers the same.
- **By the code, at gate 5.** Every line of the job, the watch and the swap was behind
  `#[cfg(feature = "test-next-format")]`. `Bulk::always` was false in a normal build. `SCHEMA_VERSION` and the format of a pack are not changed.
- One input, one machine, as in gate 3: 336 spans in 48 traces.

### The text that is left after the merges

The stop rule of the design: "live text left after the merges over 10% of what was packed (the 10% is a
proposal)". **Not run on the agent sets:** they are not on this machine. **No time is claimed.**

One count on made-up runs: `the_text_that_is_left_in_the_index_after_the_merges` (`tests/pack_job.rs`,
`--nocapture`). 96 traces, pieces on, 4 packs, each after the newest round is left live.

| moment | bytes of whole text packed so far | dead documents in the index | bytes of their stored text |
|---|---|---|---|
| after pack 1 and the commits that follow | 498,244 | 80 | 245,533 |
| after pack 2 | 1,821,673 | 183 | 628,626 |
| after pack 3 | 2,936,232 | 0 | 0 |
| after pack 4, the end | 4,203,389 | 189 | 560,020 |

- **At the end: 13.3%** (560,020 of 4,203,389). That is over the proposed 10%.
- **Why it moves.** A segment with no live document goes at the commit. A segment under one third dead stays as
  it is (`merge.rs`). After pack 3 a merge wrote the dead documents away; after pack 4 none did yet.
- **What the number is.** Stored text of dead documents (own pieces, with pieces on) over WHOLE text packed. The
  two are not the same measure of bytes. A small store has few and small segments.
- After `purge_deleted` the count is 0 (the same test).

### The planted bugs

`python3 results/pack-gate5/plant.py <scratch folder>` plants each bug alone in a worktree of its own and runs the
pack tests of gates 3 and 5 and the unit test of `bulk.rs` (the race test with 4 seeds). Result:
`results/pack-gate5/planted.json`. **45 of 47 caught.**

| # | the bug | in | tests that fail |
|---|---|---|---|
| 1 | a write to a candidate does not cancel the job | `publish.rs` | 3 tests, with `every_touch_of_a_candidate_cancels_the_job` |
| 2 | a delete of a candidate trace does not cancel the job | `store.rs` | 2 tests, with `every_touch_of_a_candidate_cancels_the_job` |
| 3 | a delete of traces that takes a candidate does not cancel the job | `delete.rs` | `every_touch_of_a_candidate_cancels_the_job` |
| 4 | a drop by time does not cancel the job | `store.rs` | `every_touch_of_a_candidate_cancels_the_job` |
| 5 | a purge does not cancel the job | `delete.rs` | 2 tests, with `every_touch_of_a_candidate_cancels_the_job` |
| 6 | a rebuild of an hour does not cancel the job | `store.rs` | **none** |
| 7 | the watch takes a candidate with a write that waits for a commit | `publish.rs` | `a_trace_with_a_write_that_waits_or_that_came_lately_is_no_candidate` |
| 8 | the watch takes a candidate with a write in the quiet time | `publish.rs` | `a_trace_with_a_write_that_waits_or_that_came_lately_is_no_candidate` |
| 9 | the writer watches the candidates of a snapshot that is not the last | `publish.rs` | 2 tests, with `a_commit_between_the_snapshot_and_the_watch_makes_the_job_read_again` |
| 10 | the publish does not look if a candidate was touched | `publish.rs` | 3 tests, with `every_touch_of_a_candidate_cancels_the_job` |
| 11 | the publish does not commit first what waits | `publish.rs` | 2 tests, with `a_stop_of_the_process_at_each_step_of_a_job_and_of_its_publish` |
| 12 | the delete of the swap takes the packed documents of the traces too | `publish.rs` | 5 tests, with `every_reader_gives_the_bytes_of_the_control` |
| 13 | the delete of the swap takes the traces that are not in the pack | `publish.rs` | 43 tests, with `a_commit_between_the_snapshot_and_the_watch_makes_the_job_read_again` |
| 14 | the swap leaves out the ready segment | `publish.rs` | 42 tests, with `a_commit_between_the_snapshot_and_the_watch_makes_the_job_read_again` |
| 15 | the swap leaves the tables of the packed traces in the cache | `publish.rs` | 6 tests, with `a_packed_span_that_is_replaced` |
| 16 | the commit of the swap does not name the pack | `publish.rs` | 30 tests, with `a_commit_between_the_snapshot_and_the_watch_makes_the_job_read_again` |
| 17 | the next pack takes the id of the pack before | `publish.rs` | 14 tests, with `a_pack_has_a_least_size_and_is_closed_at_its_size` |
| 18 | the snapshot after the swap has the packs of before | `publish.rs` | 37 tests, with `a_commit_between_the_snapshot_and_the_watch_makes_the_job_read_again` |
| 19 | the open leaves the files of packs/ that no commit names | `publish.rs` | 2 tests, with `a_stop_of_the_process_at_each_step_of_a_job_and_of_its_publish` |
| 20 | the open removes the pack that the commit names | `publish.rs` | 7 tests, with `a_stop_of_the_process_at_each_step_of_a_job_and_of_its_publish` |
| 21 | the open does not clean packs/ | `store.rs` | 2 tests, with `a_stop_of_the_process_at_each_step_of_a_job_and_of_its_publish` |
| 22 | a ready segment is no group of its own: an old delete reaches it | `bulk.rs` | `a_ready_segment_is_not_reached_by_a_delete_that_came_before_it` |
| 23 | a store with packs pushes plain deletes | `store.rs` | **none** |
| 24 | a trace with a span after the cutoff is a candidate | `pack_job.rs` | 2 tests, with `only_a_trace_whose_every_span_is_old_is_a_candidate` |
| 25 | a packed document is read and packed again | `pack_job.rs` | 15 tests, with `a_pack_has_a_least_size_and_is_closed_at_its_size` |
| 26 | the candidates are not the oldest first | `pack_job.rs` | 4 tests, with `a_pack_has_a_least_size_and_is_closed_at_its_size` |
| 27 | a trace over a limit is read again by every job | `pack_job.rs` | 2 tests, with `a_trace_over_a_limit_stays_live_and_is_counted` |
| 28 | a pack is never closed | `pack_job.rs` | `a_pack_has_a_least_size_and_is_closed_at_its_size` |
| 29 | a pack under the least size is made | `pack_job.rs` | `a_pack_has_a_least_size_and_is_closed_at_its_size` |
| 30 | a job starts with no room on the volume | `pack_job.rs` | `a_job_does_not_start_without_room_on_the_volume` |
| 31 | the job reads the own pieces of a text only | `pack_job.rs` | 35 tests, with `a_commit_between_the_snapshot_and_the_watch_makes_the_job_read_again` |
| 32 | a document that cannot be read is left out of its trace, and the trace is packed | `pack_job.rs` | `step_02_a_trace_with_a_piece_that_has_no_live_owner_stays_live` |
| 33 | the row of a text is the row of the output alone | `pack_job.rs` | 44 tests, with `a_commit_between_the_snapshot_and_the_watch_makes_the_job_read_again` |
| 34 | two documents of a trace get the row of each other | `pack_job.rs` | 44 tests, with `a_commit_between_the_snapshot_and_the_watch_makes_the_job_read_again` |
| 35 | the document of a packed span has the pack id of the pack before | `pack_job.rs` | 15 tests, with `a_pack_has_a_least_size_and_is_closed_at_its_size` |
| 36 | the check of the file is left out (5.3, steps 1 to 5) | `pack_job.rs` | `a_job_whose_check_fails_publishes_nothing` |
| 37 | the check of the documents is left out (5.3, step 6) | `pack_job.rs` | `a_job_whose_check_fails_publishes_nothing` |
| 38 | step 6 takes two documents that name one row | `pack_job.rs` | `a_job_whose_check_fails_publishes_nothing` |
| 39 | step 6 does not compare the facts of a document with its source | `pack_job.rs` | `a_job_whose_check_fails_publishes_nothing` |
| 40 | step 6 takes a document of another pack | `pack_job.rs` | `a_job_whose_check_fails_publishes_nothing` |
| 41 | step 6 does not look for words of a text in the new segment | `pack_job.rs` | `a_job_whose_check_fails_publishes_nothing` |
| 42 | step 6 does not look for pieces in the new segment | `pack_job.rs` | `a_job_whose_check_fails_publishes_nothing` |
| 43 | step 6 leaves the columns out of the facts | `pack_job.rs` | `a_job_whose_check_fails_publishes_nothing` |
| 44 | a job that does not publish leaves its files in packs/ | `pack_job.rs` | 8 tests, with `a_job_whose_check_fails_publishes_nothing` |
| 45 | a job that has ended keeps the watch of the writer | `pack_job.rs` | 5 tests, with `a_job_whose_check_fails_publishes_nothing` |
| 46 | the status counts a dead row as live | `pack_job.rs` | 2 tests, with `step_07_a_packed_span_that_is_replaced` |
| 47 | the status does not count a job that was cancelled | `pack_job.rs` | `step_04_a_write_after_the_snapshot_cancels_the_job` |

- **Bug 6 is not caught, and cannot be alone.** A rebuild writes only an hour of a trace that has a write in the
  same commit. That write cancels the job first (bug 1). The call in the rebuild is a second guard.
- **Bug 23 is not caught in a store.** The commit of step 1 of the swap keeps an old delete from the ready segment
  by itself. The second guard is proved in `bulk.rs`, where bug 22 fails the unit test. Nothing tests that the
  store turns the second guard on.
- **Two bugs were not caught at first:** 40 (step 6 takes a document of another pack) and 43 (step 6 leaves the
  columns out). No test made such a document. Two wrong documents came from it (`publish_wrong` 108 and 109).
- **Two runs.** 44 bugs ran on `5162faf8`. Bugs 35, 40 and 43 ran again on `e72fdb68`. On `e72fdb68` every bug
  still has its one place (`CHECK=1`).
- **Bugs caught by one test only:** see the table. Each such test is the only guard of its rule.

### The decisions

The table "Decisions" above, D-pack-5-1 to D-pack-5-20. No number of `docs/PLAN.md` or `docs/FINDINGS.md` is taken.
Four places where the design page says something else, or could say more:

- **6.2, step 1** names `of_trace` for the read of the job. Taken: the mode with a cache (D-pack-5-5), because
  `of_trace` holds every document of a trace. (main has no `of_trace` any more: `get_trace` is `read_trace`. The
  job reads with `Texts::new` and `Owners::Commit`, `review/pack-int2.md`.)
- **5.2, step 1** says "it gives the writer the numbers". It does not say what happens when a commit comes between
  the snapshot and that message. Taken: the writer refuses a snapshot that is not its last (D-pack-5-2). A test
  showed the lost text without it (`a_commit_between_the_snapshot_and_the_watch_makes_the_job_read_again`).
- **5.3, step 6** says "the facts of its source, and its own row". Taken: also no word of a text and no piece in
  the new segment (D-pack-5-8).
- **5.1** says "this process saw no write for one hour". So a new process packs at once. That is the design; a
  store that is opened and closed often has no quiet time.

### Changes in the files of other builders

| file | change | why |
|---|---|---|
| `src/owners.rs` | none | |
| `src/packs.rs` (the kept frames) | none | |
| `src/pack/` | none | `search.rs` came with the merge of `claude/pack-int`, not changed |
| `src/bulk.rs` | `always`, `wrap_always`, `delete_before_ready`, `add_ready`, one unit test | the ready segment and the old delete |
| `src/store/delete.rs` | two calls of a touch, behind the feature | a delete of traces and a purge cancel a job |
| `tests/model.rs` | `Cfg::packs`, `model_packs`, and the two copy helpers copy `packs/` | the model test with packs |
| `tests/pack_docs.rs`, `tests/pack_rule.rs` | none | `testing::publish_packs` is one job now, and commits first |
| `crates/core/AGENTS.md`, `docs/agents/commands.md` | one pointer, five commands | |

### What is NOT done

- **The search of packs in a store** (gate 6b). A text condition finds live spans only. Inside `not` a packed
  span counts as a span with no such text: a wrong count. A delete by a filter with a text takes the wrong traces.
  So `model_packs` asks no text condition and deletes by no such filter.
- **The times.** The p99 of writes during a publish; the time of a job and of its check: not run.
- **The agent sets.** The text left after the merges, and the segments that cover one moment after 20 packs: not
  run. No real data set was read.
- **The memory of the job.** Not counted. The job holds the facts of one trace, a segment writer with 64 MiB, and
  what the pack writer of gate 2 holds. The bound of 512 MiB is not proved for the job.
- **A low priority.** The thread has the priority of every other thread.
- **Room on the disk.** The job asks while it writes (D-pack-5-25). The read that only counts new text (`weigh`) does
  not ask: its file has at most the least size and one trace.
- **The candidates of a huge store.** One job walks the columns of every segment, up to four times, each minute. The
  memory has a bound now (D-pack-5-24). The time was not measured.
- **A close during the write of a pack file or during its check** waits for that step.
- **A pack with no live row** stays in the commit. Dead rows are never removed (gate 8). `rows_emptied` is 0.
- **Copies** (gate 9): backup, `CommitPoint::files`, S3, `disk_bytes`, the upgrade in place. `model_packs` leaves
  out the rebuild of the whole store and the copy of a commit point.
- **The status** has no public call and no route of the server. The option has no flag `--pack-after`. (Done at
  gate 10: `Store::pack_status()`, `packs` in `GET /v1/storage`, `--pack-after 7d`.)
- **The whole runs on the last commit.** See "Which code" above.
- **Not run here:** the S3 tests (no MinIO), the Node and Python packages, `bench/magpie/run.sh`, the crash test
  (`magpie-stress`), a debug build, the suites with `test-record-blocks` and with the generation layout.
- **Linear and the pictures.** The ticket was not written to (the tool did not connect, and the task says to
  contact nobody). `docs/img/architecture.py` is not changed: no part of the product changed its status.

### What the next builders must know

**Everybody.**

- A snapshot can get a pack at any commit now, also while a query runs. Take the searcher and its packs together
  (`Store::spans`), as gate 3 says.
- A new way to change a span document needs its touch (the first fact of "Facts of the code").
- `model_packs` is the place for a new rule with packs: take out its two limits (no text, no rebuild of the whole
  store) when your gate makes them right.

**Gate 6b and gate 7 (search).**

- DONE in the join (`review/pack-int2.md`): `step_12_..` is now `step_12_a_text_condition_reads_a_packed_span`
  and holds the counts of the control. Gate 6b had changed the test of gate 3 already.
- In `tests/model.rs`: remove `asks_text` from `run_case` and from `apply_delete`, and the skip of
  `check_cut_needles`. Then every text query and every delete by a filter of the model runs on packs.
- The thread of the jobs publishes while a search runs. The race test has no text query: add them there.
- A store can have many small packs: the race test made about 70 in each store. `PACK_THREAD` sets the size.

**Gate 8 (purge and again).**

- A purge cancels the job at its first round (`pack_cancel`). It does not wait for the job to end: the watch is
  cancelled, and the job stops at its next look. A publish after that look is refused by step 2 of the swap.
- A pack that is made again needs a commit that names the new file BEFORE the next open of a writer:
  `clean_packs` removes every file of `packs/` that the last commit does not name.
- The old file of a pack that a commit let go is removed by the same clean-up at the next open. Nothing removes
  it while the store is open.
- The live rows of a pack are counted in `Ctx::status`, kept by (segment, its delete number). The dead rows are
  the rows less those. `step_11_..` holds "the dead rows stay": change it.
- A swap leaves the old documents dead in their segments, with their texts, until a merge. The purge of today
  removes them (the same test).

**Gate 9 (copies).**

- Copy the files that the commit names, and nothing else of `packs/`. A job has temporary files and folders
  there: `<name>.source.tmp`, `pack-*.tmp/`, `pack-check-*.tmp/`. They hold text of users.
- A pack file is whole and flushed before the commit that names it, and it never changes after.
- The swap commit changes `meta.json` of the span index alone, at the write-log number of the commit before. An
  uploader that tells commits apart by that number alone misses it.
- The upgrade in place refuses a packed span (gate 3). `model_packs` leaves the rebuild of a whole store out at
  two places in `tests/model.rs`: put them back.
- The copy helpers of `tests/model.rs` (`crash_copy`, `copy_dir`) copy `packs/` now. They copy every file of it,
  also a temporary one, as a stop of the process leaves it.
