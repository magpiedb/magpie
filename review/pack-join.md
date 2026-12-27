VERDICT: GO ON AFTER THESE FIXES

Review of `claude/pack-join` (`b269798`) against `t3/pack-base`. Date: 2026-12-27. Machine: a cloud container, Linux, 4 CPUs, root. It was not quiet, so no time here is a result.

**In short**

- The format core is right on all that I tried. 9,000 random packs came back equal: rows, times, masks, every list, every block.
- The check before a publish passes two kinds of file that the reader refuses.
- The reader opens one kind of file that the check refuses.
- The writer and the check are not bounded at 512 MiB. Two small inputs go over it.

## How to run the tests of this review

The tests are not in the crate. Copy them in, run, take them out:

```sh
cp review/tests/review_pack.rs crates/core/tests/
cargo test --release -p magpiedb --test review_pack -- --nocapture --test-threads=1 <name>
rm crates/core/tests/review_pack.rs
```

`T <name>` below is that second line. The tests `c_`, `d_`, `f_` and the two `e_` FAIL on this branch on purpose: each shows a finding.

## Must fix now

### 1. The check passes a file with runs in the wrong order. The reader refuses it. In a debug build the check panics

- Place: `crates/core/src/pack/check.rs`, `run += vget(&mut s0)?`, in three places: `list_1` (line 575), `list_n`, `blocks`.
- A step near 2^64 wraps. So the runs 5, 3 can stand in RUNS as "5, then a step of 2^64 - 3".
- The sums of hashes do not see an order. So also `check` with the right source says yes.
- The reader adds with `saturating_add` and refuses.
- Why it matters: the check is the last gate before the live text goes away. It must not pass a file that no reader opens.

`T c_files`:

```
a word names its two runs in the wrong order (a step near 2^64)
    reader: Err("a list of a pack names a run that is not there")
    check_named: Ok(())
    check with the source: Some(Ok(()))
```

The same test with no `--release`: `panicked at crates/core/src/pack/check.rs:575:21: attempt to add with overflow`.

`T d_changed` finds it with no help: 99 of 60,000 changed files differ, all of this kind.

**Fix:** `run = run.saturating_add(vget(&mut s0)?)` in the three places. In `list_n`, also `key.0 as u64 + dx` and `key.1 as u64 + dy`: they wrap in the same way. There the order test refuses the result in a release, and a debug build stops. A made file for each.

### 2. The check passes a zstd header with a dictionary id field that says 0. The reader refuses it

- Place: `check.rs`, `unpack`: `get_dict_id_from_frame(z).is_some()`. zstd gives "none" for a field that is there and holds 0.
- The reader (`read.rs`, `unpack`) looks at the two header bits: `z[4] & 3 != 0`. That is what 3.1 says ("no dictionary id in its header").
- `T c_files`: both files (a frame, a page) give reader `Err("a block of a pack names a dictionary")`, check with the source `Ok`.
- `T f_zstd`: 56 of 10,256 headers of four parts differ, 10,158 are refused by both, 42 taken by both.
- Our writer never makes such a header. A later zstd or a second writer can.

**Fix:** the reader's test in the check, once, in a shared function of `util.rs` or `format.rs`. A made file with the id 0: `with_dictionary_id` in `pack_read.rs` puts in a 7 only.

### 3. The reader opens a file with a key that is in no run. The check refuses it

- Place: `read.rs`, `Pack::next`: `w.left = x >> 1` is tested against too many runs, not against 0. The check: "a key of a pack is in no run".
- It is so for a word, a common word and a longer key (`T c_files`, three files).
- The page says neither. 3.7 has only `runs * 2 + common`. This is a sixth case for part 2 of `pack-join.md`.
- `agent-pack-write.md` says that `check_named` gives `Wrong` "exactly when a reader refuses the file". Findings 1 to 3 show that it does not.
- Harm: small. The reader gives the word with no row. But it is a bad file that opens.

**Fix:** refuse 0 runs in `Pack::next`. Add to 3.7: "A key is in 1 run or more. A reader refuses 0."

A popular block in 0 runs is taken by both sides. Say in 3.9 that it is right, or refuse it on both sides.

### 4. Memory over the stop rule: one row of short escaped lines

- Input: one output of 1 MiB, the text `\nsrc\nsrc..` as it stands in a JSON string (a file list, one word on a line). And 600 outputs of two words.
- After the letters `\n` two words stand at one position. So a key of 8 words has 2^8 = 256 forms at each position.
- The rule "stop at a list with more keys than list 2" counts DIFFERENT keys. It does not help: the forms are few and stand 200,000 times.

`REVIEW_KB=<n> T --ignored e_memory_of_escaped`:

| escaped lines | writer | check |
|---|---|---|
| 64 KiB | 66 MiB | 81 MiB |
| 256 KiB | 259 MiB | 322 MiB |
| 1,024 KiB | 1,031 MiB | 1,285 MiB |

It grows with the text. A row may have 4 MiB. That size was not run.

