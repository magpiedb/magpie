# The tight pack (ANU-157): facts for the next builder

Read the root `AGENTS.md` and `crates/core/AGENTS.md` first. The design: `pack-design.md` in this folder. Section 3 is the file format, section 13 the gates. Decisions: `docs/PLAN.md`, `D-pack-1` and on. Its section "The tight pack: the format step, and where each decision is" says where the rows of each id are.

## The pages of the tight pack

Read `pack-design.md` first, then the page of your part.

| part | page |
|---|---|
| one pack file: the reader (gate 1) | this page |
| the writer and the check (gate 2) | `agent-pack-write.md` |
| the join of reader and writer, and what its review changed | `pack-join.md`, `pack-join-fixes.md` |
| packs in a store: `src/packs.rs` (gate 3) | `agent-pack-docs.md` |
| the frames that a reader keeps (gate 4) | `agent-pack-pages.md` |
| the job and the publish: `src/store/pack_job.rs`, `src/store/publish.rs` (gate 5) | `agent-pack-job.md` |
| the search inside packs: `src/pack/search.rs` (gate 6a) | `agent-pack-search.md` |
| a filter with a text in a store with packs: `src/packs/ask.rs` (gate 6b) | `agent-pack-store-search.md` |
| lists that stop early, the work limit, the memory account: `src/packs/account.rs` (gate 7) | `agent-pack-lists.md` |
| packs made again, the purge, a drop of whole packs, an older tokenizer: `src/store/pack_again.rs` (gate 8) | `agent-pack-purge.md` |
| the copies of a store: the files of a commit, the backup, `disk_bytes`, the upgrade in place (gate 9a) | `agent-pack-copies.md` |
| a store with packs in a bucket: `crates/s3/src/packs.rs` (gate 9b) | `crates/s3/docs/agent-pack-bucket.md` |

## Status

- Gates 1 to 10 are built. The feature is off by default: `Options::pack_after` is None.
- Gate 1: the reader of ONE pack file. At that gate no store used it, and no byte of a store changed.
- Gate 2 (the writer and its check), joined with the reader: `agent-pack-write.md`. What the two had in two ways: `pack-join.md`.
- Gate 3 (reading documents of a store with packs): `agent-pack-docs.md`. It was built in the test format.
- Gates 4 to 9 were built in the test format only: the table above.
- Gate 10 (the format step) is built: the normal build is format 15 and has the packs (`docs/PLAN.md`, D-pack-fs-1 to D-pack-fs-11; F231).
- The test feature `test-next-format` is format 16 now. It gates no pack code: the pack tests run in every build.

## Files

| file | what |
|---|---|
| `src/pack/format.rs` | the numbers, the hard limits, the footer, `code` and `decode` (the rows of one run of a key), `plain`. Shared with the writer |
| `src/pack/util.rs` | `Fault` (the one error type), `vget`, `upto`, `cut`, `Bits` (a set of rows). Shared with the writer |
| `src/pack/read.rs` | `Source`, `Pack`, `Unpacked`, `Walk` |
| `tests/pack_read.rs` | the tests of the gate, with an allocator that counts |
| `testdata/packs/` | the files, and `make.py`, the command that makes them |
| `results/pack-gate1/` | the planted bugs and their runner |

Tests reach the module as `magpiedb::internals::pack`. It is not an API.

## How to read a pack

- `Pack::open(source, id, generation)` reads the end of the file once, then the start text, the directory, the tables and the popular blocks. It reads no frame and no page.
- `Pack::frame(i)` gives an `Unpacked`: `input(row, &mut Vec)`, `output(row)`, `mask()`. Rows have their numbers of the pack.
- `Pack::page(list, page, want, f)` walks the keys of one page. `want` looks at each key, `f` gets a wanted key and can `take` its rows.
- `Pack::word(word, &mut Bits)` is one word. `Pack::all_lists` is every list, for a check and for tests only.
- `Pack::block_text(i)` and `Pack::block_rows(i, &mut Bits)` are a popular block.
- Lists of longer keys of an unknown kind are left out whole (`lists_left_out`). Nothing else of them is tested, also not how many they are.

## The rows of a longer key

- A longer key is (x, y). `Walk::take` needs the rows of x and the rows of y, as the list before gave them.
- A common key gives its exact rows. Another key gives the rows of its runs that have x and y: each MAY have the key.
- With no sets (`take(None, ..)`) a longer key gives every row of its runs. That is also a MAY.

- A common key in a run where no row has x and y is refused, when `take` has the two sets (`pack-join.md`, D).
- `all_lists` also refuses a key of list 3 or more whose parts do not follow each other. A read of one page cannot see it.

## Errors

- `Fault::Wrong` is a file against the format page. `Fault::Io` is the folder that could not give bytes. Never turn the second into the first.
- The reader never gives `Fault::Differs` or `Fault::Limit`: they are of the check and of the writer.
- A wrong file is never a panic. Run the tests in a debug build too: a sum over 64 bits stops only there (`decode` had one).
- Each refusal has words of its own. The tests name them (`WHY`, `made_files`), so a file refused by another rule fails.

