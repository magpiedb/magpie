**VERDICT: GO ON AFTER THESE FIXES** (findings 1, 2 and 3, before gate 6b uses the module)

# Review of `claude/pack-search` (gate 6a, commit 4dcd3c7)

- **No wrong count was found.** 24,600 random questions against a real store with no pack: 0 differences.
- **One panic was found:** when the system gives no more threads.
- **Memory has no bound** in two places. A pasted text as the question took 0.13 to 1.5 GB.
- No data race, no endless loop, no panic on a damaged pack.

One cloud machine, 4 CPUs, Linux, root, made-up text. No time is a result here.

**How to run the tests.** The product code is not changed. The tests are in `review/tests/`:

```sh
cp review/tests/review_pack_*.rs crates/core/tests/
cargo test --release -p magpiedb --test review_pack_search -- --nocapture
cargo test --release -p magpiedb --test review_pack_damage --test review_pack_memory -- --nocapture --test-threads=1
rm crates/core/tests/review_pack_*.rs
```

## Must fix now

### 1. `count` panics when no thread can be made

- **Where:** `crates/core/src/pack/search.rs:469` (`s.spawn`). `Scope::spawn` panics when the system refuses a thread.
- **Why it matters:** the limit of threads was hit before in this product (F25 in `crates/core/AGENTS.md`). Then a search ends in a panic, not in an error or an answer.

```
cargo test --release -p magpiedb --test review_pack_damage no_thread_left -- --nocapture --test-threads=1
limit of 20 threads: CHILD an answer 6144
limit of 3 threads: CHILD A PANIC | failed to spawn thread: Os { code: 11, kind: WouldBlock, .. }
```

- **Fix:** `std::thread::Builder::spawn_scoped`. On an error go on with the threads that are there. Let the calling thread take packs too, so there is always one.

### 2. The sets of rows of a long question are not under `Limits::sets`

- **Where:** `search.rs:609` and `:733` to `:736` (`all` and `rare` of each `Chain`), `search.rs:387` (SURE and MAY of each leaf are kept, also when both are the same).
- The text of `Limits::sets` (`:63`) promises a bound on the sets of one part. Only the sets of `Known` are counted. `sets: 0` gives the same peak.
- The question is normal: a pasted text. One row with that text is enough. The pack has 524,288 small rows, the limit of the format.

```
cargo test --release -p magpiedb --test review_pack_memory b_sets_of_rows -- --nocapture --test-threads=1
```

| question | packs, threads | peak bytes held by the call |
|---|---|---|
| words, 100 | 1, 1 | 13.4 MB |
| words, 1,000 | 1, 1 | 131.4 MB |
| words, 2,000 | 1, 1 | 262.6 MB |
| words, 1,000 | 8, 4 | 481.6 MB |
| phrase, 1,000 words | 1, 1 | 263.7 MB |
| phrase, 1,000 words, `sets: 0` | 1, 1 | 262.7 MB |

With 100,000 rows the peaks are about 5 times smaller. The design (8.6) proposes 128 MiB for all packs of the process.

**Fix:**

- A leaf that is exact needs one set, not two.
- An exact leaf in an `and` need not be kept: a row that is still open meets it.
- Ask equal parts of a text once: `the the the` makes three leaves today.
- Count `all` and `rare` against the limit. With no room, stop the chains and let the text decide.

### 3. The kept states of a frame have no bound

- **Where:** `search.rs:923` (`kept.insert`), with the ring of `search.rs:160`.
- **The size:** places where a later row stops sharing, times the open parts, times the positions of each.
- **The question that makes it large:** a pasted log as `words`. Every piece like `a.b.c.d` is a part with a state of its own. A long phrase does it too.
- **The pack that makes it large:** one trace where each input is the one before it, a little SHORTER, with another end. All places are then in the first row, and all states live at once.

```
cargo test --release -p magpiedb --test review_pack_memory a_kept -- --nocapture --test-threads=1
```

