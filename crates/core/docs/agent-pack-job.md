# The tight pack, gate 5: the job and the publish (ANU-157)

Read `pack-design.md` first: sections 5, 6, 9, 11 and 13. Then `agent-pack-docs.md` (gate 3) and `pack-join-fixes.md`.
This page has what gate 5 builds, its decisions, the facts of its code, and at its end the Report.

All of it is only in a build with the test feature `test-next-format`. The option is off. A normal build has no
line of it.

## What gate 5 builds

| part | what | where |
|---|---|---|
| candidates | the traces that a job may pack (5.1) | `store/pack_job.rs` (`candidates`), `store/publish.rs` (`Writer::pack_watch`) |
| the job | one pack from one snapshot, on a thread of its own (5.2) | `store/pack_job.rs` (`run`, `job`, `thread`) |
| the touched rule | a touch of a candidate cancels the job (5.2) | `store/publish.rs` (`Watch`, `Writer::pack_touch` and its sisters) |
| the check | steps 1 to 5 of 5.3 against the texts that the job read, and step 6 | `pack/check.rs` (gate 2), `store/pack_job.rs` (`check_segment`, `Facts`) |
| the swap | one delete, one ready segment, one commit of the span index (5.4) | `store/publish.rs` (`Writer::pack_publish`), `bulk.rs` (`add_ready`) |
| the clean-up | at the open of a writer, each file of `packs/` that no commit names goes (5.5) | `store/publish.rs` (`clean_packs`) |
| the status | packs, bytes, rows, jobs, the last error (section 11) | `store/pack_job.rs` (`Ctx::status`), `testing::pack_status` |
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

A job that does not publish removes its pack file and its temporary files. Its segment is in no commit: Tantivy
removes its files at the next commit, and an open removes them first (`remove_unfinished`).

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
| D-pack-5-1 | Where is `Options::pack_after`? | A field that only a build with `test-next-format` has | A normal build must not change. Gate 10 makes the public option |
| D-pack-5-2 | Who finds the candidates? | The job, in its own snapshot. The writer confirms: "this is the snapshot I show, and I have no later one" (`SearcherGeneration::generation_id`) | The job never holds the writer (5.2). A stale snapshot is taken again, up to 8 times |
| D-pack-5-3 | What does the writer watch? | The numbers AND the ids of the candidates | `delete_trace` knows only the id. Writes and deletes by a filter know the number |
| D-pack-5-4 | "No write for one hour" (5.1) | The writer keeps the time of the last write of each trace number, in memory. A write that waits for a commit is seen in `pending` | The design says "this process saw". A new process knows no write: a trace is a candidate at once |
| D-pack-5-5 | The job reads with which mode of `Texts`? | `Texts::new` with the cache of a rebuild (32 MiB), not `of_trace` | `of_trace` holds every document of a trace until all are read. With pieces off, a trace can have 1 GiB. The bytes are the same (test of step 1) |
| D-pack-5-6 | How are the texts read once? | The job writes them to `packs/<name>.source.tmp`. The check reads its source from there | Gate 3 read each text three times. The file goes when the job ends |
| D-pack-5-7 | The form of step 6 | A 128-bit hash of the facts of each source document, made at the read. The same walk over each document of the new segment | No second read of the sources. The walk reads the schema by itself and does not use `facts_document` |
| D-pack-5-8 | What step 6 asks | One document for each row and one row for each document; the pack id; the facts; no word of a text field; no value in a column of pieces | "Each document names its own row" alone does not see a stray word or a stray piece |
| D-pack-5-9 | The order of the documents in the segment | The order of the rows. The check asks for a one-to-one match, not for the order | A store with `cluster_by_trace` sorts a segment at its end |
| D-pack-5-10 | The old delete (5.4, the trap) | Both guards: the commit of step 1, and the proposal: the segment is a group of its own in `born`, and in a format with packs EVERY delete of the span index is a `Before` | The commit rule is a detail of Tantivy. The second guard does not need it (unit test in `bulk.rs`) |
| D-pack-5-11 | The id of a pack | Given at the watch: `next_pack`. A job that does not publish gives it back | The file holds its id. No commit ever named the id of a job that did not publish |
| D-pack-5-12 | A trace over a limit, or with a text that cannot be read | It stays live. The job keeps (number, count of its documents that are not packed) in memory. It is no candidate again until that count changes | Else every job reads it again |
| D-pack-5-13 | Too little text for a pack | No pack. The next job of the thread reads nothing while the count of candidates is the same | Else a small store reads all its old texts every minute |
| D-pack-5-14 | The order of the candidates | By the start of the first document that is not packed, then by number. At most 65,536 in one job | "The oldest come first" (5.1). The limit bounds the list that the writer watches |
| D-pack-5-15 | The clean-up at the open | Every file AND folder of `packs/` that the commit does not name. A name that cannot be removed is an error of the open | The pack writer and the check make folders there. Such a file holds text of users (as D106 for the spool) |
| D-pack-5-16 | The status | `testing::pack_status` only. No public call, no server route | No public API changes before gate 10 |
| D-pack-5-17 | A drop, a purge | A drop that drops a span cancels. A purge cancels at its first round. A delete of traces cancels when it takes a candidate | 5.2 and section 9, step 1 |
| D-pack-5-18 | The thread | One thread `magpie-pack` for a store with the option. A job every 60 s. No priority is set | The standard library has no thread priority. "Low priority" is not built |
| D-pack-5-19 | Free disk before a job (section 11) | The job asks `Space::low`: the reserve and what waits. Not the size of its own files | That size is not known before the read |
| D-pack-5-20 | `testing::publish_packs` of gate 3 | Kept, as one job of chosen traces with no cutoff, no quiet time and no least size. It commits first | The tests of gate 3 run on the real job now |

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

