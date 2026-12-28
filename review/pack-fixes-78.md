FIXES IN WORK

# The repairs of the reviews of gates 7 and 8 of the tight pack (ANU-157)

The branch `claude/pack-fixes-78`, made from `claude/pack-int3` (`fe069abc`). This page is written point by point,
as each one is pushed. The whole report comes with the last commit.

## Before: the reviewers' tests on the start commit

`tests/pack_review_gate7.rs` and `tests/pack_gate8_review.rs`, copied unchanged from the review branches, on
`fe069abc`. Raw lines: `results/pack-fixes-78/before-gate7.txt`, `before-gate8.txt`.

- **Gate 7:** 7 of the 8 `finding_*` tests fail, as the review says. The eighth is the one that passes there too.
- **Gate 8:** 2 of 5 fail (`a_damaged_pack..`: 36 and 27 places; `a_purge_that_is_done_again..`: 24 places). The
  random schedules were not run at this point.

## A. Done

The table of the kept packs of a segment is of the store now (`packs::Set::kept`), not of the process.

## B. Done

The answer of a call that took the lane becomes the document sets of the index before the lane is free
(D-pack-fix78-1, `crates/core/docs/agent-pack-lists.md`).

## C. Done

Findings 4 to 7 of the review of gate 7: one work limit for a call, the thread that asks stops with its call, a
read-only open takes `pack_scan_bytes`, and tests for the planted bugs that nothing caught.

## D. Done

Findings 2 to 5 of the review of gate 8: a purge sweeps `packs/`, a round goes on after a pack that fails, the
thread has its test and its own count, the cutoff of a drop has its test.

## E. Done

`crates/server/openapi.json` names the five pack fields of `PurgeReport`, as optional properties.