| question | rows of the frame | peak |
|---|---|---|
| words, 300 log pieces | 2,000 | 100.6 MB |
| words, 1,000 log pieces | 2,000 | 334.0 MB |
| words, 300 log pieces | 8,000 | 401.7 MB |
| words, 1,000 log pieces | 8,000 | **1,334.4 MB** |
| words, 300 log pieces, 4 packs on 4 threads | 8,000 | **1,516.8 MB** |
| phrase, 3,000 words | 8,000 | 410.9 MB |

- The frame of the 1,334 MB has 278,942 plain bytes. The work limit (8.4) counts those bytes, so it sees nothing.
- **A normal growing chat is fine:** 2,000 rows and a phrase of 3,000 words held 6.0 MB. So the question is normal and the pack is unusual.
- **Fix:** a limit for kept states. A row with no kept state reads its whole input again (`Unpacked::input`). The answer is the same.

## Later

### 4. The work limit cannot sit where the design puts it (before gate 7)

- 8.4: for a count, the need is known "after the lists and before the first frame opens", for all packs together.
- 8.7 (a) and `count` (`search.rs:457`): each thread does the lists of a pack, "then its frames". So frames of pack 1 open before the lists of pack 2 are read.
- **Fix in 8.7:** two rounds for a count. First the lists of every pack, then the sum, then the frames. Say what is kept between the rounds: an `Asked` holds two sets for each leaf.

### 5. Section 8.7 is not exact enough to build gate 7 from

- **The size of a group** is not said, and not by which time packs are sorted when their times overlap.
- **The worst kept row inside a group** is not said. If the threads share it, the frames that open depend on timing. Say: each pack uses the row that was the worst when the group began.
- **Low memory.** "One pack at a time" is a group of one. It opens other frames, so the work limit can refuse another call. That is against "the same in every run".
- **Change (b).** Does the live part give its rows to the pack part while both run? If yes, the frames depend on timing.
- **The title of (a)**, "while nothing is found", is not true for a count: it asks every pack with a row inside.
- **Threads.** 8.7 wants one limit for the process. `count` makes its threads for each call. The builder's page says so.

### 6. A long phrase reads the same pages again and again

- **Where:** `search.rs:683` (`keys_with` once for each pair of neighbours in each list) and `:730`. Also `:757`: two loops over all chains, so the square of the words for each list.
- The work limit counts frames only, so nothing stops this.

```
cargo test --release -p magpiedb --test review_pack_memory c_pages -- --nocapture --test-threads=1
```

| pack | question | reads of pages |
|---|---|---|
| 3 rows, 8 pages in all lists | `the` 100 times | 772 |
| the same | `the` 4,000 times | 31,972 |
| 200 rows, 80 pages in all lists | phrase of 500 words | 1,002 |
| the same | phrase of 2,000 words | 4,025 |

**Fix:** ask each page once for all chains of a list. Find the next chain by its offset, not by a loop. Or stop at a number of pages and let the text decide.

### 7. `Question::new` has no limit of levels

- **Where:** `search.rs:306`. Its comment says that it refuses what the engine refuses.
- The engine refuses a filter nested deeper than 32 levels (`query::check_levels`). `Question::new` takes 200. It calls itself for each level.

```
cargo test --release -p magpiedb --test review_pack_damage a_deep_filter -- --nocapture --test-threads=1
33 levels: engine Ok(0), search Ok(())
34 levels: engine Err("invalid query: the filter is nested deeper than 32 levels ..), search Ok(())
```

**Fix:** `Filter::check_depth` as the first line, or a sentence that the caller must do it.

### 8. With two wrong texts the refusal names the other one

- **Where:** `search.rs:492` (`level`). The engine reads the text of a level before the nested conditions, the search after them.
- Both refuse. The words differed in 605 of 6,240 refusals. The page says "the same words".

