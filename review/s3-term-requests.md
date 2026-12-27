VERDICT: MERGE AFTER THESE FIXES

No wrong answer, no crash, no damage found. No product code needs a change. The fixes are in the docs and the tests: findings 1 and 2 before the merge, the rest can follow.

# Review of `origin/claude/s3-term-requests`

Reviewed: 4 commits, 29bf40de to 17f74412, merge base 07c4f4eb. Merged into `origin/main` at 970796d5 (61 commits later) on a local branch that was not pushed. Linux container, 4 cores, 15 GB, user root. No timed run was made.

## Findings

Must fix now (wrong answer, lost data, store damage, a crash on a normal path): **none found.**

All findings below are "later" by that rule. 1 and 2 break Rule 1 of `AGENTS.md` or block a fast-forward, so do them before the merge.

### 1. The branch does not fast-forward, and its ids are placeholders (later; before the merge)

- Where: `docs/FINDINGS.md` (`## F2xx-S3`), `docs/PLAN.md` (`D7xx-S3`), `crates/s3/AGENTS.md:42`, `crates/s3/src/reader.rs:684`, `results/s3-term-requests-2026-12-27/README.md`, `crates/tantivy/CHANGES-FROM-TANTIVY.md` (a second row 10).
- Shows it: `git merge origin/claude/s3-term-requests` on main gives 4 conflicts (Part 1). `git grep -n 'F2xx-S3\|D7xx-S3' origin/claude/s3-term-requests` gives 7 lines in 6 files.
- Fix: rebase on main. Give the finding and the decision real numbers (main ends at F215 and D735 today). Make the Tantivy row 11.

### 2. One number of the finding has no file (later; before the merge)

- Where: `docs/FINDINGS.md`, the last limit line of F2xx-S3: "the store that showed 16 and 30 requests".
- Shows it: `grep -rn '16 and 30' results/s3-term-requests-2026-12-27/` gives nothing. No file of the folder is from that store.
- Fix: name the file that holds the 16 and the 30, or take the two numbers out.

### 3. The result files cannot be made again (later)

- Where: `results/s3-term-requests-2026-12-27/README.md`.
- Shows it: the README names the test `a_cold_text_count_..`. That test holds limits. It prints no line of the four files, and it has no question with a trace id, no `list`, no `prefix`. `git grep -n '+trace' origin/claude/s3-term-requests -- crates scripts bench` gives nothing.
- Fix: commit the code that wrote the 264 lines and put its command into the README.
- Also: `before.txt` is main at 07c4f4e. Main moved 61 commits, with search work for pieces. The "Now" numbers were not made again on today's main. The limits of the test still hold there (it passes on the merge).

### 4. Planted bug P5 is caught by no test: `every_text` always true (later)

- Where: `crates/core/src/query.rs:942-943` (line numbers of the merged tree).
- Shows it: change line 943 to `ask.every_text.store(true, ..)`. Then `magpie_changes`, the unit tests of `magpie-s3`, my comparison and 12 core test files (`cold_reads scan_reads words text_cost lookup_counts fixtures pfast fast walks real_reads words_memory smoke`) all pass: 127 passed, 0 failed.
- Why it matters: with that bug a count of a text AND a trace id opens the two text lists of every segment. That is the case the comment at `fast.rs:558` wants to keep out. Answers stay right; a bucket reader fetches more.
- Fix: add a count of a text with a trace id to `a_cold_text_count_..`. Hold that it fetches fewer bytes of `.term` files than the text alone (2,048 KB against 4,608 KB in `after.txt`).

### 5. Planted bug P9 is caught by no test: the 5% rule over several gaps (later)

- Where: `crates/tantivy/src/index/segment_reader.rs:299`.
- Shows it: change the line to `let gap = next.start.saturating_sub(end);` (each gap judged alone, the sum never). The same tests as in finding 4 all pass.
- Why it matters: the doc of `open_inverted_indexes` promises "at most 5% of the bytes of the dictionaries read together". With the bug many small gaps add up to more. The test has one small gap and one large gap only.
- Fix: in `neighbour_dictionaries_are_read_with_one_read`, add fields so that two gaps are each under 5% and together over 5%, and hold the read ranges.

### 6. The Tantivy test cannot see a wrong record option (later)

- Where: `crates/tantivy/tests/magpie_changes.rs`, `neighbour_dictionaries_are_read_with_one_read`; the code is `segment_reader.rs:309-310`.
- Shows it: planted bug P8 (the record option of the first joined field for all of them) passes `magpie_changes` and the tests of `magpie-s3`. Only two core tests catch it: `tests/fast.rs` `parallel_segment_fallback_releases_query_leases` and `tests/words.rs` `the_pass_the_query_of_before_the_scan_and_a_set`.
- Fix: give the Tantivy test fields with different options (one `Basic`, one with positions), more than one document, and a word in more than 128 documents. Then read the lists, not only the words.

### 7. A bucket reader holds more memory for a moment (later; read from the code, not measured)

