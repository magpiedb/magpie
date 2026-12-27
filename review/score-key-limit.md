MERGE AFTER THESE FIXES (one fix: finding 1, the changelog line. No data loss, no wrong answer, no store damage found.)

# Review of `claude/score-key-limit`

- Branch: `origin/claude/score-key-limit` at `c377f9bf`, 4 commits over its merge base `92711a01`.
- Main: `origin/main` at `970796d5`, 57 commits after the merge base.
- Reviewed: the merge of the two, a local branch that is not pushed. Linux container, 4 cores, user root.
- Product code: not changed. Each planted bug was reverted (`git diff` empty after each).

## The merge

Command: `git checkout -b review-merge origin/main && git merge --no-ff origin/claude/score-key-limit`.

Git reports no conflict. It merged three files by itself: `crates/core/src/lib.rs`, `crates/core/src/store.rs`, `docs-site/reference/import.mdx`. I read the three results: each is right.

One conflict that git does not see: finding 1.

## What I checked by reading

- Every producer of a score batch (`grep -rn "Prepared::Scores(\|OpRef::Scores" crates/core/src crates/s3/src`): `Store::write_scores`, the replay of the log at `open`, `prepare_replay_scores` (the rebuild of an upgrade). Only the first asks the rule. That is right.
- Every caller of `write_scores` outside tests: `POST /v1/scores` (`api.rs:472`), the logs door (`signals.rs:438`, HTTP and gRPC share it), the import (`import.rs:549`, `:554`; LangSmith feedback goes the same way), the demo, Node (`bindings/node/src/lib.rs:175`), Python (`bindings/python/src/lib.rs:178`). No path skips the check.
- The check is before the log record, so a refused batch leaves nothing. The branch's test measures the log size for that.
- Masking changes only `label` and `comment` (`mask.rs:396`), so it cannot change a key after the check.
- The limit is Tantivy's: `postings_writer.rs:179` drops a token when `len() > MAX_TOKEN_LEN` (65,530), in bytes. `<=` in `check_key` is the right side.
- Each part of a key is shorter than the key, so after this rule every id field of a new score has its term.

## Findings

No finding is "must fix now".

### 1. The changelog line is now under the released 0.4.0 (later, but fix it in the merge)

`CHANGELOG.md:33` after the merge. Main renamed `## Unreleased` to `## 0.4.0 (2026-12-27)` and tagged `v0.4.0`. Git put the new line into that section. The tag does not have the rule.

```
$ git show review-merge:CHANGELOG.md | grep -n "^## 0.4.0\|A score whose ids"
5:## 0.4.0 (2026-12-27)
33:- **A score whose ids, name, source, author and eval id are over 65,530 bytes together is refused.** ...
$ git show v0.4.0:crates/core/src/score.rs | grep -c check_key
0
```

Fix: add a new `## Unreleased` section above `## 0.4.0` and move the line there.

### 2. Three planted bugs pass every test of the branch (later)

`crates/core/tests/depth.rs:284`. See the table: P3, P8, P9. P6 passes every core test and is caught only by a server test.

- The test uses ASCII only. A count of characters in place of bytes passes (P3). The index counts bytes.
- The bad score is always the last of its batch in the core test and in `server.rs` (P6).
- No test writes `""` in an optional field next to the longest key (P8). The logs door calls the check before `normalized`, so this order matters there.

Fix: add tests 1 to 3 of `review/tests/score_key_extra.rs`. Each passes on the branch and fails with its bug.

### 3. No test of the undo of a commit with an old long key (later)

`crates/core/src/store.rs:3228`. `agent-storage.md` and `score.rs:166` say the undo of a commit must take a score with a long key. It can meet one: a commit that deletes a trace keeps the trace's scores in its undo record (`scores_now`, `store.rs:3926`, found by trace id). A check planted there (P9) passes the wider core set (see the table).

The code is right today. Only the test is missing. Fix: a test that writes a long key with `OLD_IDS`, commits, deletes the trace, stops between the two index commits, and opens. I did not write it: it needs a stop hook I did not learn.

