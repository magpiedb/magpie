# Disk step I: the plan of the integration

**Status: a plan. Nothing of it is built. PAUSED on 2026-12-04 (evening):** by `docs/LAUNCH.md` item 15a (`main` `6ae721d`) step I is built before the launch only if the measured store after stage 2 + C + D needs it. Before step 1 of this plan, finish part 1: the three runs that `docs/disk/i-results.md` lists as NOT RUN. Date: 2026-12-04. Ticket ANU-72 (disk). It follows `docs/disk/i-decisions.md` (part 1: the map file and its builder, built and tested) and the design (`~/magpie-work-notes/2026-12-04/magpie-disk-steps-design.md`, sections 6, 8, 9, 10). Line numbers are of `main` at `11836ff`.

## In plain words

Part 1 made the map file. Four steps are left, in this order:

1. **Wiring.** Tantivy writes the map file with every segment (a plugin). No query reads it.
2. **Shadow mode.** In test builds only, the store has the map files AND the old word lists. After every commit a test compares the two. Nothing ships.
3. **The look-up layer.** New code that answers "the documents of this id" from the map. Still no query uses it in a release.
4. **The cutover.** ONE commit: every reader of `docs/disk/i-readers.md` uses the new layer, the three word lists are gone from the schema, the store has a new compatibility number. Only this step saves disk.

Steps 1 to 3 wait for stage 2 of the disk work to merge (it owns `store.rs`, `dir.rs`, `packed.rs`). Step 4 waits for gates 4, 4c and 5 too (they read keys in `narrow.rs`, `prim.rs`, `fast.rs`).

## Facts of Tantivy 0.27.0 that the plan stands on

Each one is a test of part 1, not a reading of the source alone.

| fact | test |
|---|---|
| A plugin's `serialize` runs after the columns of a new segment are written and closed: the builder can read the finished `.fast` | `maps_of_new_and_merged_segments_equal_the_word_lists` (`tests/idmap.rs`): the map of every new segment equals its word lists |
| A plugin's `merge` runs after the merge of the columns: the builder reads the `.fast` of the NEW segment | the same test, steps 7 and 8: after a merge with deleted documents the map equals the word lists of the merged segment |
| A delete writes no map and changes none | the same test, step 6 (`written` does not move) |
| The plugins of an index are fixed when the index is made. A writer on an index made without the plugin is refused when the plugin is registered (`UnexpectedPlugin`); a writer on an index made with it is refused when it is not registered (`MissingPlugin`) | `the_plugins_of_an_index_are_fixed_when_it_is_made` |
| `Index::open` does not bring a plugin back: register it after every open, before a writer | the same test |
| A reader needs no plugin: `SegmentReader::open_read(Custom("ids"))` reads the file | the same test |
| `IndexMeta::list_segment_files` names the `.ids` file of each segment (from `persisted_custom_extensions` of `meta.json`), with no plugin registered | the same test. `store.rs` `live_files` (3020) and `remove_unfinished` (2897) use this list |
| The dictionary of a string column finds an id by its exact bytes (`Dictionary::term_ord`) and has the ids in the order of the word list | `idmap_support::compare`, for every id of every compared segment |

## Step 1: wiring (new file `src/idmap.rs`, small edits in `store.rs`, `lib.rs`)

- Move the plugin of the tests (`crates/core/tests/idmap_support/mod.rs`: `Ids`, `IdsWriter`, `write_map`) to `src/idmap.rs`, and declare `idmap_format`, `idmap_build`, `idmap` in `lib.rs`. The tests then take the modules from the crate (`magpiedb::internals`), not by path.
- The fields of a map: `trace_id` and `span_id`, by their field numbers of the schema, in both indexes (one plugin, one extension `ids`). The traces index has no `span_id` column: its descriptor is the empty one. `tr_id` gets no map (D-I-15).
- Where an index is MADE: `store.rs:3016` (`Index::builder()...open_or_create`). Add `.register_plugin(..)` to the builder. `open_or_create` on a folder that has an index opens it and does not bring the plugin back: register after it too.
- Where an index is OPENED, register before any writer, merge or clean-up: `open_index` (`store.rs:2954`), the read-only and follow paths (`store.rs:3222`, `Index::open(dirs[..])`), `CommitPoint::files` (`store.rs:3063`: only reads `meta.json`; needs no plugin), the S3 writer and reader (they open through `Store`; check `crates/s3/src/writer.rs` and `reader.rs` for an `Index::open` of their own at the integration), the tools of `disk.rs`.
- `new_index_writer` (`store.rs:2875`) is the one place that makes a writer: Tantivy checks the plugins there (`validate_plugins`). A missing registration is an error at the open of a writer, not a silent loss.
- The budget and the scratch folder: `Options { budget: 64 MiB, spill_dir: <store>/idmap-spill }`. The folder is in the store folder and not in an index folder, so `remove_unfinished` and Tantivy's clean-up do not see it. A writer `open` calls `idmap_build::sweep` AFTER the door and the writer lock (the door comes before anything that changes a file: `crates/core/docs/agent-storage.md`). A read-only open never sweeps.
- Two builders can run at once (a flush of one index and a merge of the other, or two merges): each has its own folder and its own budget. Under the shared accountant of the design (section 9) each takes a lease of its budget before it allocates. Part 1 does not have the accountant: it comes with step T.
- `PluginWriter::mem_usage`: the writer of the plugin holds one number. It reports its own size. The build memory is the budget, reserved at `serialize`.
- An error of the builder fails the `serialize` or the `merge`, so the commit or the merge: the store fails as for any write error of a segment (D68). It never publishes a segment with no map.