- Where: `segment_reader.rs:307` asks one range for all joined lists. `crates/s3/src/reader.rs:516-560` (`S3File::read_bytes`) holds the fetched bytes, a copy of each block and the output at once: about three times the range.
- Before: three times the largest part of ONE list. Now: three times ALL joined lists of the segment (up to seven with pieces). After the open the memory is as before, plus the gaps (at most 5%).
- The answer to "does the one read keep the bytes of every field alive": no. It keeps the joined range: the named lists and the gaps between them. All of them share one buffer, so it lives as long as any of these lists is open. They all live as long as the segment reader, so nothing is held longer than before.
- The finding says "not measured" itself. Fix: measure the peak on a store with large `.term` files, or build the output in `S3File::read_bytes` without the second copy of each block.

### 8. One sentence of `CHANGES-FROM-TANTIVY.md` is wider than the code (later)

- Where: the new row: "Not in a build with `quickwit`". Only `TermDictionary::open` has the `cfg` (`termdict/mod.rs:86`). `open_inverted_indexes` joins and reads whole lists in every build.
- Magpie never builds with `quickwit`, so no user meets it. Fix: say it of `open` only, or put the same `cfg` on the join.

## What I looked for and did not find

- **A wrong answer.** 6,204 answers of main and of the merge are the same (Part 2).
- **A read past the end, a wrong range.** `CompositeFile::range` gives the same range that `open_read` slices. `slice(start..end)` lies inside the data: `start` and `end` come from those ranges. The slice of a list in the joined bytes is `range - start`, and the list is sorted by `start`. Planted bug P1 (a wrong slice) fails three tests.
- **A panic on an older store.** `tests/fixtures.rs`, `fixtures_more.rs`, `release_0_1_0.rs`, `compat.rs` pass on the merge, in both builds. The file format is not touched.
- **More memory on a local disk.** None: a mapped file is not copied (`read_bytes` of a map is a slice), and the old open read all three parts of a list too (`fst_termdict/termdict.rs:138`, `term_info_store.rs:130-133`).
- **A slower local reader.** Not timed (see below). By the code: `open_lists` adds one read lock and at most 7 map lookups for each segment and text field of a call (`scan.rs:238`), and makes no allocation when all lists are open.

## Planted bugs

Each alone, in a tree of the merge, then taken out. T = `cargo test --release -p magpiedb-tantivy --test magpie_changes`. S = `cargo test --release -p magpie-s3 --lib`. D = my comparison against main. C = the 12 core test files named in finding 4 (run only where T, S and D all passed).

| # | the bug | file | caught by |
|---|---|---|---|
| P1 | every joined field gets the bytes of the first one | `segment_reader.rs:316` | T `neighbour_dictionaries_..`, S `a_cold_text_count_..`, D (all panic) |
| P2 | the 5% rule never stops a join | `segment_reader.rs:300` | T `neighbour_dictionaries_..` only |
| P3 | a list that is open is opened again | `segment_reader.rs:287` | T `neighbour_dictionaries_..`, S `a_cold_text_count_..` |
| P4 | `open_lists` never names the two text fields | `fast.rs:775` | S `a_cold_text_count_..` |
| P5 | `every_text` always true | `query.rs:943` | **nothing** (finding 4) |
| P6 | no single read in `TermDictionary::open` | `termdict/mod.rs:86-87` | T `neighbour_dictionaries_..`, S `a_cold_text_count_..` |
| P7 | `Words` names only the W fields for the joined read | `word.rs:245` | S `a_cold_text_count_..` |
| P8 | the record option of the first joined field for all | `segment_reader.rs:310` | C only: `fast.rs` `parallel_segment_fallback_releases_query_leases`, `words.rs` `the_pass_the_query_of_before_the_scan_and_a_set` (finding 6) |
| P9 | each gap judged alone, never the sum | `segment_reader.rs:299` | **nothing** (finding 5) |

7 of 9 caught. P5 and P9 were not run against the whole core suite (see below).

## Test counts

All on the merged tree. "Result lines" are test binaries and doc tests.

| command | passed | failed | ignored |
|---|---|---|---|
| `cargo test --release -p magpiedb-tantivy --test magpie_changes` | 9 | 0 | 0 |
| `cargo test --release -p magpiedb --no-fail-fast -- --test-threads=4` | 1,034 | 2 | 49 |
| the same with `--features pieces-off-default` | 1,034 | 2 | 49 |
| `cargo test --release -p magpie-s3 -p magpie-s3-fault` (no network) | 50 | 0 | 0 |
| `cargo check --workspace --all-targets` | exit 0 | | |

- The count of the default build has 1 test of mine in it (`term_open_diff`, which only prints NOT RUN without its variable).
- The run with `pieces-off-default` was made in two parts: cargo stops at the first test file that fails, so I ran the files after `upgrade.rs` and the doc tests in a second command with `--no-fail-fast`.
- **The 2 failures are not findings.** Both builds: `tests/upgrade.rs` `a_cleanup_that_fails_does_not_hide_the_cause` (line 1581) and `check_only_reads_and_every_command_removes_a_leftover` (line 1551). The same two fail at the same lines on plain `origin/main` 970796d5 in this container, in both builds (`cargo test --release -p magpiedb --test upgrade`, with and without the feature: 36 passed, 2 failed). The container runs as root; I did not look further for the cause.

