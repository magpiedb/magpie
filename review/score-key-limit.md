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
