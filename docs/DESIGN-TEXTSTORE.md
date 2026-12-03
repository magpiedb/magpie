# Design: disk round 2 for text with few repeats. Magpie's own text store, and previews by reference (ANU-72)

**Status: DESIGN ON PAPER. Nothing of it is built.** Date: 2026-12-03. Base: `main` at `103204c` (schema 12). Every statement about Tantivy names its file in `~/.cargo/registry/src/*/tantivy-0.27.0`, read for this design; every statement about Magpie names its file and function on `103204c`. Every byte number names its source (a finding or a file in `results/`); a number with no measured source says ESTIMATE. **No time in this design is measured.** The decisions are D220 to D229, all **PROPOSED, not decided**.

## Summary

- **Why.** On text with few repeats Magpie is still behind Quickwit's old run on `small` (514.4 MB with schema 12 and pieces on, against 477.1 MB; F72, F71), and the cheap ways are spent: zstd 19 at write time makes the load 3.6 to 5 times slower (D213, F72). F73 measured, offline, what a trained zstd dictionary does on the real 1 MiB blocks: at today's level 9 a 1 MiB dictionary saves 11.1% (`small`), 7.3% (`real-wildchat`) and 5.7% (`real-swe-smith`, 256 KiB) of the span blocks, net. And the trace summaries keep a second copy of the start of a text (the previews): 17.7 MB of `small`, 30.8 MB of `real-wildchat` (F71).
- **(a) A text store of Magpie's own**, as a Tantivy 0.27 `SegmentPlugin`: `input` and `output` stay indexed but are no longer stored in Tantivy's doc store; the plugin keeps them in a file of each segment. A commit packs at zstd 9 with no dictionary (the write path costs what it costs today). A merge that writes a segment big enough trains a dictionary on that segment's own live texts and packs with it. The dictionary lives in the segment's file and dies with it: a purge, which writes every segment with a deleted document again, trains again from the live texts only. Every read goes through `owners::Texts`.
- **(b) Previews by reference**: the summary keeps no copy of the start of a text; a list page reads it from the text store. Measured: a page of the 50 newest traces unpacks about what it unpacks today when the data is in time order (`real-wildchat`: 1 block of 1 MiB, 734 KB, against 527 KB from the summaries), and 62 times more when the traces of a page are spread over the store (`small`, random time order: 49 blocks, 51.2 MB, against 0.82 MB). So the text store needs small blocks for the texts that a summary names, or the copy stays (D224).
- **(c) Schema 13.** A store of schema 12 is refused (D211). Read on `103204c`: `open_index` refuses another schema from the commit payload before any index writer is made, so both directions get Magpie's message; Tantivy's own plugin check (`MissingPlugin`, `UnexpectedPlugin`) comes only at the first `IndexWriter`, a second guard. The plugin must be registered again after every `Index::open`. The one change a refused open makes today (the spool is emptied first) is gate D's open fault (`docs/DESIGN-UPGRADE.md`, part A, not built).
- **(d) The byte budget** on `small`: (a) about -16.7 to -18.8 MB, (b) about -17.7 MB, one audit item -3.2 MB: about 474.7 to 480.0 MB, against 477.1 MB for Quickwit. **On the edge: the estimate does not prove the target.** Two cheap offline measurements come before any code (section 6, step 0).
- **(e) The order:** step 0 offline measurements; step 1 the plugin with no dictionary (bytes as today, every read through it); step 2 the dictionary at merge; step 3 previews by reference behind an option; each with its gates (bytes, load at most 1.10 times, merge time, reads at most 1.10 times, peak memory, the purge test, the crash test).

## 1. The facts this design stands on

