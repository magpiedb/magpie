# The tight pack: the fixes after the review of the join (ANU-157)

Branch `claude/pack-join-fixes`, from `claude/pack-join` (`b269798`). The review: `review/pack-join.md` on the branch `claude/review-pack-join`. Read `pack-join.md` first.

- All five "must fix now" findings were seen to fail, then fixed. None was wrong.
- The most memory on ten worst cases: 197 MiB of Rust in the check, 264 MiB resident for the process. The stop rule is 512 MiB.
- The reader and the check say the same of 100,000 changed files. 26 planted bugs are caught.
- No store used the module then. No byte of the format changed: `the_bytes_of_the_trial` still passes.
- `pack-design.md` is not changed here. What is unclear in it: the section near the end.

## In short, for the builders of the store part

| what changed | what you must do |
|---|---|
| `check::check` takes the number of rows of the source | give it the rows that the job packed. A source with a row that the pack has not is `Differs` |
| the check can say `Fault::Limit` | treat it as any fault of the check: no publish, the traces stay live, the status shows the text |
| `Writer::finish` refuses a path that has a file (`Fault::Io`, `AlreadyExists`) | make a new random name for each try (design 4). The file that was there is not touched |
| `Made::lists_over_room`, `Made::common_left_out` | show them in the status: they say that a pack has fewer lists or fewer common keys than the rule gives |
| `Shape::room` | leave it at `ROOM`. A pack made with more room is refused by the check |
| a pack can have no longer lists, or few common keys | the search must stay right with them. It costs time only (3.7) |
| a rule of FORM | add it to `format.rs`, once. Never to the reader or the check alone |

## The five findings

Each was seen to fail first, on the code of `b269798`, with the reviewer's test moved into `tests/pack_file_findings.rs`.

```sh
cargo test --release -p magpiedb --test pack_file_findings -- --nocapture --test-threads=1 <name>
```

| # | finding | reproduced by | fixed in | proved by |
|---|---|---|---|---|
| 1 | the check passes runs in the wrong order | `c1_runs_that_go_back_by_a_step_near_2_64`, `d_changed_files` | `1d187eb` | the same two tests pass, in a release and in a debug build |
| 2 | the check passes a zstd header with a dictionary id field that says 0 | `c2_a_dictionary_id_field_that_says_0`, `f_zstd_headers` | `ec17a95` | the same two tests pass |
| 3 | the reader opens a file with a key that is in no run | `c3_a_key_that_is_in_no_run` | `6017354` | the same test passes; two made files in `pack_read.rs` |
| 4 | memory: one row of short escaped lines | `e_memory_of_escaped_lines` (ignored: slow), `e4_escaped_lines_do_not_take_memory_by_their_length` | `7695089` | the allocator: 7 MiB and 1 MiB where 1,031 and 1,285 were |
| 5 | memory: a few large outputs of ids | `e_memory_of_large_outputs` (ignored: slow), `e5_the_writer_marks_no_more_common_keys_than_its_room` | `e11d7b8` | the allocator: 90 MiB and 65 MiB where 751 and 1,655 were |

The reviewer's `c_files_by_hand` is one test for each finding here (`c1_` to `c4_`), with more files.

### 1. Runs in the wrong order

- **Seen to fail.** Four made files (a word, a common key, a key that is not common, a popular block): the reader refused, `check_named` and `check` with the right source said yes.
- **In a debug build** the unfixed check stopped: `check.rs:575: attempt to add with overflow`.
- **The root.** The reader and the check each added the steps of RUNS by themselves. The check's sum wrapped at 64 bits.
- **The fix.** `format::next_run` is the one place that reads a step of RUNS. The reader (`read::list`) and the check (`list_1`, `list_n`, `blocks`) call it. Neither side adds a run number itself.
- **The same for the two numbers of a longer key.** `format::next_pair` reads x and y for both sides. Two made files: a step of 2^64 - 1 for x, and for y.
- **Proved.** `c1_` passes in both builds. `d_changed_files` on 60,000 files of the unfixed code: it fails. On the fixed code: no file differs.

