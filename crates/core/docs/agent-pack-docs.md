# The tight pack, gate 3: reading documents (ANU-157)

Read `pack-design.md` first: sections 4, 6, 7 and 13. Then `agent-pack.md`, `agent-pack-write.md`, `pack-join.md`.
This page has the plan of gate 3, its decisions, the facts of its code, and at its end the report.

Branch `claude/pack-gate3`, from `claude/pack-join` with `main` (0.4.0, pieces on by default) merged in.

## What gate 3 builds

| part | what | where |
|---|---|---|
| the two columns | `pk_pack`, `pk_row`: number columns of a span, the last two fields of the schema. Gate 3 built them in the test format; since the format step (gate 10) they are in every build | `span.rs` |
| the payload | `packs` and `next_pack` in the commit payload of the span index | `store.rs` (`CommitInfo`), `packs.rs` (`Named`) |
| a snapshot | the searcher and the packs of its commit, changed in one step | `store.rs` (`Snapshot`, `Store::spans`), `packs.rs` (`Set`) |
| `Texts` with packs | a document with `pk_row` gives its two texts from its pack | `owners.rs` |
| the test-only publish | packs chosen traces of a store with no traffic, in one commit | `store/publish.rs` |
| rule I4 | the check of a store with packs | `packs.rs` (`rule`) |

**Not built here, on purpose:** the job on a thread, candidates, the touched rule, a ready segment, the clean-up of
`packs/` at the open, the status (gate 5). Search over packs (section 8). Purge and packs made again (gate 8).
Backup, S3, `disk_bytes`, upgrade (gate 9).

## The readers of 7.2, in today's code

Lines are of this branch before the first change of gate 3 (`9be55b2`).

| # | reader | makes its `Texts` at | public call |
|---|---|---|---|
| 1 | one span | `export.rs:312` | `get_span` |
| 2 | a whole trace | `query.rs:956` | `get_trace` |
| 3 | previews of a page of spans | `query.rs:924` | `search_query` with `preview_chars` |
| 4 | the copy order of a list of spans | `query.rs:3036` (`TopByTime::finish`) | `search_query`, two copies of one span id |
| 5 | previews longer than a summary keeps | `query.rs:2475` (`stored_texts`), from `query.rs:1560` | `find_traces` with `preview_chars` over 200 |
| 6 | old previews that a commit needs again | `query.rs:2475`, from `store.rs:4165` | a late span of a packed trace |
| 7 | the spans of a trace, block by block | `export.rs:464` (`SpanReader`), from `export.rs:293` | `trace_spans` (MCP) |
| 8 | the same reader | `export.rs:464`, from `diff.rs:432` | `diff` |
| 9 | the export | `export.rs:575` | `export`, and its cursors |
| 10 | `why` | `why/read.rs:355`, `:606`; it also reads `:413`, `:429` | `why` |
| 11 | a span that is sent again | `store.rs:3625` (`Writer::stored`) | `upsert` |
| 12 | the rebuild of an hour | `store.rs:3711` | a commit with a dirty hour |
| 13 | the search in texts of live spans | `scan_stream.rs:915` (`owner_stream::Resolver`) | a text condition |

**Readers of the tests only:** `scan.rs:617` (`testing::documents`), `scan_reference.rs:198`,
`query/list_reference.rs:102` and `:501`. They get the packs too, or they would read an empty text.

**The upgrade** (`store/upgrade.rs:560`, `Export::spans_of`) reads a store with no `Store`. It gets no packs. A packed
span there is an error, never an empty text. Gate 9 carries packs over.

**The server** has no reader of its own. A search of `crates/server/src` found no stored document and no searcher
there. It calls the public calls above, `internals::map_spans` (reader 7) and `internals::TraceReader`, which reads
numbers only.

### What each reader must do

- Readers 1 to 10: the same bytes as the control. Each has its test.
- Reader 11 never reads a packed span: it stops when the old document owns no piece. The test: an `upsert` of a
  packed span.
