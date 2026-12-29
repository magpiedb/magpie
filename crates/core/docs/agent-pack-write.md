# The writer of a pack file and its check (ANU-157, gate 2)

Read `pack-design.md` first: section 3 is the format, 5.2 the job, 5.3 the check. This page has the facts of the code.
At gate 2 no store used the module. Since gate 5 the pack job of a store writes and checks with it, in every build
since the format step (gate 10).

## Files

| file | what |
|---|---|
| `src/pack/format.rs` | the numbers, limits, footer, the code of the rows of a key (3.8). Shared with the reader |
| `src/pack/util.rs` | varints, `Fault`. Shared with the reader (since the join: `pack-join.md`) |
| `src/pack/write.rs` | `Writer`: texts in, one pack file out |
| `src/pack/check.rs` | `check`, `check_alone`: section 5.3, steps 1 to 5 |
| `tests/pack_write.rs` | every test of this page |
| `examples/pack-check.rs` | the tool: the check for one file. Not in the package |

## The writer

- `Writer::new(tmp, shape)` makes a folder of its own below `tmp` and removes it when it is dropped.
- `row(input, output, started_at)` takes the rows of one trace in the order of their start. `end_trace()` gives the row
  in the pack of each row, in the order given.
- `row` gives `Some(Over)` when the trace is over a limit. The writer has then dropped every row of that trace. Go on
  with the next trace.
- `Over::Pack` means the pack has no room for the rows (524,288): close the pack.
- `new_text()` is what a job closes a pack by (5.1: 64 MiB).
- `finish(path, id, generation)` writes the file and flushes it. On an error no file is left.
- The caller flushes the folder `packs/` (5.2). The writer does not.

## What it holds in memory

- While rows come: the last 8 inputs, and the rests and outputs of the open run. A run is under 4 MiB.
- Each finished run goes to the temporary file `runs`. A run in memory is about 80 bytes (`Run`).
- `finish` makes passes over that file. A pass holds one run, one page, and `Shape::chunk` bytes (32 MiB) of entries.
- It also holds the common keys and the different keys of one run. Both have a bound: `Shape::room` (`pack-join-fixes.md`).
- `finish` refuses a path that has a file (`Fault::Io`, `AlreadyExists`). Make a new random name for each try.
- A list is made from sorted files (`Sorter`): entries by key and run, merged with a heap.
- One pass for each list: list 8 means 8 passes that read the words of all new text.

## The choices

What the format leaves free is chosen as the trial chose it. The size numbers of the design stand on these choices.

| choice | value | where |
|---|---|---|
| a row shares with one of the 8 rows before it, 32 bytes or nothing | `BACK`, `LEAST` | `row` |
| a run is cut at 1 MiB, or at 4 times a large row | `Shape::cut` | `row` |
| order of the rows of a run: trees from the root down, the largest last | | `tree_order` |
| a frame takes runs until it has 64 KiB of new text | `Shape::frame` | `write` |
| start text: pieces of 32 KiB of frames spread over the pack, at most 1/16 of the new text | `Shape::start_text` | `write` |
| a key in 1 of 5 frames is common | `Shape::every` | `list` |
| a list with more keys than list 2 is left out, with all later ones | | `write` |
| popular blocks: lines that 1 of 20 runs has at the start of its first input | | `popular` |

**Three differences from the trial**, each only where the trial fails or holds no bound:

- A start text that begins with `37 A4 30 EC` loses its first bytes. The trial fails the pack.
- The sets of rows of the blocks that are tried hold at most 32 MiB (`BLOCK_SETS`). Later blocks are left out.
- Only layout C is written. The trial's layout A (no rows of common keys) is gone.

## The check

- `check(path, tmp, id, generation, rows, source)`: `source.row(n)` is asked once for each row, in order. `None` = no
  document names the row; it must be empty.