```
cargo test --release -p magpiedb --test review_pack_damage two_refusals -- --nocapture --test-threads=1
engine: text "++" has no searchable words
search: text "--" has no searchable words
```

**Fix:** call `parts` first in `level`, and push its leaves last.

### 9. After an error every other pack is still asked

- **Where:** `search.rs:469` to `:477`. An error in pack 3 of 200: 200 packs were asked, with 1, 2, 8 and 64 threads (test `a_panic_and_an_error_leave_no_thread`).
- **Fix:** ask no pack after the first one that failed. The error is still the one of the first pack.

### 10. `Limits::threads` has no upper bound

- `threads: 100_000` with 1,000 packs: 287 threads were seen at once. It can be one for each pack.
- With the default of 4 it was 4. **Fix:** a constant for the most threads.

### 11. Two borders have no test

- Plants P13 and P14 (below) pass every test of the builder: 63 long words in a row, and 4,096 positions.
- **Fix:** take `borders_of_the_refusals` from `review_pack_search.rs`.
- `the_shared_query_examples_are_read` only reads the filters. My test also counts them: 112 filters with a text, 98 with a row, all equal to the engine.

### 12. Small things in revision 4

- Section 13 says "a **family** over the old median limit". The table of 0.1 counts **cells**. Say which one the rule means.
- The new limits are right at the results: 50 ms with 49 ms measured, 10 ms with 6 to 10 ms measured. The page should say that they were chosen after the run.
- Gate 4 still says "a page over the rule of gate 0". A page of previews is none of the three kinds. It is not clear which number holds.

## What was checked

### Item 1: the count

My control is `Store::count` of a real store with the same live texts and packs off. Each question ran three ways: 1 thread; packs shuffled on 2 to 64 threads; little or no room for sets.

| run | worlds | questions | refused by both | with a row | wrong |
|---|---|---|---|---|---|
| small packs, 1 to 17, any shape (`REVIEW_SEEDS=0..72`) | 72 | 21,600 | 5,494 | 7,053 | 0 |
| 4 larger packs, the shape of the writer (`REVIEW_BIG=1000..1006`, `REVIEW_ASK=500`) | 6 | 3,000 | 746 | 1,197 | 0 |
| `testdata/query-examples.json` | 2 | 112 | 8 | 98 | 0 |

- The texts: JSON in JSON, code, stack traces, growing and cut chats, 26 odd words of many scripts.
- The questions: raw pieces of the texts cut at any character, 14 kinds, trees to 3 levels, times with `i64::MIN` and `MAX`, dead rows that say yes to every fact.
- The work was the same in every order and on every number of threads.

### Item 2: the five plants that "change no answer"

All five are truly without effect. My control and the builder's tests pass with each. The reasons, from the code:

| # | why no answer changes |
|---|---|
| 5 | `level` always gives an `And`. It starts from the rows inside and cuts SURE and MAY of every leaf. The rows that a block gives really have the part |
| 16 | the same `And` cuts the fact |
| 17 | each condition gives a MAY inside the rows it was given: `And` starts there, `Or` joins such sets, `Not` takes away from them, a leaf is cut |
| 21 | at a place that is the start of a row's own rest, that row has read nothing: the state is the one that it took over |
| 24 | after `dedup_by_key` there is one requirement for each offset. Two chains one offset apart name the same ones |

16 depends on 17. Both together give wrong counts: `random_questions..` and my control fail.

### Item 3: threads

- Thread sanitizer, with the standard library built for it too (`-Zbuild-std`): `pack_search` 6 times, my control on 3 worlds, the panic test. **0 reports.** A small program with a planted race gave 1 report, so the tool works.
- Without `-Zbuild-std` it reports races inside `Arc` and channels of the standard library. Those are false.
- `pack_search` 20 more times: 20 of 20 pass.
- A panic in the caller's `Rows`: it goes on to the caller, and no thread is left (20 times).
- 1,000 open packs, 4 threads: 0.1 MB held by the call.