**A store of today cannot get the plugin.** Its `meta.json` has no `persisted_custom_extensions`, and Tantivy refuses a writer (`UnexpectedPlugin`). So step 1 by itself already needs fresh stores. It must NOT reach a release as it is: it would refuse every store of schema 13 with a Tantivy error, after the door let it in. Therefore step 1 lands behind a test feature (below), or together with the cutover and its new number.

## Step 2: shadow mode (test builds only)

- A test feature of the crate, `test-idmap-shadow`, as the three that exist (`crates/core/Cargo.toml`; `.github/release-check.sh` refuses a library built with it; a mark in `testing`). With it, a new store registers the plugin and keeps the word lists. A store made with it is refused by a build without it, and the other way round, by Tantivy's check. Such a store never leaves a test.
- What shadow mode compares, after every commit of the model test (`tests/model.rs`), of `tests/smoke.rs` with the feature, and in the crash test (`magpie-stress crash`): for every segment of both indexes, `IdMap::verify`, then every id and every list against the word list (`idmap_support::compare`, moved to `testing`), then `tr_id` against trace ids of type 1. The comparison reads the word list through `SegmentReader::inverted_index`: it stays independent of the builder.
- What it must see before step 4: big traces (256 spans and more), upserts, copies, deletes by id, user, session and filter, drops, purges (`IndexWriter::merge` on one segment), the rebuild of an hour with pieces on, a crash between the two commits and the repair, a reopen, read-only followers that hold an old searcher over a merge.
- Planted bugs for shadow mode (design, section 11): a map from the column of an OLD segment after a merge; alive bits kept by segment id; a builder that skips deleted documents. Each must make the comparison fail.
- Shadow mode saves no disk (it adds the maps): never report its bytes as a result of step I. Its exit: zero differences in the suites above, with the planted bugs caught.

## Step 3: the look-up layer (in `src/idmap.rs`)

One place answers a look-up by id. No caller builds a term of `trace_id`, `span_id` or `tr_id` after the cutover.

- **The maps of a searcher.** For a `SegmentReader`: the map file (`open_read(Custom("ids"))`, opened once for a segment and kept: the bytes never change), and the string column of the field (kept too: share the handle with D302 of gate 4c, `narrow.rs`, one column in memory, not two). `Source` for Tantivy's `FileSlice` is a few lines. `IdMap::expect(max_doc, fields)` at the open of a segment's map.
- **One id.** The bytes of the id -> `Dictionary::term_ord` of the column -> `Field::live(ordinal, alive bits of THIS reader)`. No column in the segment: no document (the descriptor is the empty one). A column and no map, a map that does not fit the segment, a checksum that fails: an ERROR of the call. Never a scan of the column, and never an empty answer.
- **A key list** for the gates (`narrow.rs`, `prim.rs`): one type with two kinds, a word list (`user_id` and the other keys) and a map (`trace_id`), with `physical_doc_freq` (`Field::count`: one read, no list opened), `advance`, `seek`. The fuel of a seek in a map is rows of the table and at most 128 documents (`List::work` counts both for the tests).
- **A query** (`ExactId`): Tantivy's `Query` / `Weight` / scorer over a list of the map, with scores off. The weight needs no searcher: the scorer opens the map of the segment it is given. That is what `delete_query` needs (Tantivy makes the weight from the schema and applies it by operation number, also to documents that were added before the delete in the same commit). Never find the addresses first and delete them.
- **Many ids** (`ExactIds`): the union of the lists, each document once, in the order of the documents. It replaces every `TermSetQuery` of an id field (a `TermSetQuery` of a field with no word list is an error in Tantivy 0.27).
- **Summaries only**: `ExactId(trace_id) AND doc_type = 1` wherever `tr_id` was read (the rows "+T" of `docs/disk/i-readers.md`). A helper that cannot be called without the type keeps a caller from forgetting it.
- Memory and fuel: the open maps and columns of a searcher are leases of the pool "immutable decoded ranges, ..., ID maps and column handles" of the design (section 9). A cold look-up pays for the open of the column, one block of the dictionary, the pages of the map it touches. To MEASURE before step 4: the time of a cold and of a warm look-up against the word list (a quiet machine; the design allows no slower query).

## Step 4: the cutover (one commit)

Everything below in ONE commit. A half cutover gives wrong answers in silence: a term query of a field with a column and no word list scans the column (or is an error, by the kind of query).

