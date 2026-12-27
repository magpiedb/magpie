# The tight pack: the fixes after the review of the join (ANU-157)

Branch `claude/pack-join-fixes`, from `claude/pack-join` (`b269798`). The review: `review/pack-join.md` on the branch `claude/review-pack-join`. Read `pack-join.md` first.

No store uses the module. No byte of the format changed. `pack-design.md` is not changed here.

## The five findings

Each was seen to fail first, on the code of `b269798`, with the reviewer's test moved into `tests/pack_review.rs`.

```sh
cargo test --release -p magpiedb --test pack_review -- --nocapture --test-threads=1 <name>
```

| # | finding | reproduced by | fixed in | proved by |
|---|---|---|---|---|
| 1 | the check passes runs in the wrong order | `c1_runs_that_go_back_by_a_step_near_2_64`, `d_changed_files` | `1d187eb` | the same two tests pass, in a release and in a debug build |
| 2 | the check passes a zstd header with a dictionary id field that says 0 | `c2_a_dictionary_id_field_that_says_0`, `f_zstd_headers` | `ec17a95` | the same two tests pass |
| 3 | the reader opens a file with a key that is in no run | `c3_a_key_that_is_in_no_run` | `6017354` | the same test passes; two made files in `pack_read.rs` |
| 4 | memory: one row of short escaped lines | `e_memory_of_escaped_lines` (ignored: it is slow), `e4_escaped_lines_do_not_take_memory_by_their_length` | `7695089` | the allocator: 7 MiB and 1 MiB where 1,031 and 1,285 were |
| 5 | memory: a few large outputs of ids | `e_memory_of_large_outputs` (ignored: it is slow), `e5_the_writer_marks_no_more_common_keys_than_its_room` | the commit "finding 5" | the allocator: 90 MiB and 65 MiB where 751 and 1,655 were |

### 1. Runs in the wrong order

- **Seen to fail.** Four made files (a word, a common key, a key that is not common, a popular block): the reader refused, `check_named` and `check` with the right source said yes.
- **In a debug build** the unfixed check stopped: `check.rs:575: attempt to add with overflow`.
- **The root.** The reader and the check each added the steps of RUNS by themselves. The check's sum wrapped at 64 bits.
- **The fix.** `format::next_run` is the one place that reads a step of RUNS. The reader (`read::list`) and the check (`list_1`, `list_n`, `blocks`) call it. Neither side adds a run number itself any more.
- **The same for the two numbers of a longer key.** `format::next_pair` reads x and y for both sides. Two made files: a step of 2^64 - 1 for x, and for y.

### 2. A dictionary id field that says 0

- **Seen to fail.** 9 made files (a frame, a page of names, a page of rows; a field of 1, 2 and 4 bytes): the reader refused, the check with the right source said yes. `f_zstd_headers`: 56 of 10,256 headers differed.
- **The root.** Two functions unpacked a packed block. The check asked zstd "which dictionary", and zstd answers "none" for a field that holds 0. The reader looked at the two bits of the header.
- **The fix.** `format::unpack` is the one function for a packed block: checksum, one zstd frame, no dictionary id field, the content size, the plain bytes. The reader and the check call it. The check's own `unpack` is gone.
- **Proved.** The 9 files and all 10,256 headers: both sides say the same.
- The check now unpacks a frame with the start text as a prefix, as the reader does. Before, it made a dictionary object of it.

### 3. A key in no run

- **Seen to fail.** 4 made files (a word, a common word, a longer key, a common longer key, each in 0 runs): the check refused, the reader opened the file and gave the key with no row.
- **The root.** Each side read the number "runs * 2 + common" by itself. The reader tested it against too many runs only.
- **The fix.** `format::key_runs` reads that number for both sides. It refuses 0 runs and more runs than the pack has.
- **Proved.** The 4 files are refused by both. `pack_read.rs` has two new made files: "3.7 a word that is in no run", "3.7 a longer key that is in no run".
- **One old made file changed.** "3.7 a longer key whose part is no common key" had its key in 0 runs, so the new rule refused it first. Its key is now in one run.
- **A popular block in 0 runs** is taken by both sides, as before (`c4_`). 3.9 does not say. See "Unclear points of the design page".

### 4. Memory: one row of short escaped lines

**Seen to fail** on `b269798`, the reviewer's input (1 MiB of `\nsrc` in one output, 600 outputs of two words): writer 1,031 MiB, check 1,285 MiB. The same numbers as in the review.

**The root.** A key stood in a list once for each POSITION that has it. The repeats were taken out at the end of a run (writer) or of a row (check). After the letters `\n` two words stand at one position, so list 8 has 256 keys at each position.

**The fix.**

- `util::Once`: a list that takes its repeats out each time it is full. It holds at most twice its different things.
- The writer: `keys` and `below` of a run are such lists.
- The check: it goes position by position and holds the keys of two positions. Before, it held one entry for each position of a text, for each list.
- The check's words and common keys of a row are such lists too.

**A real bound, not only a smaller number.** One run may have at most 2,097,152 different entries in a longer list (`write::RUN_ENTRIES` / 2). A run with more ends the lists: this list and all later ones are left out. The format allows that (3.7: the number of lists is free). `Made::lists_over_room` says so.

**Proved**, with the allocator that counts the thread (zstd's own memory in C is not in it):

| input | writer | check | lists |
|---|---|---|---|
| 256 KiB of escaped lines (in every test run) | 3 MiB | under 1 MiB | 7 |
| 1 MiB of escaped lines (the reviewer's) | 7 MiB | 1 MiB | 7 |
| one row of 4 MiB less 36 bytes of escaped lines | 22 MiB | 4 MiB | 7 |
| 5 outputs of 4 MiB of escaped lines that all differ | 74 MiB | 16 MiB | 0: list 2 was over the bound |

- The files of the first three have the same lists as before the fix. `the_bytes_of_the_trial` still passes: the writer makes the same bytes.
- One cloud machine, made-up text. The times are not results.
