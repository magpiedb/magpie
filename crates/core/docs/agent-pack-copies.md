# The tight pack, gate 9a: the copies of a store in `crates/core` (ANU-157)

Read `pack-design.md` first: 3.12, 3.14, sections 4, 5.4, 5.5, 9, 10, 12 and 13. Then `agent-pack-job.md` (gate 5)
and `agent-pack-purge.md` (gate 8). This page has what gate 9a builds, its decisions, the facts of its code, and at
its end the Report.

All of it is only in a build with the test feature `test-next-format`. A normal build writes the bytes of before.

Gate 9b is the S3 part (`crates/s3`), by another builder on another branch. Nothing of it is here.

## What gate 9a builds

| part | what | where |
|---|---|---|
| the files of a commit | each pack file that the payload names, after the segment files | `store.rs` (`CommitPoint::files`, `CommitPoint::packs`) |
| the backup | it opens and copies the pack files of the commit, into `packs/` of the copy | `backup.rs` (`copy`) |
| the bytes of a store | the two folders and the packs that the snapshot names | `store.rs` (`Store::disk_bytes`) |
| the upgrade: the files | a hard link of each carried pack in the new folder, or a copy | `store/upgrade.rs` (`carry_packs`) |
| the upgrade: the spans | a packed span goes over as facts and two numbers; no text is read | `export.rs` (`Carry`), `store.rs` (`prepare_carry`), `span.rs` (`carried_doc`) |
| the upgrade: the commit | the new store names the carried packs from its first commit | `store.rs` (`Store::open_carrying`) |
| the upgrade: the check | the lines of the facts, the rows, the list of packs, the kept texts | `store/upgrade.rs` (`verify`) |
| the old copy | `packs/` of a store in the root layout belongs to it | `store/upgrade.rs` (`OldCopy::of`) |

## Words

- **Carried pack:** a pack whose file the new folder gets as it is. No row of it is unpacked.
- **Carried span:** a packed span of a carried pack. It goes over with its facts and its two numbers.
- **Kept text:** the first 200 characters of an input or an output, as the summary of a trace keeps them.
- **The control:** the same writes into a store with no packs.

## The files of a commit

`CommitPoint::files` gives the segment files of both indexes, then `packs/<file>` for each pack of the payload.
`CommitPoint::packs` gives (id, generation, file).

- **A name is checked** before it is given: `<id>-<generation>-<16 hex digits>.pack`. Another form is an error.
- **A payload that is not of a store** names no pack. The files are then those of Tantivy, as before.
- **A pack that is made again** has a new name. The commit names the new file, never the old one.

## The backup

Nothing of its order changed. It reads both `meta.json`, opens EVERY file that they name, then copies.

- **A pack file that is gone at its open** is like a segment file that is gone: the backup reads `meta.json` again.
- **A pack file that goes during the copy** stays readable: the backup holds it open.
- **Only the named files** are copied. A file of a job in work is never in the copy.
- **`packs/` of the copy** is made only when the commit names a pack. It is flushed before the record is written.
- **Tantivy's list** (`.managed.json`) of the copy names no pack: Tantivy must never remove one.

## The bytes of a store

`Store::disk_bytes` is the files of the two folders, the write log, and the packs that the snapshot names.

- **A named pack** counts with the length that the commit says. The open checked that the file has this length.
- **Files in work are NOT counted:** the temporary files of a job, a new generation that no commit names yet, an
  old generation that waits for its removal.
- **A store on folders** (`open_on`) counts the files of the commit that it shows, with its packs.

## The upgrade in place, step by step

The steps of `store/upgrade.rs` with packs. A source with no pack runs the steps of before, with no new one.

1. **Inspect.** The source opens its packs as files: a lost file or a wrong length stops here. The footer of each
   carried pack is read once.
2. **Prepare.** The new folder, empty.
3. **Carry the packs** (`carry-packs`). `gen-N+1/packs/` gets a hard link of each carried file, or a copy. A copy
   is flushed. Then the folder is flushed.
