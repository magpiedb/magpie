# Our copy of Tantivy

This folder is [Tantivy](https://github.com/quickwit-oss/tantivy) 0.27.0 with the changes below. The commit "The source of Tantivy 0.27.0 as published on crates.io, not changed" holds the untouched source: `git diff <that commit> -- crates/tantivy` shows every line of ours. `crates/tantivy/upstream.sh diff` shows the same against the crate on crates.io, with no history needed.

**Why a copy.** The load of agent runs needs two things inside the writer of Tantivy, which it has no place for from outside (decisions D612 to D614 in `docs/PLAN.md`). We do not wait for a release of somebody else, and a crate on crates.io cannot use a `[patch]` or a crate that is only a folder.

**The names.** The package is `magpiedb-tantivy` (the name `tantivy` is taken), the library is still called `tantivy`, so no `use` line changes:
`tantivy = { package = "magpiedb-tantivy", path = "crates/tantivy", version = "=<the version of Magpie>" }`. It has the version of Magpie: every release publishes both, the copy first (`docs/RELEASE.md`).

**The license.** MIT, as Tantivy (`LICENSE`, `AUTHORS`, both unchanged). Our changes in this folder are under the same license.

**The file format does not change.** A store written by this copy is read by Tantivy 0.27.0 and the other way round. The smaller crates (`tantivy-columnar`, `-stacker`, `-common`, `-bitpacker`, `-sstable`, `-query-grammar`, `-tokenizer-api`) are the published ones, pinned to their exact versions.

## The changes

The files of the index are the same, byte for byte, as those of the published Tantivy 0.27.0 for the same documents: `tests/magpie_changes.rs` writes each test index with both and compares every file. (The published crate is a dev-dependency for this only.)

| # | what | files | why | test |
|---|---|---|---|---|
| 0 | The package: the name, no `jitexpr` feature (experimental, off by default), no benches, examples, book and CI files | `Cargo.toml`, `README.md` | see above | the tests of Tantivy |
| 1 | **A merge copies whole lists.** A segment with no deleted document keeps the order of its documents in a merge, so each of its lists goes on after the one before it: the positions are copied as packed blocks while they fall on the border of a block (and packed again otherwise), the documents and their counts are read and written a block at a time. The packed blocks of documents are never copied: the best score of a block depends on the average length of a text in the new segment. The table of scores is made once per field, not once per term | `src/positions/serializer.rs` (`append_packed`), `src/positions/reader.rs` (`packed`), `src/postings/serializer.rs` (`append_segment`, `new_term`), `src/postings/segment_postings.rs` (`into_parts`), `src/index/inverted_index_plugin.rs` (`write_postings_for_field`) | Tantivy unpacks and packs every position in every merge | `tests/magpie_changes.rs`: `a_merge_..`; `positions::serializer::tests` |
| 2 | **The same words are not read again.** A text that starts with the same bytes as an earlier text of its field and segment takes its words from there, and only the rest is read. Off, unless the tokenizer was registered with `TokenizerManager::register_restartable`, which says what it promises; off in a segment that is sorted at its end | `src/postings/repeats.rs` (new), `src/index/inverted_index_plugin.rs` (`index_document`), `src/postings/postings_writer.rs`, `json_postings_writer.rs`, `recorder.rs` (`serialize_linked`), `src/core/json_utils.rs` (a parameter), `src/tokenizer/tokenizer_manager.rs` | Each step of an agent run holds the whole chat until then | `tests/magpie_changes.rs`: `texts_that_repeat_..`, `a_sorted_segment_has_no_links`; `crates/core/tests/repeats.rs` with the tokenizer of Magpie |
| 3 | **The words of a text go into the table of the terms 32 at a time**, so the waits for the memory overlap. The table is the one of `tantivy-stacker` with one more function (`look_ahead`) | `src/postings/term_table.rs` (new), `src/postings/indexing_context.rs`, `src/postings/postings_writer.rs` (`index_text`, `subscribe_hashed`) | Most of the time of the writer was one load from the memory after the other | `postings::term_table::tests`; all tests of Tantivy |
| 4 | Four counters for the tests and the benchmarks: positions merged and copied, documents and bytes taken from an earlier text (`postings::COUNTS`, not in the docs) | `src/postings/counts.rs` (new) | A test must see that the new way ran | used by the tests above |
| 5 | **A document that knows its room.** `CompactDoc::with_room` makes one that never grows, `held_bytes` says what it holds, with no look at its values. Words that are cut already (`PreTokenizedString`) are in it as plain bytes, not as JSON (`packed_bytes` says how many before they are written); the doc store still gets the JSON of Tantivy | `src/schema/document/default_document.rs`, `src/tokenizer/tokenized_string.rs`, `src/index/inverted_index_plugin.rs` (one copy of the tokens less) | The documents of a load wait in memory and must be counted before they are made; making and reading that JSON was 15% of the work of a load with pieces (F167) | `test_doc_with_room_and_tokens`, `test_packed_tokens`; `crates/core/src/span.rs`: `the_room_of_a_planned_document_is_enough` |
| 6 | **The whitespace tokenizer reads eight bytes at a time**, not one character: the same words | `src/tokenizer/whitespace_tokenizer.rs` | The list of words of a text with pointers goes through it | `test_whitespace_tokenizer_is_a_split` |
| 7 | **A cursor of a list can be opened again**, for a list of any field: `InvertedIndexReader::read_block_postings_again`, `BlockSegmentPostings::close`. The memory of the cursor is used again. The bytes of the list are read as before, and a folder can make new memory for them (the packed files of Magpie do, for a list over more than one block): the caller counts those (D688). The parts of a list are read in one function (`split`) for both ways | `src/index/inverted_index_reader.rs`, `src/postings/block_segment_postings.rs` | A word of a store with pieces has up to four short lists in each segment, and a cursor is 1 KB of memory to make (D692) | `test_open_again_is_open` |
| 8 | **The look at one word of the term dictionary** reads only the bytes of the FST that each step needs; the crate makes a whole node for each byte of the word. The same answer from the same bytes; a dictionary of another version of the FST goes through the crate | `src/termdict/fst_termdict/lookup.rs` (new), `termdict.rs` (`term_ord`) | A search asks each word of up to four fields in each segment (D692) | `termdict::fst_termdict::lookup::tests` |

The feature `compare_hash_only` does nothing for the table of the terms now (we never use it).

## The tests of Tantivy

`crates/tantivy/upstream.sh test` runs them: one command, the fail points and our own tests too. All of them apply. Upstream ignores 8 tests itself, and the tests of its features `quickwit` and `jitexpr` are not built (we use neither).

## A newer version of Tantivy

`crates/tantivy/upstream.sh take 0.28.0` merges it into our copy, file by file, and says where it needs a hand. The head of the script has the steps after it.
