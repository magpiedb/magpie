# The tight pack, gate 3: reading documents (ANU-157)

Read `pack-design.md` first: sections 4, 6, 7 and 13. Then `agent-pack.md`, `agent-pack-write.md`, `pack-join.md`.
This page has the plan of gate 3, its decisions, the facts of its code, and at its end the report.

Branch `claude/pack-gate3`, from `claude/pack-join` with `main` (0.4.0, pieces on by default) merged in.

## What gate 3 builds

| part | what | where |
|---|---|---|
| the two columns | `pk_pack`, `pk_row`: number columns of a span, in the test format only | `span.rs` |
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
| D-pack-3-1 | "The test format": a cargo feature, or a switch at run time? | The feature `test-next-format` (format 15) | Section 13 names it. A switch at run time would make a store with the number 14 and another schema. No option reaches a feature |
| D-pack-3-2 | Where are the two columns in the schema? | Right after `x_next`, as `u64` columns with no terms | The design says only "two number columns". The fields of pieces stay the last ones |
| D-pack-3-3 | The payload of a store with no pack | `packs` and `next_pack` are left out when empty and 0 | The payload of a store with no pack keeps its bytes, also in format 15 |
| D-pack-3-4 | What the payload holds as "file name" | The name inside `packs/`, never a path | A name is a path in a download (section 10). Another form than `<id>-<generation>-<16 hex>.pack` is refused |
| D-pack-3-5 | Who makes the pack list of a writer's snapshot? | The writer thread, from the list that it puts into its payloads | It wrote those bytes. A read-only store reads the list from the pinned `meta.json` |
| D-pack-3-6 | "All packs are OPENED as files": the file, or the reader of gate 1? | The file handle and its length. `Pack::open` runs at the first read | 7.1 says "their tables are read at first use". An open pack holds its start text, up to 4 MiB |
| D-pack-3-7 | When is the footer compared with the payload? | At the first read, before `Pack::open` | One small read. On S3 it would be one request for each pack at each open |
| D-pack-3-8 | A lost file | The open, or the reload, of the snapshot fails after the wait for a new `meta.json` | As a lost segment file (7.1). The store never shows a span whose text it cannot give |
| D-pack-3-9 | A damaged file | An error of the call that reads it. Other frames of the pack still read | Rule 5 of section 0. A frame has its own checksum |
| D-pack-3-10 | The kind of the error | `Error::Io`: `NotFound` for a lost file, `InvalidData` for a damaged one. The text names the file | D-pack-2-7 left it to this gate. A new case of the public `Error` would change the packages |
| D-pack-3-11 | How does a reader get the packs? | An argument of `Texts::new` and `Texts::of_trace`, with no default | A new reader cannot forget it: it does not compile. A packed span with no packs is an error |
| D-pack-3-12 | Frames kept by a reader | The last one, for each `Texts` | Enough for right bytes. "Frames kept between rows" is gate 4. A count says how many were unpacked |
| D-pack-3-13 | The test-only publish: a ready segment, or documents? | Documents, added one by one by the writer thread | The ready segment and the swap are gate 5. One commit of the span index all the same |
| D-pack-3-14 | The rows of a trace, in which order? | By start, then by place in the index | `Writer::row` asks for the order of the start |
| D-pack-3-15 | Step 8 of 6.2 (the rebuild) and step 5 (the cache) | Built now | Reader 6 needs a write after the publish. Without both, that write can lose a text |
| D-pack-3-16 | A text condition on a store with packs | Unchanged: it does not find a packed span | Section 8 belongs to other builders. No public option makes a pack |
| D-pack-3-17 | Rule I4, where? | `testing::pack_rule`, for tests and for a later check tool | The design names both users |

## How the test-only publish works

It is `testing::publish_packs(&store, &trace_ids, shape)`, in `store/publish.rs`. It exists only in a build with
`test-next-format`. `shape`: the choices of the pack writer; the tests take small frames, so a trace lies in several.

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
- `tests/pack_join.rs`, `tests/pack_write.rs`: one expectation each now knows the test format. A pack file holds
  the schema number of its build, and that is 15 there. Both tests failed in that build before, on the code of the join.

## Facts of the code, for whoever changes it

- **A snapshot** is `(span searcher, traces searcher, packs)` under one lock (`store::Snapshot`). Take the span
  searcher and the packs together with `Store::spans()`, or all three with `Store::all()`. Never take the packs apart.
- **A new reader of a stored text** makes a `Texts` with the packs of its snapshot. `Set::none()` is only for a reader
  with no store. A packed span read with no packs is an error.
- **`Texts::apart(seg, doc)`** says "a text of this document is not all in it": a pointer, or a pack. Ask it, not
  `pointed`, before a read that skips `whole`. `pointed` stays the question of the scan: a packed span is no candidate.
- **A packed document** is read by `whole`, `start` and `text`. Each asks `packed` first. A segment with no packed
  document is asked once; a schema with no packs is never asked (`Fields::pk` is None).
- **The writer** has `packs`, `next_pack` and `pack_set`. `span_payload` writes the list, `payload` (the traces
  index) never does. `Writer::show` is the one place that shows a new snapshot.
- **A delete of the span index** that must leave packed documents is wrapped in `packs::Unpacked`: the rebuild of an
  hour and the test publish. Never wrap in a build with no packs: the column is not there.
- **`testing::publish_wrong(n)`** makes the test publish write documents against I4. It is for the whole process:
  only `tests/pack_rule.rs` sets it.
- **Errors.** A lost file: `Error::Io`, `NotFound`, "pack file packs/<name> is not there". Damage: `Error::Io`,
  `InvalidData`, "the store is damaged: pack file packs/<name>: ..". A folder that fails keeps its own kind.
- **Counts.** `testing::pack_counts`: packs opened, frames unpacked, rows read, bytes given. Gate 4 can count with them.

