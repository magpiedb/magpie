# Pieces (ANU-72): store and index a repeated piece once

Read the root `AGENTS.md` and `crates/core/AGENTS.md` first. The design: `docs/DESIGN-PIECES.md`.

## Status and file format

- Schema 10 (ANU-72 build step 1, D80 to D82, F56) is the file format of pieces. In every store of the product its 11 fields of pieces (`f::PIECE_COLUMNS`, `PIECE_ENDS`, `R_PIECE`, `PIECE_WORDS` in `span.rs`; the last 11 of the schema) are empty, no text is cut, and `Options::pieces` changes nothing. `Fields` has handles for the eight that build step 2 fills (`p`, `o`, `r`, `r_end`: input, output), none yet for `r_piece` and the words fields.
- Build step 2 (F58, D84 to D88): with the test switch `testing::CUT_TEXTS` a store cuts each `input` and `output` of 256 bytes or more into pieces, every piece the span's own: one value of the text field for each piece, `o_in` / `o_out`, the end bytes (`r_in_end`, `r_out_end`), and the numbers (`p_in`, `r_in`, ...). No pointer: the store is not smaller, it is a little larger. The switch is per thread and a store takes it at `open` (set it before `Store::open`, and set it back before you open a control store). Its start value is the environment variable `MAGPIE_TESTING_CUT_TEXTS=1`, read in that one place. Never use the switch outside a test or a measurement, and never tie it to `Options::pieces`.
- `next_piece` (D81) is in the payload of every commit: three calls of `payload(..)` in `store.rs` (the two commits of `commit_inner`, and `finish_spans` for a half-done drop or delete). `open` reads it from the span index (`span_sizes`). It stays 0 in a store that cuts no text; with the test switch on each piece takes a number (`tests/pieces.rs` computes the numbers it expects with the store's cutter, `internals::Cutter`).

## The cut

- The cut is made on the caller's thread (`prepare_spans`, `Fields::to_doc` with a `Cutter`); the piece numbers come from the writer thread (`Writer::apply`, `Fields::number_pieces`), like the trace number. An `upsert` gives the new version new numbers (the rule "the same numbers again" comes with the pointers, build step 3).
- The cut rules have ONE copy: `crates/core/src/cut.rs` (rules 1, 3, 4 of the design). The bench takes it from `magpiedb::internals` and has only rule 2, the table, R and the seams of its own. The three planted bugs of the cutter have no `PIECES_PLANT` switch any more: `results/anu72-step2/plant.py` plants them in `cut.rs` and also runs `cargo test -p magpie-bench cut_rules`.
- The cutter is a hash of the last 32 bytes. A test text made from a few fixed parts has few different runs of 32 bytes, so few places for a cut: 24 KB of 13 parts gave 8 pieces. Put made-up words (`w<number>`) into a text that a test wants cut often (`mixed` in `tests/pieces.rs`, `Gen::cut_text` in `tests/model.rs`).
- A piece is 256 bytes or more, so the first 200 characters of an ASCII text are in its first value: a test of a preview over two values needs characters of 3 bytes and an early cut (`han_with_an_early_cut` in `tests/pieces.rs`).
- A PIECE that ends with a word too long to index has the end mark in the index; the whole text has it only at its own end. A compare of the index of a cut text with the index of the whole text must leave the mark out (`the_index_of_a_cut_text_is_the_index_of_the_whole_text`).
- A value with no word in it (signs only) still moves the next value of its field one position on: Tantivy adds 1 after every value (`index_text`, `POSITION_GAP`), and a value with no token has no end to glue to (test `values_follow_each_other`). A piece of a cut text must never be such a value.
- A text that is empty has no value (`Fields::to_doc`). Never `add_text` an empty `input` or `output`: an empty value is a gap of 4,096 positions between two runs of pieces. `has_input` and `has_output` say what the span has.

## The two analyzers and phrases

- Two analyzers (`tokenizer.rs`). `field_analyzer()` is the one registered under `magpie`, for `error`, `input`, `output`: the words of the plain one at the same positions, each 0 positions long, plus two marks that are words of the index: U+0002 at the position of a last word that is too long to index, and U+0003 (4,096 positions long, `GAP`) for an empty value. `analyzer()` is the plain one: queries (`tokenize` in `query.rs`), the cutter of a later step, the reference copies in `tests/model.rs` and `bench/real/convert.mjs`. For a text with one value the index has the words and positions of the plain one (test `one_value_has_the_positions_of_the_plain_analyzer`), so those copies did not change.
- Never tokenize a query with `Index::tokenizer_for_field`: a query that ends with a word of 256 bytes or more would get the end mark as its last word.
- A word list of `input`, `output` or `error` can hold the end mark. Code that walks the word lists (`contains.rs` counts, `disk.rs`) sees it as a word. No text query can name a mark: a query word comes from the plain analyzer.
- A phrase of 4,096 positions or more is refused in `Store::build` (`MAX_PHRASE_POSITIONS`, D82): `phrase`, `contains`, `prefix`, each part between spaces of `words`, also for `errorText`. The limit counts positions (the last minus the first plus 1), not words. `testdata/query-examples.json` has three cases for it.

## Reads of a cut text

- Every read of `input` or `output` from a stored document goes through `Fields::text` (all values, one after the other, then the end bytes) or `Fields::text_start` (the first n characters: it copies only the values that hold them). Never `get_first` for these two fields, and never join all values for a preview. `a_cut_text_reads_back_everywhere` (`tests/pieces.rs`) compares every read call with a store that cut nothing; a read of the first value only fails it (planted bugs 17 and 18 of step 2; in step 1 the second one could not be caught).

## Tests of pieces

- A test that checks what the cutter wrote must not take the number it expects from the cutter: planted bug 6 of step 2 (an end position one too high) passed `the_columns_say_what_the_document_has` until the test tokenized each stored value alone. `model_cut` cannot see a wrong value of `p_in`, `o_in` or `r_in`: nothing reads these columns before build step 3, so the columns test is what holds them.
- An assert that prints two long texts puts megabytes into the tool output. Show a few bytes around the first difference (`same_reads` in `tests/pieces.rs`).
- In `tests/model.rs` the cut is in seeds of its own (`model_cut`, `Cfg::cut`). With `cut` off the generator must take the same random numbers as before: a change there moves every old case, and then every old planted bug must be planted again.
- The planted bugs of ANU-72 build steps 1 and 2 are in `results/planted-bugs-anu72-step2.jsonl` (38: the script `results/anu72-step2/plant.py`; the file of step 1 is the record of that step). After a change of `cut.rs`, of `field_analyzer`, of the text code of `Store::build`, of the texts in `to_doc`, of `Fields::text` or `text_start`, of `number_pieces`, of the commit payload, or of `Gen::cut_text` and `Gen::cut_needles` in the model test: plant them again.
- See `stress/AGENTS.md`: the crash test's marker word.

## The bench of pieces

- `span::schema()` is the schema of a store, and `internals::store_schema()` gives it to the bench. The bench (`bench/magpie/src/pieces/index.rs`) puts its own fields after it and takes the store's field where it has the same one (`r_in`, `o_in`, `r_piece`, ...); a name twice is a panic in Tantivy (`SchemaBuilder::add_field`). For step 1c the bench changes the options of `w_in` and `w_out` in their place. A work folder of the bench that was built before this (`keep`) must be built again: the field numbers moved.
- A merge of segments keeps the order of the values of a number column (Tantivy columnar 0.27, tested in F48). The recipes of the pieces design depend on it.
- In an AND of two queries Tantivy does not ask the second query for a segment where the first has no document. A count of the work of a query must be made per segment, or the two sides do not compare (F51, `results/pieces-1b-TABLES.md`).
- `magpie-bench pieces` takes one more needle (Q12) when the data folder has `truth-extra.json`, and `bench/magpie/run.sh` makes that file. Compare two runs of the bench only on the same data folder: a run before and a run after the first `run.sh` differed in 46 numbers, and the code was not the cause.
- The phrase search of pieces (F57, D83) is in the bench only (`bench/magpie/src/pieces/one.rs`). It needs the stitches (`x_in`, `x_out`), which are not in schema 10.

## The docs folder

The line of `docs/` from the old layout:

```
docs/               QUICKSTART.md (every command on it was run: run them again when a route or an answer changes), PRODUCT.md, PLAN.md, FINDINGS.md, MARKET.md, DESIGN-PIECES.md (the design for "store and index a repeated piece once", ANU-72: its build step 1, the file format of schema 10, is in the store (F56); nothing is cut yet; its sizes are from the bench; the counting programs are in `bench/pieces-estimate/`); market/: the research reports behind MARKET.md (1 to 4: trace products; 5: the databases we compete with); img/: the two system design pictures and the script that draws them
```
