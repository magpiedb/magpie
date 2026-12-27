REVIEW IN PROGRESS. No verdict yet: this line becomes the verdict when the review is done.

# Review of `claude/score-key-limit`

- Branch: `origin/claude/score-key-limit` at `c377f9bf`, 4 commits over its merge base `92711a01`.
- Main: `origin/main` at `970796d5`, 57 commits after the merge base.
- Reviewed: the merge of the two (a local branch, not pushed). Linux container, 4 cores.

## Part 1: the merge

Command: `git checkout -b review-merge origin/main && git merge --no-ff origin/claude/score-key-limit`.

Git reports no conflict. It merged three files by itself: `crates/core/src/lib.rs`, `crates/core/src/store.rs`, `docs-site/reference/import.mdx`.

One conflict that git does not see: finding 1 below (the changelog line is now under the released 0.4.0).

(more parts follow)

## Part 2 (draft): planted bugs in the core, first pass

Each bug alone, on the merged branch. Run: `cargo test --release -p magpiedb --test depth --test score_joins --test scores --test score_key_extra -- --test-threads=4`. `score_key_extra` is `review/tests/score_key_extra.rs` (mine, not of the branch). A wider run for the bugs that escape comes later.

| # | Planted bug | Caught by a test of the branch | Caught by `review/tests` |
|---|---|---|---|
| P1 | `<` in place of `<=` (65,530 refused) | yes, `depth.rs` `a_score_key_too_long_...` | yes |
| P2 | `<= MAX_ID + 1` (65,531 taken) | yes, same test | yes |
| P3 | counts characters, not bytes | NO | yes, test 2 |
| P4 | session, author, eval id not counted | yes, same test | - |
| P5 | the bytes between the parts not counted | yes, same test | yes |
| P6 | only the last score of a batch is checked | NO | yes, test 1 |
| P7 | the replay of the log at `open` asks the rule | yes, same test | - |
| P8 | the rule is asked before `normalized` (`""` counts) | NO | yes, test 3 |
| P9 | the undo of a commit asks the rule (`store.rs:3228`) | NO | no |
| P10 | the rebuild of an upgrade asks the rule | yes, same test | - |
| P11 | the error holds the whole name and id | yes, same test (`e.len() < 300`) | - |
| P15 | no check at all in `write_scores` | yes, same test | yes |
