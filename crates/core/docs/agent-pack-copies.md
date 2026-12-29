# The tight pack, gate 9a: the copies of a store in `crates/core` (ANU-157)

Read `pack-design.md` first: 3.12, 3.14, sections 4, 5.4, 5.5, 9, 10, 12 and 13. Then `agent-pack-job.md` (gate 5)
and `agent-pack-purge.md` (gate 8). This page has what gate 9a builds, its decisions, the facts of its code, and at
its end the Report.

Gate 9a built all of it in the test format (the feature `test-next-format`). Since the format step (gate 10) it is
in every build, and packs are off by default.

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
- **A payload that cannot be read** is an error of both calls: a copy without its packs must not pass in silence. Since the
  format step that is so in every build.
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

**Where the span id is enough.** With one live copy of a span id, the id names the copy that gave the text. So no
row is read.

**Where it is not: several live copies of one id** (made with `write`). The kept input can be of one copy and the
kept output of another. Copies with the same facts are chosen by the PAIR of their texts. So a text of another copy
in the pair changes the choice, and `verify` refuses the upgrade.

- **What the upgrade does:** when a preview is of a span id with more than one live copy, each carried copy of that id
  gets the first characters of its own row, read from the pack.
- **The cost:** one look in the span index for each preview of a trace with carried spans, and those rows. Not timed.

## A pack that is not carried

`carried_packs` says which packs go over as files. A pack is carried when a live document names it and this
build keeps its format.

- **A pack with no live row** stays behind. The new store does not name it. The old copy keeps the file.
- **A pack of a format that the build does not keep:** its rows are read through the pack and written as live
  spans, with their texts. A later job packs them again.
- **Today the build has one format.** So the second case is reached only by `testing::UPGRADE_UNPACK`.
- **The id of the next pack** goes over in every case. No id is used twice in one store.
- **A store with packs before and no live span** upgrades too: no pack goes over, the next id does. `verify` asks
  for the source's list and next id in every case.
- **A source between its two commits** counts the spans of its last whole commit. A pack that its drop or delete
  empties is carried with no live row. A round or a purge lets it go.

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
| D-pack-9a-3 | A payload that cannot be read as a store's | An error. At gate 9a only in a build with packs; since the format step in every build | An uploader would get a list that lacks the packs. At gate 9a a normal build had to get no new error |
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
| D-pack-9a-17 | `packs/` in the old copy | At gate 9a only in a build with packs. Since the format step every build has packs | At gate 9a a normal build passed over a folder of that name |
| D-pack-9a-18 | A pack that is not carried and the threads of the walk | One thread | Its rows are read through one reader of packs, in the order of the walk. As for a store with pieces |

## Facts of the code, for whoever changes it

- **`CommitPoint::files` is used by other crates** (`crates/s3`, the bench). They get
  `packs/` names, in every build since the format step. A caller that takes only names of one form must take this form too, or skip it on purpose.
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
- **The source of an upgrade reads rows with `packs::Set::apart`** (D-pack-int4-2): readers of its own, at most 4. It
  takes nothing of the memory account of the searches and never its lane.
- **The test doors:** `testing::UPGRADE_UNPACK` (packs that are not carried), `UPGRADE_NO_LINKS` (a copy),
  `UPGRADE_PACKS` (seven counts of the last upgrade), `UPGRADE_PART_ROWS` (small parts of the walk),
  `UPGRADE_CHANGE` 3 (a carried span with a wrong row) and 4 (with a wrong kept output), `BACKUP_FLUSHED` (what a
  backup flushed, in order), `BACKUP_READ` (a call between the read and the opens).
- **`UPGRADE_UNPACK`, `UPGRADE_NO_LINKS` and `UPGRADE_PACKS` are for the whole process.** A test that sets or
  reads one takes the lock of its file (`alone`).

## What the next gates must know

- **Gate 9b (S3):** `CommitPoint::files` gives `packs/<file>` after the segment files, and `CommitPoint::packs`
  gives (id, generation, file). The names are checked there.
- **A copy from before a purge** holds the old generation with the deleted text. This gate changes nothing of that.
- **Gate 10 (the real format step):** a source of a format with no packs names none, and nothing is carried. The
  step `carry-packs` does not run. Built: the step from format 14 to 15 is a relink (`tests/upgrade_relink.rs`).
