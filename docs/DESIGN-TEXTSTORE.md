# Design: disk round 2 for text with few repeats. Magpie's own text store (ANU-72). Revision 2

**Status: DESIGN ON PAPER. Nothing of it is built.** Revision 2: 2026-12-03, base `main` at `103204c` (schema 12). Revision 1: `git show c0b0bc3:docs/DESIGN-TEXTSTORE.md`. Every statement about Tantivy names its file in `~/.cargo/registry/src/*/tantivy-0.27.0`; every statement about Magpie names its file and function on `103204c`. Every byte number names its source; a number with no measured source says ESTIMATE. **No time in this design is measured.** The decisions are D220 to D229, all **PROPOSED, not decided**.

## The review of revision 1, and what revision 2 does

A second model (Codex Astra) read revision 1: "do step 0 after changes", six findings. I read each against the source; none was wrong.

| Finding | Checked | Revision 2 |
|---|---|---|
| P1. A map by `SegmentId`, filled at the first text read, does not keep a text file alive: a reader opens Tantivy's own files under `META_LOCK` (`reader/mod.rs` `open_segment_readers`), but no custom file (`index/segment_reader.rs` `open`); a merge and its clean-up can delete `A.<ext>` before the first text read of an old snapshot; the export keeps bare `SegmentReader`s after it drops the searcher (`export.rs`: "only the segments are kept") | True | 2.6: the text files are part of the snapshot, opened with a retry protocol before the snapshot is shown, held by it and by the export, never looked up later (D228) |
| P1. The kept preview is also how a reader picks the copy of a span id that the summary chose (`query.rs` `trace_texts`, `Of::Starts`, `stored_texts`; `trace.rs` `Running`), and a short kept preview means "the whole text" | True (`trace_texts`: "A kept text of fewer than `KEPT_PREVIEW_CHARS` characters is the whole text") | 3: previews by reference are OUT of round 2; the previews stay inline as today; what a later round needs is written down (3.2) |
| P2. D224 has no complete routing (two runs sparse in doc id, input and output in different runs, big records), and a plugin's merge does not see the summaries of the other index (`plugin.rs` `PluginMergeContext`) | True | D224's routing is dropped from round 2; its requirements are in 3.2 |
| P2. The byte range of revision 1 mixed scenarios (one dictionary copy against D222's one per segment; F73's whole documents against texts alone; summary previews from schema 11) | True: the review's arithmetic is right | 6: step 0 is run: ONE complete layout per data set, with the real segments of a load, which of them a merge wrote, the plugin's own bytes and the doc store without the texts |
| P2. Level 9 alone does not make the load path or the memory safe: a plugin writer's `mem_usage` counts in Tantivy's flush threshold (`indexer/segment_writer.rs`, `index_writer.rs`), merges run during a load, training has memory | True | 2.3: a streaming writer with a bound, training admission and fallbacks; gates on the whole load with its merges (D229) |
| P2. The gates miss the text reads of the fast search (gate 4 reads owner texts through `owners::Texts`), cold reads, and the purge and reader races | True | 5: those gates and tests |

## Summary

- **Why.** On text with few repeats Magpie is still behind Quickwit's old run on `small`, and zstd 19 at write time is ruled out (D213). F73 measured offline that a trained zstd dictionary at level 9 saves 5.7% to 11.1% of the span blocks.
- **Round 2 is one thing: a text store of Magpie's own** as a Tantivy 0.27 `SegmentPlugin`. `input`, `output` and the end bytes of a cut text leave Tantivy's doc store; a commit packs them at zstd 9 with no dictionary; a merge that writes a segment of 64 MiB of text or more trains a dictionary on that segment's own live texts and packs with it. The dictionary lives in the segment's file and dies with it, so a purge (which writes every segment with a deleted document again) trains again from live texts only. The text files are part of every snapshot. The previews stay inline.
- **Step 0, measured (section 6):** one complete layout per data set (schema 12, pieces on), from the real segments of a load. With the policy of D221 (a dictionary only where a merge wrote 64 MiB of text or more) the store is **2.62% smaller on `small` (500,926,413 bytes of files), 1.01% on `real-wildchat`, 2.54% on `real-swe-smith`**; the split alone, with no dictionary, is 0.47% and 0.43% LARGER on the first two (0.61% smaller on `real-swe-smith`). In each load one final segment is a merge output, and it is the only one that gets a dictionary.
- **Go / no-go by the design's own stop rule:** **NO-GO for a prototype.** The stop rule of 6.4 asks `small` below Quickwit's 477,106,176 bytes at the same boundary. The layout is 23,820,237 bytes above it in file lengths (500.9 MB), and 53,705,764 above it in allocated bytes (530.8 MB estimate), which is the boundary of Quickwit's number (6.3). Even a dictionary in every segment (500.2 MB) and F71's previews by reference (17.7 MB, not in round 2) would not bring it under 477.1 MB. The design goes back to the table (6.4).