1. `span.rs`: `trace_id` and `span_id` lose their terms (a column and the stored value stay). `tr_id` keeps its place in the schema with no terms, not stored, no column, and `trace_doc` stops writing it. `SCHEMA_VERSION` gets its new number.
2. Every place of `docs/disk/i-readers.md` (45 on the day of the inventory) reads through step 3. `python3 results/disk-i/readers.py --check` must pass on the merged tree, and the search of the design (by `TermQuery`, `TermSetQuery`, `delete_term`, `inverted_index`) is read by hand once more.
3. The plugin is registered for every store (the test feature of step 2 goes away; shadow mode stays as a test switch that ALSO writes the word lists into a scratch index, or goes: decide then).
4. The tests that name the number or the terms: `tests/scores.rs` (`old_scores_stay_valid`), `tests/pieces.rs` (the two refusal tests; `schema13_keeps_no_terms_of_parent_and_root_ids` turns over), `door.rs` (`the_numbers_of_tantivy_and_of_the_store_change_together`), `tests/delete.rs` (`segments_with_term` asks the column's dictionary).
5. The release fixtures: `testdata/stores/v13-*` are made again by `make_the_fixtures`, by a decision in `docs/PLAN.md` (D255). Never edit an expected file.
6. A test that fails when one reader is left on the old path (design, section 11, "I public-path cutover"): with the word lists gone, a left-over `TermQuery` of `trace_id` scans the column and still answers right, only slower. So the test must count: a look-up of one id may read at most the documents of that id (the store's work counters, as `testing::work`), on a store with many other traces.
7. `testdata/id-lookups/cases.json` passes unchanged (`tests/idmap_cases.rs`), and the three doors run the shared examples (`cargo test -p magpie-server`, the Node tests, the Python tests).
8. The docs: `docs/FINDINGS.md` (a new F section: bytes of fresh loads before and after, the answers, the times), `docs/PLAN.md` (the decisions), `docs/PRODUCT.md`, `docs/MARKET.md` if a cell changes, `crates/core/AGENTS.md` and `docs/agent-queries.md` (the rule "never a term of an id field"), `docs/img/architecture.py`.

Order of merges (design, section 10): stage 2 and the doc store levels; then T; then steps 1 to 3 of I; then gates 4, 4c, 5; then the cutover. If the gates merge first, steps 1 to 3 are not blocked by them: they touch no file of a gate.

## The compatibility number

- Part 1 and steps 1 to 3: no new number. No release build writes or needs a map.
- The cutover: one new number. The design proposes 16 (14 is stage 2, 15 is T). The number is given at the merge to `main`, from `main`'s number then: two branches must never take the same number for two layouts.
- A store of the old number is refused by the door before a byte changes (`door.rs`), and a store of the new number by an old build. No migration in place: the policy of this repo is refusal (`docs/DESIGN-UPGRADE.md`). A rewrite of an old store into the new form is a tool of its own, to design if a user has a store to keep. Before release 1 there is none.
- The format of the map has a number of its own (`VERSION` 1 in the header). A map of another number is `Error::Unknown`: the open of the segment fails. A change of the map's layout is a new map version AND a new compatibility number of the store.

## Other parts that the cutover touches

- **S3** (`crates/s3`): a commit point lists its files with `IndexMeta::list_segment_files` (`store.rs` `live_files`), which names the `.ids` files. So the uploader copies them, with their bytes as they are. To verify, not to assume: `cargo test -p magpie-server --test s3` on a store with maps; a restore; a remote reader. A manifest check that knows file endings must take `ids`.
- **Purge** (`Store::purge_deleted`): a purge is a merge of one segment, so the plugin writes a new map from the new column. The old `.ids` goes with the old segment's files. The byte test of `tests/delete.rs` (no byte of a deleted id in any file) must hold for `.ids` too: a map holds no id text, only numbers; the id text is in the column, as today.
- **Step T**: `.ids` passes through its directory unchanged. **Step S**: does not touch id fields.
- **`disk.rs`** (the bench's report of bytes by part): a row for `.ids`.
- **`Store::disk_bytes`**, `bench/fair-disk.mjs`: the live file list has the `.ids` files with no change, by the list above. Check the three sizes W, A, L on a fresh load.

## What must be measured before the cutover, and is not yet

| question | state |
|---|---|
| The disk bytes of a fresh load with the word lists gone and the maps there | NOT MEASURED. The bytes of the maps alone on the real data sets: the run is written and NOT RUN (`docs/disk/i-results.md`); F82's estimate of the saving is from files of the research |
| The time of a look-up by id through the column's dictionary and the map, cold and warm, against the word list | NOT MEASURED. The dictionary of a column is an SSTable (a block is decoded for each look-up); the word list is an FST |
| The time and the memory of the build at a commit and at a merge of the product (a 64 MiB budget) | NOT MEASURED. The count of the builder's allocations is a test that is written and NOT RUN (`tests/idmap_memory.rs`) |
| The key start of the gates with a map as the key list | not built |
| The cost of the SHA-256 of D-I-9 for each segment | NOT MEASURED |