- **A later format step** adds its number to `pack::format::SCHEMAS` (3.12). A carried file keeps the number of the
  build that wrote it, and the reader takes every number of the list.
- **A step that changes the tokenizer** needs nothing here: the pack is carried, and the thread makes it again
  (gate 8).
- **The option `pack_after`** is not asked by an upgrade. The new store has the packs of the source, whatever the
  caller says.

## Report

The report is of gate 9a, before the format step (gate 10). Then "the test format" was format 15, the feature
`test-next-format`, and a normal build (format 14) had no packs. Since the format step the normal build is format 15
and has the packs, and every pack test runs in every build.

GATE 9A DONE c532edba

Gate 9a is built on the branch `claude/pack-gate9a`, in the test format only. Its stop rule is a copy that does not
open, or has another text: no test found one. The first line names the last commit of code and tests; this page
came after it.

- **DONE means:** each part of the task is built and has its test against the control, 27 planted bugs are
  caught, and the four whole modes ran.
- **It does not mean** measured or reviewed. See "What is NOT done": no time, no review, and the kept texts of a
  summary are taken on trust from the source, with a check after.
- **The base:** `origin/claude/pack-base3` at `db674a23`. Nothing was merged in since.
- **No file of `crates/s3` and of `crates/server` changed.** `src/packs.rs` did not change at all.

### What is built

| what | where | state |
|---|---|---|
| The files of a commit name each pack (id, generation, file) | `store.rs` (`CommitPoint::files`, `packs`) | built |
| The backup copies the packs of its commit, and reads `meta.json` again when one is gone | `backup.rs` | built. The loop of before does it: one new folder, one flush |
| `Store::disk_bytes` with the named packs | `store.rs` | built |
| The upgrade carries a pack: a hard link, or a copy | `store/upgrade.rs` (`carry_packs`) | built |
| The facts of a packed span go over with their two numbers, and no text is read | `export.rs`, `store.rs` (`prepare_carry`), `span.rs` | built |
| `Named::emptied` and the id of the next pack go over | `store.rs` (`open_carrying`) | built |
| A pack that is not carried: its rows become live spans | `store/upgrade.rs` (`carried_packs`) | built, reached by a test switch only |
| Undo, finalize and the purge of the old copy | `store/upgrade.rs` (`OldCopy::of`) | one line: `packs/` belongs to the old copy |
| A restore of a backup | no new code | tested |
| The list of 3.12 | `pack/format.rs` (`SCHEMAS`), from gate 1 | no new code. Its unit test holds the rule |

### The tests

| file | tests | what they hold |
|---|---|---|
| `tests/pack_copies.rs` | 14 | one test for each row of section 10, and the refusals of an upgrade |
| `tests/pack_copies_stops.rs` | 2, and the child | an upgrade, its undo and its finalize stopped at each step; a source between its two commits |
| `tests/pack_copies_race.rs` | 1 | backups while publishes, rounds of packs made again and purges run |
| `tests/pack_copies_normal.rs` | 1, in a normal build | a payload that cannot be read was no error there. Deleted at the format step: it is an error in every build |
| `tests/pack_copies_edges.rs` | 10, and a child | the repairs after the review: `review/pack-fixes-9a.md` |
| `tests/model.rs` | `model_packs` | changed: its look at a commit point on folders runs with packs too |

**The store of the tests** (`pack_copies_support/common.rs`, `fill`) has two packs: one of generation 1 with
emptied rows, one with a dead row that still has its text. Next to them: a replaced packed span, a second copy of
a packed span, a late live span of a packed trace, deleted traces, and live runs.

**Each read** of `pack_job_support/common.rs` (`reads`) is compared with the control: the export, every trace and
span, pages with previews, lists of traces, sessions, a diff, `why`.