### 2. A dictionary id field that says 0

- **Seen to fail.** 9 made files (a frame, a page of names, a page of rows; a field of 1, 2 and 4 bytes): the reader refused, the check with the right source said yes. `f_zstd_headers`: 56 of 10,256 headers differed.
- **The root.** Two functions unpacked a packed block. The check asked zstd "which dictionary", and zstd answers "none" for a field that holds 0. The reader looked at the two bits of the header.
- **The fix.** `format::unpack` is the one function for a packed block: checksum, one zstd frame, no dictionary id field, the content size, the plain bytes. The check's own `unpack` is gone.
- **Proved.** The 9 files are refused by both. All 10,256 headers: both sides say the same.
- The check now unpacks a frame with the start text as a prefix, as the reader does. Before, it made a dictionary object of it.

### 3. A key in no run

- **Seen to fail.** 4 made files (a word, a common word, a longer key, a common longer key, each in 0 runs): the check refused, the reader opened the file and gave the key with no row.
- **The root.** Each side read the number "runs * 2 + common" by itself. The reader tested it against too many runs only.
- **The fix.** `format::key_runs` reads that number for both sides. It refuses 0 runs and more runs than the pack has.
- **Proved.** The 4 files are refused by both. `pack_read.rs` has two new made files: "3.7 a word that is in no run", "3.7 a longer key that is in no run".
- **One old made file changed.** "3.7 a longer key whose part is no common key" had its key in 0 runs, so the new rule refused it first. Its key is now in one run.
- **A popular block in 0 runs** is taken by both sides, as before (`c4_`). 3.9 does not say.

### 4. Memory: one row of short escaped lines

**Seen to fail** on `b269798`, the reviewer's input (1 MiB of `\nsrc` in one output, 600 outputs of two words): writer 1,031 MiB, check 1,285 MiB. The same numbers as in the review.

**The root.** A key stood in a list once for each POSITION that has it. The repeats went out at the end of a run (writer) or of a row (check). After the letters `\n` two words stand at one position, so list 8 has 256 keys at each position.

**The fix.**

- `util::Once`: a list that takes its repeats out each time it is full. It holds at most twice its different things.
- The writer: `keys` and `below` of a run are such lists.
- The check goes position by position and holds the keys of two positions. Before, it held one entry for each position of a text, for each list.
- The check's words and common keys of a row are such lists too.

**A real bound.** One run may have at most 2,097,152 different entries in a longer list (`RUN_ENTRIES` / 2). A run with more ends the lists: this list and all later ones are left out (3.7: the number of lists is free). `Made::lists_over_room` says so.

### 5. Memory: a few large outputs of ids

**Seen to fail** on `b269798`, the reviewer's input (5 outputs of 4 MiB of hex ids): writer 751 MiB, check 1,655 MiB, a file of 101,607,135 bytes. The same numbers as in the review.

**The root.** Three things had no bound:

- The common keys. With 5 frames a word in 1 frame is common, so all 2.8 million words were, and 3 million keys in each of the lists 2 to 8. The writer and the check hold every common key in a map.
- The entries that the check reads at once. A file of entries had the runs of whole frames. With 5 frames that was all of them.
- The part of the sorter in memory. It went to its file between two runs only.

**The fix: a room, in `format.rs`.** These are numbers of this writer and of this check. They are NOT limits of the format: a reader tests none.

| number | value | what the writer does over it |
|---|---|---|
| `COMMON_WORDS` | 32 MiB; a word counts its bytes and 64 | from the first word in the order of the list that has no room, no word is common |
| `COMMON_KEYS` | 524,288 for all longer lists together | the same, for keys |
| `RUN_ENTRIES` | 4,194,304 entries of one list in one run | the lists end: this list and all later ones are left out |
| `RUN_KEYS` | 2,097,152 keys of all longer lists in one run | the same |

