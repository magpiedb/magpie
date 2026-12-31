# The tight pack: the join of the reader and the writer (ANU-157)

Gate 1 (the reader) and gate 2 (the writer and its check) were built side by side, each from `pack-design.md` alone.
This page says what they had in two ways, which way stands, and why. Read it after `agent-pack.md` and `agent-pack-write.md`.

Branch `claude/pack-join`, from `t3/pack-base` (`eb330b7e`), with both builders merged in. No store used the module then.

## What is joined

| file | what | from |
|---|---|---|
| `src/pack/format.rs` | every number and limit of section 3, the footer, `plain`, `packed_bound`, `code`, `decode` | both |
| `src/pack/util.rs` | varints, `cut`, `upto`, `zig`, `zag`, the error `Fault`, `Bits` | the reader |
| `src/pack/read.rs` | the reader | gate 1 |
| `src/pack/write.rs`, `check.rs` | the writer, the check before a publish | gate 2 |
| `tests/pack_read_write.rs` | the tests of the join | new |
| `results/pack-join/` | the planted bugs of the join | new |

`format.rs` gives `util.rs` on (`pub use`). So `use super::format::*` is enough for each side.

## Part 1: two copies of one thing

The two `format.rs` came from the same trial file. Each number and limit had the same VALUE in both. They differed in names, in places and in how careful the code was.

| # | what | the reader had | the writer had | stands | why |
|---|---|---|---|---|---|
| 1 | the error type | `util::Error`: `Io`, `Wrong` | `format::Fault`: `Io`, `Wrong`, `Differs`, `Limit` | `util::Fault`, four cases | one type for all three. `Error` is also the name of the crate's public error |
| 2 | the text of `Io` | `pack: <error>` | `pack: io: <error>` | the writer's | a reader of a log sees that the folder failed, not the file |
| 3 | varints, `cut`, `upto`, `get32`, `get64`, `zig`, `zag`, `Short` | `util.rs` | `format.rs` | `util.rs` | they are tools, not numbers of the format |
| 4 | the second number of KEY_PAGES | `KEY_KIND` | `KEY_ROWS_HERE` | `KEY_KIND` | 3.15 says "kind 1" |
| 5 | `HEAD`, `PIECE` | `pub` | private | `pub` | the reader's tests cut files at these places |
| 6 | `packed_bound` | `const fn` | `fn` | `const fn` | the same formula of 3.10 |
| 7 | the sums in `decode` | saturating | one plain `1 + ..` | saturating | an interval of 2^64 - 1 rows in OTHERS stops a debug build at the writer's sum (tried alone, with `rustc -C debug-assertions`) |
| 8 | kind and flags of a part | two `u16` | one `u32`, split | two `u16` | 3.2 writes them so. The bytes are the same |
| 9 | `code` (writes ENDS and OTHERS) | not there | `format.rs` | `format.rs` | it is the other half of `decode` |
| 10 | the four bytes of a zstd frame | a constant in `read.rs` | a literal in `check.rs` | `format::ZSTD` | a number of 3.1, once |
| 11 | the door to the module | `internals::pack` | `pub mod pack` | `internals::pack` | the engine's one door for what is not an API |
| 12 | unit tests of `format.rs` | 7 | 8 | 12: all of the reader, and the 5 of the writer that are not the same test | the writer's footer tests have a SKIP part and an empty part |

**Not a difference:** `MAX_SETS` (48 MiB) is in both. Section 3.10 does not have it: it is a number of the search (gate 6). It stays, with that note.

**Not moved:** the limits of one trace (5.1: 65,536 rows, 16 MiB, 1 GiB, a row of 4 MiB less 36 bytes) stay in `write.rs`. They are rules of the job, not of the file.

## Part 2: two readings of the design

Here the reader and the check did not say the same of one FILE. Each is a place where the design page allows two readings. That is a fault of the page. Each row has the proposed text.

| # | place | the file | the reader | the check | stands |
|---|---|---|---|---|---|
| A | 3.2 | a part that is not one packed block says plain bytes over 0 | refused | took it | refused |
| B | 3.4 | a frame whose latest time is before its earliest | refused | took it | refused |
| C | 3.6, 3.10 | 99 lists of a kind that the build does not read | left out | refused (over 15) | left out |
| D | 3.8 | a common key, ENDS 0, in a run where no row has both parts | gave no row | refused | refused |
| E | 3.7 | a key of list 3 or more whose two parts do not follow each other | did not look | refused | refused, by a read of the whole lists |

How each was found: A, B and C by the 174 made files of `pack_read.rs`, D and E by the 21 wrong writers of gate 2.