## 1. The facts this design stands on

| Fact | Where |
|---|---|
| Tantivy 0.27's doc store compressor is a closed enum (none, LZ4, zstd with a level), with no dictionary; the footer has one byte for it and `Decompressor::from_id` panics on an unknown id | `store/compressors.rs`, `store/decompressors.rs`, `store/footer.rs`; F73 |
| `SegmentPlugin` is public: a plugin owns files of its own in each segment (`SegmentComponent::Custom(ext)`); its writer gets every whole document in doc order right after the built-in store (`add_document`, stored fields or not); it has its own `merge(PluginMergeContext)` with the source readers, the doc id mapping, the target segment, the schema and the settings, and nothing of another index | `plugin.rs`, `indexer/segment_writer.rs`, `index/index.rs` |
| The plugin set is fixed when an index is made (`persisted_custom_extensions` in `meta.json`) and checked when an `IndexWriter` is made (`validate_plugins`: `MissingPlugin`, `UnexpectedPlugin`), NOT at `Index::open`, which restores only the built-in plugins; a custom plugin must be registered again after every open; a read-only path that makes no writer has no such guard | `index/index.rs` (`validate_plugins`, `register_plugin`), `indexer/index_writer.rs`; F73 note |
| A plugin writer's `mem_usage` is part of the memory that decides when Tantivy flushes a segment | `indexer/segment_writer.rs`, `indexer/index_writer.rs` |
| A reader opens the built-in files of each segment under `META_LOCK`, then lets it go; no custom file is opened there; `Segment::open_read(Custom(ext))` resolves the name again later; a file that a reader has open stays readable after an unlink (Unix) | `reader/mod.rs` `open_segment_readers`, `index/segment_reader.rs` |
| The files of a living segment include the plugin's files (`IndexMeta::list_segment_files` adds the persisted extensions), so Tantivy's clean-up and Magpie's `remove_unfinished` keep them | `index/index_meta.rs`, `index/index.rs` `list_segment_files`; `store.rs` `remove_unfinished` |
| A file written through Tantivy's `Directory` (`open_write`, also `atomic_write`) is registered as managed; `garbage_collect` deletes every managed file that no living segment lists | `directory/managed_directory.rs` |
| A commit's segment files are on stable storage before `meta.json` names them (`sync_directory` before `meta.json`; `IndexDir` writes each file with `terminate_ref` and flushes the drive there) | `indexer/segment_updater.rs` `save_metas`; `crates/core/src/dir.rs` |
| Each plugin's `serialize` runs before `SegmentWriter::finalize` returns; `IndexMerger::write` calls every plugin's `merge` before it returns, and the merge is published after it | `indexer/segment_writer.rs`, `indexer/merger.rs`, `indexer/segment_updater.rs` |
| Tantivy's store merge stacks a source's blocks as they are only with no deletes, at least 6 blocks and the same compressor | `store/plugin.rs` `merge` |
| The span index is sorted only with `Options::cluster_by_trace` (off by default) | `store.rs` `create_index` |
| Magpie's snapshot is the pair of searchers in `snap`, set after a commit (`commit_inner`, `finish_spans`), at open, and in a read-only store's `Follow::load` (which pins both `meta.json` first) | `store.rs` |
| Every read of a stored span TEXT goes through `owners::Texts` except the physical copy of a rebuild (`copy_document`); `Texts` is made per call, per export, per batch | `crates/core/docs/agent-pieces.md`; `owners.rs`; `store.rs` `copy_document` |
| `open_index` refuses another schema from the commit payload (`payload_seq`) and the schema JSON (`check_schema`) before any index writer is made; a refused open has emptied the spool first (gate D's open fault) | `store.rs`; `docs/DESIGN-UPGRADE.md` gate D |
| A purge writes every segment with a deleted document again (round 1 by groups, round 2 each alone), and Tantivy puts a later delete on a merge that ends after it | `store/delete.rs` `purge_deleted`; `indexer/segment_updater.rs` |
| The S3 writer takes a commit's files from `CommitPoint::files` (the files of `meta.json`'s segments, with the persisted extensions) and opens them in the commit hook | `store.rs`; `crates/s3/src/writer.rs` |
| `zstd` 0.14.5 is in the tree with `zdict_builder` on | `cargo tree -p magpiedb -e features -i zstd`; F73 |