- Places: `write.rs`, step 5: `keys.push` and `below.push` for each position, `dedup` only after the whole run. `check.rs`, `texts`: `row_keys[n].push` and `cur`, `up` for a whole text.

**Fix:** in the writer, sort and dedup `keys` and `below` each time they double. In the check, go position by position as `close` does, and dedup `row_keys` in the same way. Then add this input to the memory test.

### 5. Memory over the stop rule: a few large outputs of ids or numbers

- Input: 5 traces, each with one output of 4 MiB of short hex ids. 20,970,871 bytes of new text, over the 16 MiB at which a job makes a pack.
- With 5 frames every word is in 1 of 5 frames. So all 2,767,443 words are common, and so are 3.0 million keys in each of the lists 2 to 8.
- `T --ignored e_memory_of_large`: **writer 751 MiB, check 1,655 MiB** (Rust bytes of the thread; zstd is not in it).
- The file has 101,607,135 bytes. That is 4.8 times the new text.
- `agent-pack-write.md` says that a pass holds "one run, one page, and `Shape::chunk` bytes". It does not name `common` and `levels`: they hold every common key of every list.

**Fix:** a bound on the common keys. Which keys are common is free (3.7), so `list` in `write.rs` can stop to mark keys as common when the maps reach a number of bytes. The check holds the same maps, so its bound follows. Also stop the longer lists when they cost more than they can save (this file). Write the true bound in the page.

The measured 78 MiB of D-pack-2-9 is right for its own input. "The bound of 512 MiB holds" is not right as a general sentence.

## Later

6. **`Writer::finish` writes over a file that is there.** `File::create` cuts it to 0 bytes, and an error removes it. `T h_`: "the old file is gone". The names of 4 are never used twice, so this is a second belt. Fix: `create_new(true)`, and remove only a file that this call made.
7. **The check does not see rows that the pack does not have.** The source is asked for the rows of the FILE only. `T h_`: a source of 2 rows, a pack of 1 row: `Ok(1)`.

   The tool too: `pack-check testdata/packs/normal/example.pack` with a fourth line in the rows file ends with exit 0.

   Fix: `check` takes the number of rows of the source and compares; the tool refuses a line too many. Else gate 5 must compare `Checked::rows`: write that into 5.3.
8. **Eight planted bugs that no test catches**, six of them with a real effect. See the table below.

## Numbers and limits that I looked at and found right

- Every number of the file is tested before a reserve, in the reader. A frame and a page never held more than `frame_memory` and `page_memory` plus 400 bytes in 60,000 changed files.
- `T g_`: four parts of 8 MiB that ask for as much as they can. The open held at most 44 MB before it refused.
- No panic, no read past the end and no endless loop in the reader. The check: only finding 1, in a debug build.
- The writer gives the same bytes on two runs, for each of the first 9,000 random packs.
- The 5 known cases of `pack-join.md`, part 2 (A to E): code, test and page say the same. The proposed texts are not yet in `pack-design.md`, as that page says itself.

## Planted bugs of this review

26 bugs, one at a time, with `review/tests/plant.py`. It runs the unit tests of the module, `pack_join`, `pack_read` and `pack_write`. With no bug all pass. **18 caught, 8 not caught.** All names of tests: `review/tests/planted.json`.

| # | file | the bug | tests that fail |
|---|---|---|---|
| 1 | `format.rs` | a backslash is a plain sign | 8: `each_rule_of_the_format_has_a_file_that_breaks_it`, .. |
| 2 | `format.rs` | ENDS may start right after the last row | 3: `the_rows_of_a_run`, .. |
| 3 | `format.rs` | a footer may have more runs than rows | 3: `each_rule_of_the_format_has_a_file_that_breaks_it`, .. |
| 4 | `format.rs` | the start text may have 8 MiB | 3: `each_rule_of_the_format_has_a_file_that_breaks_it`, .. |
| 5 | `format.rs` | a page of a list may have 1 byte more | 2: `each_rule_of_the_format_has_a_file_that_breaks_it`, .. |
| 6 | `read.rs` | the last key of a page may be the first of the next one | 1: `the_check_and_the_reader_agree_on_changed_plain_bytes` |
| 7 | `read.rs` | the first word of a page is looked for on the page before | 2: `every_row_and_every_list_of_the_normal_packs`, .. |
| 8 | `read.rs` | a cut inside a character is not looked at when the rest is ASCII | **NOT CAUGHT** |
| 9 | `read.rs` | a dictionary id of 2 bytes is taken | **NOT CAUGHT** |
| 10 | `read.rs` | whole() reads the first 64 KiB of a part | 2: `every_crafted_file_of_the_second_writer`, .. |
| 11 | `read.rs` | frame_of is wrong for the first row of a frame | 5: `each_rule_of_the_format_has_a_file_that_breaks_it`, .. |
| 12 | `read.rs` | main_row leaves out the first row of the run | 1: `every_row_and_every_list_of_the_normal_packs` |
| 13 | `write.rs` | the mask has no bit for the capital sharp s | 4: `every_file_of_the_writer_is_read_by_the_reader`, .. |
| 14 | `write.rs` | the earliest start is the one of the first row of the run | **NOT CAUGHT** |
| 15 | `write.rs` | a word too long at the end of a piece is forgotten | 5: `every_file_of_the_writer_is_read_by_the_reader`, .. |
| 16 | `write.rs` | a start text may begin as a dictionary of zstd | **NOT CAUGHT** |
| 17 | `write.rs` | a block in another tree may start inside a word | 4: `every_file_of_the_writer_is_read_by_the_reader`, .. |
| 18 | `write.rs` | a failed pack leaves its file | 2: `a_directory_over_its_limit_fails_the_pack_and_leaves_no_file`, .. |
| 19 | `write.rs` | one row more than a pack can have | 1: `a_full_pack_and_the_limits_of_runs_and_frames` |
| 20 | `write.rs` | a list keeps 2 GiB in memory | **NOT CAUGHT** |
| 21 | `check.rs` | a row after the latest time of its frame passes | 1: `the_check_is_of_this_pack_and_of_this_source` |
| 22 | `check.rs` | the Kelvin sign needs no bit | **NOT CAUGHT** |
| 23 | `check.rs` | a block may start inside a word | **NOT CAUGHT** |
| 24 | `check.rs` | a row with no document may have a text | 1: `the_check_is_of_this_pack_and_of_this_source` |
| 25 | `check.rs` | the checksum of a frame is not tested | 2: `the_check_and_the_reader_agree_on_changed_plain_bytes`, .. |
| 26 | `check.rs` | a list 2 or more with a wrong common key passes | **NOT CAUGHT** |