- Reader 12 must never see a packed span (6.2, step 8). Its collect and its delete get "has no `pk_row`".
- Reader 13 is the second resolver. A packed span is no candidate of the scan: it has no recipe. Nothing of
  section 8 is built, so a text condition does not find a packed span yet.

## Decisions

The numbers are of the work branch. Each row says where the design allows two readings, or says nothing.

| id | the question | taken | why |
|---|---|---|---|
| D-pack-3-1 | "The test format": a cargo feature, or a switch at run time? | The feature `test-next-format` (then format 15). Since the format step (gate 10) the normal build is format 15 and has the packs | Section 13 names it. A switch at run time would make a store with the number 14 and another schema. No option reaches a feature |
| D-pack-3-2 | Where are the two columns in the schema? | At gate 3: right after `x_next`. Since the format step (D-pack-fs-1): the LAST two fields. `u64` columns with no terms | The design says only "two number columns". At gate 3 the fields of pieces stayed the last ones |
| D-pack-3-3 | The payload of a store with no pack | `packs` and `next_pack` are left out when empty and 0 | The payload of a store with no pack keeps its bytes, also in format 15 |
| D-pack-3-4 | What the payload holds as "file name" | The name inside `packs/`, never a path | A name is a path in a download (section 10). Another form than `<id>-<generation>-<16 hex>.pack` is refused |
| D-pack-3-5 | Who makes the pack list of a writer's snapshot? | The writer thread, from the list that it puts into its payloads | It wrote those bytes. A read-only store reads the list from the pinned `meta.json` |
| D-pack-3-6 | "All packs are OPENED as files": the file, or the reader of gate 1? | The file handle and its length. `Pack::open` runs at the first read | 7.1 says "their tables are read at first use". An open pack holds its start text, up to 4 MiB |
| D-pack-3-7 | When is the footer compared with the payload? | At the first read, before `Pack::open` | One small read. On S3 it would be one request for each pack at each open |
| D-pack-3-8 | A lost file | The open, or the reload, of the snapshot fails after the wait for a new `meta.json` | As a lost segment file (7.1). The store never shows a span whose text it cannot give |
| D-pack-3-9 | A damaged file | An error of the call that reads it. Other frames of the pack still read | Rule 5 of section 0. A frame has its own checksum |
| D-pack-3-10 | The kind of the error | `Error::Io`: `NotFound` for a lost file, `InvalidData` for a damaged one. The text names the file | D-pack-2-7 left it to this gate. A new case of the public `Error` would change the packages |
| D-pack-3-11 | How does a reader get the packs? | An argument of `Texts::new` and of `read_trace` (before the merge of main: of `Texts::of_trace`), with no default | A new reader cannot forget it: it does not compile. A packed span with no packs is an error |
| D-pack-3-12 | Frames kept by a reader | The last one, for each `Texts` | Enough for right bytes. "Frames kept between rows" is gate 4. A count says how many were unpacked |
| D-pack-3-13 | The test-only publish: a ready segment, or documents? | Documents, added one by one by the writer thread | The ready segment and the swap are gate 5. One commit of the span index all the same |
| D-pack-3-14 | The rows of a trace, in which order? | By start, then by place in the index | `Writer::row` asks for the order of the start |
| D-pack-3-15 | Step 8 of 6.2 (the rebuild) and step 5 (the cache) | Built now | Reader 6 needs a write after the publish. Without both, that write can lose a text |
| D-pack-3-16 | A text condition on a store with packs | Unchanged: it does not find a packed span | Section 8 belongs to other builders. No public option makes a pack |
| D-pack-3-17 | Rule I4, where? | `testing::pack_rule`, for tests and for a later check tool | The design names both users |

## How the test-only publish works

It is `testing::publish_packs(&store, &trace_ids, shape)`, in `store/publish.rs`. It exists in every build
since the format step (gate 10). `shape`: the choices of the pack writer; the tests take small frames, so a trace lies in several.