- **The check has the same room.** A file over it is refused with `Fault::Limit`. So the check's memory has a bound for any file, and every file of this writer passes.
- **The check splits its files of entries by run** when one has over 4 MiB and more than one run. So it reads 4 MiB of entries, or those of one run.
- **The sorter** puts a full part to its file also in the middle of a run of a longer list, from a megabyte on.
- **The reviewer's file** has 15,191,636 bytes now: 479,804 of its 2,767,443 words are common.

## Memory, counted

The stop rule of gate 2 is 512 MiB. Every number is the most bytes of Rust that the thread held (an allocator that counts the thread). `VmHWM` is the most resident memory of the test process: it has zstd's own memory too.

| input | writer | check | `VmHWM` | test (`e_memory_of_..`, ignored) |
|---|---|---|---|---|
| 5 outputs of 4 MiB of ids (finding 5) | 90 MiB | 65 MiB | 156 MiB | `large_outputs` |
| 5 EQUAL outputs of 4 MiB of ids | 102 MiB | 197 MiB | 252 MiB | `five_equal_outputs_of_ids` |
| 17 outputs of 4 MiB of ids, 71 MiB of new text | 99 MiB | 24 MiB | 263 MiB | `a_full_pack_of_ids` |
| 6 outputs of 4 MiB of words of two letters | 85 MiB | 68 MiB | 124 MiB | `outputs_of_words_of_two_letters` |
| 5 outputs of 4 MiB of words of four letters | 73 MiB | 117 MiB | 186 MiB | `outputs_of_words_of_four_letters` |
| 524,288 traces of one row | 56 MiB | 54 MiB | 241 MiB | `a_pack_of_the_most_rows` |
| 1 MiB of escaped lines (finding 4) | 7 MiB | 1 MiB | 42 MiB | `escaped_lines` |
| one row of 4 MiB less 36 bytes of escaped lines | 22 MiB | 4 MiB | 109 MiB | `the_longest_row_of_escaped_lines` |
| 5 outputs of 4 MiB of escaped lines that all differ | 74 MiB | 16 MiB | 115 MiB | `escaped_lines_that_all_differ` |
| the builders' full pack, 67 MiB of new text | 78 MiB | 31 MiB | 180 MiB | `the_memory_of_a_full_pack_is_under_512_mib` (`pack_write.rs`) |

- **The most is 197 MiB**, in the check: every run has every common key of the pack, about a million. That is the worst case of one run, and it is what the room allows.
- **Why these inputs.** Each makes one thing as large as it can be: the common keys (equal outputs), the different words of a run (four letters), the keys of a run that are not common (two letters), the positions with two words (escaped lines), the runs (one row each), the new text (17 outputs).
- **The builders' pack has the same bytes as before** (36,369,690). Its check went from 55 MiB to 31 MiB.
- **In every test run**, with a small room or a small input: the tests `e4_` and `e5_` of `pack_file_findings.rs`. They need no 4 MiB of text, so they are fast.
- **`VmHWM` is one run each.** A second run of the first two rows gave 147 and 264 MiB with the same bytes of Rust.
- **Limits.** One cloud machine (4 CPUs, Linux), made-up text. No real data set. zstd level 19. The times are not results.

### What has no proof

- **`Shape::depth` over 8.** The writer keeps, for each piece of a run, the keys that end at its last position. With two words at each position that is 2^depth numbers a piece. The product has depth 8: 22 MiB for the longest row. Depth 16 is not measured.
- **The popular blocks.** The writer keeps the text of each block that it tries. My estimate from the code, not measured: about 130 MiB for a pack of 64 MiB whose prompts are made for it. I made no input that goes over 512 MiB, so there is no bound and no test.
- **The check of a file of another writer** can hold 42 MiB for each of the two parts of tables (`g_an_open_with_large_numbers`: 8 MiB of table, 17 bytes a page). This writer makes a page of 32 KiB.

## Sisters: the same fault in other places

### One reading for both (`51fe3b1`)