### A. Section 3.2, the footer: "plain bytes (0 = the part is not one packed block)"

The page does not say what a reader does with another number. And START with an empty start text is a packed block of 0 plain bytes (3.3), so 0 does not always mean "no block".

Proposed text, in place of the words in the table of the footer and as a line below it:

> `u64` plain bytes of the part when it is unpacked.
>
> - A part that is not one packed block (kinds 1, 5, 6, 8, 9) says 0. A reader refuses another number.
> - A part that is one packed block says its plain bytes. 0 is right for an empty start text.

### B. Section 3.4: "The sums of times wrap at 64 bits"

Two sums are in a frame: the earliest start from the frame before, and the latest from the earliest. The page lets both wrap. A wrapped second sum gives a frame that ends before it starts.

Proposed text, in place of that line:

> The sum of the earliest starts wraps at 64 bits. The latest start does not wrap: a frame whose latest start is before its earliest is refused. Times are ms since 1970, also negative.

A writer never makes such a frame: the difference of two times is under 2^64. The reader's builder asked for this line too (D-pack-9).

### C. Sections 3.6 and 3.10: the limit of 15 lists

3.10 says "lists of longer keys: 15". 3.6 says a reader leaves out a kind that it does not know. The number of lists stands BEFORE the kind in KEY_PAGES, so a reader can test it first.

Proposed text, a line in 3.6:

> Of a kind that it does not know, a reader tests nothing: also not the first number of KEY_PAGES. The limit of 15 lists (3.10) is of kind 1.

Why this way: a later kind may give the first number another meaning. Parts 7 to 9 have the SKIP flag for that.

### D. Section 3.8: "RUNS of a key names exactly the runs that have it"

For a common key (x, y), ENDS = 0 means "all n rows that can have it". When no row of the run has x and y, n is 0. The page does not say if that is a fault of form.

Proposed text, a line in 3.8:

> A run that RUNS names for a common key has a row that can have the key. ENDS = 0 with no such row is refused by a reader that has the rows of x and of y.

A reader with no sets cannot see it (`Walk::take(None, ..)`). A key that is not common has RUNS alone, and neither side tests it by form: the check finds it against the texts.

### E. Section 3.7: "x = the first n-1, y = the last n-1"

So for n of 3 or more the second part of x is the first part of y. The page does not say who finds a key that breaks this. A read of one page cannot: it has not the list before.

Proposed text, a row in the table of 3.11:

> | a key of list n ≥ 3 whose parts x and y do not share their n-2 words | when the whole lists are read (the check before a publish, `all_lists`). Never by a read of one page |

### F. Sections 3.11 and 5.3: form and fact in one file

Not a difference of the two readers, but found with them. `check` stops at the first fault. A file with a wrong list in run 0 and a fault of form in run 1 is called `Differs`. So `Differs` does not say "the form is right".

- New: `check::check_named(path, tmp, id, generation)` tests the form alone and passes over a fault of fact.
- It gives `Wrong` exactly for a file that the reader refuses. The tests of the join hold that.
- Proposed text for 5.3: "The check stops at the first fault of either kind. No publish follows any fault."

### G. Section 13, gates 1 and 2: the lists of `writer.py`

`writer.py` takes a word to be a run of ASCII letters and digits. The tokenizer of the store does not. So 10 of its 82 files are right in form and wrong in fact: the check with texts calls them `Differs`, and every reader takes them.

Proposed text, a line below the table of the gates:

> The files of `writer.py` are files for the FORM. Their lists are right only for ASCII text with no escape. A test of the check against them uses `check_named`.

The 10 files are named in `pack_read_write.rs` (`WRONG_IN_FACT`).

## Part 3: the tests of the join

All in `tests/pack_read_write.rs`, but (b) and one of (c), which need the tools of `pack_read.rs`.

| test | what it holds |
|---|---|
| `every_file_of_the_writer_is_read_by_the_reader` | (a) 160 made-up stores, a seed each: the writer makes, the check passes, the reader reads. Rows, times, masks, list 1, each longer list and the blocks against the source |
| `every_crafted_file_of_the_second_writer` (`pack_read.rs`) | (b) all 73 files of `writer.py cases`: opens, or is refused by the rule that the test names |
| `the_check_and_the_reader_agree_on_every_case_file` | (c) the 73 files and the 9 normal packs: both take the form or both refuse it |
| `the_check_and_the_reader_agree_on_every_made_file` (`pack_read.rs`) | (c) the 174 made files, one for each rule of section 3 |
| `the_check_and_the_reader_agree_on_changed_files_of_the_writer` | (c) 450 changed bits and cuts of files of the writer |
| `the_wrong_writers_of_gate_2_with_the_reader` | (c) 21 wrong writers, 60 packs each: the same verdict of form, and each is seen with no check |
| `the_check_and_the_reader_agree_on_changed_plain_bytes` (`pack_read.rs`) | (c) 3,000 good packs with one change inside a block, a page, a frame, the directory or the footer, with right checksums |