## What I could not check

- **Times.** No timed run: 4 shared cores, other work on the machine (Rule 2). The local-disk speed is argued from the code only.
- **A real bucket, MinIO.** No network test. The bucket reader was checked only with the bucket in memory of `crates/s3`.
- **Memory.** Finding 7 is read from the code. Nothing was measured.
- **The whole core suite for each planted bug.** One run takes about an hour here. P5, P8 and P9 got 12 chosen core test files; another file could still catch P5 or P9.
- **The server, Node and Python tests.** Not asked for and not run. The JSON shape of a query is not changed by the branch.
- **The numbers of `before.txt`.** I did not build 07c4f4e to make them again; there is no code for it (finding 3).
- **The commits of my review branch** have the author name of this container's git settings (an AI name, in the author field). The rule on commit messages is kept: no such name and no Co-Authored-By line in a message. I saw it after the first push and did not rewrite it: that would need a force-push.

## Part 1. The merge

`git merge origin/claude/s3-term-requests` on a branch from `origin/main`. Four conflicts. All four are "both sides added at the same place". I kept both sides in each. No code conflict.

| file | what met | how solved |
|---|---|---|
| `crates/tantivy/CHANGES-FROM-TANTIVY.md` | main added row 10 (a worker that fails says why). The branch added its own row 10 | kept both. The row of the branch must become 11 |
| `crates/tantivy/tests/magpie_changes.rs` | main added the test `a_worker_that_fails_says_why_in_every_order` at the end. The branch added `neighbour_dictionaries_are_read_with_one_read` at the end | kept both tests, one after the other |
| `docs/FINDINGS.md` | main added F211 to F215 at the end. The branch added `F2xx-S3` at the end | kept both, the section of the branch last |
| `docs/PLAN.md` | main added "Pieces on by default" (D7xx). The branch added `D7xx-S3` | kept both, the section of the branch last |

The files that merged with no conflict but changed on both sides: `crates/core/src/fast.rs`, `pfast.rs`, `query.rs`, `scan.rs`. The merged tree builds (`cargo build --release -p magpiedb --tests`: finished, warnings only).

The author of the branch must do this merge again on the branch. The fix: rebase or merge main, number the row 11.


## Part 2. The hunt

**Wrong answers: none found.** The test `review/tests/term_open_diff.rs` builds 16 made-up stores and writes every answer as a line. I ran it on plain `origin/main` (970796d5) and on the merged tree and compared the files.

- Stores: 8 shapes, each with `pieces` off and on. Several segments (5). No output at all. No input at all. Input only in one segment. A large dictionary (about 880,000 different words in one segment). 3 segments with a third of the traces deleted. A large list of `attributes`. 3 segments where the middle one has no text.
- Questions: 20 texts (words, phrase, contains, prefix; with a match, with none, of several pieces), each alone, with a trace id, with a kind, inside `not`, inside `or`. Plus a trace id alone and no filter.
- Each question three ways: a count on the writer store, a count on a new read-only open (the lists are opened by this question alone), rows on another new open, and all questions backwards on one open.

```
$ TERM_DIFF_OUT=diff-main.txt   cargo test --release -p magpiedb --test term_open_diff   (in a tree of origin/main)
test result: ok. 1 passed
$ TERM_DIFF_OUT=diff-merged.txt cargo test --release -p magpiedb --test term_open_diff   (in the merged tree)
test result: ok. 1 passed
$ wc -l diff-main.txt ; diff diff-main.txt diff-merged.txt ; echo $?
6204
0
```

6,204 lines, no line differs, no line is an error. Limit: the folder is a local one (mapped files). The same code joins the lists there, but the bucket reader was compared only by the tests of `crates/s3`.

## Part 3. The numbers of the finding against the result files

Checked with a script that reads all 264 lines of the four files (66 lines each).

- Every number of the table of `F2xx-S3` is in `before.txt`, `after.txt`, `before-attributes.txt` or `after-attributes.txt` (lines `b256K c1048576K`). All 8 rows match.
- "15 requests, before 48": `pieces=true b8K c64K {"words":"common"}`: 48 in `before.txt`, 15 in `after.txt`. Match.
- "28%": 5,888 KB against 4,608 KB is 27.8%. Match.
- "up to 1.9% more bytes": `pieces=true b8K c1048576K {"contains":"zzzq comm"}` in the attributes files: 6,216 KB to 6,336 KB is 1.93%. Match. It is the only question of the 132 that got more bytes (1.55% without attributes). No question got more requests.
- "Every answer the same": `n=` is the same in all 132 pairs of lines. "A second count makes no request": `warm ... 0 req` in all 132 lines of the two after files.
- "A question with only a trace id makes the requests it made before": the 12 `null+trace` lines are the same before and after.
- The result files hold no text of a data set. The only words are the made-up ones of the questions (`common`, `words`, `here`, `eedle1`, `needl`, `zzzq`, `comm`).

Findings of this part: 1, 2 and 3 above.