4. **Build.** The build store opens with the list of the carried packs and the id of the next pack. Each carried
   span is written as facts with its two numbers.
5. **Verify.** The new generation is walked as the source was. Then the list of packs and the kept texts.
6. **The tail, the publish.** As before. The open that applies the tail finds the packs in its payload.

A failure before the rename of the record removes the new folder with its links. The source is not changed.

## A carried span, from the source to the new document

- **The walk** (`Export::carrying`) gives a packed document of a carried pack as `Entry::Carried`: the span with
  both texts empty, the pack id, the row, and "has an input", "has an output" from the columns.
- **Its line** for the sums is the line of those facts, then `pack row has_input has_output`.
- **The build store** (`Store::prepare_carry`) makes the normal document of that span. Then it sets the two flags
  as the source had them and adds `pk_pack` and `pk_row`.
- **The writer thread** treats it as every span of a replay: the number of its trace, the summary, the saved sums.

So a carried document has no text field and no field of pieces. Rule I4 holds by the way it is made.

## The kept texts of a summary

A summary keeps the first 200 characters of one input and of one output of its trace. The writer needs them for
a span that it writes, and a carried span comes with no text.

- **The source has them.** Its summary of the trace keeps both texts and names the span of each. A carried span
  with that span id gets the text. No row is read.
- **A source that stopped between its two commits** has summaries that are not those of its spans. Then each
  carried span gets the first characters of its row, read from the pack.
- **The check.** With texts from the summaries, `verify` compares the two kept texts of every trace of the new
  generation with the source. Another text refuses the upgrade.

**Why the span id is enough.** A copy of that id with another start gets the text too, and is not chosen: the
rule takes the same copy as in the source. Copies with one start are chosen by their texts, and the least text is
the one that the summary kept.

## A pack that is not carried

`carried_packs` says which packs go over as files. A pack is carried when a live document names it and this
build keeps its format.

- **A pack with no live row** stays behind. The new store does not name it. The old copy keeps the file.
- **A pack of a format that the build does not keep:** its rows are read through the pack and written as live
  spans, with their texts. A later job packs them again.
- **Today the build has one format.** So the second case is reached only by `testing::UPGRADE_UNPACK`.
- **The id of the next pack** goes over in every case. No id is used twice in one store.

## Undo, finalize, purge

Each folder has a name of its own for a pack file. Removing one name leaves the other.

- **Undo** puts the old record back and removes the new folder. The old folder has its packs and its generations
  of then. A text purged since is back, as gate 8 said.
- **Finalize** removes the old copy. For a store whose old files are in the store folder itself, that is `packs/`
  there too.
- **A purge in the new folder** removes the old copy first, then makes its packs again as new files.
- **A pack made again in the new folder** by a round removes the link there. The old folder keeps its file.

## Decisions