- **The lists are counted a third time.** Test (a) makes list 1 and each longer list from the words of `internals::analyzer()`, with no line of the writer or of the check.
- **Other seeds:** `PACK_JOIN_SEEDS=160..3000`. One run of 2,840 more seeds passed (397,875 rows, 1,700,037 longer keys). It took 71 s on a cloud machine that was not quiet: not a result.
- **More changes:** `PACK_READ_CHANGES=25000` made 50,000 changed files in one run (226 s). Both took 10,582 and both refused 39,418. None differed.
- **The 73 files:** gate 1 had 46. `make.py` with the `writer.py` of the base made 73. The 45 old files kept their bytes; 28 are new. The reader needed no change for them.

## Part 4: the planted bugs of the join

`python3 results/pack-join/plant.py` plants one bug at a time and runs `pack_read_write`, `pack_read` and `pack_write`, every test to its end. The result of the last run is `results/pack-join/planted.json`.

| # | the bug | in | tests that fail | of them, tests of the join |
|---|---|---|---|---|
| 1 | the limit of a word is 1,024 bytes | `format.rs` | 4 | case files, made files |
| 2 | a frame may have 4,097 runs | `format.rs` | 3 | case files |
| 3 | the kind of the longer lists is 2 | `format.rs` | 7 | case files, made files |
| 4 | the footer has the runs before the rows | `format.rs` | 14 | writer -> reader, changed plain bytes, made files |
| 5 | ENDS is written one row late | `format.rs` | 9 | writer -> reader |
| 6 | ENDS is read one row late | `format.rs` | 21 | writer -> reader, changed plain bytes, case files, made files |
| 7 | a time is read with the wrong sign | `util.rs` | 6 | writer -> reader |
| 8 | the reader gives an output one byte short | `read.rs` | 4 | writer -> reader |
| 9 | the reader takes a common key in a run where no row can have it | `read.rs` | 2 | changed plain bytes, wrong writers |
| 10 | the reader takes a key whose two parts do not follow each other | `read.rs` | 2 | changed plain bytes, wrong writers |
| 11 | the reader takes another pack id or generation | `read.rs` | 4 | writer -> reader, case files |
| 12 | the check takes plain bytes of a part that is no block | `check.rs` | 2 | changed plain bytes, made files |
| 13 | the check takes a frame that ends before it starts | `check.rs` | 1 | made files |
| 14 | the check tests the limit of the lists for an unknown kind | `check.rs` | 1 | made files |
| 15 | the check takes another pack id or generation | `check.rs` | 4 | writer -> reader, case files, made files |
| 16 | the writer says kind 0 for its longer lists | `write.rs` | 6 | writer -> reader |
| 17 | the writer gives the latest time of a frame a ms too early | `write.rs` | 9 | writer -> reader |

- **17 of 17 caught**, each by a test that this join added.
- Bugs 1 to 7 are in the shared code: both sides are wrong together. The files of the second writer, the source rows or the third count of the lists show them.
- Bugs 13 and 14 fail one test only: the made file of that rule.

The lists of each side alone still stand: `results/pack-gate1/plant.py` (63 bugs of the reader) and `write::testing::plant` (21 wrong writers).

## Part 5: what is open

| open | who |
|---|---|
| The seven proposed texts of part 2 are not in `pack-design.md`. The code follows them already | the owner of the design |
| `TOKENIZER` is a constant of `format.rs`. 3.12 puts it in `tokenizer.rs`, with a hash of the toolchain's tables. Both builders left it | gate 8 |
| The first schema with packs: `SCHEMAS` was `[14]` (D-pack-5). Done at gate 10: `[15]` (D-pack-fs-6) | gate 10 |
| A key that is not common, named in a run where no row has both parts: by fact only (part 2, D) | the design |
| `results/pack-gate1/plant.py` was not run again on the joined code | the next builder |
| No time is measured here. No real data set was read | gates 0, 2, 3 |
| `pack-trial/` was on this branch. It left at the format step: `writer.py`, `spec.py` and `review3_writer.py` are in `testdata/packs/` now | the merge |
