# Disk step I, part 1: decisions

**Status: BUILT and TESTED as two files that nothing of the store uses yet.** Date: 2026-12-04. Ticket ANU-72 (disk). Base: `main` at `11836ff`. Design: `~/magpie-work-notes/2026-12-04/magpie-disk-steps-design.md`, section 6 (the layout) and section 10 (what can start now). Research: `results/disk-stage4/report.md`, section 5 (F82).

## In plain words

To find the spans of a trace, the store has a word list of every trace id and span id. Those word lists are about 12 MB of a store of real chats. The ids are already in the store a second time, in a column. Step I keeps the column and adds a small map file for each segment: for each id of the column, the documents that have it. Then the word lists can go.

Part 1 is the map file and the code that writes it, with tests. It changes no query and no store. The numbers of the tests are in `docs/disk/i-results.md`. What comes next is in `docs/disk/i-integration.md`. Every place that must change with it is in `docs/disk/i-readers.md`.

## Files

| file | what |
|---|---|
| `crates/core/src/idmap_format.rs` | the format: the bytes, the reader (`IdMap`, `Field`, `List`, `Live`), the check that refuses a damaged map (`IdMap::open`, `IdMap::verify`). No Tantivy in it |
| `crates/core/src/idmap_build.rs` | the builder: sorts the pairs (id, document) within a memory budget, with scratch files; `build_from_fast` builds from the finished column file of a segment |
| `crates/core/tests/idmap.rs` | the format against a second writer of the bytes, damage, seeks, scratch files; maps written by a `SegmentPlugin` inside Tantivy against the word lists, with deletes and merges |
| `crates/core/tests/idmap_stores.rs` | the maps of a whole store against its word lists: a store made by the test, and the real data sets (ignored without a path) |
| `crates/core/tests/idmap_memory.rs` | the bytes that the builder asks of the allocator, against its budget |
| `crates/core/tests/idmap_cases.rs`, `testdata/id-lookups/cases.json` | the answer of every public call that looks up by id, on the store of today: the acceptance test of the cutover |
| `crates/core/tests/idmap_support/mod.rs` | shared by the tests: the comparison with the word list, the test plugin |
| `results/disk-i/` | `readers.py` (the inventory), `plant.py` (the planted bugs), the result files |

Not in `lib.rs`: the two source files are taken by the tests by their path (`#[path]`). No file of an open gate, of disk stage 2, and no Cargo file was changed.

## Decisions

**D-I-1. The layout is the one of the design, section 6.** Header 64 bytes, one descriptor of 128 bytes for each field, the streams in pages of 4,096 bytes with a CRC32 after each page, a SHA-256 of the file as its last 32 bytes. Three modes for a field: empty; one document for each id (a bit-packed document for each ordinal); lists (bit-packed list starts, bit-packed counts, LEB128 steps). The exact bytes are at the top of `idmap_format.rs`. The magic is `MAGPID01`, the version 1.

**D-I-2. Where the design left room, a content has ONE form.** The descriptors are right after the header. The streams follow with no gap: the fields in the order of their ids, for each field A, B, C. `file_length` counts the trailer. A place is counted from the first byte of the file. Widths are the least that hold the values (`doc_width = ceil(log2(max_doc))`, 0 for a segment of one document; the width of the list starts is that of the length of the lists; the width of the counts is that of the largest count). A LEB128 number has no byte too many. No bit is set after the last value of a bit-packed stream. A field has the mode "one document for each id" exactly when every id of the dictionary has exactly one document. Why: two builders, or one builder twice, give the same bytes for the same segment (the tests compare the builder with a second writer byte for byte, and two budgets with each other), and a file in another form is a fault that the check sees. `IdMap::open` checks what needs no read of a stream; `IdMap::verify` checks the rest.

**D-I-3. A long list starts with a counted table.** A list of more than 128 documents starts with the number of its runs (u32), then one row for each run of 128 documents: its last document (u32), the last document before the run (u32), the byte of its first step (u64, from the first byte after the table). "Counted" in the design is read as: the count is in the file. The reader compares it with the count of the id (`ceil(count / 128)`): a count that does not fit its list is damage. A seek reads rows by halving and then one run: at most 128 documents (`a_seek_reads_rows_of_the_table_and_one_run`).