GATE 5 PARTLY 6cf77a6e

**This is the report of a run that is not at its end.** The code and the tests are pushed. The four whole runs,
the planted bugs and the last counts are in work: the lines below say "in work" where a number is not there yet.

### The base

The branch `claude/pack-int` was not there two hours after the start. So the base is the one that the task names for
that case: `claude/pack-gate3` with `claude/pack-join-fixes` merged in (commit `462126e2`, no conflict). The search
of gate 6a (`src/pack/search.rs`) is NOT in this branch.

### What is built

Every row of "What gate 5 builds" above. The tests: `tests/pack_job.rs` (28), `tests/pack_job_check.rs` (1),
`tests/pack_job_stops.rs` (2), `tests/pack_job_race.rs` (1), `model_packs` in `tests/model.rs`, one unit test in
`bulk.rs`. The 16 tests of gate 3 run on the real job.

### Test counts

One machine: a cloud container with 4 CPUs, as root. `--release --no-fail-fast -- --test-threads=4`, on the code of
`6cf77a6e`. Counts, no times. The 2 failures of each row are the known tests of `tests/upgrade.rs` that fail for root.

| mode | passed | failed | ignored |
|---|---|---|---|
| normal build, pieces on | 1,097 | 2 | 60 |
| normal build, `--features pieces-off-default` | 1,097 | 2 | 60 |
| `--features test-next-format`, pieces on | 1,147 | 2 | 60 |
| `--features test-next-format,pieces-off-default` | in work | | |
| `cargo test --release -p magpie-server` | in work | | |

### Planted bugs

In work: `python3 results/pack-gate5/plant.py <scratch folder>`, 47 bugs.

### What is NOT done

- The search of packs in a store (gate 6b): a text condition does not find a packed span, and inside `not` it
  counts one as a span with no such text. `step_12_a_text_condition_does_not_read_a_packed_span_yet` holds that.
- No time is measured. The p99 of writes during a publish: not run.
- The purge of a pack (gate 8), copies of a store (gate 9).
