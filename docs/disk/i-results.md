# Disk step I, part 1: what was measured

**Status: MEASURED for answers, bytes and counted memory. No time was measured** (other builders used this machine; part 1 has no timed benchmark). Date: 2026-12-04. Ticket ANU-72 (disk). Base: `main` at `11836ff`. One machine (macOS, Apple silicon). The tables are made by `python3 results/disk-i/table.py` from the files of `results/disk-i/`; a number that is not in a file there is not in this doc.

## In plain words

The map file finds exactly the documents that the old word lists find. That was checked for every id and every document of two real stores, of a store made by a test, and of indexes with deletes and merges. A damaged map is refused. The code that writes the map stays inside its memory limit. The bugs that were put in on purpose were all found by the tests.

It does not say yet how many bytes a store saves, or how fast a look-up is: the store still has its word lists, and no query reads a map (`docs/disk/i-integration.md`).

## 1. Equal to the word lists

**The claim.** For every segment of both indexes of a store: the ids of the column are the ids of the word list of the field, in the same order; the dictionary of the column finds each id by its bytes at its place; the count of the map is the document frequency of the word list; the list of the map is the list of the word list, document by document, deleted documents too. And for the traces index: the documents of each `tr_id` term are the documents of that trace id with `doc_type` 1, and no document of type 1 is missing.

**How.** `crates/core/tests/idmap_stores.rs`, `maps_of_a_real_store_equal_its_word_lists` loads a data set with the store of this branch (the code of `main`: batches of 1,000 spans, a commit for every 64 MiB of lines, as `magpie-bench ingest`), closes it, and reads both index folders with Tantivy alone. For each segment it builds the map from the segment's column file with two budgets (64 MiB: all in memory; 1 MiB: scratch files), asks that the two give the same bytes, runs the whole check of the map (`IdMap::verify`), and compares with the word lists (`idmap_support::compare`). The comparison reads the word list with `SegmentReader::inverted_index`: it shares no code with the builder. The result files hold counts, sizes and hashes only.

<!-- equal:begin -->
<!-- equal:end -->

Sources: `results/disk-i/equal-small.json`, `results/disk-i/equal-real-wildchat.json`. The command is at the top of the test file.

The bytes of the map files are the bytes of the maps ALONE. They are not a saving: the word lists that they replace are still in these stores. F82 measured 3,367,601 (`small`) and 2,171,040 (`real-wildchat`) bytes for maps of the research layout, with no counts, no tables and no checksums of pages (`results/disk-stage4/report.md`, section 5): the layout here has all three.

The same comparison runs in the normal test suite on smaller data: a store made by the test with upserts, copies, scores, a long trace and deletes in the last commit (`maps_of_a_generated_store_equal_its_word_lists`), and indexes where a plugin writes the map inside Tantivy's segment writer and merger, with ids of many forms, deletes and two merges (`maps_of_new_and_merged_segments_equal_the_word_lists`, and the same with the least budget).

## 2. Memory of a build

`crates/core/tests/idmap_memory.rs` counts the bytes that the thread of the builder holds, with an allocator of the test. It is a count of the Rust allocations, not the memory of the process. The output of the build goes to a counter, so the bytes of the map itself are not in the count (in the product they go to Tantivy's file writer).

<!-- memory:begin -->
<!-- memory:end -->

Source: `results/disk-i/build-memory.json` (`MAGPIE_IDMAP_MEMORY_OUT=results/disk-i/build-memory.json cargo test --release -p magpiedb --test idmap_memory -- --nocapture`).

## 3. Planted bugs

`results/disk-i/plant.py`, in one scratch checkout: one bug at a time, the three test files, the file put back. A bug counts as caught only when a test FAILS with it (a build that does not compile is not a catch).

<!-- planted:begin -->
<!-- planted:end -->

Source: `results/disk-i/planted-bugs.jsonl`.

## Limits

- One machine, one load of each data set, no deletes or upserts in the real loads (the made store and the plugin tests have them).
- No time: not of a build, not of a look-up. The cost of a look-up in the column's dictionary (an SSTable) against the word list (an FST) is the open question of step I (`docs/disk/i-integration.md`).
- The memory count does not see what Tantivy holds for the open column beyond the allocations of the builder's thread (mapped files are not allocations).
- The disk saving of step I on a product store: NOT MEASURED.