## 2. The text store

### 2.1 What moves, and what stays

- **Moves:** every value of `input` and `output` of a span document (one value for a whole text, one per own piece of a cut text) and the end bytes of a cut text (`r_in_end`, `r_out_end`). `input` and `output` stay indexed with positions (the search does not change) and lose `STORED`; `r_in_end`, `r_out_end` leave the schema of the doc store.
- **Stays in Tantivy's doc store:** ids, numbers, `name`, `kind`, `model`, `error`, `attributes`, `events`, `status`, `pv_in`, `pv_out`. **The traces index does not change** (the previews stay inline, section 3).

### 2.2 The file of a segment (D220)

- **D220 (PROPOSED).** A `SegmentPlugin` of `magpiedb` on the span index only, one extension (a name such as `mtext`). Not a fork.
- **The file:** a header of 16 bytes (a format number, the dictionary's length, its checksum), the dictionary when the segment has one, the blocks, an index of 12 bytes per block (the first doc id, the byte offset), a footer of 16 bytes (the offset of the index, the count of blocks, a checksum of header and index), then Tantivy's file footer. A block is a u32 length and one zstd frame. Its payload: the records of consecutive documents, a u32 offset per document and a u32 count (Tantivy's own layout). A block closes as Tantivy's does: when its bytes plus 8 per document pass 1 MiB. A record, for the input then the output: the count of values (VInt), each value (VInt length, bytes), the end bytes (VInt length, bytes); a document with no text has the 4 bytes of an empty record. Step 0 measures exactly this layout.
- **A record over one block** is a block alone (as in Tantivy's store). Step 0 counts them.

### 2.3 Writing, packing and memory (D221, D229)

- **D221 (PROPOSED). The commit packs at zstd 9 with no dictionary; a merge whose output holds at least 64 MiB of text trains one** (1 MiB at 256 MiB of text or more, else 256 KiB; never 128 KiB or less, F73) **on the live records of its own output, and keeps it only when the blocks with it plus the dictionary are smaller than without.** Training on the texts it packs is not a held-out test, and it is not "at least as good as F73" (the samples, the sizes and the records differ): step 0 measures it.
- **D229 (PROPOSED). The resource rules.**
  - **The writer streams.** `create_writer` opens the segment's file (`segment.open_write(Custom(ext))`); `add_document` appends the record to the open block, and when the block closes it packs it and writes it. Its memory is one block (1 MiB and offsets) and one compressor; `mem_usage` says that, so the flush threshold moves by about 1 MiB per writer, not by the text of a segment. `serialize` packs the last block, writes the index and the footer, and closes the file with its Tantivy footer before it returns, and returns every error.
  - **No sorted index in round 2.** With `cluster_by_trace` Tantivy writes its store to a temporary file and orders it at `serialize`; the plugin would need the same with a second file name. A store with the text store refuses `cluster_by_trace` at open (it is off by default; a bench variant only).
  - **A merge reads twice and holds a bound.** Pass 1 takes a seeded sample of the live records (at most 100 times the dictionary and 64 MB) and trains. Pass 2 reads the live records in the mapping's order and packs them. Its memory: the sample, the trainer's own (not measured: a gate), one block.
  - **Admission:** one training at a time per process (a server holds many stores). A merge that finds the trainer busy, or whose training fails, packs with no dictionary; a later merge of that segment can train. A dictionary is never trained on dead records, and never kept from a source.
- **The load is not "unchanged".** Today the doc store packs whole documents at level 9; with the text store, the doc store packs the rest and the plugin packs the texts, both at level 9, in two streams. Step 0: the split alone, with no dictionary, is +0.47% (`small`), +0.43% (`real-wildchat`) and -0.61% (`real-swe-smith`) of the store (6.2). Merges during a load now train. So the load gate (section 5) is the whole load with its merges and their backlog, not the codec alone.

### 2.4 Where the dictionary lives (D222)

- **D222 (PROPOSED). One dictionary per segment, in the segment's own text file.** It is flushed with the file before `meta.json` names the segment and deleted with the segment by Tantivy's clean-up. Step 0 counts each copy.
- **Not chosen: one dictionary shared by a group of segments** outside the segments: it cannot live in Tantivy's `Directory` (its clean-up deletes it), it needs lists, reference counts and an order of flushes, and a purge would write again every segment that used it.

### 2.5 How a merge carries the blocks

- **Stack** a source's blocks byte for byte only when the index is not sorted, the source has no deleted document, and the source's dictionary is the target's (both none). Tantivy's own rule, with the dictionary as part of "the same compressor".
- **Pack again** in every other case, and always when the target gets a dictionary. A deleted document is never copied (the mapping has live documents only).

### 2.6 Reads, and the life of a text file (D223, D228)

- **D223 (PROPOSED).** For a span document, `Fields::text` and `Fields::text_start` are no longer a source of its text. `owners::Texts` (`whole`, `text`, `start`) and the rebuild's copy (`copy_document`) read the records of (segment, doc) from the text file of the snapshot they were given.
- **D228 (PROPOSED). The text files are part of the snapshot.** The snapshot becomes three things: the span searcher, the traces searcher, and an `Arc` of the open text file of every segment of the span searcher. Wherever `snap` is set today (after a commit, in `finish_spans`, at open, in `Follow::load`): reload the readers; then take `META_LOCK`, open the text file of every segment of the new span searcher and check its header and footer, let the lock go; only then set the snapshot. A file that is not there means that its segment is no longer living (a merge and its clean-up ran after the reload): reload and try again, a bounded number of times, then return the error and KEEP the old snapshot. Never a current segment in place of an old one, never an empty text.
  - An open file stays readable after an unlink (Unix), so a snapshot can be used for as long as it is held: a query, a page, `get_trace`, and the export, which keeps each segment's text file with its `SegmentReader` until it has passed that segment.
  - A text file reader holds its file, its block cache (bounded in bytes, as `doc_cache_blocks`, D70) and its dictionary, made once per reader, never once per `Texts` call. Snapshots share a reader through a map of WEAK references by `SegmentId`: an entry dies with the last snapshot that holds it, so a purge does not leave old dictionaries held.
  - The plugin is registered on the span index at every open path: `create_index`, `open_index`, `Follow::open` (a read-only store and `open_on`); one helper. A read-only path makes no writer, so `MissingPlugin` does not guard it: the helper checks that `meta.json` names the extension and that every segment's file has a valid header. `CommitPoint::files` needs only the persisted extension list.
- **What a read costs:** a stored span document is now read from two files: the doc store block (ids, numbers) and the text block. The doc store without the texts is 37.6 MB on `small` against 166.0 MB with them (step 0, 6.2). Not measured in time: the read gates of section 5 decide.

### 2.7 Crash safety

- **The writer's duty:** write through `segment.open_write(Custom(ext))`; close the writer with its Tantivy footer before `serialize` or `merge` returns; return every error of write, close and flush. Tantivy does not finish a plugin's file for it.
- **With it:** a commit's text file is on stable storage before `meta.json` names its segment; a crash before `meta.json` leaves a file that `remove_unfinished` deletes at the next open. A crash during a merge, also during its training, leaves the sources published and the target unpublished. The write log and the two-index commit with `repair` do not change. This is read in the source, not tried by a kill; a kill test does not prove the order of a power cut.

### 2.8 The privacy rule (D225)

- **Said plainly:** after a delete and before a purge, a deleted text can be in a dictionary, also in one that live blocks use. An ordinary merge is not a deadline: a finished segment keeps up to a third dead documents (`merge.rs`, D56).
- **D225 (PROPOSED).** A dictionary is trained only on the live records of the segment it packs, when that segment is written, and stored only in that segment's file. A merge never stacks a block of a source with deleted documents and never keeps a source's dictionary. So a purge that returns `segments_with_deleted: 0` leaves no dictionary trained on a document deleted before the call. A purge that stopped in the middle (a crash) is not an erasure: call it again (it finds what is left).
- **Limits:** as today's purge: files unlinked, not overwritten; a read-only process or a held snapshot keeps old files until it lets them go; copies outside the folder (backups, S3 objects) are not touched.

## 3. Previews: inline in round 2 (D224)

- **D224 (PROPOSED). Round 2 keeps every preview as a stored copy:** `tr_input`, `tr_output` in the summary, `pv_in`, `pv_out` in the span. The review showed why "by reference" is not a byte question first: the kept preview is how a reader picks the copy of a span id that a summary chose (`Running`'s rules, `Of::Starts`), and a short kept preview means "the whole text".

### 3.1 What a page of 50 rows would unpack (counted; hypothetical)

`disk::page` (`results/textstore/page-*.json`) counts the blocks that hold the documents of a page when today's whole documents are packed again in blocks of a size. It is not the layout of this design (the texts alone, stacked short blocks), and not a time. The newest 50 traces by reference with 1 MiB blocks: 1 block, 734,108 bytes on `real-wildchat` (written in time order), 49 blocks, 51,232,839 bytes on `small` (written in random time order), against 526,745 and 823,667 bytes from the summaries today. Neither data set has sessions.

### 3.2 What a later round needs before previews by reference

1. **A persisted mode per text of a summary:** no text, an inline preview, or a reference; a reader decodes a row by its mode, never by the option it was opened with; mixed rows (input inline, output by reference); a store reopened with the option changed keeps old rows as they are.
2. **A reference that reproduces `Running`'s choice:** a reference only when the source span id has exactly one live document at the commit that builds the summary, else inline (copies with other texts, ties); tests with copies of different texts, input and output from different copies, empty texts, Unicode at the 200th character, long previews, sessions, rebuild, purge, a merge with a read-only refresh, and a reopen with the option on then off; every answer equal to schema 12's.
3. **Routing, if small blocks are wanted:** a complete map from (doc id, which text, value) to run, block and record, kept through stacking; an input for the merge from the traces index (the plugin's merge does not have it) and its life against later commits; bounded prefix chunks for a long text; bytes fetched and bytes unpacked counted apart; tests of scattered and filtered pages, segments that never merge, and old texts that become sources.

## 4. The format: schema 13 (D226)

- **D226 (PROPOSED).** `SCHEMA_VERSION` 13: `input`, `output` not stored; `r_in_end`, `r_out_end` out of the doc store; the span index made with the text store plugin. As D211: a store of schema 12 is refused at open (writer, read-only, `open_on`); the way up is `export` with the old build and `magpie-server import` with the new one.
- **The order to keep:** `open_index` refuses another schema from the payload and the schema JSON before any index writer is made, so both directions get Magpie's message; the plugin is registered right after `Index::open`, before any writer, merge or clean-up. The one change a refused open makes today, the emptied spool, is gate D's fault (`docs/DESIGN-UPGRADE.md` part A, not built): schema 13 comes after gate D, or carries gate D's test for both directions. (Gate D is built since 2026-12-03, F76: the door refuses another number before the spool is emptied, and `tests/compat.rs` checks both directions.)
- **S3:** the files of a commit come from `CommitPoint::files`, which lists the persisted extensions, so a text file goes with its segment. To test: upload, manifest, restore, `open_on`. A first read through `open_on` fetches a text file's header (with the dictionary) besides the tail that `prefetch_tails` fetches today: count the requests.

## 5. Tests, planted bugs and gates

**Tests (each fails without its part):**
- `the_text_store_reads_back_everywhere`: every read of 5.1 against a control store with no text store (texts, previews, export lines as a set, `get_trace`), pieces on and off, cut texts, pointer texts, empty texts, a record of exactly a block and of more than a block.
- `a_snapshot_keeps_its_text_files` (D228): hold a read-only snapshot and an export before their first text read; merge, purge and clean up in another process; then read every old text, refresh, read the new snapshot. A text file missing or damaged at open and at refresh: the new snapshot fails, the old one stays. A count of the registration on every open path.
- The model test with the text store on: `check_state` reads every text; seeds with merges, upserts, deletes, drops, purges, reopens.
- `a_merge_stacks_only_what_it_may`: a source with a deleted document, two dictionaries, a target that gets a dictionary: packed again (a test hook counts it); a clean source with no dictionary is stacked byte for byte.
- The privacy tests of D225: a secret in many spans so that the trainer takes it (asserted in the dictionary bytes BEFORE the delete); delete, purge, then the decoded records, the dictionaries, the postings and the columns hold no secret (a raw search of compressed files alone is not enough; `tests/delete.rs` says so); a merge held after its training, a delete that comes before its publication, racing purge round 1; a kill after one purge target is published and before the rest, reopen, purge again; a live block that shares a dictionary with the deleted document; a segment under 64 MiB after the delete; a segment with no live document left.
- `a_plugin_file_of_a_living_segment_survives_remove_unfinished`; `magpie-stress crash` with kill points in `serialize`, in `merge`, in the training.
- The refusal tests of section 4; `disk::parts` adds up with the plugin's `space_usage`.

**Planted bugs (each must fail a test above):** `Fields::text` read on a span document; `copy_document` copies no text; the end bytes left out; the empty record left out (the doc ids shift); a text file looked up at the first read instead of held by the snapshot; a refresh that sets the snapshot before its text files are open; a merge that stacks a source with a deleted document; a merge that stacks across two dictionaries; a merge that keeps a source's dictionary (the privacy bug); training samples from dead documents; the dictionary checksum of the header not checked (a wrong dictionary must be an error, never other text); a block index off by one; a dictionary made once per `Texts` call; the plugin not registered on a read-only open.

**Gates (each on a quiet machine, AC power, five back-to-back rounds against `main`, every answer checked; the stop rule is any one that fails):**

| gate | rule |
|---|---|
| bytes, `small` with pieces on | below Quickwit's old run AT THE SAME BOUNDARY (section 6.3), and Quickwit run again on the same data with the fair harness before any claim |
| bytes, every other data set (`real-wildchat`, `real-swe-smith`, `heavy`, `real-lmcache`) | not larger than schema 12 |
| the load with its merges | at most 1.10 times `main` (median), with the merges' backlog at its end, the bytes they wrote again, and a purge's duration measured |
| reads, cold (first read after open, after a merge, after a refresh) and warm: `get_span`, `get_trace` (Q4), a page of 50 search results (Q22), a page of 50 traces (Q23), a page of sessions on data with sessions, the export | at most 1.10 times `main` (median and p95) |
| the text reads of the fast search (gate 4): a long phrase verified against owner texts, the scan fallback, `contains` and `prefix`, each with selective trace and time filters, and sparse pages | at most 1.10 times `main`; counted: text blocks, doc store blocks, dictionaries made, bytes fetched and unpacked |
| peak memory of a load, of a merge that trains, of a search that reads texts | at most 1.15 times `main` |
| the snapshot test, the privacy tests, the crash test, the model test | pass |

## 6. Step 0, measured, and the order to build in

### 6.1 How step 0 was made (`results/textstore/step0.sh`, `step0.py`, `disk::split`)

- **The load:** `magpie-bench ingest` of each data set, pieces on, the default doc store (zstd 9, 1 MiB blocks), schema 12 on `main` at `103204c`; `disk::parts` right after it; then the store's bytes at three boundaries (files of the segments that `meta.json` names; every file of the store folder; `du`), the sha256 of the data file; the store and the work files deleted after the run.
- **`disk::split`** (`crates/core/src/disk.rs`, an ignored test, a measurement tool): every live span document of each real segment stored again through Tantivy's own `StoreWriter` with the store's settings, twice, into counters: whole (the control) and without `input`, `output`, `r_in_end`, `r_out_end` (the doc store of this design); the moved values, exact (each value as stored, the end bytes), into a work file in `/tmp`.
- **`step0.py`:** the text file of 2.2, byte for byte (records, blocks closed by Tantivy's rule, zstd 9 frames, the index of 12 bytes per block, the header and footer of 16 bytes each, Tantivy's file footer as long as the segment's real `.store` footer), per real segment. Every record is encoded and decoded back to its values, every block unpacked and every record compared (no FAIL). A dictionary per segment trained on that segment's own live records (D221: 1 MiB at 256 MiB of text, else 256 KiB; seeded sample, at most 100 times the dictionary and 64 MB), kept only when it saves.
- **Which segments a merge wrote:** the commits of the load made again from the data file with the bench's rule (`bench/magpie/src/main.rs`: batches of 1,000 lines, a commit when the batch brings the uncommitted bytes to 64 MiB or more, one at the end); a final segment whose document count is one commit's count is a commit's own segment, any other count a merge output; the counts add up to the spans (checked). No delete, no upsert, no sorted index in these loads (0 deleted documents).
- **A change, not a guess:** change = (doc store without texts + text files) - (whole documents stored again), both stored again the same way; the whole documents stored again are within 0.01% to 0.06% of the store's `.store` files (the stacked short blocks of merges). Each total = the measured store + the change.
- **Arms:** B, the split with no dictionary; C, the policy (D221: merge outputs of 64 MiB of text or more); D, a dictionary in every final segment of 64 MiB or more (optimistic: as if every one were written by a merge); E, a dictionary in every final segment.

### 6.2 The complete layout, per data set

| | `small` | `real-wildchat` | `real-swe-smith` |
|---|---:|---:|---:|
| store today, file lengths (`disk_bytes`) | 514,419,625 | 578,941,008 | 338,663,077 |
| commits of the load; final span segments; of them merge outputs | 17; 3; 1 | 14; 7; 1 | 18; 4; 1 |
| text of each final segment, bytes (the merge output first) | 612,009,422; 40,249,766; 29,466,703 | 379,596,073; 48,066,180; 48,217,268; 47,489,849; 47,390,042; 47,051,058; 11,227,598 | 596,207,030; 40,230,341; 39,311,667; 20,912,558 |
| whole span documents stored again (the control) | 165,972,886 | 196,091,008 | 97,001,235 |
| doc store without the texts | 37,610,095 | 25,094,407 | 9,867,950 |
| text files, no dictionary | 130,762,767 | 173,458,233 | 85,063,821 |
| of them the plugin's own bytes (index, header, footer, Tantivy's footer) | 8,344 | 8,190 | 8,520 |
| largest record; records over one block | 6,546; 0 | 50,790; 0 | 144,128; 0 |
| **B, split, no dictionary: change** | **+2,399,976 (+0.47%)** | **+2,461,632 (+0.43%)** | **-2,069,464 (-0.61%)** |
| C, the policy: segments with a dictionary; dictionary bytes | 1; 1,048,576 | 1; 1,048,576 | 1; 1,048,576 |
| C: text files | 114,869,579 | 165,150,935 | 78,534,845 |
| **C, the policy: change** | **-13,493,212 (-2.62%)** | **-5,845,666 (-1.01%)** | **-8,598,440 (-2.54%)** |
| **C: the store, file lengths** | **500,926,413** | **573,095,342** | **330,064,637** |
| D, every segment of 64 MiB or more | as C (no commit's segment reaches 64 MiB of text) | as C | as C |
| E, every segment: change; the store | -14,196,188 (-2.76%); 500,223,437 | -8,436,052 (-1.46%); 570,504,956 | -8,969,451 (-2.65%); 329,693,626 |

What it says:
1. **Splitting the texts out costs bytes before any dictionary** on `small` and `real-wildchat` (+0.47%, +0.43%): the doc store loses the packing that the fields of one document share. On `real-swe-smith` it saves 0.61%.
2. **Only merge outputs get a dictionary, and a load leaves few of them:** one per data set. The segments of the last commits hold 11 to 48 MB of text each, under 64 MiB, and never merged.
3. **The dictionary on the one big segment saves 6.5 to 15.9 MB of its blocks, net** (`small`: 117,368,861 to 100,427,097 plus 1,048,576; `real-wildchat`: 104,791,457 to 95,435,583 plus 1,048,576; `real-swe-smith`: 72,717,380 to 65,139,828 plus 1,048,576). Trained on its own segment it saved 13.5% (`small`), 7.9% (`real-wildchat`) and 9.0% (`real-swe-smith`) of those blocks with the dictionary counted.
4. **A dictionary in every segment adds little:** 0.7 MB, 2.6 MB and 0.4 MB more than the policy (E against C): the small segments pay for their own copy.
5. **The whole layout is 1.0% to 2.6% of the store.** F73's held-out estimate on whole documents was 3.7%, 2.5% and 1.7%; the split costs and the policy's few dictionaries take most of it back.

### 6.3 Which boundary 477.1 MB is

- **477,106,176 bytes is `du` (allocated bytes) of Quickwit 0.9.3's index folder, `qwdata/indexes/spans`: its one split and `metastore.json`**, Quickwit in Docker on a bind mount, measured from the macOS side (`results/quickwit-default-small.json`, `bench/quickwit/run.sh`: `du -sk "$DATA/indexes/spans"`). It is not file lengths and not the whole `qwdata` folder.
- **The three boundaries** (the fair harness records the first two for Quickwit, `bench/quickwit/query.mjs`: `disk_live_bytes` = `size_published_splits`, `disk_store_bytes` = file lengths of the whole `qwdata`; neither was run for `small`, Docker): (1) live published files, (2) every file of the store, file lengths, (3) allocated bytes (`du`).
- **Magpie, measured** (`step0-boundaries-*.json`):

| | `small` | `real-wildchat` | `real-swe-smith` |
|---|---:|---:|---:|
| (1) live files (the segments `meta.json` names, both indexes) | 514,362,033 | 578,880,559 | 338,604,661 |
| (2) every file of the store folder | 514,419,625 | 578,941,008 | 338,663,077 |
| (3) allocated (`du`) | 544,305,152 | 617,472,000 | 363,876,352 |
| (3) minus (2) | 29,885,527 (5.81%) | 38,530,992 (6.66%) | 25,213,275 (7.44%) |

- **Allocated bytes are 5.8% to 7.4% over the file lengths** on this Mac's file system (APFS, blocks of 4,096 bytes): every file of a finished store is allocated past its end (`allocation-real-wildchat-on.json`: 93 files, about 414 KB each on average). Neither Magpie's nor Tantivy's directory asks for it (no `set_len`, `fallocate` or `F_PREALLOCATE` in `crates/core/src` or `tantivy-0.27.0/src/directory`): the file system reserves it. Not measured: whether it goes away later, and what a Linux file system does. Quickwit's number on the same host is one big split file and a small metastore.
- **The step 0 layout against 477,106,176:** at Quickwit's own boundary (3), 530,811,940 (an estimate: today's `du` plus the change, each new file rounded on its own) is 53,705,764 above; in file lengths, 500,926,413 is 23,820,237 above, and Quickwit's own file lengths cannot be larger than its `du` by much. **At no boundary is the layout under 477.1 MB.** A fair claim needs Quickwit run again with the fair harness (boundaries 1 and 2) on the same data.

### 6.4 The order

**The stop rule (unchanged from revision 1): if step 0 does not bring `small` below Quickwit's 477.1 MB at the same boundary, the design goes back to the table before step 1.** It does not (6.2, 6.3): **no prototype.**

What the table has now, in order of the bytes they can hold on `small` (none of them measured as a change yet):
1. **The allocated bytes over the file lengths: 29.9 MB on `small` (5.8%), 38.5 MB on `real-wildchat`, 25.2 MB on `real-swe-smith`**, more than this design's whole saving. First measure it again: an hour later on the same store, on Linux (ext4, XFS), and Quickwit's on the same host; then, only if it holds, find what makes the file system reserve it.
2. **Experiment B, one W for the spans of an hour:** W is 35.1 MB of `small` with pieces on (F68, F71); offline first, net of its routing.
3. **The audit of the id word lists:** `span_id` 14.5 MB and the second word list of the trace id 3.2 MB on `small` (F71).
4. **Quickwit again with the fair harness** (Docker) on `small` and `real-wildchat`, for boundaries (1) and (2).

If the text store comes back, the build order stays: (1) the plugin with no dictionary (schema 13, D220, D223, D226, D228, D229) with every read through it; (2) the dictionary at merge (D221, D222, D225), the privacy tests first; (3) previews by reference only after the three items of 3.2.

## 7. The decisions (all PROPOSED)

| # | Proposal |
|---|---|
| D220 | The text store is a `SegmentPlugin` of `magpiedb` on the span index (`input`, `output`, the end bytes of a cut text), not a fork of Tantivy |
| D221 | A commit packs the text store at zstd 9, 1 MiB blocks, no dictionary; a merge with at least 64 MiB of text trains a dictionary (1 MiB at 256 MiB of text, else 256 KiB) on its own live records, kept only when it saves |
| D222 | One dictionary per segment, in the segment's own text file |
| D223 | Every read of a stored span text goes through `owners::Texts` and the rebuild's copy, from the snapshot's text file |
| D224 | Round 2 keeps every preview inline (`tr_input`, `tr_output`, `pv_in`, `pv_out`); previews by reference need the three items of 3.2 first |
| D225 | The privacy rule: a dictionary is trained on the live records of its own segment; a merge never stacks a source with deletes or keeps a source's dictionary; a purge is the erasure, a crashed purge is not |
| D226 | Schema 13; schema 12 refused (D211); the payload check before any writer, the plugin registered after every open; after gate D, or with gate D's test |
| D227 | The stop rule of 6.4 is applied: step 0 does not bring `small` below 477.1 MB at any boundary, so no prototype; the table of 6.4 comes first |
| D228 | The text files are part of the snapshot: opened under `META_LOCK` with a bounded retry before the snapshot is shown, held by it and by the export, shared by weak references, checked on every open path |
| D229 | The resource rules: a streaming writer (one block of memory), no sorted index in round 2, a merge in two passes with a bounded sample, one training at a time per process with a no-dictionary fallback |