1. The writer commits what waits.
2. It reads every live document of each trace that has no `pk_row`, with its whole texts through `Texts`.
3. It writes one pack file into `packs/` with the writer of gate 2, and flushes the file and the folder.
4. It runs the check of gate 2 (5.3, steps 1 to 5) against the same texts.
5. It deletes those documents and adds a copy of each with no text, no field of pieces, no preview, and the two numbers.
6. It commits the span index alone, at the same write-log number, with the pack in the payload.
7. It forgets the facts and tables of the packed traces, and shows the new snapshot.

A trace over a limit of the writer stays live. A failure before step 5 removes the file and changes nothing.

## Changes in the files of gates 1 and 2

- `src/pack/`: no change. `read.rs`, `write.rs`, `format.rs`, `check.rs` and `util.rs` are those of the join.
- `tests/pack_read_write.rs`, `tests/pack_write.rs`: one expectation each now knows the test format. A pack file holds
  the schema number of its build, and that is 15 there. Both tests failed in that build before, on the code of the join.

## Facts of the code, for whoever changes it

- **A snapshot** is `(span searcher, traces searcher, packs)` under one lock (`store::Snapshot`). Take the span
  searcher and the packs together with `Store::spans()`, or all three with `Store::all()`. Never take the packs apart.
- **A new reader of a stored text** makes a `Texts` with the packs of its snapshot. `Set::none()` is only for a reader
  with no store. A packed span read with no packs is an error.
- **`Texts::apart(seg, doc)`** says "a text of this document is not all in it": a pointer, or a pack. Ask it, not
  `pointed`, before a read that skips `whole`. `pointed` stays the question of the scan: a packed span is no candidate.
- **A packed document** is read by `whole`, `start` and `text`. Each asks `packed` first. A segment with no packed
  document is asked once. A segment of format 14 has neither column: every read of the two goes through `packs::column`,
  never `fast_fields().u64(..)` (D-pack-fs-2).
- **The writer** has `packs`, `next_pack` and `pack_set`. `span_payload` writes the list, `payload` (the traces
  index) never does. `Writer::show` is the one place that shows a new snapshot.
- **A delete of the span index** that must leave packed documents is wrapped in `packs::Unpacked`: the rebuild of an
  hour and the test publish. A segment of format 14 has no such column: read it through `packs::column`.
- **`testing::publish_wrong(n)`** makes the test publish write documents against I4. It is for the whole process:
  only `tests/pack_rule.rs` sets it.
- **Errors.** A lost file: `Error::Io`, `NotFound`, "pack file packs/<name> is not there". Damage: `Error::Io`,
  `InvalidData`, "the store is damaged: pack file packs/<name>: ..". A folder that fails keeps its own kind.
- **Counts.** `testing::pack_counts`: packs opened, frames unpacked, rows read, bytes given. Gate 4 can count with them.

## Report

The report is of gate 3, before the format step (gate 10). Then "the test format" was format 15, the feature
`test-next-format`, and a normal build (format 14) had no packs. Since the format step the normal build is format 15
and has the packs, and every pack test runs in every build.

Gate 3 is built on the branch `claude/pack-gate3`. Its stop rule is one empty or wrong text: no test found one.

### What is built

| what | where | state |
|---|---|---|
| The two columns `pk_pack`, `pk_row` | `span.rs` (`f::PK_PACK`, `Fields::pk`) | at gate 3 only with `test-next-format`; every build since the format step |
| The pack list of the commit | `store.rs` (`CommitInfo::packs`, `next_pack`), `packs.rs` (`Named`) | written only when a pack exists |
| A snapshot with its packs | `store.rs` (`Snapshot`, `Store::spans`, `Writer::show`, `Follow`) | every build; the set is empty with no pack |
| `Texts` with packs | `owners.rs` (`packed`, `apart`, `whole`, `texts_of`, `start`, `text`, `read_trace`) | every reader of 7.2 gets its packs |
| The rebuild leaves packed spans | `store.rs` (`Writer::rebuild`), `packs.rs` (`Unpacked`) | 6.2, step 8 |
| The test-only publish | `store/publish.rs`, `testing::publish_packs` | at gate 3 only with `test-next-format`; every build since the format step |
| Rule I4 | `packs.rs` (`rule`), `testing::pack_rule` | reads every word list: for tests and a check tool |
| A lost and a damaged file | `packs.rs` (`Set::open`, `Open::pack`, `Set::texts`) | an error with the name of the file |