**D-I-4. A page is checked the first time it is read after an open.** Each stream of an open map has one bit for each page. A read checks the CRC of a page whose bit is not set, then sets it. A page that does not fit its CRC never gets its bit: every later read of it is an error again. The header and the descriptors are checked by `open`. The SHA-256 of the file is checked by `verify` only (the builder's own check and a tool): not at every open.

**D-I-5. The reader knows no Tantivy.** `idmap_format.rs` reads through a small trait (`Source`: a length, and "fill this buffer from this place"). The tests use bytes in memory. The integration gives it Tantivy's `FileSlice`. Why: the format can be tested, fuzzed and read by a tool with no index.

**D-I-6. A cursor only goes on, and gives the documents as they are in the segment.** `List::next` and `List::seek` give every document of an id, deleted ones too, in order. `Field::count` is the number of documents of an id, deleted ones too, from one read: the number that `TermInfo::doc_freq` gave (the gates choose their start with it). `Field::live` takes the alive bits of the caller's searcher and filters. The file has no alive bits and never changes after a delete. Never keep a filtered list for another searcher.

**D-I-7. The builder sorts pairs and never holds a list.** A pair is `ordinal << 32 | document` (8 bytes). The pairs of a field are sorted in a buffer; a full buffer goes to a scratch file as a sorted run; 16 runs of one level are merged into one run of the next (so at most 17 scratch files are open). The sorted pairs are then read once for the plan (the mode, the widths, the lengths) and once for each stream. A list of more than 128 documents is read three times (its length, its table, its steps): no list is ever in memory, however long. A pair that comes twice (one id twice on one document) is in the map once, as in the word list.

**D-I-8. The memory budget is one number for the whole build of a segment.** `Options::budget`: the most bytes that the builder asks of the allocator at one time (`DEFAULT_BUDGET` 64 MiB, the "64 MiB for each active writer" of the design, section 9; at least 64 KiB). From it: a buffer for one scratch file (budget / 64, at most 64 KiB), room for a merge of 16 runs, 16 KiB for small things, and the rest for pairs. The sorted pairs of a finished field stay in memory while the next field fits next to them; if not, they go to a scratch file. The open column is NOT in the budget: it is the caller's (measured: `docs/disk/i-results.md`).

**D-I-9. SHA-256 is in the format file.** The crate has no SHA-256 among its dependencies (`ring` is a dev-dependency), and this change may not edit a Cargo file. `idmap_format.rs` has the function of FIPS 180-4 in about 90 lines; `sha256_is_the_one_of_ring` compares it with `ring` on 300 lengths and on pieces. Its speed is NOT MEASURED. At the integration: keep it, or take `ring` or `sha2` as a dependency of the crate (a Cargo change, with the look at the features of the whole build that `docs/agents/lessons.md` asks for).

**D-I-10. The hash of a field is the SHA-256 of the bytes of the column's dictionary.** The ordinals of a map are ordinals of ONE dictionary. The descriptor holds the SHA-256 of that dictionary as it is in the column file: the first part of the column, whose length is the last 4 bytes of the column (`open_column_bytes` of `tantivy-columnar` 0.27.0). `build_from_fast` compares that length with `Dictionary::num_bytes` of the opened column and stops when they differ, so a later Tantivy with another layout cannot give a wrong hash in silence. All 0 when the column is absent. A reader does not hash the dictionary at a query: the check after a build and a tool do (`idmap_build::check_columns`: the number of documents, the fields, the hash and the number of ids of each dictionary). A map that was built from the column of another segment fails there, also when both segments have as many documents (`tests/idmap.rs` asks it for every pair of segments).

**D-I-11. A segment with no column of a field has an explicit empty map.** A segment of the traces index with only session rows has no trace id; no segment of the traces index has a `span_id`. The descriptor is there, with mode 0. A field that the file does not name is an ERROR (`IdMap::field`), and so is an ordinal that the map does not have: a look-up must never turn a wrong file into an empty answer.

**D-I-12. Deletes change nothing in the file; a merge builds the map again.** The map of a segment is written once, after the columns of the segment (`serialize` of a `SegmentPlugin` runs after the built-in parts). A delete only changes the alive bits. A merge writes the map of the NEW segment from the column of the new segment (`merge` of the plugin runs after the merge of the columns): no document number or ordinal of an old segment is used. `max_doc` of a merged segment is the sum of the alive documents of its sources, and `build_from_fast` stops when the new column file has another number of rows. Tested with a plugin of the tests inside Tantivy's own segment writer and merger (`maps_of_new_and_merged_segments_equal_the_word_lists`), also with the least budget, so with scratch files.

**D-I-13. Scratch files are in a folder that Tantivy does not list.** `idmap-spill-<pid>-<random>` under `Options::spill_dir`, made at the first pair that does not fit, with `create_dir` (a name that is there is never opened). It is removed when the builder goes away, also on an error. `sweep` removes the folders that a stopped process left; call it only where no builder runs (the open of a writer, under the writer lock). A run has a CRC32 of what was written; the read for the plan compares it. No flush to the drive: a scratch file is gone with its process. So no commit, no manifest and no upload ever names one.

**D-I-14. OPEN: an id of more than 65,530 bytes.** Tantivy drops a term of more than 65,530 bytes from a word list (`MAX_TOKEN_LEN`) and keeps the value in the column (`where_the_column_and_the_word_list_differ`). The store has no limit for an id. So today such a span is stored and counted, and no look-up by its id finds it; with the map it would be found. No real client sends such an id: it goes on the list of ANU-81 with this limit line. To decide at the cutover: refuse an id of more than 65,530 bytes at the write (my recommendation: one rule, the same before and after), or accept the changed answer.

**D-I-15. `tr_id` needs no column and no map of its own.** `tr_id` is the trace id on a trace summary. The summary also has the field `trace_id`, as the scores do. The tests show, for every segment of the traces index of the made store and of both real data sets: the documents of each `tr_id` term are exactly the documents of that trace id whose `doc_type` is 1, and no document of type 1 is missing (`summaries_are_trace_ids_of_type_one`). So a reader of `tr_id` becomes: the list of `trace_id`, filtered by `doc_type` = 1. The filter is not optional: the same list holds the scores of the trace (`docs/disk/i-readers.md`, "+T").

**D-I-16. The map file is not compressed.** Bit-packed values and LEB128 steps, read in place. Disk step T passes `.ids` through unchanged (design, section 5).

**D-I-17. Limits of part 1.** At most 2^32 ids of a field in one segment (a pair is 8 bytes); at most 16 fields in a file; a bit-packed value has at most 56 bits (a map of at most 2^56 bytes of lists); a budget of at least 64 KiB. Each is refused with an error that names it, before anything is written.

**D-I-18. The compatibility number.** Part 1 changes no store: no new number. The cutover takes ONE new number (the design proposes 16 for I after 14 for stage 2 and 15 for T; the number is given when the change merges, never by a branch for itself). A store with maps written next to the word lists ("shadow mode") is a store for tests only and never leaves a test build: `docs/disk/i-integration.md`.

## What part 1 does NOT do

- No query, delete or gate reads a map: the look-up layer (an exact-id query, a key list for the gates, deletes by a query of our own) is part 2.
- No plugin in the library: the plugin is in the tests (`idmap_support::Ids`). It is the code to move to `src/idmap.rs`.
- No time was measured: not of a build, not of a look-up, not of the SSTable look-up in the column's dictionary. The design asks for cold and warm look-up times before the cutover.
- No memory accounting with a shared lease (design, section 9): the budget is a number that the builder keeps, not a reservation in a store-wide accountant.
- The disk saving is NOT MEASURED on a product store: the word lists are still there. The map bytes are measured (`docs/disk/i-results.md`).