- `rows` is the number of rows of the source. A pack with another number of rows is `Differs` (`pack-join-fixes.md`).
- The check can say `Fault::Limit`: the pack is over the room of the check (`ROOM`). Treat it as any fault of the check.
- `check_alone(path, tmp)`: no source. It tests the form, and lists, blocks and masks against the file's own texts.
- `check_named(path, tmp, id, generation)`: the form alone. `Wrong` exactly when a reader refuses the file. Not for a publish.
- `check` and `check_alone` stop at the first fault. So `Differs` does not say that the form is right (`pack-join.md`, F).
- The check uses `format.rs`, `util.rs` and no line of `write.rs` or `read.rs`. Every rule of form is one function
  of `format.rs`, and the reader calls the same function (`pack-join-fixes.md`, "One reading for both").
- It tests every rule of form of section 3. A file that passes is one that no reader refuses.
- A fault of form is `Fault::Wrong`. A file that is right in form and wrong in fact is `Fault::Differs`.

**Step 3 in little memory.** For each run two sums of 128-bit hashes must be equal: one from the lists, one from the
words of the whole text of each row (`tokenizer::analyzer()`).

- List 1: a hash of (word, row).
- A common key of list n: a hash of (list, its number, row).
- Every other key: a hash of (list, its two parts), once for each run.

**Why files on the disk.** The rows of a key of list n are told from the rows of its two parts (3.8), and the lists
are in the order of the keys. So the entries of the common keys go to files by run (`Buckets`, about 4 MiB each)
and are read again run by run.

**Not in the check:** step 6 of 5.3 (the documents of the new segment). It needs a store: gate 5.

## The limits and their tests

| limit (3.10, 5.1) | what the writer does | test |
|---|---|---|
| row of 4 MiB less 36 bytes | `Over::Row`, the trace stays out | `the_largest_row_fits_and_one_byte_more_keeps_its_trace_out` |
| plain bytes of a frame, 4 MiB | a run is cut; the largest frame is under it | the same |
| 65,536 rows, 16 MiB new, 1 GiB whole text of a trace | `Over::Rows`, `NewText`, `WholeText` | `a_trace_over_a_limit_stays_out` |
| 524,288 rows of a pack | `Over::Pack` | `a_full_pack_and_the_limits_of_runs_and_frames` |
| 8,192 rows of a run | the run is cut | the same |
| 4,096 runs of a frame | the frame is closed | the same |
| directory, 8 MiB | the pack fails, no file is left | `a_directory_over_its_limit_fails_the_pack_and_leaves_no_file` |
| a part of tables, 8 MiB | the pack fails | `a_table_of_pages_over_its_limit_fails_the_pack` |
| 15 lists of longer keys | `Writer::new` refuses | `choices_over_a_limit_are_refused` |
| 256 popular blocks, 8 MiB | a block with no room is left out | `popular_blocks_over_their_limits_are_left_out` |
| start text, 4 MiB | cut to it | `the_memory_of_a_full_pack_is_under_512_mib` |
| footer, 4 KiB | at most 10 parts: 364 bytes | `format.rs`: `a_wrong_footer_is_refused` |

**Guarded in the code, with no input that reaches it:** a page over `MAX_PAGE`, a word over 1,023 bytes, a packed
block over the bound of zstd. The pack fails there (`within`).

## The planted bugs

`write::testing::plant(n)` makes the writers of the thread wrong. It exists only with the test feature
`test-pieces-by-hand`. The test: `the_check_finds_every_planted_bug`. It prints the reason of each refusal.

| n | the wrong writer | the check says |
|---|---|---|
| 1 | no words of some outputs in list 1 | list 1 is not what the texts give |
| 2 | words of a shared piece for one row only | the same |
| 3 | rows of list 1 told with the main tree at row 0 | names rows that its run does not have |
| 4 | a key over a cut is not found | a key that is not common too few |
| 5 | a key goes over a word too long to index | list 2: a common key with a row too many |
| 6 | a key of three words whose parts are of two texts | two parts that do not follow each other |
| 7 | rows of a longer key told from all rows | names rows that its run does not have |
| 8 | a key that is not common is left out | a key that is not common too few |
| 9 | two common words change their numbers | list 1 has not both of its parts in that run |
| 10 | a run of a key that is not common is left out | a key that is not common too few |
| 11 | the mask from the inputs only | the mask is 1, and its texts need 3 |
| 12 | times of a frame from its first run | its start is not between the two times |
| 13 | an output loses a space | its output is not the one of its source |
| 14 | of two words at one position only the first | list 1 is not what the texts give |
| 15 | a block names a row without its text | is a row of the popular block and has not its text |
| 16 | a wrong checksum of a part | its checksum is another |
| 17 | another main tree in the directory | names rows that its run does not have |
| 18 | words of an output for the next row | list 1 is not what the texts give |
| 19 | a wrong count of common keys in a table | another number of common words before it |
| 20 | a common longer key has every row that can have it | a common key with a row too many |
| 21 | some words have every row of their run | list 1 is not what the texts give |

