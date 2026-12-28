# The tight pack, gate 8: purge, packs made again, drops (ANU-157)

Read `pack-design.md` first: 3.12, 3.14, sections 5, 6, 9, 11 and 13. Then `agent-pack-docs.md` (gate 3) and
`agent-pack-job.md` (gate 5). This page has what gate 8 builds, its decisions, the facts of its code, and at its
end the Report.

All of it is only in a build with the test feature `test-next-format`. A normal build writes the bytes of before.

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
2. The merges of before: no segment has a dead document. The copies that a swap left go here too.
3. Every pack with a dead row is made again. A pack with no live row leaves, with no new file.
4. One commit names the new generations. The old files go.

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
| D-pack-8-11 | A pack that cannot be made again in a purge | The purge fails with its error. The old file stays named | A purge that says "done" with the text on disk would be a lie |
| D-pack-8-12 | Which tokenizer numbers are read? | A lower number is read, a higher one refused | 3.12: an old number. A higher one is of a later build |
| D-pack-8-13 | What "no list" means in the search | Every row inside is MAY, none is SURE: the text of each row says | The answer is exact. Only the work grows |
| D-pack-8-14 | Who makes an old pack again? | The rule of the background. A purge only when it has a dead row | 3.12: "in the background" |
| D-pack-8-15 | When does the background look? | After each job of the thread, one round for every pack that is due | One thread, one pack work at a time (5.2) |
| D-pack-8-16 | What the rule reads | The footer of each pack (rows, tokenizer) and the kept counts of live rows by segment | It must not load 200 packs or read every packed row each minute |
| D-pack-8-17 | `PurgeReport` and the status | New fields only in the test format | No public API changes before gate 10 (D-pack-5-16) |
| D-pack-8-18 | A drop that an open finishes (`finish_drop`) | It lets no pack go. The next round or purge does | The repair knows the cutoff alone. A named pack with no live row is read by nobody |
| D-pack-8-19 | The test number of "an older tokenizer" | `TOKENIZER - 1`, written by a test switch of the pack writer | No build ever wrote another number. The reader's rule is "lower" |

## Facts of the code, for whoever changes it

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

GATE 8 PARTLY 78ecdf65

Gate 8 is built on the branch `claude/pack-gate8`, in the test format only. Its stop rule is the planted text in
any file: no test found it. It is PARTLY and not DONE for the reasons of "What is NOT done", first of all:

- **The base did not move.** `origin/claude/pack-int2` was still `b9e128e4` at the end: the merge of `main` (its
  stage 2) is not in it, so it is not in this branch.
- **No time is measured**, by the rules of the task: not the time of a pack that is made again, not of a purge.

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
| `tests/pack_purge.rs` | 6 | the stop rule after a delete and a replace; a drop; the rule of a third; an older tokenizer; readers over a purge; a purge next to a job at 5 steps |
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

**The races, one run** (the test prints them): 72 looks at 12 stores; 32 purges next to the jobs; 670 jobs
published, 79 cancelled; 209 packs made again by the thread, 257 let go; 83 pack files read by the last looks.

**The model test, one run:** 23 packs made again by a round of the test, 7 let go, 54 rows emptied; 9 purges of a
store with packs, which made again or removed 6 packs.

### Test counts, in each mode

IN WORK: the four whole modes run now. This part is filled in at the next push.

### The planted bugs

IN WORK: `python3 results/pack-gate8/plant.py <scratch folder>` runs now (26 bugs). This part is filled in at the next push.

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

- **The merge of `main`.** See the top. The four whole modes ran on the base `b9e128e4` with gate 8.
- **Times and memory.** Not measured: a pack made again (zstd 19 in the product shape), its check, a purge with
  many packs. The memory of `remake` is not counted: one frame, the writer, the open old pack.
- **One round makes every due pack before its one commit.** The disk needs room for all new files at once. A
  round asks for the reserve only.
- **A close** waits for the file and the check of the pack that is in work. Between two frames it stops.
- **`pack_after: None`** starts no thread. Then nothing makes packs again but a purge.
- **A drop** reads the pack column of every segment with a packed document. Not kept, not measured.
- **A drop that an open finishes** lets no pack go (D-pack-8-18).
- **A pack that cannot be made again** stops the purge with an error. No test makes such a pack.
- **An old snapshot** keeps the old file open after it is removed. The promise is about the files of the folder.
- **Copies** (gate 9): a backup, a bucket or the old copy of an upgrade made before a purge holds the text.
- **A real older tokenizer** does not exist: the test file has right lists and the number 0. The mask of a frame
  is read by no search today.
- **A loss of power.** Every stop is `abort`: the page cache lives on. The flush of the folder has no test.
- **The model test** still asks no text condition in a case with packs. That switch belongs to gate 7.
- **`Store::disk_bytes`** does not count `packs/` (gate 9). `PurgeReport` has the bytes of the packs apart.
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
