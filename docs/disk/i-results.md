# Disk step I, part 1: what was run, and what was not

**Status: the normal test suite of part 1 was RUN (section 1). Three runs are WRITTEN and NOT RUN: the real data sets, the memory count, the planted bugs (sections 2 to 4). No time was measured.** Date: 2026-12-04. Ticket ANU-72 (disk). Base: `main` at `11836ff`. One machine (macOS, Apple silicon), other builders on it.

The work was paused that evening: by `docs/LAUNCH.md` item 15a (`main` `6ae721d`) step I is built before the launch only if the measured store after stage 2 + C + D needs it. The three runs are the first thing to do when the work goes on.

## In plain words

On small data, made by the tests, the map file finds exactly the documents that the old word lists find: every id, every document, with deletes and merges. A damaged map is refused. That is proved by tests that ran.

Not proved yet: the same on the two real stores, that the code which writes the map stays inside its memory limit, and that the tests catch bugs that are put in on purpose. The tests for all three are written; they were not run.

It does not say how many bytes a store saves, or how fast a look-up is: the store still has its word lists, and no query reads a map (`docs/disk/i-integration.md`).

## 1. What ran: the normal suite of part 1

`cargo test --release -p magpiedb --test idmap --test idmap_stores --test idmap_cases -- --test-threads=2` (through `~/magpie-work-notes/slot.sh`, `nice -n 15`, `CARGO_BUILD_JOBS=4`), on the commit named in the last line of this section.

| test file | tests | what they show |
|---|---|---|
| `tests/idmap.rs` | 14 | the builder writes the bytes of a second, plain writer of the format, for 120 random segments with every mode and two budgets (in memory, and through scratch files); every list reads back; a seek reads rows of the table and at most 128 documents; every changed bit of three small maps is refused by the whole check, and no read gives a wrong answer (the open or a read of the page sees it); a cut or longer file is refused; another version or flag is "unknown"; 18 kinds of wrong content with right checksums are refused; scratch files are merged in two levels and removed, also after an error; inside Tantivy (a plugin of the test) the map of every new and merged segment equals the word lists, with ids of many forms, copies, documents with no id, a trace of 1,000 spans, deletes and two merges, and each look-up of alive documents equals a term query of a searcher; the same with the least budget; the plugin set of an index is fixed when it is made; where the column and the word list differ |
| `tests/idmap_stores.rs` | 1 (and 1 ignored: section 2) | a store made by the test (upserts, copies, scores on traces, spans and sessions, a trace of 700 spans, deletes in the last commit): the map of every segment of both indexes, built with two budgets, equals the word lists of `trace_id` and `span_id`; `tr_id` holds exactly the trace ids of type 1; the alive spans of each trace through the maps are the answer of `get_trace` |
| `tests/idmap_cases.rs` | 1 (80 checks) | the answers of `testdata/id-lookups/cases.json` on the store of today: the acceptance test of the cutover |

**Result.** One full run, on the working tree before commit `b1e6ba0` (2026-12-04): `tests/idmap.rs` 13 passed, 1 FAILED; `tests/idmap_stores.rs` 1 passed, 1 ignored; `tests/idmap_cases.rs` 1 passed. The failed test was `the_builder_writes_the_bytes_of_the_reference`, at round 3: the same length, other bytes. The cause was read from the test, not seen in a run: the test's own second writer gave a field with NO column a random hash, and the format says all 0 there (D-I-10). The fix is in the test (`parts`), with a message that names the first other byte, the descriptors and the lists (`difference`). **The run after the fix: NOT DONE when this line was written** (the job waited for a free build slot for an hour and was stopped by its time limit). Until that run is green, "the builder writes the bytes of the reference" is proved for the rounds before round 3 only, and by `scratch_files_are_bounded_and_removed` (one field, over a million pairs), which passed.

## 2. NOT RUN: the real data sets

`maps_of_a_real_store_equal_its_word_lists` (`tests/idmap_stores.rs`, ignored without a path) loads a data set with the store of this branch (batches of 1,000 spans, a commit for every 64 MiB of lines, as `magpie-bench ingest`), closes it, reads both index folders with Tantivy alone, builds the map of every segment with two budgets (64 MiB and 1 MiB), runs the whole check and compares every id and every list with the word lists, and `tr_id` with the trace ids of type 1. Its result file holds counts, sizes and hashes only.

```sh
for set in small real-wildchat; do
  MAGPIE_IDMAP_DATA=<data>/$set MAGPIE_IDMAP_NAME=$set MAGPIE_IDMAP_OUT=$PWD/results/disk-i/equal-$set.json \
    cargo test --release -p magpiedb --test idmap_stores maps_of_a_real_store -- --ignored --test-threads=2 --nocapture
done
```

<!-- equal:begin -->
NOT MEASURED: no `results/disk-i/equal-*.json`.
<!-- equal:end -->

F82 measured 3,367,601 (`small`) and 2,171,040 (`real-wildchat`) bytes for maps of the research layout, with no counts, no tables and no checksums of pages (`results/disk-stage4/report.md`, section 5). The layout of part 1 has all three: its bytes on these data sets are NOT MEASURED.

## 3. NOT RUN: the memory of a build

`tests/idmap_memory.rs` counts the bytes that the thread of the builder holds, with an allocator of the test (a count of the Rust allocations, not the memory of the process), in seven cases from the least budget (64 KiB) to the default (64 MiB, 24 M pairs), and through the column file of a segment of 600,000 documents. It asserts that the count stays under the budget. The file was compiled; the test was never run, so the assertion and its bounds are untested.

```sh
MAGPIE_IDMAP_MEMORY_OUT=$PWD/results/disk-i/build-memory.json cargo test --release -p magpiedb --test idmap_memory -- --test-threads=2 --nocapture
```

<!-- memory:begin -->
NOT MEASURED: no `results/disk-i/build-memory.json`.
<!-- memory:end -->

## 4. NOT RUN: planted bugs

`results/disk-i/plant.py` plants 20 bugs, one at a time, in a scratch checkout, and runs the test files (the four of the brief, each in two or more forms: an off-by-one in the permutation, a list cut short, a deleted document not filtered, a checksum not checked; and of the design: an unchecked document, a document twice, a count that does not fit, a wrong base of a run, a seek that misses an edge, a seek that reads every run, a wrong hash, a budget with no room). The script checked that each pattern is in its file exactly once. No bug was planted: until the run, "the tests catch these bugs" is NOT PROVED.

```sh
git worktree add --detach <scratch> HEAD
CARGO_TARGET_DIR=$PWD/target python3 results/disk-i/plant.py <scratch> $PWD/results/disk-i/planted-bugs.jsonl
```

<!-- planted:begin -->
NOT MEASURED: no `results/disk-i/planted-bugs.jsonl`.
<!-- planted:end -->

After a run of 2, 3 or 4: `python3 results/disk-i/table.py` puts the tables between the marks above.

## Limits

- Section 1 is small data made by tests: at most a few thousand documents in a segment, one process, no crash.
- No time: not of a build, not of a look-up. The cost of a look-up in the column's dictionary (an SSTable) against the word list (an FST) is the open question of step I (`docs/disk/i-integration.md`).
- The disk saving of step I on a product store: NOT MEASURED.