### 4. A score with an old long key does not move by export and import (later, a limit)

`crates/server/src/import.rs:554`. The export gives the score. The import of that line is refused, counted and named. The changelog says only "A store that has one still opens".

Shown by test 4 of `review/tests/score_key_extra.rs` (passes: 1 of 2 scores goes into the new store). The upgrade in place keeps such a score (the branch's test, `rebuild_same`).

This needs a key over 65 KB that a real client does not send. Fix: one limit line in `docs/FINDINGS.md` and in ANU-81.

### 5. A trace with an id of 65,527 to 65,530 bytes takes no score (later, a limit)

`docs-site/libraries/errors.mdx:63` says a trace id has at most 65,530 bytes. The key of a score is the trace id, three bytes and a name of one byte or more. So the longest trace id that takes a score has 65,526 bytes.

Shown by test 5 of `review/tests/score_key_extra.rs`. Fix: nothing in code. One sentence in the same limit line as finding 4.

### 6. The docs count the bytes between the parts in a way that is not exact (later, a doc line)

`docs-site/libraries/errors.mdx:64`: "with one byte between two parts". `score.rs:185`: a key has 3 such bytes, or 6 as soon as a session, an author or an eval id is set, also for the parts that are not set.

Example from the branch's own test (`depth.rs`, `x(8)`): trace `t`, name `q` and an eval id. Three parts, so a reader counts 2 bytes between them. The code counts 6. `CHANGELOG.md:33` and the genai guide name no such bytes at all.

Fix: "plus 3 bytes, or 6 when the score has a session, an author or an eval id".

### 7. `check_key` builds the whole key to measure it (later, not measured)

`crates/core/src/score.rs:169`. `write_scores` now builds each key twice (once for the check, once in `score_to_doc`). The logs door builds it once more per evaluation. I did not time it: no timed run in this container (Rule 2).

Fix, if a score load ever shows it: sum the lengths of the parts.

## Planted bugs

Each bug alone on the merged branch, then reverted. Core run: `cargo test --release -p magpiedb --test depth --test score_joins --test scores --test score_key_extra -- --test-threads=4`. Server run: `cargo test --release -p magpie-server --lib --test genai_logs --test server --test import`. "Extra" is `review/tests/score_key_extra.rs` (mine).

| # | Planted bug | Caught by a test of the branch | Caught by extra |
|---|---|---|---|
| P1 | `score.rs:169` `<` in place of `<=` (65,530 refused) | yes: `depth.rs` `a_score_key_too_long_for_the_index_is_refused_and_an_old_record_opens` | yes |
| P2 | `<= MAX_ID + 1` (65,531 taken) | yes: same test | yes |
| P3 | counts characters, not bytes | NO | test 2 |
| P4 | session, author and eval id not counted | yes: same test | no |
| P5 | the bytes between the parts not counted | yes: same test | yes |
| P6 | `store.rs:6817` only the last score of a batch is checked | core: NO. Server: yes, `import.rs` `bad_lines_are_skipped_counted_and_named` | test 1 |
| P7 | the replay of the log at `open` asks the rule | yes: same `depth.rs` test | no |
| P8 | the rule is asked before `normalized` (a `""` field counts) | NO | test 3 |
| P9 | the undo of a commit asks the rule (`store.rs:3228`) | NO | no |
| P10 | the rebuild of an upgrade asks the rule | yes: same `depth.rs` test | no |
| P11 | the error holds the whole name and id | yes: same test (`e.len() < 300`) | no |
| P12 | `logs.rs:194` the logs door does not ask | yes: `genai_logs.rs` `an_evaluation_with_a_name_too_long_is_refused_alone` | - |
| P13 | the logs door answers the reason `EvalBad` | yes: same test | - |
| P14 | `redact.rs:217` the rule is not in `SCORE_RULES` | yes: `redact::tests::engine_messages_by_their_shape`, `server.rs` `a_score_with_a_key_too_long_for_the_index_gets_400`, `import.rs` `bad_lines_...` | - |
| P15 | no check at all in `write_scores` | yes: same `depth.rs` test | yes |

P3, P8 and P9 again, each alone, against a wider core set: `--lib` and the 21 test files that write scores (`backup bulk compat delete depth disk_space export fixtures generations list_work log_sink mask model packed pieces refused_delete release_0_1_0 score_joins scores smoke upgrade`). Each time: 521 passed, 2 failed. The 2 are the `upgrade.rs` tests that fail on plain main too (below). So no test of that set catches P3, P8 or P9.

Limit: I did not run the rest of the core files or the whole server suite with P3, P8 and P9.

## Test counts

All on the merged branch (`origin/main` `970796d5` + `c377f9bf`), release build, Linux, 4 cores, root.

| Command | Passed | Failed | Ignored | Time |
|---|---|---|---|---|
| `cargo test --release -p magpiedb -- --test-threads=4` | 1,034 | 2 | 49 | 39 min |
| the same with `--features pieces-off-default` | 1,034 | 2 | 49 | 40 min |
| `cargo test --release -p magpie-server` | 517, and 23 of the 24 of `oauth.rs` | 0, and 1 test that never ends | 88 | 20 min |
| `cargo check --workspace --all-targets` | ok, exit 0 | - | - | 1 min |

- The first core run also had my 5 extra tests: all 5 passed (1,039 in all).
- The 2 core failures, in both runs: `tests/upgrade.rs` `a_cleanup_that_fails_does_not_hide_the_cause` and `check_only_reads_and_every_command_removes_a_leftover`.
- The server test that never ends: `tests/oauth.rs` `the_flags_of_the_login_are_checked`. It waits for a server that must refuse a folder it cannot write. I stopped that test binary after about 18 minutes. Its 23 other tests had passed.
- `cargo check` prints 2 "unused variable" warnings in `crates/server/tests/s3/sync.rs`. Plain main prints the same 2.
- The 86 `SKIPPED` lines of the server run are the upgrade tests that need `test-next-format`. That is not a pass.

### The three failures are not findings: they fail on plain main too

On `origin/main` `970796d5`, same container:

```
$ cargo test --release -p magpiedb --test upgrade -- a_cleanup_that_fails_does_not_hide_the_cause check_only_reads_and_every_command_removes_a_leftover
test a_cleanup_that_fails_does_not_hide_the_cause ... FAILED
test check_only_reads_and_every_command_removes_a_leftover ... FAILED
test result: FAILED. 0 passed; 2 failed; 0 ignored; 0 measured; 36 filtered out; finished in 0.27s
$ timeout 240 cargo test --release -p magpie-server --test oauth the_flags_of_the_login_are_checked
test the_flags_of_the_login_are_checked has been running for over 60 seconds
(exit 124: stopped by the timeout)
```

My reading of the cause, not proven: the container runs as root, and root can write a folder that the test made read-only. I ran the two core tests on main without `pieces-off-default` only.

## What I could not check

- The Node and Python packages: not built, not run. I read their one call (`bindings/node/src/lib.rs:175`, `bindings/python/src/lib.rs:178`): both go through `Store::write_scores`.
- `testdata/query-examples.json` in Node and Python: not run. The branch does not change a query type.
- `bench/magpie/run.sh dev zstd9-b1048576` and `... live`: not run (no data set here, and no timed run in a shared container).
- The S3 tests (need MinIO) and the macOS tests (`disk_full.rs`): not run.
- A debug build of `tests/depth.rs`: not run. `agent-storage.md` asks for it for the depth tests; the new test has no deep value.
- The undo of a commit with an old long key (finding 3): read, not run.
- P3, P8 and P9 against the whole suites: only the wider core set.
- The cost of the check on a score load (finding 7): not measured.
- The author field of my commits on this branch is the one this container is set to. The messages name no AI.