## Memory

- A number is tested against its limit before memory is reserved for it. A list read from a part is reserved for no more entries than the bytes of the part can hold.
- `Pack::memory()` is what an open pack holds. `frame_memory(i)` and `page_memory(list, page)` say the most of a read before it starts.
- A zstd frame that says another content size is refused before the reserve. With no content size in its header, the plain bytes of the directory are reserved, and they are inside the limit.
- zstd's own context is in the C heap and not counted: 96,000 bytes (printed by `an_open_pack_holds_what_it_says`).
- The allocator of the test counts the reading thread only (lessons.md). A read that fails also holds the text of its error: `ERROR_TEXT`.

## zstd

- A frame is unpacked with the start text as a PREFIX (`DCtx::ref_prefix`): always raw content, and no copy of the start text.
- The reader still refuses a start text that begins with `37 A4 30 EC` (3.3). A writer with a dictionary object would read it as a dictionary of zstd.
- Python's `ZstdDict` refuses a raw start text under 8 bytes. zstd itself takes it. `writer.py` cannot make such a file.
- `find_frame_compressed_size` also takes a skippable frame. So the reader tests the four magic bytes of a zstd frame itself.

## The test files

- Make them again: `python3.14 testdata/packs/make.py` from the repo root. Python 3.14 has `compression.zstd`; here it came with `uv python install 3.14`.
- The packed bytes depend on the version of zstd. A new run can change every file, so commit the files of one run together.
- 73 crafted files since the join (gate 1 had 46). The words of the rule that refuses each: `WHY` in `pack_read.rs`.
- `cases.json` comes from the lines that `writer.py cases` prints. `make.py` gives it a program that always says yes.
- `normal/*.json` is what `read` of `make.py` reads: the reading code of `spec.py`, with a result. The unchanged `spec.py` runs too, and its sums must agree.
- `writer.py` writes the mask 0. So no test text has ß, ẞ, İ or the Kelvin sign: `spec.py` would refuse it.

## When a rule of the format changes

- Change the page (`pack-design.md`, section 3) first. It is the one copy.
- Then `format.rs` and `read.rs`, `testdata/packs/spec.py` and `writer.py`, the files (`make.py`), and the test that names the rule.
- Plant the bug: `python3 results/pack-gate1/plant.py` plants each bug of its list and says which tests fail.

## Names that are not the names of the trial

| trial | here | why |
|---|---|---|
| `util::Res` = a boxed error | `util::Res` with `util::Fault` (`Io`, `Wrong`, and two cases of the writer) | a caller must tell a folder error from a wrong file |
| `rules::plain` | `format::plain` | the rule of 3.5 belongs to the format |
| `MAX_FOOTER`, `HEAD`, `PIECE` private | `pub` | the tests cut files at these places |
| `packed_bound` calls zstd | a `const fn` with the formula of 3.10 | a test compares it with zstd |
| `format::longest_word`, `schemas`, `rows_of_a_run` | unit tests | `format::code` is there since the join |
| `SCHEMAS` = `[14, 15]` | `[15]`, and `[15, 16]` with `test-next-format` | 3.12: a number after the build's schema is refused |
| `read::Pack::open(path, ..)` | `open(Box<dyn Source>, ..)` | 7.1: a map, a bucket, a test folder |
| `scan::Parsed`, `Layout` | `read::Unpacked`, `Row` | no tree of nodes: that is the search (gate 6) |
| `Pack::walk`, `take`, `Walk.key` | `Pack::page`, `Walk::take`, `Walk::pair()` | public, with the checks of a caller's sets |
| `Like`, `Known`, `Runs`, `words_like`, `keys_with_rows`, `keys_with_runs`, `Counts`, `sets` | not here | they are the search (gates 6 and 7) |
| `Pack.popular` with a set of rows each | `block_text`, `block_rows` | an open pack holds the streams, not 256 sets |
| `KEY_PAGES` kind 0 is read (layout A) | every kind but 1 is left out | 3.6: product code never reads kind 0 |

New names: `format::KEY_KIND`, `util::get64`, `read::NONE`, `Pack::lists_left_out`, `Pack::frame_memory`, `Pack::page_memory`, `Pack::whole` (kept from the trial).

## Limits of gate 1

- The work of ONE crafted frame is rows times the depth of a chain of shared parts: the walk to the row that owns a byte. A real frame has short chains. Not measured.
- The limits of 3.10 allow an open pack to hold far more than the 4 MB of 8.6: 524,288 frames of one row, or a table of 8 MiB of pages. `Pack::memory()` says the true number.
- `all_lists` holds one set of rows for each common key of a list. It has no bound but the size of the lists.
- No read is timed. No file larger than 67 KB is in the tests.
- The tokenizer number is a constant of `format.rs`. The design puts it in `tokenizer.rs`, with a hash of the toolchain's tables: not built.