| row of section 10 | test | what it asks |
|---|---|---|
| `CommitPoint::files` | `the_files_of_a_commit_name_each_pack_that_its_payload_names` | the names before and after a pack is made again; five wrong names are errors |
| the backup | `a_backup_has_the_packs_and_a_restore_of_it_gives_every_text` | the named files byte for byte, no file in work, no pack in Tantivy's list |
| a purge between the read and the open | `a_purge_between_the_read_and_the_open_of_a_backup`, `a_pack_made_again_between_..` | the copy has generation 1, and no file of it has the purged text |
| a backup during pack work | `backups_while_publishes_rounds_of_packs_made_again_and_purges_run` | each copy is one state of the store and reads as the control at that state |
| `disk_bytes` | `disk_bytes_is_the_sum_of_the_files_with_the_named_packs` | the sum; files in work not counted; read-only; on folders; after a new generation |
| the upgrade | `an_upgrade_in_place_carries_the_packs` | links and copies; no frame unpacked; the status with its emptied rows; a new pack; undo |
| a pack that is not carried | `a_pack_that_is_not_carried_becomes_live_spans`, `a_pack_with_no_live_row_is_not_carried` | one pack, every pack; the next id |
| the stops | `an_upgrade_with_packs_that_is_stopped_at_each_of_its_steps` | open, reads, rule I4, the files of `packs/`; then the upgrade and the undo |
| undo and purge | `a_purge_after_an_upgrade_..`, `a_finalize_after_an_upgrade_..` | the old packs go; the purged text is in no file under the store folder |
| a restore | in the backup test and in the race test | the copy opens for writing, takes a write, a pack and a purge |

**The stops, one run** (the test prints it): 46 stops with pieces on and off. Each of the 15 steps of an upgrade
with packs, each of the 5 steps of an undo, each of the 3 steps of a finalize.

**The store of the stops** has a tail in its write log: a new run, a delete of a packed trace and a replace of a
packed span. The upgrade applies it in the new folder.

**The races, one run:** 45 copies of 3 stores, 21 different states. 31 copies had packed spans, 18 a pack of a
later generation. The stores made 30 publishes and 12 purges; rounds and purges made or let go 17 packs.

**No text is read:** the stop test asks for 0 frames unpacked. `an_upgrade_in_place_carries_the_packs` lets the
upgrade read the copies of a span id that has several, and no other row. The source between its two commits reads rows, and its test asks for more than 0.

### Test counts, in each mode

One machine: a cloud container with 4 CPUs, as root, Linux. Counts, no times.

`cargo test --release --no-fail-fast -p magpiedb [--features ..] -- --test-threads=4`. The two rows of the test
format have `--target-dir target/test-feature-test-next-format`.

| mode | passed | failed | ignored |
|---|---|---|---|
| normal build, pieces on | 1,156 | 2 | 63 |
| normal build, `--features pieces-off-default` | 1,155 | 3 | 63 |
| `--features test-next-format`, pieces on | 1,289 | 2 | 63 |
| `--features test-next-format,pieces-off-default` | 1,289 | 2 | 63 |

- **The 2 failures** of every mode: `a_cleanup_that_fails_does_not_hide_the_cause` and
  `check_only_reads_and_every_command_removes_a_leftover` of `tests/upgrade.rs`. They fail for root (known).
- **The third failure of the second row:** `word::tests::thousands_of_words`, a unit test that compares two
  times. The planted bugs ran next to it. Alone, the same binary passed 3 times of 3.
- **Which code.** No code of the product changed after `2667fb39`, where the runs began. The two rows of the test
  format ran with the tests of `c532edba`: 14, 2 and 1 tests of the gate, and the child.
- **Against the base:** not compared with a run of `claude/pack-base3`. No such run was made here.
- **`cargo check --workspace --all-targets` passes.** With `--features test-next-format` it passes without the
  two packages (`--exclude magpie-node --exclude magpie-python`), as since gate 5.
- **Other things ran next to the runs:** the planted bugs and builds of this gate. No count changes by that.

### The bytes of a normal build

`results/pack-gate3/bytes.sh <scratch folder> origin/claude/pack-base3`: the same input written by the base and by
this tree, with pieces on and off. Result: `results/pack-gate9a/bytes.txt`.

```
results/pack-gate3/bytes.sh <scratch folder> origin/claude/pack-base3, on commit c532edba of claude/pack-gate9a
same: pieces on: 27 segment files of the span index byte for byte as the base, both payloads, the names of all 58 files, and 2137398 bytes of answers (every trace, session and span)
same: pieces off: 27 segment files of the span index byte for byte as the base, both payloads, the names of all 58 files, and 2137398 bytes of answers (every trace, session and span)
OK: a store written with packs off has the files of the base (db674a23)
```

- **What it proves:** a store written by a normal build of this tree has the files of the base.
- **What it does not prove:** the backup and the upgrade of a normal build. For them the tests of before ran in
  the two normal modes (`tests/backup.rs`, `tests/upgrade.rs`), with no new failure.

