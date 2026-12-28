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

GATE 8 PARTLY (the commit of this page)

The code and the tests of the gate are on the branch `claude/pack-gate8`. The stop rule is the planted text in
any file: no test found it. The Report is filled in at the end of the run; until then it names what is done.

### What is built

| what | state |
|---|---|
| A pack made again from its live rows (3.14) | built |
| The purge of packs inside `purge_deleted` | built |
| The drop of whole packs at the commit of a drop | built |
| The rule of the background: a third dead, an older tokenizer | built |
| A pack of an older tokenizer: read, searched with no list | built |
| The answers of the control at once after a delete, a replace, a drop | tested, no code needed |