### The tests

All are in `tests/pack_docs.rs` (15 tests) and `tests/pack_rule.rs` (1 test). They run in every build since the format step.

| test | what it holds |
|---|---|
| `every_reader_gives_the_bytes_of_the_control` | The property test. 24 seeds: pieces on and off, every text cut or the rule of the product. Two packs, writes to packed traces, a merge, two reopens, a read-only store |
| `a_packed_document_has_its_two_numbers_and_no_text` | Section 4: the document, the file name, the payload. Filters of facts and sums as the control |
| `every_later_commit_names_the_packs` | The list goes on over commits, a reopen and a delete. The next pack gets the next id |
| `a_store_with_no_pack_has_no_new_file_and_no_new_byte_in_its_payload` | Packs off |
| `a_rebuild_of_an_hour_leaves_its_packed_spans` | Reader 12, step 8 of 6.2 |
| `a_packed_span_that_is_replaced` | Reader 11, step 7 of 6.2: the same text, another text, none |
| `a_span_with_the_old_prompt_right_after_the_publish_owns_its_text` | Step 5 of 6.2 |
| `a_reader_that_follows_the_writer_gets_the_packs_of_its_commit` | Section 7.1, a read-only store over two publishes |
| `an_export_that_is_open_over_a_publish_gives_its_snapshot` | Section 7.1, in the writer's store |
| `a_lost_pack_file_stops_the_open_with_its_name` | A lost file. The open store still reads it |
| `a_pack_file_of_another_length_stops_the_open` | A cut file, a longer file, an empty file |
| `a_damaged_pack_file_is_an_error_of_the_read_and_never_a_text` | 151 changed bits all over one file |
| `another_pack_under_the_name_of_the_commit_is_refused` | The footer against the commit |
| `a_trace_over_a_limit_stays_live` | A row over 4 MiB: its trace is not packed |
| `a_text_condition_finds_a_packed_span_through_its_pack` | Reader 13. Until gate 6b it was `a_text_condition_reads_no_packed_span_yet` and held a count of 0 (`agent-pack-store-search.md`) |
| `a_document_against_rule_i4_is_seen_by_the_rule_and_refused_by_a_reader` | Six ways to break I4 |

**Every read path of the property test:** `get_span`, `get_trace`, `export` (whole, by trace, from a time), `trace_spans`
with cursors, `internals::map_spans`, `search_query` with previews of 0 to 1,000 characters and with cursors,
`find_traces` with previews, `find_sessions`, `get_session`, `diff_traces`, `why_traces`. And a look that each span
has a text that was written for it, not only the text of the control.

**Counts of one run of the 24 seeds** (the test prints them): 1,587 packed documents at the end, 1,646 rows, 59 dead
rows, 47 packs, 18,285 frames unpacked, 75,269 rows read. The test fails when the cases get fewer.

**The damaged file, one run:** of 151 changed bits, 31 were seen by no read of a text (a list, a page), 44 were an
error of some reads (a frame), 76 an error of every read (the start text, the directory, the footer). No read gave
an empty or another text.

### Test counts, in each mode

One machine: a cloud container with 4 CPUs, as root. `--test-threads=4`. Counts, no times.