### The planted bugs

`python3 results/pack-gate9a/plant.py <scratch folder>` plants each bug alone in a worktree of its own and runs the
three test files of the gate. Result: `results/pack-gate9a/planted.json`.

**27 of 27 caught.**

| # | the bug | in | tests that fail |
|---|---|---|---|
| 1 | the files of a commit name no pack | `store.rs` | 5 tests, with `the_files_of_a_commit_name_each_pack_that_its_payload_names` |
| 2 | the files of a commit name a pack without its folder | `store.rs` | 4 tests, with `the_files_of_a_commit_name_each_pack_that_its_payload_names` |
| 3 | the name of a pack file in a commit is not checked | `store.rs` | `the_files_of_a_commit_name_each_pack_that_its_payload_names` |
| 4 | a backup passes over a pack file that is gone at its open | `backup.rs` | `a_pack_made_again_between_the_read_and_the_open_of_a_backup` |
| 5 | a backup makes no folder for the packs | `backup.rs` | 3 tests, with `a_backup_has_the_packs_and_a_restore_of_it_gives_every_text` |
| 6 | a backup puts the packs into Tantivy's list of managed files | `backup.rs` | `a_backup_has_the_packs_and_a_restore_of_it_gives_every_text` |
| 7 | disk_bytes does not count the packs | `store.rs` | `disk_bytes_is_the_sum_of_the_files_with_the_named_packs` |
| 8 | disk_bytes counts every file of packs/, also the files in work | `store.rs` | `disk_bytes_is_the_sum_of_the_files_with_the_named_packs` |
| 9 | disk_bytes of a store on folders does not count the packs | `store.rs` | `disk_bytes_is_the_sum_of_the_files_with_the_named_packs` |
| 10 | the upgrade copies a pack where a hard link works | `upgrade.rs` | 5 tests, with `a_pack_with_no_live_row_is_not_carried` |
| 11 | the copy of a pack lacks its last byte, and its length is not asked | `upgrade.rs` | 5 tests, with `an_upgrade_refuses_a_carried_span_that_names_another_row` |
| 12 | a pack with no live row is carried | `upgrade.rs` | `a_pack_with_no_live_row_is_not_carried` |
| 13 | the upgrade carries no pack: every row becomes a live span | `upgrade.rs` | 9 tests, with `an_upgrade_refuses_a_carried_span_that_names_another_row` |
| 14 | the old copy of a store does not include its packs | `upgrade.rs` | 3 tests, with `a_finalize_after_an_upgrade_removes_the_old_packs_and_keeps_the_new_ones` |
| 15 | the emptied rows of a pack do not go over | `upgrade.rs` | 9 tests, with `an_upgrade_refuses_a_carried_span_that_names_another_row` |
| 16 | the emptied rows do not go over, and the upgrade does not compare the packs | `upgrade.rs` | `an_upgrade_in_place_carries_the_packs` |
| 17 | the id of the next pack does not go over, and the upgrade does not compare it | `store.rs` | 4 tests, with `a_pack_with_no_live_row_is_not_carried` |
| 18 | a carried span says that it has no input | `span.rs` | 9 tests, with `a_pack_with_no_live_row_is_not_carried` |
| 19 | a carried span names the row after its own | `span.rs` | 9 tests, with `a_pack_with_no_live_row_is_not_carried` |
| 20 | the upgrade does not compare the row of a carried span | `export.rs` | `an_upgrade_refuses_a_carried_span_that_names_another_row` |
| 21 | a document of a pack that is not carried is carried | `export.rs` | `a_pack_that_is_not_carried_becomes_live_spans` |
| 22 | the build store of an upgrade writes an hour of carried spans again from their records | `store.rs` | `an_upgrade_never_writes_an_hour_of_carried_spans_again` |
| 23 | a carried span keeps no text for the summary of its trace | `upgrade.rs` | 8 tests, with `a_pack_with_no_live_row_is_not_carried` |
| 24 | the summary of a trace gets the output of the source as its input | `upgrade.rs` | 8 tests, with `a_pack_with_no_live_row_is_not_carried` |
| 25 | the summary of a trace gets the output of the source as its input, and the upgrade does not compare the kept texts | `upgrade.rs` | 8 tests, with `a_pack_with_no_live_row_is_not_carried` |
| 26 | a source between its two commits is asked for its summaries | `upgrade.rs` | `an_upgrade_of_a_store_with_packs_that_stopped_between_its_two_commits` |
| 27 | the first characters of a row: the output in the place of the input | `upgrade.rs` | `an_upgrade_of_a_store_with_packs_that_stopped_between_its_two_commits` |