Findings 1 to 3 had one root: two readings of the same bytes. So every rule of form is now one function of `format.rs`, and the reader and the check both call it.

| bytes | the one function | before |
|---|---|---|
| the parts of the footer, the start text, which parts must be there | `opened`, `block_part` | `Pack::open` and `Check::open`, `Check::all` |
| a packed block | `unpack` | two functions (finding 2) |
| every byte against the checksum of its part | `whole` | two loops |
| the directory | `directory` | two functions |
| a table of pages | `table` | two functions |
| the keys of a page of names: first key, order, end of the page, common keys | `Names`, `next_word`, `next_pair`, `key_runs` | `Pack::next` and two loops of the check (findings 1 and 3) |
| the two parts of a longer key | `key_parts` | `all_lists` and `list_n` |
| a step of RUNS; ENDS and OTHERS | `next_run`; `decode` | three sums (finding 1); `decode` was shared |
| the popular blocks | `popular` | two loops |
| the rows of a frame: mask, heads, cuts, UTF-8, main tree | `parse` | `read::parse` and 50 lines of the check |

- `check.rs` lost 301 lines (997 to 696). It keeps what only it does: the sums of hashes, the entries by run, the comparison with the texts.
- **One place is still read in two ways, on purpose:** the rows of a common longer key. The reader has bit sets of the whole pack (`read::list`), the check has intervals of one run (`common_rows`). The random test holds them together.
- **The refusals of the check have the words of the reader now.** Three strings changed in `pack_write.rs`.

### The random test: 100,000 files, 0 differences

`d_changed_files` asks of each changed file: do the reader and the check say the same? It changes frames, the directory, names, each stream of a page, tables, blocks, the start text, and the zstd frame of any block.

```sh
REVIEW_CHANGES=100000 cargo test --release -p magpiedb --test pack_file_findings d_changed -- --nocapture
```

- **On the final code (`88b5bf5`): 100,000 files, 0 differ.** Both take 16,532, both refuse 83,468. 12,531 files had a changed zstd frame. Class `ROOM`: 0.
- On the code of the shared reading (`51fe3b1`) and of finding 5 (`e11d7b8`), with the first form of the test: 100,000 files each, both take 18,890, both refuse 81,110, 0 differ.
- On the unfixed code (`b269798`), 60,000 files: 99 differ, all of finding 1.
- One cloud machine. A run of 100,000 files takes about 19 minutes.

**Classes that differ by design**, named in the test: one, `ROOM`. The check refuses a right file that is over its room (`Fault::Limit`). No file of the random test is near it: the count must be 0. `e5_the_check_refuses_a_pack_over_its_room` makes the three kinds.

### Sums of numbers from a file

I read every sum in `format.rs`, `read.rs` and `check.rs` again.

| sum | state |
|---|---|
| the steps of RUNS (check, three places) | wrapped: finding 1. Now `next_run`, saturating |
| x and y of a longer key (check) | wrapped in a release, stopped a debug build. Now `next_pair`, checked |
| the common keys of a page (`Names`) | checked |
| ENDS and OTHERS (`decode`) | saturating, since the join |
| places of frames and pages, rows of runs, the two cuts of a page | each number is under a limit of 3.10 before the sum |
| the times of the frames | wrap by design (3.4) |

No other sum that can wrap was found.

### Memory reserved by a number from a file

I read every reserve again. Each number is under its limit of 3.10, or under the bytes of its part, before the reserve. Two places had no bound, both in the check, both by numbers of its OWN files: the file of entries that it reads whole (now split), and the maps of common keys (now the room).

`Pack::all_lists` of the reader still holds one set of rows for each common key. It is for tests only, as its text says. The check does not use it.

## The "later" list of the review