Bugs 3, 6, 7, 9, 16, 17 and 19 are found by form, the others by the comparison with the texts.

## Memory, counted

One run on one cloud machine (4 CPUs, Linux), made-up text (`agent_trace`: a shared prompt, chats that grow, tool
output with ids). The command:

```sh
cargo test --release -p magpiedb --test pack_write -- --ignored --nocapture --test-threads=1 the_memory_of_a_full_pack
```

| | bytes |
|---|---|
| new text of the pack | 67,232,378 (16,191 rows, 714 runs, 532 frames) |
| the file | 36,369,690 |
| whole text that the check reads | 787,447,975 |
| most bytes of Rust, writer thread | 81,908,403 |
| most bytes of Rust, check thread | 57,793,562 |
| most resident memory of the process (`VmHWM`) | 188,145,664 |

- The allocator counts the thread only, and not what zstd holds in C. `VmHWM` has both.
- The stop rule is 512 MiB. All three numbers are under it.
- **Not measured:** a real data set, a quiet machine, a pack whose FILE has 64 MiB.
- The writer took 50 s and 72 s in two runs, the check 17 s. The machine was not quiet: these are not results.

## The bytes of the trial

`the_bytes_of_the_trial` holds the SHA-256 of the files that the trial's writer made of three made-up stores
(`CORPORA`). This writer makes the same bytes, but the schema number of the footer: the trial wrote 14, this build
writes 15 (D-pack-fs-6). The test puts 14 back and compares every byte. How the numbers were made, when the trial
was in the repo:

```sh
PACK_TRIAL_DIR=/tmp/t cargo test --release -p magpiedb --test pack_write -- --ignored sources
gate0 prep /tmp/t/lines/spans.ndjson /tmp/t/lines/trial 0     # the trial, built in a copy (below)
gate0 packs /tmp/t/lines/trial /tmp/t/lines/trial/c           # a harness line added to the copy
sha256sum /tmp/t/lines/trial/c/0.pack
```

- **The trial is not in the repo any more** (its Rust sources left with `pack-trial/`). It did not build in the
  repo: `main.rs` named `../crates/core/src/contains.rs` from `src/`. A copy with a link to `crates` and absolute
  paths in its `Cargo.toml` did.
- `packs` was not in the trial. It called `build::plan(&runs, 0, 0)` and then `write::write` with `SHAPE` for each pack.
- **Where the page fixes the bytes:** the plain bytes of every block, once the choices above are made.
- **Where it does not:** the packed bytes. They are those of zstd 1.6.0 at level 19 (`zstd-sys` 2.2.0).

## The second reader and the second writer

Both need Python 3.14 (`compression.zstd`). With 3.13: `pip install backports.zstd`, and a module `compression/zstd.py`
with `from backports.zstd import *`.

- `spec.py <folder> c` read the three files of `CORPORA` with no error. Its counts are in `THE_TRIAL`, and the check
  must count the same.
- `writer.py example`: the file of section 3.15 (539 bytes) passes `pack-check`.
- `writer.py cases <script that runs pack-check>`: every file that must be refused is refused.
- Eight "wrong" lines of that run are right: the reviewer's files have a list 1 that is not the list of their texts,
  one file has schema 15, and one has another generation, which the tool does not know.

## Not built here

- A pack that is made again with empty rows (3.14, gate 8). The reader is `agent-pack.md`.
- Step 6 of the check. The job, its thread and the flush of the folder (gate 5).
- The test of the tokenizer number: a hash of `is_alphanumeric` and `to_lowercase` for every `char` (3.12).