| mode | command | passed | failed | ignored |
|---|---|---|---|---|
| normal build, pieces on | `cargo test --release -p magpiedb` | 1,078 | 2 | 51 |
| normal build, pieces off | the same with `--features pieces-off-default` | 1,078 | 2 | 51 |
| test format, pieces on | the same with `--features test-next-format` and its target folder | 1,094 | 2 | 51 |
| test format, pieces off | the same with `--features test-next-format,pieces-off-default` | 1,094 | 2 | 51 |
| the server | `cargo test --release -p magpie-server` | 537 | 1 | 88 |

- **The 2 failures** are the same in every core mode: `a_cleanup_that_fails_does_not_hide_the_cause` and
  `check_only_reads_and_every_command_removes_a_leftover` of `tests/upgrade.rs`. They fail for root (known).
- **The 1 failure of the server** is `the_flags_of_the_login_are_checked` (`tests/oauth.rs`). It makes a folder
  read-only too; as root the server starts and the test waits for ever. I stopped that child. The same test binary
  passes under `setpriv --reuid=65534`.
- **The S3 tests of the server did not run:** no MinIO here. They print SKIPPED (86 lines), which is not a pass.
- `cargo check --workspace --all-targets` passes.
- **How the counts were made.** `cargo test` stops at the first test file that fails. So the two normal modes and
  the server are sums of two runs: up to the failing file, then the files after it. The two test-format rows are
  one run each, with `--no-fail-fast`.
- **Which code.** Both test-format rows have the 16 tests of the gate. The row "pieces on" ran on the last commit
  of code and tests (`b3ff8a8a`). Both normal modes and the server ran before `tests/pack_rule.rs` and the last
  test of `pack_docs.rs` were added. Those are files of the test format: a normal build compiles neither.

### Packs off changes nothing

- **No new file:** a store with no pack has no folder `packs/` (test, in the test format).
- **No new byte in a payload:** `packs` and `next_pack` are left out when empty and 0 (the same test).
- **`SCHEMA_VERSION`** is unchanged: 14, and 15 with `test-next-format` as before.
- **The files, against `main`:** `results/pack-gate3/bytes.sh` writes one fixed input with a build of `origin/main`
  (`1f5854d3`) and with this branch. Result: `results/pack-gate3/bytes.txt`.

| compared | pieces on | pieces off |
|---|---|---|
| segment files of the span index, by SHA-256 | 27 of 27 the same | 27 of 27 the same |
| both commit payloads | the same | the same |
| names and kinds of all files | 58 the same | 58 the same |
| answers of the store (every trace, session, span) | 2,137,398 bytes the same | 2,137,398 bytes the same |

**What is not byte-equal, and why.** The segment files of `traces/` differ between two runs of ONE build. The writer
keeps the traces of a commit in a hash map, and writes their summaries in its order. The script proves it with a
second run of this branch. So for `traces/` it compares kinds, counts and the answers, not hashes.

**One input, one machine.** 336 spans written in 48 traces, four commits, a replaced span and a deleted trace in
three of them, one indexing thread, no groups of a load.

### The planted bugs

`python3 results/pack-gate3/plant.py <scratch folder>` plants each bug alone in a worktree of its own and runs
`pack_docs` and `pack_rule`. Result: `results/pack-gate3/planted.json`. **35 of 36 caught.**