| # | item | state |
|---|---|---|
| 6 | `Writer::finish` writes over a file | done (`e11d7b8`): a new file or an error. Test `h_` |
| 7 | the check does not see rows that the pack has not | done (`e11d7b8`): `check` takes the rows of the source; the tool refuses a line too many. Test `h_` |
| 8 | bug 26: the check and the common keys of list 3 and more | the reviewer's test `i_only_a_longer_list_is_wrong` is in the crate. Planted again below |
| 8 | bug 20: a list that never goes to the disk | new test `e5_a_list_goes_to_the_disk_when_its_room_is_full`. Planted again below |
| 8 | bug 14: the earliest start | `a_random_packs_come_back` gives rows in another order. Planted again below |
| 8 | bug 9: a dictionary id of 2 bytes | `c2_` has fields of 1, 2 and 4 bytes. Planted again below |
| 8 | bug 8: the UTF-8 look | not a bug: the order test before it refuses the same words. Left as it is |
| 8 | bugs 22, 23: two more wrong writers (no Kelvin bit; a block inside a word) | NOT done |
| 8 | bug 16: a start text with the magic of a zstd dictionary | NOT done: no test makes one in the writer |

## Planted bugs

26 bugs, one at a time, in the fixed code. `results/pack-join/plant-review.py` plants each in a scratch copy with its own target folder, and runs the unit tests of the module and the four test files. The unchanged copy passed first.

- **First run: 23 of 26 caught.** Then three new tests. **Second run of those three: 3 of 3 caught.**
- The runs had fewer random packs than a normal run: `REVIEW_SEEDS=0..300`, `REVIEW_CHANGES=4000`.
- The first run was on `92472af`, the second on `9ee1640`.

| # | file | the bug | tests that fail |
|---|---|---|---|
| 1 | `format.rs` | the steps of RUNS are added with a sum that wraps (finding 1 again) | **not caught** in the first run. With the new test: `c1_runs_that_go_back_by_a_step_near_2_64` |
| 2 | `format.rs` | a key may name one run twice | `each_rule_of_the_format_has_a_file_that_breaks_it`, and 29 more |
| 3 | `format.rs` | a longer key may stand twice in a page | `each_rule_of_the_format_has_a_file_that_breaks_it`, and 2 more |
| 4 | `format.rs` | a dictionary id field of 1 or 2 bytes is taken (finding 2 again, for both sides) | `c2_a_dictionary_id_field_that_says_0`, and 1 more |
| 5 | `format.rs` | a key in no run is taken (finding 3 again, for both sides) | `c3_a_key_that_is_in_no_run`, and 2 more |
| 6 | `format.rs` | the last key of a page may be after the first key of the next page | `each_rule_of_the_format_has_a_file_that_breaks_it`, and 3 more |
| 7 | `format.rs` | a page may have another number of common keys than the table of the next page says | `each_rule_of_the_format_has_a_file_that_breaks_it`, and 2 more |
| 8 | `format.rs` | the two parts of a key of list 3 or more need not follow each other | **not caught** in the first run. With the new test: `c5_a_key_whose_two_parts_do_not_follow_each_other` |
| 9 | `format.rs` | the popular blocks may have more runs than the pack (no limit before the loop) | `each_rule_of_the_format_has_a_file_that_breaks_it` |
| 10 | `util.rs` | a list of repeated things keeps its repeats (finding 4 again) | `e4_escaped_lines_do_not_take_memory_by_their_length`, and 1 more |
| 11 | `check.rs` | the check keeps the keys of the position before over a gap of positions | `every_file_of_the_writer_is_read_by_the_reader`, and 5 more |
| 12 | `write.rs` | the writer has no bound for the entries of one run | `e5_a_run_over_the_room_ends_the_lists` |
| 13 | `write.rs` | the writer has no bound for the keys of all lists of one run | `e5_a_run_over_the_room_ends_the_lists` |
| 14 | `write.rs` | the writer marks every word of the rule as common (finding 5 again) | `e5_the_writer_marks_no_more_common_keys_than_its_room` |
| 15 | `write.rs` | the writer marks every longer key of the rule as common (finding 5 again) | `e5_the_writer_marks_no_more_common_keys_than_its_room`, and 1 more |
| 16 | `write.rs` | a list never goes to the disk between two runs (bug 20 of the review) | `e5_a_list_goes_to_the_disk_when_its_room_is_full` |
| 17 | `write.rs` | a list never goes to the disk in the middle of a run | **not caught** in the first run. With the new test: `e5_a_list_goes_to_the_disk_when_its_room_is_full` |
| 18 | `write.rs` | finish writes over a file that is there | `h_a_file_that_is_there_and_rows_that_are_missing` |
| 19 | `write.rs` | the earliest start of a run is the one of its first row (bug 14 of the review) | `a_random_packs_come_back` |
| 20 | `check.rs` | the check takes any number of common words | `e5_the_check_refuses_a_pack_over_its_room` |
| 21 | `check.rs` | the check takes any number of common keys of the longer lists | `e5_the_check_refuses_a_pack_over_its_room` |
| 22 | `check.rs` | the check takes any number of keys of one run | `e5_the_check_refuses_a_pack_over_its_room` |
| 23 | `check.rs` | the check reads a file of entries whole, however large | `e5_the_check_reads_the_entries_of_many_small_runs_in_parts` |
| 24 | `check.rs` | the check splits a file of entries by a wrong run | `e5_the_check_reads_the_entries_of_many_small_runs_in_parts`, and 1 more |
| 25 | `check.rs` | the check does not ask how many rows its source has | `h_a_file_that_is_there_and_rows_that_are_missing` |
| 26 | `check.rs` | the check takes a common key of a longer list with a row too many (bug 26 of the review) | `i_only_a_longer_list_is_wrong` |