What the 8 say:

- **26, the check does not look at the common keys of list 3 and more.** The most important one.
  `check` stops at the first fault, and in every wrong file of the tests list 2 is wrong too.
- **My test for 26.** It is `i_only_a_longer_list_is_wrong`. It makes files where only a longer list is wrong. It fails with this bug and passes with the right code. Take it over.
- **22, 23, the check without the Kelvin sign, and with a block that starts inside a word.** No wrong writer makes such a file. Two more bugs for `write::testing::plant`.
- **20, a list that never goes to the disk.** Only the ignored test of 64 MiB could see it. I did not run that one with the bug.
- **16, a start text with the magic of a zstd dictionary.** No test makes one in the writer. It is rare: the bytes are no UTF-8, so they can only come from the heads of a frame.
- **9, a dictionary id of 2 bytes.** The made file has an id of 1 byte only. See finding 2.
- **14, the earliest start.** The same result, as long as the rows come in the order of their start, as `row` asks. No test gives them in another order.
- **8, the UTF-8 look.** The same result: the order test before it refuses such a word. The second half of that condition can go.

## The proposed fixes, tried

I put the fixes of findings 1, 2 and 3 into a scratch copy (not pushed) and ran the tests again.

- `c_files`, `d_changed` (20,000 files) and `f_zstd` pass. `pack_join` and `pack_write` pass.
- One test of `pack_read` needs a change: `each_rule_of_the_format_has_a_file_that_breaks_it`. Its file "3.7 a longer key whose part is no common key" has a key in 0 runs, so the new rule refuses it first. Give that key one run.
- The fixes of findings 4 and 5 are not tried.

## Test counts

| command | result |
|---|---|
| `cargo test --release -p magpiedb --test pack_join` | 4 passed |
| `.. --test pack_read` | 12 passed |
| `.. --test pack_write` | 13 passed, 2 ignored |
| `cargo test --release -p magpiedb --lib pack::` | 15 passed |
| `cargo check --workspace --all-targets` | exit 0, with warnings (none in `src/pack/`) |
| `T a_random`, seeds 0 to 9,000 (default 2,500) | 9,000 packs, 586,328 rows, 4,352,826 longer keys, 4,394 blocks, 0 wrong. Each pack was made two times |
| `T b_the` | 11 edges right: no row, one row, 4 MiB less 36 bytes (input, output, both, not ASCII), one word of 4 MiB, 65,536 rows (two kinds), one row over each limit |
| `REVIEW_CHANGES=60000 T d_changed` | both take 11,379, both refuse 48,522, 99 differ (finding 1) |
| `T c_files` | 6 of 8 files differ (findings 1, 2, 3) |
| `T f_zstd` | 56 of 10,256 headers differ (finding 2) |
| `T g_`, `h_`, `i_only` | pass |

The random packs have words around 255, 382 and 1,023 to 1,025 bytes. The tokenizer leaves out 256 bytes and more, so a word of 1,023 bytes is in no list of the writer. The reader's limit of 1,023 is held by the case files of the builders.

## What I could not check

- A real data set, and a quiet machine. No time was measured.
- The two memory cases at a full 64 MiB of new text, and one row of 4 MiB of escaped lines.
- What zstd holds in C in findings 4 and 5. The true numbers of the process are higher.
- The ignored memory test of the builders: I did not run it, so 78 MiB is their number.
- `spec.py` and `writer.py`: not run.
- macOS, Windows, and a full disk in the middle of a pack.
- A pack with rows that have no document (3.14): no writer makes one yet.
- An open file with the limits of 3.10 all reached at once.