| id | the question | taken | why |
|---|---|---|---|
| D-pack-9a-1 | Where do the packs stand in `CommitPoint::files`? | After the segment files, as `packs/<file>` | A caller that copies the list in order has the files of `meta.json` first, as before |
| D-pack-9a-2 | A caller needs the id and the generation | A second call, `CommitPoint::packs` | `files` gives paths. The S3 part needs (id, generation, file) |
| D-pack-9a-3 | A payload that cannot be read as a store's | No pack, no error | `files` never read the payload before. A normal build must not get a new error |
| D-pack-9a-4 | What does `disk_bytes` count in `packs/`? | The named files, by the length in the commit | A file in work comes and goes inside one job. The status of the packs has their bytes too |
| D-pack-9a-5 | How does a packed span reach the new store? | Through the write path of the build store, as a span with no text | The summaries, the saved sums and the session rows come from the facts, as for every span |
| D-pack-9a-6 | Where do the kept texts of a summary come from? | From the summary of the source. From the rows only when the source stopped between its commits | "No text is read." A read of the rows unpacks nearly every frame of every pack |
| D-pack-9a-7 | Who sees a kept text that is wrong? | `verify`: the kept texts of every trace, source against new | A build with another rule for the previews must fail loudly, not publish another text |
| D-pack-9a-8 | Which packs are carried? | Those that a live document names | Nothing reads a pack with no live row. A round would let it go anyway (D-pack-8-4) |
| D-pack-9a-9 | "A format that the build does not know" | A rule in `carried_packs`, with a test switch in its place | One format exists. A file that the reader refuses cannot be read into live spans either |
| D-pack-9a-10 | A link or a copy? | A hard link. A copy after ANY error of the link | The reasons differ by system: another volume, a file system with no links, a limit of links |
| D-pack-9a-11 | The room for the packs | Asked only before the first copy | A link takes no room. The upgrade cannot try a link before it may write |
| D-pack-9a-12 | When are the files carried? | Before the build store opens, as a step of its own | The open of a writer removes each file of `packs/` that its commit does not name |
| D-pack-9a-13 | How does the build store know the packs? | `Store::open_carrying`: a new store that starts with a list | No commit of it may lack the list: a stop after any commit leaves a store that opens |
| D-pack-9a-14 | What does `verify` compare of a pack? | The list (generation, file, length, checksum, emptied rows) and the next id | The file is the same file, or a copy with its length. A reader checks the footer at the first read |
| D-pack-9a-15 | The step list of a store with no pack | The same as before | `carry-packs` runs only with a carried pack. The tests of the old steps count them |
| D-pack-9a-16 | The counts of an upgrade with packs | `testing::UPGRADE_PACKS`, no field of `UpgradeReport` | No public API changes before gate 10 (D-pack-5-16) |
| D-pack-9a-17 | `packs/` in the old copy | Only in a build with packs | A normal build passed over a folder of that name. It still does |
| D-pack-9a-18 | A pack that is not carried and the threads of the walk | One thread | Its rows are read through one reader of packs, in the order of the walk. As for a store with pieces |

## Facts of the code, for whoever changes it

- **`CommitPoint::files` is used by other crates** (`crates/s3`, the bench). In the test format they now get
  `packs/` names. A caller that takes only names of one form must take this form too, or skip it on purpose.
- **A new kind of file of a store** goes into `CommitPoint::files`. The backup copies exactly that list.
- **`Named` goes over whole** in `open_carrying`. A new field of `Named` is carried with no change here.
- **The build store must never open without its list** once the links are made: its open would remove them
  (`publish::clean_packs`).
- **A carried span must have both texts empty.** `prepare_carry` refuses one with a text.
- **`Entry::Carried` has a line of its own.** A change of that line changes both walks alike. So a test must hold
  what the line compares (`an_upgrade_refuses_a_carried_span_that_names_another_row`).
- **`Rows::part` has no reader of packs** (the walk on several threads). It refuses a packed row whose pack is not
  carried. `Workers::of` gives one thread in that case.
- **A step that changes which span gives a preview** must make `Source::summary_texts` return None, so that the
  rows are read. Else `verify` refuses every store with packs.
- **The test doors:** `testing::UPGRADE_UNPACK` (packs that are not carried), `UPGRADE_NO_LINKS` (a copy),
  `UPGRADE_PACKS` (six counts of the last upgrade), `UPGRADE_PART_ROWS` (small parts of the walk),
  `UPGRADE_CHANGE` 3 (a carried span with a wrong row), `BACKUP_READ` (a call between the read and the opens).
- **`UPGRADE_UNPACK`, `UPGRADE_NO_LINKS` and `UPGRADE_PACKS` are for the whole process.** A test that sets or
  reads one takes the lock of its file (`alone`).

## Report

GATE 9A PARTLY f473fe6b

The code and the tests of every part are on the branch. PARTLY: the planted bugs and the four whole modes are
running, and their counts are not written here yet.

### What is NOT done

- **The planted bugs:** running.
- **The four whole modes:** running.