| Fact | Where |
|---|---|
| Tantivy 0.27's doc store compressor is a closed enum (none, LZ4, zstd with a level): no dictionary; the footer has one byte for it and `Decompressor::from_id` panics on an unknown id | `store/compressors.rs`, `store/decompressors.rs`, `store/footer.rs`; F73 |
| `SegmentPlugin` is public: a plugin owns files of its own in each segment (`SegmentComponent::Custom(ext)`), its writer gets every whole document in doc order right after the built-in store (`add_document`, stored fields or not), and it has its own `merge(PluginMergeContext)` with the source readers, the doc id mapping and the target segment; registered with `IndexBuilder::register_plugin` | `plugin.rs`, `indexer/segment_writer.rs` (the loop after `store_writer.store`), `index/index.rs` |
| The plugin set is fixed when an index is made: `meta.json` keeps `persisted_custom_extensions`. Tantivy checks it when an `IndexWriter` is made (`validate_plugins`: a plugin missing is `MissingPlugin`, one too many `UnexpectedPlugin`), not at `Index::open`, which restores only the built-in plugins: a custom plugin must be registered again after every open (`Index::register_plugin`) before any write, merge or clean-up | `index/index.rs` (`validate_plugins`, `register_plugin`), `indexer/index_writer.rs` |
| The files of a living segment include the plugin's files: `IndexMeta::list_segment_files` adds `persisted_custom_extensions`, so Tantivy's clean-up and Magpie's `remove_unfinished` (which deletes every segment-named file that the list does not have) keep them | `index/index_meta.rs`, `index/index.rs` `list_segment_files`; `store.rs` `remove_unfinished` |
| A file written through Tantivy's `Directory` (`open_write` and also `atomic_write`) is registered as managed, and `garbage_collect` deletes every managed file that no living segment lists | `directory/managed_directory.rs` |
| A commit's segment files are on stable storage before `meta.json` names them: Tantivy calls `sync_directory` right before it writes `meta.json`, and `IndexDir` flushes the drive there | `crates/core/src/dir.rs` (module docs) |
| Tantivy's store merge stacks a source's blocks as they are (no deletes, at least 6 blocks, the same compressor) and packs the documents again otherwise | `store/plugin.rs` `merge` |
| The span index is sorted only with `Options::cluster_by_trace` (off by default): with it a merge reorders documents (a non-trivial `doc_id_mapping`) | `store.rs` `create_index` |
| Every read of a stored span TEXT goes through `owners::Texts` (`whole`, `text`, `start`) except the physical copy of a rebuild (`copy_document`, which calls `Fields::text`) | `crates/core/docs/agent-pieces.md` "Reads through owners"; `store.rs` `copy_document`; grep of `fs.text(` |
| The doc store has 44 reads in 9 files in all (the texts are only a part of what they read) | F73 |
| `zstd` 0.14.5 is in the tree with `zdict_builder` on | `cargo tree -p magpiedb -e features -i zstd`; F73 |
| A purge writes every segment with a deleted document again (`IndexWriter::merge`, round 2 each alone), and its proof is that no file then holds a deleted document | `store/delete.rs` `purge_deleted`; D47, F41 |
| Masking runs before the write log: everything the store keeps is masked text | `crates/core/docs/agent-storage.md` "Masking", D77 |
| Today's version check: the commit payload's `schema_version` (D211: another schema is refused) | `store.rs` (`CommitInfo`, the check near "this build reads magpie schema") |

## 2. (a) The text store

### 2.1 What moves, and what stays

- **Moves into the text store:** every value of `input` and `output` of a span document (one value for a whole text, one per own piece of a cut text), and the end bytes of a cut text (`r_in_end`, `r_out_end`). In the schema these two fields stay indexed with positions (the search does not change) and lose `STORED`; `r_in_end` and `r_out_end` leave the schema of the doc store (they are only ever read with the text).
- **Stays in Tantivy's doc store:** the ids, the numbers, `name`, `kind`, `model`, `error` (short, and indexed for `errorText`), `attributes`, `events`, `status`, and the stored previews of pointer texts `pv_in`, `pv_out` (section 3.4). On `small` the moved values are 681.7 MB of the 890.5 MB of stored span documents before packing (`results/dict-levels/parts-small-on.json`, `stored_before_compression`: `input` 428.1 MB, `output` 253.6 MB).
- **The traces index does not change in (a).** (b) changes its previews.

### 2.2 The file and the plugin

