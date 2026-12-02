# Design: a store of an older format opens in a newer build, with no export and import (ANU-73). Version 1

**Status: DESIGN. Nothing of it is built. Nothing was run for it: no build, no test, no benchmark.** Date: 2026-12-02. Base: `00c2c58`. Every statement about the code names its file and function, read on that commit. Every time, size and memory number of an upgrade is **not measured**.

Input: `docs/market/11-upgrade-and-takeover.md`, Question 1 (research by another model: pattern B, a rebuild into a new generation with one atomic switch, with pattern A for compatible changes). Each thing taken from it was checked against the code. Its traps are the checklist of section 12. Its open points are in sections 15 and 18.

## Summary

1. **Three numbers and a list say what a store is.** The layout number (the folder). The index number (`schema_version`: fields, tokenizer, stored form, the rules of summaries and sums, and Tantivy's file format). The log number (the record form of `wal/`). The list of features (optional parts that a reader must know).
2. **Every open looks first and changes nothing before it knows the store** ("the door"). An older build refuses a newer store before it changes one byte: locally and in a bucket. Today it does not: section 1, facts 3 and 12.
3. **A store folder holds generations.** A generation is one complete set of the files of a store: `gen-<number>/`. A small file, `store.json`, names the live one. An upgrade builds a new generation next to the old one. **Publish is one atomic replace of `store.json`.**
4. **One state machine, two kinds of build.** A **rebuild** reads every live span and score of the old generation and writes them again with the code of the new build. A **relink** is for a compatible change: hard links to the old files, new `meta.json`. Verify, publish and finalize are the same for both.
5. **The source is the stored documents.** Every field of a span and of a score is in its stored document (proved in section 6). Summaries, saved sums and session rows are made again. The tail of the write log is read with the old record form and written in the new form; the first open applies it, as after a crash.
6. **An upgrade never masks, never prices, never asks the depth rule.** It is a replay of data that the store holds, not a new write.
7. **`Store::open` never rebuilds by itself** (default). It does a relink by itself. A rebuild is a call of the library (`magpiedb::upgrade`) or a command (`magpie-server upgrade`). The store takes no writes while a rebuild runs.
8. **Downgrade:** promised until publish (the old generation is not touched). After publish only when the user asked to keep the old generation, and then without the writes made after publish. Never a conversion back.
9. **The door and the layout must be in the first public release.** The behaviour of a published build is fixed for ever: this is the last moment where the right refusal is free. The rebuild itself can come later, but before the first change of the format.
10. **Seven gates in nine changes**, each change small enough for one review. The gates that change the files (1a, 1b) come first and change no behaviour.

## 0. Words used

| Word | Meaning |
|---|---|
| store folder | the folder that `Store::open` gets. One store = one folder = one writer process |
| generation | one complete set of the files of a store: the span index, `traces/`, `wal/`, `spool/`. A folder `gen-<number>` in the store folder |
| the record | the file `store.json` in the store folder: the layout number and the number of the live generation |
| the numbers | the layout number, the index number, the log number, and the list of features |
| the door | the first thing of every open: it reads the numbers and decides. It changes nothing |
| source | the generation that an upgrade reads |
| rebuild | an upgrade that writes every live document again. (Not the rebuild of one hour of `docs/DESIGN-PIECES.md`.) |
| relink | an upgrade that keeps the files and changes only the two `meta.json` |
| tail | the records of the write log that the last commit does not hold |
| apart | the two indexes are at different commits: the writer stopped between its two commits |
| R | the index number of the first public release (11 today; the release decides) |

## 1. What the code does today

Each fact was read in the code on `00c2c58`.

1. **Where the version is.** `SCHEMA_VERSION` is 11 (`span.rs`). It is in the payload of every commit of both indexes: `CommitInfo` in `store.rs` (`format`, `schema_version`, `wal_seq`, `text_bytes`, `spans`, `next_piece`), written by `payload()`. The payload is a string in Tantivy's `meta.json`.
2. **What refuses.** `payload_seq` (`store.rs`) refuses when `schema_version != SCHEMA_VERSION`: older and newer alike. `check_schema` refuses when the schema in `meta.json` is not the schema of the build, compared as JSON. A writer runs both in `open_index`; a read-only store runs them in `Follow::newest` (through `commit_seq`) and `Follow::open`.
3. **A writer open changes files before it knows the version.** The order in `Store::open`: `WriterLock::acquire` (makes the folder and the lock file), `refuse_unfinished_download`, `wal::refuse_damaged`, **`wal::empty_spool` (removes files)**, and only then `open_index`. So a build that refuses a store has emptied its spool first. Harmless today (no open reads the spool), but it is not "refuses before it changes one byte".
4. **A folder with no `meta.json` becomes a new store.** `Store::open` calls `create_index` when `path/meta.json` is not there. The span index is in the store folder itself; `traces/`, `wal/`, `spool/` and `.magpie-writer.lock` are next to its files.
5. **`CommitInfo`, `Op` (`wal.rs`) and `Undo` (`store.rs`) take unknown JSON fields without a word** (no `deny_unknown_fields`). `Span` and `Score` refuse them. So an older build would drop a new field of a log record or of the payload and go on.
6. **The write log has no version.** A file is `wal/<number of its first record>.log`. A record is `len u32 | crc32 u32 | seq u64 | JSON of Op` (`wal.rs`, the module docs, `Wal::encode`). No file header. `read_files` reads them: a cut or damaged record ends its file; a whole record that cannot be decoded stops the open (D25); a gap in the numbers stops the replay.
7. **A replay** (`Store::open`, the loop over `Replayed`): spans go through `prepare_spans` and `Writer::apply`; scores through `Fields::score_to_doc`; a drop through `Writer::drop_old`; a delete through `Writer::delete_traces`. It does not normalize, price, mask or ask the depth rule (`Fields::to_doc` asks `Span::rules`, not `validate`). Then `open` commits.
8. **Apart.** Each commit commits `traces/` first, then the spans (`Writer::commit_inner`). The commit record of the traces index holds an `Undo`. After a stop between the two, `Writer::repair` takes the traces commit back (scores by `score_keys` and `old_scores`; summaries, rows and sessions made again), or finishes it when it was a drop (`finish_drop`: spans that start before the cutoff go) or a delete (`finish_delete`: spans go whose trace number has no live summary).
9. **One writer.** `WriterLock` is a lock of the operating system on `.magpie-writer.lock` in the store folder, the first thing of a writer open (D97). `Fence` keeps threads of a closed store from the folder. `internals::writer_lock` gives the lock to code that changes a folder with no store open (`magpie_s3::restore`).
10. **A half-done step that `open` must see** has a model: the file `s3-restoring` (`store::UNFINISHED_DOWNLOAD`). `restore_locked` (`crates/s3/src/writer.rs`) makes it before the first byte and writes the span index's `meta.json` last. Every open refuses a folder with it.
11. **An atomic replace of a file exists:** `IndexDir::atomic_write` (`dir.rs`): a temporary file, a flush to the drive, `rename`, a flush of the folder.
12. **In a bucket, a build takes a store before it knows the version.** `magpie_s3::prepare` downloads (`restore_locked`) and makes its claim manifest (`put_manifest`) before `Store::open` runs. The claim fences the writer that held the store. So an older build that is started by mistake on a newer store downloads all of it, takes the store away from the healthy writer, and then fails at `open`.
13. **The manifest** (`Manifest` in `crates/s3/src/lib.rs`, format `magpie-s3-1`) holds both `meta.json` as they are, so it holds the payload with the version. `prepare` refuses a folder whose last commit has a lower `wal_seq` than the newest manifest. `Uploader::upload` uploads a file only when its list `uploaded` does not have the name; `Prepared::attach` fills that list from the newest manifest at a start.
14. **The path that exists today** is `Store::export` and `Store::export_scores` (`export.rs`: JSON lines of one commit, oldest first, in bounded memory) and `magpie-server import` (`crates/server/src/import.rs`). Section 5 says why this path cannot be the upgrade.
15. **Tantivy 0.27.0** writes index format 7 and reads 4 to 7 (`src/lib.rs`: `INDEX_FORMAT_VERSION`, `INDEX_FORMAT_OLDEST_SUPPORTED_VERSION`; the check is `Footer::is_compatible` in `src/directory/footer.rs`). `IndexMeta` has public fields and is `Serialize` (`src/index/index_meta.rs`). `Index::builder().open_or_create` refuses an index whose schema is not the given one (`src/index/index.rs`). A field with no posting file in a segment reads as empty (`SegmentReader::inverted_index`, `src/index/segment_reader.rs`). A field with no fieldnorm in a segment is an ERROR when its norm is asked for (`SegmentReader::get_fieldnorms_reader`, same file).

## 2. What follows from "nothing was ever published"

- **No reader for today's stores is needed.** The oldest store that must be upgradable is a store of the first public release. Stores of schema 4 to 11 as they are today (the span index in the store folder, no record) get one line in section 15.
- **The door can still be made right in every build that will ever exist.** After the release, each published build refuses, or fails to refuse, as it was built. Facts 3, 5 and 12 of section 1 are then fixed for ever. So gates 1a and 1b are a part of the first release.
- **The layout can still change for free.** Section 4 moves the span index out of the store folder. After a release that would need an upgrade of its own.
- **The first fixture is made by the release build**, at its tag (section 13). It cannot be made later without that build.
- **The upgrade code has no real old format to work on yet.** It is proved on the format of today against itself (the identity rebuild, section 13) and on a test-only next format.

## 3. The invariants

- **U1, the door.** No open, of a writer or read-only, on a path or in a bucket, changes a byte of a store before it has read the numbers and accepted them. The one exception: a writer makes the lock file when it is not there (an empty file).
- **U2, one live generation.** At every moment, also after a crash at any point, the record names exactly one generation, and that generation is whole: both indexes, and every log record that was accepted and is not in a commit.
- **U3, the source is not touched.** Until publish, an upgrade writes only inside the new generation folder. Every file of the source and the record have the bytes they had.
- **U4, nothing is lost.** After a rebuild, the live spans of the new generation are the live spans of the source as a multiset (two copies of one span id stay two), and the scores are the same set. After the first open, every record of the tail is applied, as far as an open of the source would have applied it.
- **U5, masked text only.** An upgrade writes no text that the source does not hold, and writes text only into the new generation. It never runs a mask, a price table or the depth rule.
- **U6, numbers only go up.** The commit number (`wal_seq`) of the new generation is the commit number of the source. Record numbers go on from there.
- **U7, no mixed store.** A reader never sees one index of the old generation with one of the new.

## 4. What is versioned, and who may read what

### 4.1 The numbers

| Number | Where | What a change of it means |
|---|---|---|
| **layout** (1) | the record, `store.json` | the names in the store folder, or the form of the record |
| **index** (`schema_version`, today 11) | the payload of every commit of both indexes, as today | anything in the two indexes that is ours: a field or its options, the tokenizer, the stored form of a span or a score, a rule of summaries, saved sums, session rows or the commit record. And Tantivy's `INDEX_FORMAT_VERSION`: a test pins it to 7 next to `SCHEMA_VERSION`; who changes one changes the other |
| **log** (1) | the payload (new field `log`) | the form of a record of `wal/` and `spool/`: the header, the JSON of `Op` |
| **features** (none yet) | the payload (new field `features`, a list of names) | an optional part of the format that this store uses, and that a build must know to read the store right |

**Why the tokenizer and the saved sums have no number of their own.** A separate number is needed only when some code must choose by it. A change of the tokenizer and a change of a sum rule both end in the same act, a rebuild, and no reader reads "old tokens" or "old sums". A table in code says for each index number what changed (for the words of `inspect`). A rebuild of `traces/` alone, for a change of a sum rule only, would be a third kind of build: not built (section 16).

**Why the log has a number of its own.** The log is not in a commit. Its form can change with no change of the indexes (a new `Op`), and fact 5 says an older build would read such a record wrong, not refuse it. And the log is read with the OLD form at an upgrade: the code must know which.

**Why features.** A number forces every store to move. A feature costs nothing for a store that does not use it. The first one is real: `pointers` (pieces, gate 3b of `docs/DESIGN-PIECES.md`). A build of gate 3a and a build of gate 3b both write schema 11, and `next_piece > 0` is true in both. The gate 3a build would read a span with a pointer and give back a part of its text, with no error. With the feature, it refuses. (This design asks gate 3b to turn the feature `pointers` on; section 18, question 7.)

**Why the numbers stay in the payload and not in the record.** The payload changes with the segment list in one atomic step (the docs of `CommitInfo`). It goes to the bucket inside the manifest with no new code (fact 13). One place, no second copy to keep equal. The record holds only what is about the folder.

**Not chosen: one number for everything.** Then a new log record would force a rebuild of the indexes, and an optional feature would stop every older build on every store.

### 4.2 The record

`store.json`, in the store folder. Unknown fields are refused: a build that does not know a field does not guess.

```json
{"format":"magpie-store","layout":1,"generation":3,"old":2,"last_upgrade":{"from":12,"to":13,"at_ms":1798848000000}}
```

`old` is there only while an old generation is kept for an undo (section 10). `last_upgrade` is for people. The file is replaced with the steps of `IndexDir::atomic_write` (one copy of that code).

### 4.3 The door

`door::look(folder)` reads, in this order, and writes nothing: the record; the mark `s3-restoring`; the payloads of both `meta.json` of the live generation (with the small reader of `commit_seq`, not with Tantivy). Both payloads are asked: after a stop between two commits the traces index can hold newer numbers than the spans.

| The store has | A writer open | A read-only open |
|---|---|---|
| no record, and nothing else in the folder but lock files, the S3 note, and `gen-*` folders | a new store (4.4) | "no store" |
| no record, and other files | refuse: not a store of a published build | the same |
| a layout this build does not know | refuse | refuse |
| an index number above the build's | refuse: "made by a newer build" | refuse |
| the build's index number, a feature the build does not know | refuse, and name the feature | refuse |
| the build's index number, a higher log number | refuse | fine: it reads no log |
| the build's index number, a lower log number | go on: the replay reads the tail with the old form, the open commits with the new log number, and only then takes writes (8.3) | fine |
| a lower index number that the build can take as a source | by `Options::upgrade` (section 9): upgrade, or `Error::NeedsUpgrade` | `Error::NeedsUpgrade` |
| an index number below the oldest source of the build | refuse, and name the build that reads it | the same |

Only after the door says "go on" a writer does what changes files: it removes generation folders that the record does not name (4.4), empties the spool, opens the indexes, opens the log. `wal::refuse_damaged` is asked after the door (the mark is a file of the generation).

The same function is the first thing of `magpie_s3::prepare` (on the two `meta.json` of the newest manifest, before the download and before the claim) and of `Reader::open` and `Reader::update` (`crates/s3/src/reader.rs`). This closes fact 12.

### 4.4 The layout

```
<store folder>/
  .magpie-writer.lock        as today
  store.json                 the record
  gen-0000000003/            the live generation: the span index, traces/, wal/, spool/
  gen-0000000004/            only while an upgrade builds it
  s3-writer.json, s3-writer.lock, s3-restoring      as today
```

- **A new store:** the writer makes `gen-0000000001/`, then the record, then goes on as today (a generation with no commit yet is the `fresh` case of `Store::open`).
- **One rule for every leftover:** a writer open, after the door, removes every `gen-*` folder that the record does not name (as `generation` or as `old`). This one rule serves a build that did not publish, a creation that did not finish, the old generation after a publish, and the new one after an undo. A folder that cannot be removed is an error of the open that names it (the rule of the spool, D106): it holds text.
- Inside a generation nothing changes. `CommitPoint::files` gives paths in a generation, as it gives paths in the store folder today.

**Not chosen: the new files in the same folders, and a switch of the two `meta.json`.** Two files are two renames: not one atomic step. A mark with "finish it at the next open" could repair that, but an older build would not know the mark, and `remove_unfinished` (`store.rs`) deletes segment files in the store folder that `meta.json` does not name: the new generation.
**Not chosen: a rename of the whole store folder.** A store folder is often a mount point, which cannot be renamed, and two renames are needed.
**Not chosen: the old layout for stores that were never upgraded, generations after.** Two layouts for ever.

## 5. Why not the export and the import

The path of today, run by the upgrade itself, would lose data and break rules:

- `import` writes with `upsert` (`import.rs`, the module docs): two copies of one span that were written with `write` become one.
- It goes through `Store::add`: the mask of today runs on text that was masked with the policy of then; the depth rule refuses a span of more than 64 levels that an older build accepted (the import counts it as a bad line).
- The lines are a file with every text of the store, outside the store, and the import sorts them in a second temporary folder: two more copies of the text on disk, and two more places for the text of a deleted user.
- It does not carry the tail of the write log, and it needs the old build to export.

What is taken from it: the walk of `Export` (one commit, oldest first, bounded memory, exact costs).

## 6. Where the source data comes from

**Claim: the live stored documents of the two indexes, with the tail of the write log, hold everything that a rebuild needs.**

| What | Where it is in a store | Proof in the code |
|---|---|---|
| every field of a span | the stored document of the span | `span.rs`, `before_pieces` and `schema`: each field of `Span` has a stored field (`exact`, `text`, `stored`, or `STORED`). `Fields::from_doc` reads all 29 fields back. `is_root`, `has_input`, `has_output`, `duration_ms`, `total_tokens`, `has_error` and `trace_num` are not stored: `to_doc` and the writer make them from the span |
| a cut text (pieces, every piece own) | the values of the text field in order, then `r_in_end` / `r_out_end` | `stored_text` in `span.rs` |
| the three costs, to the nano-dollar | `cost_nanos`, `input_cost_nanos`, `output_cost_nanos` | `Export::line` (`export.rs`) reads them with `span::dollars`, so that a write gives the same nano-dollars. `from_doc` alone divides by 1e9, which can be one off above 2 million dollars: the rebuild uses the way of the export |
| every field of a score | the stored document of the score, in `traces/` | `Fields::score_to_doc` and `score_from_doc` (`score.rs`): all 12 fields. The key (`sc_key`) is not stored: `score_key` makes it from the score |
| two copies of one span | two live documents | `Store::write` does not look for an older version (`store.rs`) |
| a delete or a drop that is not purged | the documents are dead: not live | the walk reads live documents only. **An upgrade carries no dead document**: the new generation holds no deleted text |
| summaries, saved sums, session rows, trace numbers, piece numbers, `text_bytes`, `spans` | made from spans by the writer | `Writer::commit_inner`; the model test holds "summary == summary computed from the live spans" and exact sums (`crates/core/docs/agent-storage.md`). The new writer makes them again and gives new numbers |
| writes that were accepted and not committed | the tail in `wal/` | fact 6. With `Durability::None` there is no tail; nothing of it was promised |
| the doc store settings | not a part of the format (D69) | from the options of the upgrade |
| `sort_by_field` (`cluster_by_trace`) | `index_settings` of the span index's `meta.json` | `create_index` (`store.rs`): carried from the source, not from the options |

**A source that is apart** (fact 8). The spans are at commit N, `traces/` at N+1. A rebuild cannot run `Writer::repair` (it has no writer of the old format). It reads the `Undo` of the commit record and applies the same three rules as it reads:

- a drop (`drop_before: Some(cutoff)`): only the spans that start at the cutoff or later;
- a delete (`delete: true`): only the spans whose trace number has a live summary;
- else: the scores minus those whose key is in `score_keys`, plus `old_scores`; all spans.

The commit number of the new generation follows `repair` too: after a drop or a delete it is the number of the traces index (as `finish_spans` sets it), so the record of that drop or delete in the tail is not applied a second time; else it is the number of the span index, and the tail holds the records of commit N+1 again (when the store has a log), which the first open applies. This is a second copy of the rules of `repair`: section 13 has the test that holds the two together, and section 18 asks a review to attack it.

**A relink of a source that is apart** needs no such rule: each `meta.json` keeps its own commit number, and the first open of the new generation runs `Writer::repair` as it does today.

**What a store does NOT hold, so no upgrade can give it back:**

- the text before masking (never stored: D77);
- a version of a span that an `upsert` replaced, a deleted trace, a dropped span;
- the spool of a store with no log (no open reads it);
- the mask counts (in memory only);
- the JSON of a span as it came in: a cost is whole nano-dollars; `attributes` come back from Tantivy's stored object. A rebuild holds what every read of the store holds today, not more.

## 7. The upgrade: every state

One process runs it, with the writer lock of the store folder held from the first step to the last. Folder names: the source is `gen-N`, the new generation `gen-N+1`.

| State | On disk | A crash here: what the next open finds, and does |
|---|---|---|
| **1. Inspect** | nothing new | nothing happened |
| **2. Prepare** | `gen-N+1/` is made, empty | a folder that the record does not name: a writer open removes it (4.4); a read-only open does not look at it. The store is `gen-N` |
| **3. Build** | `gen-N+1/` fills | the same |
| **4. Verify** | `gen-N+1/` is whole; nothing is written | the same |
| **5. Publish** | `store.json` is replaced: `generation: N+1` | before the rename: as above. After it: the store is `gen-N+1`; `gen-N` is a folder that the record does not name (or names as `old`) |
| **6. Finalize** | `gen-N/` is removed | a part of `gen-N/` is left: a writer open removes the rest |

There is no state "half published": the rename of the record is the only step that changes which generation is live (U2, U7). There is no record of an upgrade in work: a build is never taken up again after a crash. It starts again from the source, which is not changed (U3). Reason: a build that goes on must prove that the source is still the source it started from (an older build may have opened the store and written in between); a new start needs no proof. The price is the time of a second build: section 15.

**1. Inspect.** The door. Then: the mark `wal/DAMAGED` of the source refuses the upgrade with the words of `wal::refuse_damaged` (the operator acts first, D99). The whole tail is read and decoded now, with `wal::read_files` and the record decoder of the source's log number: a whole record that cannot be read stops the upgrade here with the error of D25, before any work. The free disk is asked (9.4). Tantivy's checksum of every source file is checked (`Index::validate_checksum`): a rebuild must not copy damage into a store that then counts as verified.

**2. Prepare.** Remove a leftover `gen-N+1/`, make it new.

**3. Build.** Section 8.

**4. Verify.**
- Rebuild: (a) while it read the source, the build made a sum of a hash of each span (its JSON by `serde_json`, with exact costs) and of each score, and a count. Now it reads every live stored document of the new generation and makes the same sum: equal sums and counts, or the upgrade fails (U4). (b) Both indexes are at one commit number, the one that section 6 gives. (c) The count of summaries is the count of distinct trace ids. (d) Tantivy's checksum of every new file.
- Relink: the file lists of both `meta.json` are the lists of the source; every link is there with the size of its source; both indexes open with the schema of the build.
- No query is compared between the old and the new generation: after a change of the tokenizer the answers of a text query may differ by design. What must be equal is the data.
- A failed verify removes `gen-N+1/` and reports. The store is `gen-N`.

**5. Publish.** Flush the folders of `gen-N+1` to the drive (each file was flushed by the commit and by the writer of the tail). Then replace the record. With `keep_old`: `old: N`.

**6. Finalize.** Without `keep_old`: remove `gen-N/` at once, in the same call.

**The open of a read-only store in another process, while this runs.** It reads the record once and stays on that generation. Until finalize it answers as before. After finalize its files are open and still readable (Unix), and it answers from the old generation; its `refresh` then fails with "the store moved to generation N+1: open it again". A limit, said plainly: its queries between two refreshes do not fail, they are old (section 18, question 9).

## 8. The two kinds of build

A table in code gives the kind for each step of the index number: `(12, Relink)`, `(13, Rebuild)`, and so on. An upgrade over several steps is a rebuild when one step is; else a relink. The oldest source of the build is one constant.

### 8.1 Rebuild

1. Open the source read-only through `Pinned` (`dir.rs`: every write call on it is an error), with no tokenizer: reading stored documents needs none. The reader of a source version is the code that reads one whole span of that version (`Fields::from_doc` of then; with pointers of pieces, also the resolver of owners of then). While the stored form of a version is the form of today, it is today's function, with the fields found by name.
2. Open the new generation as a store with `Durability::None`, no mask, no prices, no retention, and the options of the caller for the rest (doc store, heap, threads).
3. Walk the spans of the source with the walk of `Export` (oldest first, bounded memory), as `Span` values, not as lines. Give them to the new store in batches through ONE new internal call, `Store::replay(Op)`: `prepare_spans` and `submit`, with `replace: false`. That is `Store::add` without the depth rule, `normalize`, `settle_cost` and the mask: the way of a replay (fact 7). Every batch carries the commit number of the source (the one that section 6 gives) as its record number (`replay` gives the number itself; it takes none from the log), so every commit of the build has that number in its payload (U6; `Writer::run` takes `applied_seq` from the record).
4. The same for the scores (`Op::Scores`).
5. Close the new store: it commits and waits for its merges.
6. Write the tail (8.3).

Oldest first matters: the segments of the new store then follow time (D35), which lists and retention need. The import does the same for the same reason.

### 8.2 Relink (the compatible case)

A change of the index number is a relink only when ALL of these hold:

- **C1.** Every document of the store means under the new build what it meant under the old one.
- **C2.** A query gives over an old document the answer it would give if the new build had written that document. So a new field for NEW input (the cached tokens of schema 7) can be a relink: an old span never had the value. A new field that the writer COMPUTES from a span (`has_input` of schema 9) cannot: old documents would lack what the new build would have written.
- **C3.** No analyzer of an indexed field changes.
- **C4.** No summary, saved sum or session row of existing data changes.
- **C5.** In Tantivy's schema, the change only ADDS fields at the END (the number of an old field does not move: segment files name fields by number), changes no option of an old field, and the new fields have no fieldnorm (fact 15: a segment with no norm for a field is an error when the norm is asked for).
- **And a test says so** on the fixture of the version before (section 13): every answer of the fixture, a merge of an old segment with a new one, a delete, a purge. No test, no relink: the table says `Rebuild`.

How it is built:

1. Make `gen-N+1/` and `gen-N+1/traces/`. Hard-link every file that the two `meta.json` of the source name (the list of `CommitPoint::files`). A file never changes once a `meta.json` names it (the docs of `CommitPoint::files`), so a link is as good as a copy. Where a link fails (a file system with no links), copy the file.
2. Write each `meta.json` new: Tantivy's `IndexMeta` of the source with `schema` = the schema of the build, and the payload with the new numbers. Each index keeps its own commit number.
3. Write `.managed.json` for both (the code of `restore_locked`, moved to one place).
4. Write the tail (8.3).

Most steps of the history of `SCHEMA_VERSION` added fields, but by C1 to C5 only two would have been a relink: 8 (new input fields of scores, at the end of the schema of then) and 11 (four fields that no writer fills; and no store had the gap that changed). 4, 5 and 9 added values that the writer computes; 6 and 10 changed the analyzer; 7 put its fields in the middle of the schema. (Read from the comment on `SCHEMA_VERSION` and the order in `before_pieces`, not from the git history.) So a relink will not be the common case unless new fields are planned for it. From gate 4 on, a test holds that the schema only grows at its end.

**Not chosen: readers of the old form in the query path** (the full pattern A). Each query type would need a path for each old form, for ever. A relink makes the old files a store of the new form once, and every reader has one form.
**Not chosen: old and new generations queried together** (pattern C). A trace, a session and a saved sum can span both; every join would need two forms.

### 8.3 The tail

`wal::read_files` (the function of every open) reads the source's log files with the record decoder of the source's log number. Each record is written again with `Wal::encode`, with its own number, into `gen-N+1/wal/`, and flushed. So a cut record, a gap and a whole record that cannot be read mean at an upgrade exactly what they mean at an open. The first normal open of the new generation applies the tail and commits, as after a crash.

One difference to say plainly: a delete by filter in the tail (`Op::Delete`) is applied by the new build. With a text condition and a new tokenizer it can match other traces than the old build would have matched. Every query after the upgrade has the same difference.

**Turning a feature on, and a new log number with no change of the indexes,** need no generation: a writer open, after its replay, commits with the new payload (`features`, `log`) BEFORE it takes the first write that uses them. A stop between the two commits of that commit leaves the traces index with the new numbers; the door reads both payloads, so an older build refuses.

**Not chosen: the build applies the tail itself.** Then two places apply a log record (the open and the build). With the tail carried, the replay stays in one place, and verify can compare the committed data alone.

## 9. The command and the API

### 9.1 The library (`magpiedb`)

- `inspect(path) -> StoreInfo`: the numbers, the features, the generation, a kept old generation with its bytes, and what this build would do (`Same`, `Relink`, `Rebuild`, `Refuse` with the reason). It reads only. No lock.
- `upgrade(path, &Options, &UpgradeOptions, progress) -> UpgradeReport`: the state machine of section 7. `UpgradeOptions`: `keep_old` (default false). The report: the numbers before and after, the kind, spans, scores, records of the tail, bytes before and after, the time of each state.
- `finish_upgrade(path)` and `undo_upgrade(path)`: only for a store with a kept old generation (section 10).
- `Options::upgrade`: `Never` (an open never changes the format), **`Compatible` (default: an open does a relink by itself; a rebuild is `Error::NeedsUpgrade`)**, `Any` (an open also runs a rebuild, and returns when it is done).
- `Error::NeedsUpgrade { from, to, rebuild }`. Its words name the call and the command.

**Why a rebuild is never the default of an open.** It takes long and needs the disk a second time. A server with many tenant stores (`--tenants-dir`) would start many at once and fill the disk; a failed append fails a store (D101), so a full disk hurts stores that have nothing to do with the upgrade. **Why a relink is.** It is a few file operations and no second copy. Without it every small release would need a step of an operator for each tenant.

### 9.2 The server

- `magpie-server upgrade --dir <store folder> [--keep-old] [--dry-run]`, and with `--tenants-dir <directory>`: `--tenant <id>` or `--all` (one store after the other). It prints the report of `inspect` first, then progress (spans done of all spans, bytes), then the report. `--dry-run` stops after inspect. The server must not run on the folder: the writer lock refuses.
- `magpie-server upgrade --finish` and `--undo`.
- A server that finds a store that needs a rebuild does not start, and says: which store, from which number to which, "run `magpie-server upgrade --dir ...`; the store is not changed until that is done". With `--tenants-dir`: the server starts; that tenant answers 503 with those words; the others work.
- `--auto-upgrade` (off by default) is `Options::upgrade = Any`, one store at a time.

### 9.3 How long the store is not writable

- Relink: the time of one open plus the links. **Not measured.**
- Rebuild: from the start of the call to the end of publish. **Not measured.** The only number that exists: 10 M spans were loaded at 96,373 to 111,075 spans per second (`docs/FINDINGS.md`, the line "Runs of the same binary differ here"). By arithmetic the write part of a rebuild of that store is 90 to 104 s; the read of the source, the merges, the read-back of verify and the checksums come on top. This is not a result.
- Reads during a rebuild: a process of the OLD build that has the store open read-only goes on (section 7). `magpie-server` has no read-only mode on a local folder (`main.rs`: `--read-only` needs `--s3`), so a single server answers nothing while its store is rebuilt. With a bucket: section 11.

### 9.4 Free disk

- Rebuild: the new generation is about the live part of the source, plus the room of its merges. The upgrade refuses to start when the free disk is under the bytes of the source's index files plus two times `final_segment_bytes` (1 GiB by default). The factor is a guess until gate 7 measures it. A disk that fills in the build fails the build; the folder is removed; the source is whole.
- Relink: the two `meta.json` and the tail.
- With `keep_old`: the old generation stays. After a rebuild that is the whole store a second time. After a relink it is nothing at first, and grows as merges replace linked files in the new generation.

## 10. Downgrade

**Promised:**

1. **Until publish, the old store is not touched** (U3). Stop the upgrade (also with a kill) and start the old build: its writer open removes the folder that the record does not name, and the store is as it was.
2. **After publish, only with `keep_old`:** `undo_upgrade` puts the record back to the old generation. The old build then opens the store **as it was at the upgrade. Every write after the publish is lost.** The call says how many records that is and needs a flag that says "lose them".
3. **A patch release never changes a number.** The release check fails when a patch tag has other numbers than the tag before it.

**Said plainly, not promised:**

- An older build never reads a new generation. There is no conversion back.
- With the default options, starting a newer build on a store is one-way when that release does a relink: the open relinks and finalizes. Who wants a way back sets `Options::upgrade = Never` and runs `upgrade --keep-old`.
- After finalize, the way back is the user's own copy of the folder from before the upgrade, or a commit point of the old generation in a bucket while its objects are there (section 11). Both without the later writes.
- In a bucket, an undo does not put the bucket back (section 11).

**A kept old generation and privacy.** It holds the text of every user as it was at the upgrade, also of a user deleted since. So `purge_deleted` removes a kept old generation first, and says so in its report: the promise of the purge ("no file of the store holds a deleted document") stays true, and the undo ends there. `drop_before` does not remove it: `inspect` and the status of the server show the kept generation and its bytes.

## 11. S3

- **The upgrade is local.** The order at the start of a writer with `--s3`: the door on the newest manifest (4.3); `prepare`; the door on the folder; the upgrade by the policy; `Store::open`; the uploader. No second mechanism in the bucket.
- **After a rebuild** every file has a new name: the first upload is the whole store. **Not measured.** After a relink the file names are the old names: `Uploader::upload` knows them and uploads only the manifest.
- **Publish in the bucket** is the conditional create of the next manifest, as for every commit. It holds both `meta.json` of one generation (U7).
- **`wal_seq` goes on** (U6), so the check of `prepare` ("the folder is older than the bucket") holds.
- **The old objects** go by the cleanup of today: after `--s3-gc-grace` (30 min) from the manifest that replaced them.
- **Readers.** A reader of the old build refuses the new manifest at its door and keeps the one it has; it answers from the old generation until the cleanup removes the objects, and its status shows the refusal. A reader of the new build cannot read an old manifest (`NeedsUpgrade`). So the order is: set the grace longer than a restart of the readers takes; upgrade the writer; restart the readers with the new build inside the grace. During a long rebuild the readers of the old build answer from the last manifest. The block cache of a reader fills again after a rebuild (new objects).
- **The restore of an old commit point with a new build.** `prepare` on an empty folder: the door on the manifest says "an older index number, a source of this build"; the download goes into `gen-0000000001/`, and the record is written last, before the mark `s3-restoring` goes. Then the folder is an old store like any other: the local upgrade runs. A manifest below the oldest source, or above the build: refused before the download and before the claim.
- **Undo.** After an undo the folder is behind the bucket, and `prepare` refuses it, as it refuses every folder that is behind. The existing rule holds: upload the folder to a prefix with no store. An undo does not delete or change a manifest.
- **The manifest format does not change.**

## 12. Privacy and masking; the traps of the research

**Masking (D77).** `Store::replay` is a third way into the index, next to `Store::add` and `Store::write_scores`. It is allowed for one reason: what it takes comes out of a store, where every text is masked. It is `pub(crate)`, and only the upgrade calls it. The rule in `AGENTS.md` gets one more sentence in the same change. An upgrade takes no mask policy and no price table.

**Places with text.** An upgrade makes one: the new generation folder. No export file, no temporary file outside it. The old generation goes at finalize. Files are unlinked, not overwritten (the limit of `purge_deleted` today).

| Trap of the research | Here |
|---|---|
| Tokenizer changes: a merge copies old tokens | a change of an analyzer is never a relink (C3): the text is tokenized again from the stored text |
| Mixed old and new segments in a merge | only after a relink, and only for a change that passed C1 to C5 with a test of that very merge |
| The first open reads the log with new structs | the door comes first; the tail is read with the decoder of its log number; D25 stays |
| Not enough source to rebuild | section 6 |
| Deletes, scores, sessions, pieces | live documents only; scores are read as documents; session rows are made again; a span with pointers is read by the resolver of its version |
| Two indexes published one by one | one record names one generation with both (U7); a manifest holds both |
| Hard links and cleanup | only files that never change are linked; each generation has its own `meta.json`, `.managed.json`, `wal/`; removing one generation removes names, not the bytes of the other |
| An open is already a change | the door (U1); section 10 says which open is one-way |

## 13. How it is tested

### 13.1 Fixture stores

- **Where:** `testdata/stores/v<index number>-<case>/`: a whole store folder, with `expected.jsonl` (every live span and score after the tail is applied, sorted) and `seed.json`. No lock files.
- **How made:** `crates/core/examples/make_fixture.rs`, run with the RELEASE build of that version, at its tag. It writes spans from the generator of the model test with a fixed seed: every field of `Span` and `Score`; text of the languages of `tests/languages.rs`; a span of 64 levels; a cost above 2 million dollars; a span written twice with `write`; an `upsert`; scores on a trace, a span and a session.
- **Cases:** `closed` (closed clean); `tail` (stopped with records in the log); `apart`, `apart-drop`, `apart-delete` (stopped between the two commits, with the switches that exist: `testing::ABORT_BETWEEN_COMMITS`, `ABORT_IN_DROP`, `ABORT_IN_DELETE`); `dead` (a delete and an `upsert` in the last commit, so `Store::segments` shows `deleted_docs > 0`); `nolog` (`Durability::None`, a file in the spool); later `pieces`.
- **No real data:** the texts come from the generator only. The test `fixtures_are_what_their_seed_makes` makes `expected.jsonl` again from the seed and compares the bytes.
- **Never edited:** `testdata/stores/SHA256SUMS` lists every file; the test `fixtures_are_not_changed` fails on any other byte. A fixture of a published version is never made again.
- **Size:** a few hundred spans each. **Not measured**; the maker fails above 300 KB per fixture, and the number is fixed when the first one exists.
- A test copies a fixture to a temporary folder before it opens it.

### 13.2 The tests, by name

The door and the layout:
- `an_older_build_refuses_a_newer_store_and_changes_nothing`: a store with a higher index number, a higher log number, an unknown feature, an unknown layout, an unknown field in the record. A writer and a read-only open. Every file of the folder is hashed before and after: the spool and the log too. (Fails on today's order: fact 3.)
- `prepare_refuses_a_newer_store_before_the_claim` (`crates/server/tests/s3.rs`): no download, no new manifest. (Fails today: fact 12.)
- `a_folder_that_is_not_a_store_is_refused`, `a_new_store_that_did_not_finish_is_made_again`.
- `the_record_is_replaced_in_one_step`: a child process stops before the temporary file, after it, after the rename and before the flush of the folder; the store opens each time as one whole generation.
- `a_leftover_generation_is_removed_or_the_open_fails` (a folder that cannot be removed is an error that names it).
- `the_numbers_of_tantivy_and_of_the_index_change_together`.
- Every test of today, the model test and `magpie-stress crash`, on the new layout.

The rebuild:
- `identity_rebuild_gives_the_same_store`: in the model test. A random store of the model is rebuilt from the format of the build to itself; every query of the model gives the same answer; the spans are equal as a multiset.
- `rebuild_of_a_store_apart_equals_its_open`: for `apart`, `apart-drop`, `apart-delete`: the rebuild of a copy, opened, holds what an open of another copy holds. This is what keeps the three rules of section 6 equal to `Writer::repair`.
- `the_tail_is_applied_after_an_upgrade`, `a_cut_tail_gives_what_an_open_gives`, `a_whole_record_that_cannot_be_read_stops_the_upgrade_before_the_build`.
- `a_rebuild_masks_nothing_and_prices_nothing`: the upgrade runs with another mask policy and another price table in its options; texts and costs are the ones of the source.
- `a_span_of_126_levels_survives_a_rebuild`, `a_cost_above_two_million_dollars_keeps_its_nano_dollars`, `two_copies_of_a_span_stay_two`.
- `dead_documents_do_not_come_back`, and `the_bytes_are_gone_after_an_upgrade` (the search of `tests/delete.rs` over every file of the store folder after finalize, for a secret that was deleted before the upgrade).
- `the_source_is_untouched_until_publish`: every file of the old generation and the record hashed before the build, after it, and after a verify that fails.
- `a_failed_verify_publishes_nothing`, `a_full_disk_in_a_build_leaves_the_source`, `a_writer_is_refused_while_an_upgrade_runs`.
- `a_kept_old_generation_goes_at_a_purge`, `undo_gives_the_old_store_back`.
- `a_read_only_store_says_that_the_store_moved`.

A crash at every state: `magpie-stress upgrade-crash`. A child runs an upgrade and is killed at a hold point: after prepare; after each k-th batch; after the commit of the build; in the read-back of verify; before the temporary record; after it and before the rename; after the rename and before the flush of the folder; in the middle of finalize. The parent then (a) opens the store and compares it with the model, and (b) runs the upgrade again to its end and compares again. For a kill before the rename, the parent also opens the folder with the door of an "older build" (a test switch that lowers the numbers of the build) and expects the old store, whole.

The relink:
- `relink_keeps_every_answer` (a test-only next index number with one field more at the end), `a_merge_of_an_old_and_a_new_segment_keeps_every_answer`, `a_delete_and_a_purge_after_a_relink`, `relink_of_a_store_apart_is_repaired_by_the_open`, `a_relink_makes_no_second_copy`, `where_a_link_fails_the_file_is_copied`, `the_schema_only_grows_at_its_end`, `a_feature_is_on_disk_before_the_first_write_that_uses_it`, `an_older_build_refuses_after_a_stop_between_the_two_commits_of_a_new_number`.

### 13.3 Planted bugs (file: `results/planted-bugs-anu73.jsonl`)

The door: the spool is emptied before the door; only the span payload is asked; an unknown feature is let through; a read-only open creates the lock file; `prepare` claims before the door.
The record: the rename with no flush of the folder (seen only by the counted flushes, as `testing::MARK_FLUSHES`); the record written in place, not through a temporary file; leftover folders removed before the door.
The rebuild: `upsert` in place of `write` (two copies become one); `Store::add` in place of `replay` (masked again; a deep span refused); costs through `from_doc` alone; dead documents read too; the scores of `score_keys` not taken back for a source that is apart; a drop that is apart reads every span; the tail not carried; the tail carried with new numbers; the commit number of the build is not the number of the source; verify compares counts only; verify reads the source two times; finalize before publish.
The relink: a field put in the middle of the schema; the `meta.json` of the source is written, not the new one; the file of a link is opened for writing.

## 14. The gates

Each gate is one change for one review. After each gate every test is green. Timed runs: a quiet machine, AC power, back to back (Rule 2).

**Gate 1a. The layout and the record. No change of behaviour.** *(In the first public release.)*
- Built: `gen-<number>/`, `store.json`, the creation of a new store, the rule for leftover folders, `internals` helpers for the S3 writer (`local_seq`, `restore_locked`, `is_empty` use the generation folder), the tests that write into `meta.json` by hand moved to the new paths.
- Tests: all of today's; `the_record_is_replaced_in_one_step`; `a_new_store_that_did_not_finish_is_made_again`; `a_leftover_generation_is_removed_or_the_open_fails`; the S3 tests with MinIO.
- Planted bugs: the three of "the record".
- Measured: `bench/magpie/run.sh dev zstd9-b1048576` and `... live` against `main`; the time of an open.
- Stop rule: a load or a query more than 5% slower; one test of `tests/second_writer.rs` that needs a weaker claim.

**Gate 1b. The door, and the numbers.** *(In the first public release.)*
- Built: `door::look`; `log` and `features` in `CommitInfo`; the order of `Store::open`; the door in `prepare`, `Reader::open`, `Reader::update`; `magpiedb::inspect`; a read-only store that says the store moved; the pin of Tantivy's format number.
- Tests: the list "the door and the layout" of 13.2.
- Planted bugs: the five of "the door".
- Measured: the time of the door for one store; for 1,000 small stores in a row.
- Stop rule: a file of a refused store that changed.

**Gate 2. Fixtures.** *(In the first public release.)*
- Built: `make_fixture.rs`, the fixtures of version R, `SHA256SUMS`, the three fixture tests, a line in the release steps: "make the fixtures at the tag".
- Tests: `fixtures_are_what_their_seed_makes`, `fixtures_are_not_changed`, `a_fixture_of_this_build_opens_and_answers`.
- Measured: the bytes of each fixture.
- Stop rule: a fixture that is not the same bytes on a second run of the maker for the parts that the tests compare (`expected.jsonl`).

**Gate 3a. The rebuild as a function, with verify. Nothing is published.**
- Built: the source reader; `Store::replay`; the build into a folder that the caller names; verify; the sentence in `AGENTS.md` on the third way into the index.
- Tests: `identity_rebuild_gives_the_same_store`; the three of `rebuild_of_a_store_apart_equals_its_open`; the tail tests; the masking, depth, cost and copies tests; `dead_documents_do_not_come_back`; `the_source_is_untouched_until_publish` (its build part).
- Planted bugs: the twelve of "the rebuild" but the last.
- Measured: nothing timed.
- Stop rule: one answer of the model that differs. One rule of section 6 that cannot be held equal to `repair` by a test: stop and say so (section 18, question 5).

**Gate 3b. The state machine.**
- Built: prepare, publish, finalize, `keep_old`, undo, `Options::upgrade`, `Error::NeedsUpgrade`, `magpiedb::upgrade`, the free-disk check, `purge_deleted` and a kept generation.
- Tests: `magpie-stress upgrade-crash`; `a_failed_verify_publishes_nothing`; `a_full_disk_in_a_build_leaves_the_source`; `a_writer_is_refused_while_an_upgrade_runs`; `the_bytes_are_gone_after_an_upgrade`; `a_kept_old_generation_goes_at_a_purge`; `undo_gives_the_old_store_back`.
- Planted bugs: finalize before publish; and the planted bugs of 1a again (the record has new writers).
- Measured: nothing timed.
- Stop rule: one kill after which the store is not one whole generation.

**Gate 4. The relink, features, a new log number.**
- Built: 8.2 and the end of 8.3, behind a test-only next index number (no real change of the format rides on this gate).
- Tests: the list "the relink" of 13.2.
- Planted bugs: the three of "the relink".
- Measured: nothing timed. The count of file operations of a relink.
- Stop rule: Tantivy does not merge a segment that lacks a field with one that has it, or gives another answer after: then there is no relink, every step is a rebuild, and the design says so in one line. This is the least checked part (section 19).

**Gate 5. S3.**
- Built: the order of section 11; the restore into a generation folder.
- Tests (MinIO, `S3_TESTS=require`): an upgrade and then an upload, read by a reader of the build; a reader with lowered numbers keeps its manifest and says why; the restore of a manifest of version R, then the upgrade; an undo and then `prepare` (refused with today's words); after a relink no segment file is uploaded again.
- Planted bugs: `crates/server/tests/s3-planted.sh` gets: the door after the claim; a manifest with one `meta.json` of each generation; the upload after a relink sends every file.
- Measured: the bytes and the requests of the first upload after a rebuild and after a relink.
- Stop rule: a reader that shows one index of each generation.

**Gate 6. The command, the server, the packages, the docs.**
- Built: `magpie-server upgrade` and its flags; the words of a server that does not start; 503 for one tenant; `--auto-upgrade`; the calls in Node and Python; `crates/server/README.md`, the package READMEs, `docs/QUICKSTART.md`; the cell "Magpie today" of `docs/MARKET.md`; the box in `docs/img/architecture.py`.
- Tests: the server tests for each sentence above; the shared examples still pass in all three (`cargo test -p magpie-server`, Node, Python).
- Stop rule: none of its own.

**Gate 7. Measure, then promise.** Section 15. Only after it a doc may say how long an upgrade takes.

**Which gates before the first public release:** 1a, 1b and 2 must be in it. 3a to 6 must be done before the first change of a number after the release. Doing them before the release is better: then the release can promise the upgrade in its notes, with a test behind it.

## 15. What must be measured before a promise (all OPEN, all "not measured")

On the 10 M span store of the scale harness, on a quiet machine, on AC power:

1. A rebuild: the wall time of each state (inspect with the checksums; the build; the wait for merges; the read-back of verify; publish; finalize), and spans per second.
2. The peak memory of a rebuild (`phys_footprint`, not RSS: `docs/agents/lessons.md`).
3. The peak disk of a rebuild: the source, the new generation, the room of the merges. Then the factor of 9.4 is replaced by the number.
4. The same with pieces on, when pieces exist: a span is cut again.
5. A relink: the time against the number of files; the disk.
6. The door: the time for one open; for 1,000 tenant stores at a server start.
7. The first upload after a rebuild (MinIO on this machine: not a result for real S3).
8. How long a second build after a crash takes (no build is taken up again): if the time of the largest store that a user has is too long to pay two times, checkpoints become a gate of their own.
9. The time the store takes no writes, and what an OpenTelemetry sender does in that time (how long it tries again before it drops): read in its docs, then tested.

## 16. Not covered

- Stores of builds before the first public release (schema 11 and lower, the span index in the store folder): `export` with that build, `magpie-server import` with the new one.
- A store or a record that somebody changed by hand.
- Writes while a rebuild runs (an online upgrade). Later, if gate 7 says the pause is too long.
- A conversion back to an older format.
- A build that goes on after a crash.
- A rebuild of `traces/` alone for a change of a sum rule.
- A reader of a newer build on an older store (possible later for a relink: `Pinned` holds the `meta.json` in memory, so a read-only open could read old files with the new schema and write nothing).
- Tenants with S3: not built at all today (`docs/S3.md`).
- Windows, and file systems where a lock, a rename or a flush does not do what it does on a local disk (the limits of D97).
- A Tantivy version that no longer reads the format of a supported source: then that build links the old Tantivy under a second name for the source reader, or the source is retired with a named build in between. Decided when it happens.
- The stores of the benchmarks in this repo: made again by the harness.

## 17. Decisions for PLAN.md when this is built

1. The numbers: layout, index (`schema_version`), log, features; where each is; one index number for schema, tokenizer, stored form, derived rows and Tantivy's format.
2. The door: before any change; both payloads; the same function for a path, a manifest and a reader.
3. Generations and the record; publish is the replace of the record; one rule removes every folder that the record does not name.
4. No build is taken up again after a crash.
5. The source of a rebuild is the live stored documents; the three rules for a source that is apart.
6. `Store::replay`: the third way into the index; no mask, no price, no depth rule.
7. The tail is carried in the new form with its numbers; the first open applies it.
8. A relink only under C1 to C5 and a test; the schema only grows at its end.
9. `Options::upgrade`: `Compatible` by default; a rebuild is never the default of an open.
10. Downgrade: until publish; after it only with `keep_old`, without the later writes; a purge ends it.
11. S3: the upgrade is local; the door before the claim; the grace is the time for the readers.
12. Fixtures: made by the release build at its tag, never changed.

## 18. Open questions for a review

1. **The layout.** Is moving the span index out of the store folder, before the release, the right price for one atomic publish? The other way (a mark, and "finish at the next open") keeps the layout and gives up U2 and U7 as they are written.
2. **The numbers in the payload, the pointer in the record.** Is there a case where a build must know a number and cannot read a payload (a generation with no commit yet is taken as "the numbers of this build")?
3. **Relink by default at an open.** It makes the start of a newer build one-way for some releases. Should the default be `Never`, with more steps for an operator?
4. **`keep_old`.** Default off. Should a kept generation have a longest life? Is "a purge removes it" the right rule, or should the purge refuse and ask?
5. **The three rules for a source that is apart** are a second copy of `Writer::repair`. Is the test `rebuild_of_a_store_apart_equals_its_open` enough to hold them together? It can run only while the build can open the format of the fixture, so for an older fixture the rules stand alone.
6. **Verify reads the new generation whole.** Is one more pass the right price before the source is removed? Is a sum of hashes strong enough against a span that is lost while another is doubled (a sum of 128-bit hashes of the JSON; a count next to it)?
7. **The feature `pointers`** is asked of gate 3b of pieces. If the first release comes before gate 3b, the feature list is what makes a release-1 build refuse a store with pointers. Is a feature right, or a new index number?
8. **The tail and a delete by filter:** applied by the new tokenizer (8.3). Is that acceptable, or must an upgrade refuse a source whose tail holds a delete by filter with a text condition?
9. **A read-only store on a path after a new generation:** old answers until its `refresh` fails. Should every query fail at once?
10. **The summary of a trace** must be a function of the set of its spans, whatever their order, or a rebuild gives another summary than the source had. The model test says so for the orders it makes. Does a rebuild make an order it never makes (oldest first over the whole store)?
11. **`deny_unknown_fields` on the record** means every new field of the record is a new layout number. Too strict?
12. **Fixtures of two real old formats of this repo** (schema 9 to 11 is a rebuild; 10 to 11 is a relink by C1 to C5) could prove the code on a real change before the release. They are of builds that were never published, and their folders would be put into the new layout by hand. Worth it?

## 19. What I did not check

- **Tantivy, merges:** how the merger of 0.27.0 handles a segment that has no data of a field that the schema has (postings, columns, the doc store). Not read. Read: only `SegmentReader::inverted_index` and `get_fieldnorms_reader`.
- **Tantivy, columns:** that a column that a segment does not have reads as empty. Not read in the source; the code of today relies on it (`SpanColumns::open` in `export.rs` opens columns that are "written only when the span has the value").
- **Tantivy, tokenizers:** that no read of a stored document and no open of a segment asks for the tokenizer of a field. Read: `Index::open` takes none, and the lookup is in `tokenizer_for_field` (`src/index/index.rs`). Not read: every caller of it.
- **Tantivy:** that `Index::open` on a folder that refuses writes (`Pinned`) writes nothing for an index of an older Tantivy format. The read-only store of today opens that way for the format of today.
- **Tantivy:** the form of `meta.json` across Tantivy versions; that a `meta.json` written from `IndexMeta` with another schema opens (the base of the relink).
- **The summary rules** (`trace::Running`): not read for order dependence (question 10).
- **`ByNum`** (`store/delete.rs`): its second argument was not read; the rule "spans whose trace number has a live summary" is from `finish_delete`.
- **`Writer::delete_inner`:** that every change of scores of a delete is in the traces commit. Not read.
- **`Uploader::upload`:** read for the rule "a known name is not uploaded again"; the cleanup (`gc`) was not read.
- **`crates/server/src/tenants.rs`:** not read; what section 9.2 says about tenants is a design, not a description.
- **Hard links** on the file systems that users have; the cost of removing a large folder.
- **The bindings** (Node, Python): not read.
- **The git history of `SCHEMA_VERSION`:** what 8.2 says about the old steps is from the comment in `span.rs` and the order of the fields today.
- **Line 327 and after of `docs/market/11-upgrade-and-takeover.md`** (the list of links): not read.
- **Nothing was run.** No number in this document is a result.