- **One bug was not caught at first:** 4, a backup that passes over a pack file that is gone. After a purge a
  segment file is gone first, so the test of the purge never came to the pack file.
- **Its test:** `a_pack_made_again_between_the_read_and_the_open_of_a_backup`. A round changes the pack file alone.
- **Runs.** 26 bugs ran on `2667fb39`. Bug 4 ran again on `c532edba`, which adds its test and no code.
- **Three more tests came from thinking of a bug before it was planted:** a pack with no live row, the check of a
  file name in a commit, and `disk_bytes` of a store on folders.
- **Rows 16, 17 and 25 plant two changes:** the bug, and the check of `verify` that refuses it. So a test of the
  reads must catch it, not the upgrade alone.
- **Bugs caught by one test only:** see the table. Each such test is the only guard of its rule.
- **Not in these runs:** the model test and the tests of the gates before. Their binaries take long to build.

### Changes in the files of other builders

| file | change | why |
|---|---|---|
| `src/store.rs` | `CommitPoint::files` and `packs`; `disk_bytes`; `open_carrying`, `prepare_carry`, `Carried`; a refusal in `rebuild`; six test switches | the parts above |
| `src/backup.rs` | the folder `packs/` of the copy and its flush; the call `BACKUP_READ` | the backup |
| `src/export.rs` | `Entry::Carried`, `Export::carrying`, the columns of a packed document | the walk of an upgrade |
| `src/span.rs` | `Fields::carried_doc` | the document of a carried span |
| `src/store/upgrade.rs` | the packs of a source, `carry_packs`, the kept texts, three checks in `verify`, `OldCopy::of` | the upgrade |
| `tests/model.rs` | four lines removed | the model test passed over a commit point with packs |
| `src/packs.rs` | nothing | |

**`fn refuse` and `fn payload_packs` of `store.rs`** are `pub(crate)` now: `export.rs` and `upgrade.rs` call them.

### What is NOT done

- **One review, with repairs after it:** `review/pack-fixes-9a.md`. Its two later findings are in a backlog. Nobody
  reviewed the repairs.
- **The kept texts of a summary** come from the source on trust. `verify` compares them after. A source whose
  summaries are wrong for another reason gets an upgrade that is refused, not repaired.
- **A real format step with packs** does not exist. Every upgrade of a test is a rebuild of the same format.
- **A pack of an older schema number** in the list of 3.12: no build wrote one, and no test carries one.
- **A pack that is not carried** is reached by a test switch. No build has a second pack format.
- **No whole checksum of a pack at the upgrade.** The length and the footer are asked. A bit that is wrong inside
  a frame goes over, and a reader finds it at its read (3.11).
- **Room.** The upgrade asks for room for copies only. `old_copy_bytes` counts linked files, which a finalize
  does not free.
- **The mean size of a span** (`text_bytes` of the commit) falls after an upgrade: a carried span counts with no
  text. What that does to the merge limit was not measured.
- **Times and memory.** Not measured: an upgrade with many packs, the walk of the summaries in `verify`, a
  backup of a store with many packs.
- **A build store that commits many times** is tested on a small store with a switch for small parts.
- **A loss of power.** Every stop is `abort`. Tests ask that the flushes of `carry-packs` and of `packs/` in a copy
  are made, in their order. No test shows what a drive holds after a loss of power.
- **A pack file that goes DURING its copy** has no test of its own. The race test meets it by chance.
- **"What packing replaced spans again gives back"** (section 12, OPEN for gate 9): not measured.
- **The option of a server** (`magpie-server backup`, `upgrade`) and the two packages: not run with packs.
- **Not run here:** the server suite, the S3 tests, the Node and Python packages, `bench/magpie/run.sh`, the crash
  test, the tests in a debug build.
- **`docs/agents/check-split.py`** says FAIL on this branch and on its base alike. Not looked into.
- **Linear, `docs/FINDINGS.md`, `docs/PLAN.md`.** Not written: the Linear tool did not connect, and no number of
  the product changed. The decisions are in this page under placeholder names.