| # | the bug | in | tests that fail |
|---|---|---|---|
| 1 | whole() does not look for a pack: a packed span has no text | `owners.rs` | 11 tests, with the property test |
| 2 | a preview of a packed span is its output for its input | `owners.rs` | 9 tests, with the property test |
| 3 | a preview of a packed span is not cut to its length | `owners.rs` | 9 tests, with the property test |
| 4 | get_trace does not read a packed span in its second step | `owners.rs` | 11 tests, with the property test |
| 5 | apart() does not know a packed span | `owners.rs` | 11 tests, with the property test |
| 6 | the row of a document is read one too high | `owners.rs` | 10 tests, with the property test |
| 7 | a packed document with a text of its own is read | `owners.rs` | rule I4 |
| 8 | the kept frame is told by its number alone, not by its pack | `packs.rs` | property test |
| 9 | the kept frame is told by its pack alone, not by its number | `packs.rs` | 9 tests, with the property test |
| 10 | the output of a row is the output of the row before | `packs.rs` | 10 tests, with the property test |
| 11 | a pack file of another length opens | `packs.rs` | another length |
| 12 | the footer of a pack is not compared with the commit | `packs.rs` | another pack |
| 13 | a lost pack file is left out of the snapshot | `packs.rs` | lost file |
| 14 | the delete of unpacked documents takes packed ones too | `packs.rs` | rebuild, property test |
| 15 | a fault of a pack that is not UTF-8 gives the bytes as they are | `packs.rs` | **none** |
| 16 | a normal commit does not carry the pack list on | `store.rs` | 5 tests, with the property test |
| 17 | a writer that opens does not read the pack list | `store.rs` | 8 tests, with the property test |
| 18 | a reader that follows keeps the packs of its first commit | `store.rs` | reader follows |
| 19 | the rebuild of an hour copies its packed spans too | `store.rs` | rebuild |
| 20 | the rebuild of an hour deletes its packed spans | `store.rs` | rebuild |
| 21 | an old preview that a commit needs is read with no packs | `store.rs` | 4 tests, with the property test |
| 22 | the document of a packed span keeps its input | `store.rs` | 12 tests, with the property test |
| 23 | the document of a packed span keeps its stored preview | `store.rs` | 8 tests, with the property test |
| 24 | the publish reads the own pieces of a text only | `publish.rs` | 9 tests, with the property test |
| 25 | the publish gives two documents the row of each other | `publish.rs` | 10 tests, with the property test |
| 26 | the publish leaves the tables of the packed traces in the cache | `publish.rs` | replaced span, old prompt |
| 27 | the publish deletes the packed documents of older packs too | `publish.rs` | property test |
| 28 | the publish writes the pack id of the pack before into its documents | `publish.rs` | reader follows, later commits, property test |
| 29 | rule I4 does not look for a stored text of a packed document | `packs.rs` | rule I4 |
| 30 | rule I4 takes two documents that name one row | `packs.rs` | rule I4 |
| 31 | rule I4 takes a row after the last one of its pack | `packs.rs` | rule I4 |
| 32 | rule I4 takes a document with one of its two numbers | `packs.rs` | rule I4 |
| 33 | rule I4 does not read the word lists | `packs.rs` | rule I4 |
| 34 | rule I4 does not read the columns of pieces | `packs.rs` | rule I4 |
| 35 | the previews of a page of spans are read with no packs | `query.rs` | 9 tests, with the property test |
| 36 | the copy order of a list of spans is read with no packs | `query.rs` | property test |

- **Bug 15 is not caught, and cannot be by a file.** The reader of gate 1 refuses a frame whose pieces are not
  UTF-8, and a shared part ends at an ASCII sign. So the text that `packs.rs` puts together is always UTF-8. The
  check there is a second guard.
- **Bug 7 was not caught at first.** No test could make a packed document with a text. `testing::publish_wrong` and
  `tests/pack_rule.rs` came from it, and with them the six bugs of rule I4 itself (29 to 34).
- **Two runs.** Bugs 1 to 28, 35 and 36 ran on commit `964e70e7`, bugs 7 and 29 to 34 on `12c45dfe`.
- **Bugs caught by one test only:** 8, 11, 12, 13, 18, 19, 20, 27, 36. Each of those tests is the only guard of its rule.

### The decisions

The table "Decisions" above, D-pack-3-1 to D-pack-3-17, and `docs/PLAN.md`. Nothing was decided against the design.
Three places where the design page could say more:

- **Section 4** does not say where the payload field lives when the traces index commits alone. Taken: the pack
  list is in the payload of the span index only (D-pack-3-3).