**What the three misses said.**

- **Bugs 1 and 8: one function for both sides has a price.** When that function is wrong, the reader and the check are wrong together, and "both say the same" passes. So a rule of form needs a file by hand that BOTH must refuse. `c1_` asks that now, and `c5_` is new.
- **The random test cannot see such a bug either.** It only finds a difference of the two sides. The files by hand do: `c1_` to `c5_` here, 176 made files and 73 case files in `pack_read.rs`.
- **Bug 17: the test's input did not show the step.** With ids the pass of list 1 held the most. The new input has few words and 400,000 keys of two words in one run: 38 MiB with the step, 55 MiB without.
- **Bug 9** has no test that the runner names for it. A made file of `pack_read.rs` caught it.

## Unclear points of the design page

`pack-design.md` is not changed here (another builder has revision 4). The code follows the right column already.

| place | what the page does not say | what the code does |
|---|---|---|
| 3.7 | may a key be in 0 runs? | no: both sides refuse it. Proposed line: "A key is in 1 run or more. A reader refuses 0." |
| 3.9 | may a popular block be in 0 runs? | yes: both sides take it. It says nothing and costs nothing |
| 3.1 | "no dictionary id in its header": is a field that says 0 an id? | yes: the field must not be there (the two bits of the header are 0) |
| 3.8 | "runs left out since the last one": what if the sum leaves the pack or 64 bits? | refused. Proposed line: "The runs of a key rise. No sum of numbers of a file wraps: a reader refuses the number" |
| 3.7 | how large are x and y? | numbers of common keys, at most 32 bits; a larger one is refused |
| 3.7 | "which keys are common is free": is there a bound? | this writer has one (the room). Proposed line for 5.2: the four numbers, and "the check refuses a pack over them" |
| 3.7 | "stops before the first list that has more keys than list 2" | the lists also end at a run that is over `RUN_ENTRIES` or `RUN_KEYS` |
| 5.3 | step 2, "every row": of the pack, or of the source? | both: the check takes the number of rows of the source |
| 5.2, 13 | the 512 MiB: Rust's bytes, or the process with zstd? | the tests count Rust's bytes of the thread, and print `VmHWM` of the process |
| 4 | "a name is never used twice" | `finish` holds it: a file that is there is an error |

The five cases A to E of `pack-join.md`, part 2, stand as that page says. I did not read revision 4 of the design.