### Item 5: damaged packs

- The 73 crafted files: 47 open. 4,558 answers, 558 errors.
- 18,000 files with 1 to 3 changes behind right checksums: 12,449 open. 261,736 answers, 37,040 errors.
- **0 panics, 0 calls over 20 seconds.**
- An answer on such a file can be a wrong count. That is by design: the check before a publish must find it (3.11).

### Item 6: the numbers of revision 4

- The text that the builder was given is not in the repo, and no raw file of gate 0 is. So I could not compare the numbers with their source.
- Inside the page they agree: 10 + 20 cells are the 26 + 4 of the next row; 109.9x and 91.2x are the 109.91x and 91.16x of section 2; 39 and 49 ms are under the new 50 ms.
- "Not changed: sections 1, 3 to 7 and 9 to 11" is true in the diff.
- Section 13 agrees with the rest, but for findings 4, 5 and 12.

## Item 7: planted bugs

`python3 review/tests/plant.py <a copy of the repo>`. One bug at a time. R = `random_questions..`, E = `the_counts_are_the_counts_of_the_engine`, W = `the_packs_of_the_second_writer..`, D = `a_damaged_pack_is_an_error..`, U = the unit test of the words. "Mine" = `review_pack_search`.

| # | the bug | builder's tests that fail | mine |
|---|---|---|---|
| P1 | the walk over a piece stops at the first word after it | R, E, W, `a_word_of_1023_bytes..` | yes |
| P2 | rows of a longer key that is not common are forgotten | R, E, W | yes |
| P3 | a common longer key with no room is forgotten | R | yes |
| P4 | a common word with no room is forgotten by the longer lists | R, W | yes |
| P5 | a whole word that is not common is forgotten by the longer lists | R, E, W, D | yes |
| P6 | the start of a time range is outside it | R, E | yes |
| P7 | a leaf that is not MAY for a row counts as true | R, E, W | yes |
| P8 | the ring keeps an old count | R, E, W | yes |
| P9 | two words at one position meet one requirement twice | R, E | yes |
| P10 | a word that is not ASCII keeps its large letters | R, E, U | yes |
| P11 | a word of 256 bytes is kept | R, U | yes |
| P12 | the page that starts before the first key is not read | R, E, W | yes |
| P13 | 63 long words in a row are refused as 64 are | **none** | yes |
| P14 | a phrase of 4,096 positions is not refused | **none** | yes |
| P15 | a pack with an error counts as 0 | D, `a_set_of_another_size..` | no: no error in it |
| P16 | a phrase goes on from the input into the output | R, W | yes |
| P17 | no more words are read when one of the parts is found | R, E, W | yes |
| P18 | an `or` forgets rows that a later branch MAY have | R, E, W | yes |
| P19 | a chain one word short is sure | R, E | yes |

The builder's tests catch 17 of 19. The two others change a refusal, not a count.

## Test counts

| command | result |
|---|---|
| `cargo test --release -p magpiedb --test pack_search --test pack_read --test pack_write --test pack_join` | 38 passed, 0 failed, 2 ignored |
| `cargo test --release -p magpiedb --lib` | 243 passed, 0 failed, 19 ignored |
| `cargo check --workspace --all-targets` | no error |
| my tests (3 files in `review/tests/`) | 15 passed, 0 failed |

## What I could not check

- The numbers of gate 0 against their source (above).
- Any time. A phrase near 4,096 positions took seconds of CPU on tiny packs here. That is what made me count pages (finding 6). It is not a measurement.
- Windows and macOS. Real data sets. A pack on a slow disk or in a bucket.
- A stack overflow of `Question::new` on a very deep filter: 200 levels passed, I tried no more.
- The sanitizer does not see inside zstd (C code).
- The rest of the test files of the crate, the server, Node and Python: not run by me.