- **Section 7.1** says "opened as files" and "tables at first use", and not when the footer is compared with the
  commit. Taken: at the first read (D-pack-3-7).
- **Section 13, gate 3** does not say if the rebuild (6.2, step 8) is of this gate or of gate 5. Taken: of this
  gate, because reader 6 needs a write after a publish (D-pack-3-15).

### What is NOT done

- **Search over packs** (section 8). A text condition does not find a packed span (D-pack-3-16). What a `not`
  around it answers was not tested.
- **The real publish** (gate 5): the job, candidates, the touched rule, a ready segment, the swap, step 6 of the
  check, the clean-up of `packs/` at the open, the status. A stop inside the test publish can leave a file in `packs/`.
- **Purge** (gate 8). `purge_deleted` leaves the rows of deleted spans in a pack file. No pack is made again.
- **Copies** (gate 9): `CommitPoint::files`, the backup, S3 and `disk_bytes` do not know `packs/`. By the code, a
  copy of a store with packs has no pack file, and its open then names the missing file. Not run.
- **Upgrade** (gate 9): by the code, the upgrade in place reads a packed span as an error before it changes the
  store. Not run.
- **Frames kept between rows** (gate 4): a reader keeps one frame. No count of frames for a trace or a page is held.
- **The memory account of 8.6:** an open pack and a kept frame are in no account.
- **A refused open is not fully "nothing changed":** a writer that finds a pack file lost has emptied the spool
  and removed segment files of no commit before. A crash leaves both anyway.
- **No time is measured.** No real data set was read. No `docs/FINDINGS.md` section: no number of the product changed.
- **Not run here:** the S3 tests (no MinIO), the Node and Python packages, `bench/magpie/run.sh`, the crash test.

### What the next builders must know

**Gate 4 (pages).**

- `Set::texts` keeps one frame for each `Texts` (`Kept`). A page of previews reads the documents in the order of
  the doc store, and the rows of a pack are in tree order. Count first: `testing::pack_counts`, slot 1.
- A preview reads the whole row and cuts it. There is no preview in a pack (7.3).
- `get_trace` (`owners::read_trace`) reads the live spans of a trace first, as main does, then the packed ones by
  pack and row. Before the merge of main (`review/pack-int2.md`) it was a second step of `Texts::need`.

**Gate 5 (job and publish).**

- Keep from `store/publish.rs`: the texts through `Texts::whole`, the check before the first change, `Set::open`
  BEFORE the commit that names the pack, the commit at the number of the last commit, `forget_nums`, then `show`.
- Replace: documents added one by one (use a ready segment), the delete by trace id (use trace numbers), the
  read of the texts three times (pack, check, documents), the missing clean-up.
- `facts_document` and `CopyColumns::put_facts` (`store.rs`) are the copy of the facts. `copy_document` now copies
  the two numbers too: a physical copy of a packed document stays packed.
- A new delete of the span index that can meet a packed document needs `packs::Unpacked`, or a reason why not.
- Step 6 of the check (5.3) is the only guard, with rule I4, against two documents that name one row. No reader
  sees that fault (`tests/pack_rule.rs`, way 2).
- `Published::over` names the traces over a limit. `Over::Pack` ends the pack: the traces after it stay live.

**Gate 6 (search).** A packed document has no word in any list, and rule I4 tests it. `Texts::pointed` is false for
it, so the scan never gets one. `a_text_condition_reads_no_packed_span_yet` must change with your first step.
(Done in gate 6b: `agent-pack-store-search.md`.)

**Gates 8 and 9.** `Set::open` takes an open pack over from the snapshot before only when the whole name is the
same: id, generation, file, length, checksum. A new generation is a new file and is opened. The old snapshot keeps
the old file open until its last reader goes.

**Everybody.** The tests of gates 1 and 2 pass in the test format since this branch (two expectations knew only
schema 14). Run the test format with `--no-fail-fast`: two tests of `upgrade.rs` fail for root and stop the run.