## What the other pages say that is no longer true

I may not change them. Their owners must.

| page | says | now |
|---|---|---|
| `agent-pack-write.md`, "The check" | "It uses `format.rs`, `util.rs` and no line of `write.rs` or `read.rs`" with its own reading of the file | true, but the reading of the form IS `format.rs` now, the same as the reader's |
| the same | `check(path, tmp, id, generation, source)` | `check(path, tmp, id, generation, rows, source)` |
| the same | `check_named` gives `Wrong` "exactly when a reader refuses the file" | true since these fixes. It was not: findings 1 to 3 |
| the same, "What it holds in memory" | "A pass holds one run, one page, and `Shape::chunk` bytes" | also the common keys (the room) and the different keys of one run |
| the same, "Memory, counted" | check 57,793,562 bytes | 32,279,726 for the same pack |
| the same, the table of the 21 wrong writers | bug 19: "another number of common words before it" | "a page of a pack has another number of common keys", the words of the reader. Bug 16 has "part 1 of a pack is damaged" before its old words |
| `agent-pack.md`, "Files" | `read.rs` has `Unpacked`, `Walk`; `format.rs` the numbers | `format.rs` also has `opened`, `directory`, `table`, `parse`, `Names`, `unpack`. `read.rs` gives `Frame`, `Row`, `Unpacked`, `NONE` on |
| `agent-pack.md`, "Errors" | "The reader never gives `Fault::Limit`" | still true. The CHECK gives it for a pack over its room |
| `pack-join.md`, part 4 | `results/pack-join/plant.py` | not run again: it changes lines of `read.rs` and `check.rs` that moved to `format.rs` |

## What is NOT done

- **The reviewer's "stop the longer lists when they cost more than they can save".** No rule for it. The file of finding 5 went from 4.8 times its new text to 0.72 times by the room alone.
- **Two more wrong writers** for `write::testing::plant` (bugs 22 and 23 of the review), and a start text that begins as a zstd dictionary (bug 16).
- **A bound for the popular blocks and for `Shape::depth` over 8** ("What has no proof").
- **The check's 197 MiB for one run** could be smaller: an entry takes 24 bytes and a set of rows a map entry. Not tried.
- **Which keys are common when the room is full** is "the first in the order of the list". Keys in most frames would be better for the search. Not measured, not built.
- **The two old runners** `results/pack-gate1/plant.py` and `results/pack-join/plant.py` were not run: their lines moved. `results/pack-join/plant-review.py` has 26 bugs of the fixed code.
- **`spec.py`, `writer.py`, `make.py`** were not run. No byte of the format changed, and the 73 case files are the same.
- **A real data set, a quiet machine, macOS, Windows, a full disk.** Nothing of that. No time here is a result.
- **`docs/FINDINGS.md`, `docs/PLAN.md`, Linear.** Not touched: outside of this work. The numbers are on this page only.
- **The debug build before a push.** It ran in full on the code of finding 1, of finding 3, of the shared reading, of findings 4 and 5, and on `ae5e4ce` and `88b5bf5`. Before the push of finding 2 only its made files ran in a debug build.

**One number in a commit message is wrong.** `51fe3b1` says "check.rs lost 190 lines". It lost 301 (997 to 696). I did not count before I wrote.

## How to run it all

```sh
cargo test --release -p magpiedb --test pack_read --test pack_write --test pack_read_write --test pack_file_findings
cargo test --release -p magpiedb --lib pack::
cargo test -p magpiedb --test pack_read --test pack_write --test pack_read_write --test pack_file_findings   # debug: overflow checks on
cargo test --release -p magpiedb --test pack_file_findings -- --ignored --nocapture --test-threads=1 e_memory_of_five_equal
```

- `pack_file_findings`: 18 tests in every run, 9 ignored (the slow memory tests).
- Run a memory test alone to read its own `VmHWM`.
- A debug run of the four files takes about 15 minutes on 4 CPUs.
