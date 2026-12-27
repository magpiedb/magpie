VERDICT: REVIEW NOT FINISHED (this line is replaced at the end)

# Review of `origin/claude/s3-term-requests`

Reviewed: 4 commits, 29bf40de to 17f74412, merge base 07c4f4eb. Merged into `origin/main` at 970796d5 (61 commits later) on a local branch. Linux container, 4 cores, 15 GB. No timed run was made.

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

## Part 3. The numbers of the finding against the result files

Checked with a script that reads all 264 lines of the four files (66 lines each).

- Every number of the table of `F2xx-S3` is in `before.txt`, `after.txt`, `before-attributes.txt` or `after-attributes.txt` (lines `b256K c1048576K`). All 8 rows match.
- "15 requests, before 48": `pieces=true b8K c64K {"words":"common"}`: 48 in `before.txt`, 15 in `after.txt`. Match.
- "28%": 5,888 KB against 4,608 KB is 27.8%. Match.
- "up to 1.9% more bytes": `pieces=true b8K c1048576K {"contains":"zzzq comm"}` in the attributes files: 6,216 KB to 6,336 KB is 1.93%. Match. It is the only question of the 132 that got more bytes (1.55% without attributes). No question got more requests.
- "Every answer the same": `n=` is the same in all 132 pairs of lines. "A second count makes no request": `warm ... 0 req` in all 132 lines of the two after files.
- "A question with only a trace id makes the requests it made before": the 12 `null+trace` lines are the same before and after.
- The result files hold no text of a data set. The only words are the made-up ones of the questions (`common`, `words`, `here`, `eedle1`, `needl`, `zzzq`, `comm`).

Findings of this part are F-A, F-B and F-C below.

## Part 2. The hunt (first results; more below as it goes)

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

## Part 5. Tests (first results; the table at the end is the full one)

- `cargo test --release -p magpiedb-tantivy --test magpie_changes`: 9 passed, 0 failed.
- `cargo test --release -p magpie-s3 -p magpie-s3-fault` (no network): 42 + 8 passed, 0 failed.
- `cargo check --workspace --all-targets`: finished, exit 0.
- `cargo test --release -p magpiedb --features pieces-off-default -- --test-threads=4`: 2 tests of `tests/upgrade.rs` fail: `a_cleanup_that_fails_does_not_hide_the_cause` (upgrade.rs:1581) and `check_only_reads_and_every_command_removes_a_leftover` (upgrade.rs:1551). **Not a finding:** the same two fail at the same lines on plain `origin/main` in this container (`cargo test --release -p magpiedb --features pieces-off-default --test upgrade` in a tree of 970796d5: 36 passed, 2 failed). The container runs as root (`id -u` is 0); I did not look further for the cause.

## Part 4. Planted bugs (in progress)

Each bug alone, in a tree of the merge. Run for each: the Tantivy test file, the unit tests of `magpie-s3`, and my answer comparison.

- P1, each joined field gets the dictionary of the first one: caught (`neighbour_dictionaries_are_read_with_one_read`, the S3 count test, my comparison: all panic).
- P2, the 5% rule never stops a join: caught by `neighbour_dictionaries_are_read_with_one_read` only.
- P3, a list that is open is opened again: caught by the Tantivy test and the S3 count test.
- P4, `open_lists` never names the two text fields: caught by the S3 count test.
- P5, `every_text` always true in `Store::count`: NOT caught by these three. A wider run follows.
- P6, the one read of `TermDictionary::open` taken out: caught by the Tantivy test and the S3 count test.
- P7 to P9: running.