- **D220 (PROPOSED).** The text store is a `SegmentPlugin` of `magpiedb` with one extension of its own (a name such as `mtext`), registered on the span index only, at `create_index`. Not a fork of Tantivy: the doc store's compressor cannot take a dictionary (section 1), and a fork of a pinned version is a cost for every later upgrade.
- **The writer** (`PluginWriter`): `add_document(doc_id, doc)` downcasts to `TantivyDocument` (the store writes nothing else) and takes the values of `input`, `output` and the end bytes in their order; a document with no text gets an empty record. `serialize` packs the records in blocks (section 2.3) in doc order, or in the order of `doc_id_map` when the index is sorted (`cluster_by_trace`).
- **The file of one segment:** a header (format number of the text store, the dictionary id or none, the dictionary bytes when there is one, section 2.4), the blocks, an index of blocks (the first doc id and the byte offset of each block), a footer with the offset of the index and a checksum of the header and index. A block is a u32 length and one zstd frame, as Tantivy's own; the payload of a block is, for each document, its records (text number, value count, the values as u32 length + bytes, the end bytes), then the offsets.
- **The reader:** one per segment, opened from `Index::segment(meta).open_read(Custom(ext))` when a searcher sees the segment for the first time, held in a map by `SegmentId` beside the searcher (a segment file never changes). A block cache bounded in bytes, as `doc_cache_blocks` (D70). The dictionary is loaded once per segment (`zstd`'s decoder dictionary, kept in memory with the reader).
- **`space_usage`**: the plugin reports its bytes (header, dictionary, blocks, index), so `disk::parts` shows them (a test asks that the parts add up to the file sizes, as F71 checked).

### 2.3 Packing: no dictionary at commit, a dictionary at merge

- **D221 (PROPOSED).** A commit packs the text store at **zstd 9 in blocks of 1 MiB with no dictionary**: the same work as today's doc store for the same bytes, so the load gate (at most 1.10 times) is not put at risk by the codec. A merge whose output segment holds at least `T` bytes of text (start: 64 MiB) trains a dictionary on the live texts of that output and packs with it at level 9; a smaller merge packs as a commit does, or stacks (section 2.5).
- **Why at merge:** the merge runs in Tantivy's merge threads, off the write path (D213: the next disk idea must not pay at write time). F73: training one 1 MiB dictionary took 12 to 70 s on 64 MB of samples (a direction, busy machine); packing with it ran at 0.7 to 0.8 times the speed of level 9 alone. Both are merge time, which is a gate of its own (section 5).
- **The training samples:** the records of the merge's output, sampled with a fixed seed, at most 100 times the dictionary and 64 MB (as F73). A dictionary of 1 MiB (256 KiB when the output holds less than 256 MiB of text); never 128 KiB or less (F73: from -3.4% to +4.4%, unsure). Training on the very texts it packs is not a held-out test: it can only do as well or better than F73's held-out numbers, which is why step 0 measures it (section 6).
- **The level stays 9.** Level 6 with a dictionary was smaller than level 9 alone and packed faster (F73), but the dictionary is at merge, where level 9 with it saves the most; the commit keeps level 9 so a segment that never merges is as small as today.

### 2.4 Where the dictionary lives

- **D222 (PROPOSED). One dictionary per segment, in the segment's own text file.** It is written in the same file as the blocks it packs, is flushed with it before `meta.json` names the segment, and is deleted with the segment by Tantivy's clean-up. No file of its own, no list, no reference count.
- **Its cost, measured:** one copy per segment. With 3 span segments on `small` and 7 on `real-wildchat`, a 1 MiB dictionary in each segment turns the held-out level-9 saving of F73 from 18.8 into 16.7 MB (`small`) and from 14.7 into 8.4 MB (`real-wildchat`) (F73, point 7: arithmetic on measured bytes). A dictionary only in segments of at least `T` bytes of text keeps the young, small segments without one.
- **Not chosen: one dictionary shared by a group of segments,** kept once outside the segments. Three reasons: (1) it cannot live in Tantivy's `Directory` (its garbage collection deletes it: section 1), so Magpie keeps a folder, a list and reference counts of its own, with an order of flushes against `meta.json` (the dictionary on stable storage before any segment that names it is published) and a rule for a read-only process that opens an older commit; (2) the privacy rule (section 2.7) needs every segment that used it to be written again after a purge, which can be the whole store; (3) a crash between a merge and the reference count leaves a dictionary that nobody names or a segment whose dictionary is gone. The bytes it saves over D222 are the copies (F73 point 7). It comes back only if step 0 shows that the copies decide the target.

### 2.5 How a merge carries the blocks

- The plugin's `merge(PluginMergeContext)` gets the source readers, the doc id mapping and the target segment.
- **Stack** a source's blocks as they are, byte for byte, when: the mapping is trivial (no index sort), the source has no deleted document, and the source's dictionary is the target's (both none). This is Tantivy's own rule with "the same dictionary" as part of "the same compressor" (`store/plugin.rs`).
- **Pack again** in every other case, and always when the target gets a dictionary (a new dictionary is a new target dictionary): read each live document of the mapping in its order, unpack its records with the source's dictionary, pack them with the target's.
- A deleted document is never copied (the mapping has live documents only): this is what makes the purge remove its text (section 2.7).

### 2.6 Reads: one door

- **D223 (PROPOSED).** For a span document, `Fields::text` and `Fields::text_start` of a `TantivyDocument` are no longer a source of its text: the text store is. `owners::Texts` (`whole`, `text`, `start`) reads the records of (segment, doc) from the text store reader, then does what it does today (own values, recipes, owners in the same trace and hour). The physical copy of a rebuild (`store.rs` `copy_document`) reads the text from the text store too. A text read that does not go through these two is a bug: a test walks the code paths of 5.1 (`get_span`, `get_trace`, the export, the previews, `stored_texts`, the rebuild, the scan) against a control store with pieces off and no text store, and a planted bug reads `Fields::text` on a document and must fail it.
- **What a read costs:** a read of one text unpacks one block of the text store instead of one block of the doc store, plus the doc store block for the other fields when the call needs them (`get_span`, a page row: two blocks where today there is one). The doc store without the texts holds about a quarter of today's bytes before packing on `small` (890.5 minus 681.7 MB): more documents per block of the same size. Not measured: the read gates of section 5 decide.

### 2.7 Crash safety

- **A commit.** The text store file is a segment file: written by the plugin's `serialize` in `SegmentWriter::finalize`, flushed by `sync_directory` before `meta.json` names the segment (`dir.rs`). A crash before `meta.json`: the file is a leftover, and `remove_unfinished` deletes it at the next open, as any other file of an unfinished segment. Nothing in the write log or the replay changes: the texts come back from the log.
- **A merge.** The plugin writes the target's file inside Tantivy's merge; Tantivy publishes the target only after every plugin's `merge` returned (`indexer/merger.rs` `IndexMerger::write` merges the plugins in order; `indexer/segment_updater.rs` ends the merge after it). A crash during a merge, also during the training of its dictionary: the target is not published, its files are leftovers, the sources are whole. A dictionary is part of its segment's file (D222): there is no second file to order.
- **The tests:** `magpie-stress crash` with the text store on (kill points in the plugin's `serialize` and in its `merge`, before and after the training), the model test (`check_state` reads every text), and `a_plugin_file_of_a_living_segment_survives_remove_unfinished`.

### 2.8 The privacy rule: a purge must leave no deleted text in a dictionary

- **D225 (PROPOSED).** A dictionary is trained only on the live texts of the segment it packs, at the moment that segment is written, and it is stored only in that segment's file. A delete marks documents dead; a purge (`purge_deleted`) then writes every segment with a dead document again: the merge packs the live documents only and, when the target is big enough, trains a NEW dictionary on them. So after a purge that returns `segments_with_deleted: 0`, no dictionary in the store was trained on a deleted document.
- **The proof, as a test.** The purge test of today (`tests/delete.rs`, the `unique` secrets that no live text holds) runs with the text store on, a dictionary in every segment (`T` set low by a test hook), the secret in many spans so that the trainer takes it into the dictionary (a test asks, before the delete, that the secret's middle is in the dictionary bytes: else the test proves nothing), then delete, purge, and a raw search of every file of the store folder for the secret's middle: none. A planted bug keeps the old dictionary when a merge packs again: the test must fail.
- **The limits, said plainly:** the same as the purge of today (files unlinked, not overwritten; a read-only process holds old files until it moves on; copies outside the folder are not touched). A text that is still live in another span is not "deleted": its bytes can be in a new dictionary because a live document holds them.

## 3. (b) Previews by reference

### 3.1 What the store keeps today

- A trace summary keeps the first 200 characters (`KEPT_PREVIEW_CHARS`) of the input of its first span and of the output of its last span (`trace.rs` `trace_doc`: `tr_input`, `tr_output`, and `tr_input_from`, `tr_output_from` when the span is not the root), so a list of traces or sessions reads no stored span (D71, F49). On `small` these values are 33.8 MB before packing (90,000 summaries) and 17.7 MB of the traces doc store after (F71: a load without them, schema 11); on `real-wildchat` 48.2 and 30.8 MB.
- A span with a pointer piece in the first 200 characters of a text keeps that preview in `pv_in`, `pv_out`, so a page of search results never reads an owner (F68): 1.7 MB of `small`, 1.0 MB of `real-wildchat` (F71).

### 3.2 What a page then reads (measured, counts)

`disk::page` (`crates/core/src/disk.rs`) counts, for the 50 rows of a page, the doc store blocks that hold the documents that give the previews, each block once, for each block size, on the documents of the store (`results/textstore/page-*.json`, `page.sh`; schema 12, pieces on; no times):

| page of 50 | data set | today: summaries (16 KiB blocks) | by reference, 16 KiB blocks | 64 KiB | 256 KiB | 1 MiB (today's span blocks) |
|---|---|---|---|---|---|---|
| the 50 newest traces | `small` (random time order) | 50 blocks, 823,667 bytes | 50 blocks, 855,943 | 50, 3,308,537 | 50, 13,100,429 | 49, 51,232,839 |
| the 50 newest traces | `real-wildchat` (time order) | 32 blocks, 526,745 bytes | 27 blocks, 502,830 | 9, 605,614 | 3, 649,428 | 1, 734,108 |
| 50 search results with a word (for comparison: these read stored spans today) | `small` | | 23 blocks, 401,217 | 17, 1,129,501 | 18, 4,713,536 | 18, 18,822,025 |
| 50 search results with a word | `real-wildchat` | | 16 blocks, 283,296 | 6, 405,535 | 2, 387,402 | 1, 734,108 |

Neither data set has sessions: a page of sessions was 0 rows on both. Not counted: the work to find the document of each source span (a term lookup of trace id and span id per row; a summary cannot keep a document address, a merge changes it), and a decoder that stops at the end of the 200 characters (it unpacks a block up to the text, not always all of it).

**What it says.** When a page's traces were written close in time (live traffic, `real-wildchat`), their texts are in the same few blocks, and by reference unpacks about what the summaries unpack today. When they are spread over the store (`small`: the bench loads it in random time order; a filtered list over a long time range), each row unpacks its own block: 62 times today's bytes with 1 MiB blocks, 4 times with 64 KiB, the same with 16 KiB.

### 3.3 The design, and when a stored copy must stay

- **D224 (PROPOSED).** Previews by reference only together with small blocks for the texts that a summary names, and behind an option until the read gates pass. At a merge the writer knows each live summary's two source spans; the text store packs THEIR texts in a second run of blocks of 16 KiB with the segment's dictionary, and every other text in 1 MiB blocks. A list row then reads one 16 KiB block, as today. The source of a trace's output changes when a later span comes: that span is in a newer segment, packed by its commit at 1 MiB with no dictionary until it merges, so a list of the newest traces reads 1 MiB blocks of the newest segments (in time order: few blocks, `real-wildchat` above).
- **Its bytes, an ESTIMATE to measure in step 0:** on `small` a trace has about 9 spans (809,982 spans, 90,000 traces), so the summaries name 2 of about 18 texts per trace; their share of the text BYTES is not measured. F71 measured 16 KiB blocks with a 110 KiB dictionary at +12% against 1 MiB with none (`small`, held-out). If that share is about a ninth of the bytes, the small blocks cost about 2 MB (a ninth of 166 MB, times 12%), against 17.7 MB of previews saved.
- **A stored copy must stay** (1) for `pv_in`, `pv_out`: by reference, a preview whose start is in an owner's piece reads the owner (F68: 4.55 to 9.65 owner documents per page of 1,000-character previews); they cost 1.7 MB and 1.0 MB: keep them; (2) for every summary while the option is off; (3) whenever a read gate of section 5 fails: the list of traces is the most used page of a trace tool (F46), and its speed comes before 17.7 MB.

## 4. (c) The format: schema 13

- **D226 (PROPOSED).** `SCHEMA_VERSION` 13: `input` and `output` not stored; `r_in_end`, `r_out_end` out of the doc store; the span index made with the text store plugin; with D224 on, the summary without `tr_input`, `tr_output` (their `_from` fields stay to name the source). `tests/scores.rs` `old_scores_stay_valid` has the number as text.
- **Old stores.** As D211: a store of schema 12 is refused at open (writer, read-only, `open_on`); the way up is `export` with the old build and `magpie-server import` with the new one. Before launch there is no second reader.
- **The refusals, and their order (read on `103204c`).** `Store::open` empties the spool (`wal::empty_spool`), then `open_index` (`store.rs`) opens each Tantivy index with `Index::open` (no plugin check), refuses another schema from the commit payload (`payload_seq`) and another schema JSON (`check_schema`), and only after that are index writers made and `remove_unfinished` run. So a schema-13 build refuses a schema-12 folder, and a schema-12 build a schema-13 folder, with Magpie's message, before Tantivy's plugin check (`validate_plugins` at the first `IndexWriter`), which stays a second guard. Two things to keep: the text store plugin is registered on the span index right after `Index::open` and before any writer, merge or clean-up (Tantivy fails closed without it, `MissingPlugin`); and the one change a refused open makes today, the empty spool, is the fault that gate D's test `a_refused_open_changes_nothing` names (`docs/DESIGN-UPGRADE.md`, part A: the door `store.json`, `door::look`; designed, not built on `103204c`). Schema 13 comes after gate D, or keeps today's order and gets gate D's test for both directions.
- **Tests:** `a_refused_open_changes_nothing` (gate D) with a schema-12 folder opened by a schema-13 build and the other way: every file hashed before and after, the message names the schema; the release fixtures of gate F get a schema-13 fixture.

## 5. (d) Tests, planted bugs and gates

**Tests (each fails without its part):**
- `the_text_store_reads_back_everywhere`: every read call of 5.1 against a control store with no text store (texts, previews, export lines as a set, `get_trace`), with pieces on and off, cut texts, pointer texts, empty texts, texts of exactly a block.
- The model test: `check_state` with the text store on; its seeds with merges, upserts, deletes, drops, purges, reopens.
- `a_merge_stacks_only_what_it_may`: a source with a deleted document, a sorted index, two dictionaries: each is packed again (counted by a test hook), and a clean source is stacked byte for byte.
- `a_dictionary_is_trained_on_live_texts_only` and the purge test of section 2.8.
- `a_plugin_file_of_a_living_segment_survives_remove_unfinished`; the crash test with kill points in `serialize`, in `merge` and in the training.
- The refusal tests of section 4.
- `disk::parts` adds up with the plugin's `space_usage`.

**Planted bugs (each must fail a test above):** a read of `Fields::text` on a span document; `copy_document` copies no text; the end bytes left out of a record; the record of a document with no text left out (the doc ids shift); a merge that stacks a source with a deleted document; a merge that stacks across two dictionaries; a merge that keeps the source's dictionary when it packs again (the privacy bug); training samples taken from all documents of the sources, dead ones too; the mapping of a sorted index ignored; the dictionary id of the header not checked on read (a wrong dictionary must be an error, never other text); a block index off by one; the plugin registered on the traces index too; D224's small blocks not used for a summary's source.

**Gates (each on a quiet machine, AC power, five back-to-back rounds against `main`, every answer checked; the stop rule is any one that fails):**

| gate | rule | from |
|---|---|---|
| bytes, `small` with pieces on | below Quickwit's 477,106,176 (old run; run Quickwit again on the same data before any claim) | MARKET, F71 |
| bytes, every other data set (`real-wildchat`, `real-swe-smith`, `heavy`, `real-lmcache`) | not larger than schema 12 | F72, F73 |
| load time | at most 1.10 times `main` (median) | D213 |
| merge time | measured and written; the merge of the bench's own merges and of a purge at most 1.5 times `main` (start value: to be set with the first numbers) | new |
| reads: `get_span`, `get_trace` (Q4), a page of 50 search results (Q22), a page of 50 traces (Q23), the export of a whole store | at most 1.10 times `main` (median and p95) | F50, F46 |
| peak memory of a load and of a merge with training | at most 1.15 times `main` | the research report of F71 |
| the purge test, the crash test, the model test | pass | 2.7, 2.8 |

## 6. (e) The risks, and the order to build in

**Risks:**
1. **The byte target is on the edge.** On `small` (store 514,409,182 bytes): the text store with a 1 MiB dictionary per segment -16.7 MB (F73: held-out, per segment) to -18.8 MB (one copy); previews by reference -17.7 MB (F71); the summary's second word list of the trace id -3.2 MB (F71, an audit item, not designed here). The sum gives about 474.7 to 480.0 MB against 477.1 MB. The unknowns go both ways: a dictionary trained on its own segment does better than held-out (not measured); D224's small blocks cost about 2 MB (estimate); the doc store without the texts packs at another ratio (not measured). If step 0 says no, the next lever is Experiment B (one W for the spans of an hour: W is 35.1 MB of `small`, F68, F71).
2. **Reads pay twice** (the doc store block and the text store block) where today one block holds both (section 2.6). The read gates decide; a smaller doc store block for the remaining fields is a lever (it holds a quarter of the bytes).
3. **The plugin API is new** in Tantivy 0.27 (`plugin.rs`): it fixes the plugin set at the creation of an index, and a later Tantivy may change the trait. The text store is then code of ours to keep in step with each Tantivy upgrade (the pin `=0.27.0` stays).
4. **Merges get heavier:** training (12 to 70 s for one dictionary, F73, a direction), packing at 0.7 to 0.8 times the speed, and the memory of the samples (up to 64 MB) and of the trainer. A purge writes the whole store again when a user is everywhere (ANU-38): with training, longer.
5. **Every text read changes path.** The model test and the read-everywhere test are the guard; one missed path reads an empty text (`Fields::text` on a document with no stored text gives an empty string, not an error: the planted bug makes it fail).
6. **S3 mode:** the S3 writer and reader take the files of a store from its folder (`crates/s3/src/writer.rs`, `reader.rs`: `read_dir`), so a new extension goes with them; the restore and the manifest must be tested with it.
7. **Privacy:** a dictionary is stored text. D225 and its test are a precondition of step 2, not a follow-up.

**The order:**
0. **Offline, bytes only, before any code** (the tools of F73): (i) each real segment packed with a dictionary trained on its own live texts (D221, D222: the number the design really gets); (ii) D224's bytes: the texts that the live summaries name, in 16 KiB blocks with the dictionary, the rest in 1 MiB; (iii) the doc store without `input`, `output` and the end bytes, packed as today. **Stop rule:** if (i) + (ii) + the previews saved do not bring `small` below 477.1 MB, the design goes back to the table before step 1 (with Experiment B as the next lever).
1. **The plugin with no dictionary** (schema 13, D220, D223, D226): every read through it; bytes about as schema 12; the read-everywhere test, the model test, the crash test, the refusal tests; gates: load, reads, memory.
2. **The dictionary at merge** (D221, D222, D225): the purge test first; gates: bytes, merge time, memory.
3. **Previews by reference** behind an option (D224): gates: Q23 and the session page at most 1.10 times; then a decision on the default.
4. The audit items of F71 (the second word list of the trace id; the `span_id` word list), and Experiment B.

## 7. The decisions (all PROPOSED)

| # | Proposal |
|---|---|
| D220 | The text store is a `SegmentPlugin` of `magpiedb` on the span index (`input`, `output` and the end bytes of a cut text), not a fork of Tantivy |
| D221 | A commit packs the text store at zstd 9 in 1 MiB blocks with no dictionary; a merge with at least `T` bytes of text (64 MiB) trains a dictionary (1 MiB; 256 KiB under 256 MiB; never 128 KiB or less) on its own live texts and packs with it at level 9 |
| D222 | One dictionary per segment, in the segment's own text file; no shared dictionary |
| D223 | Every read of a stored span text goes through `owners::Texts` and the rebuild's copy, from the text store; `Fields::text` on a span document is not a source of text |
| D224 | Previews by reference only with a run of 16 KiB blocks for the texts that the live summaries name, behind an option until the read gates pass; `pv_in`, `pv_out` stay |
| D225 | The privacy rule: a dictionary is trained on the live texts of the segment it packs, and a purge's writes train again; proved by a raw search of the store after a purge |
| D226 | Schema 13; schema 12 refused (as D211); the refusal goes through gate D's door, with Magpie's message, before Tantivy's plugin check |
| D227 | The build order of section 6, with step 0 (offline) and its stop rule first |
