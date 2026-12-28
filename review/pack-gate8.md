VERDICT: (in work)

# Review of gate 8 of the tight pack (ANU-157)

Notes as the work goes on. The diff was read whole.

- 1 (MUST FIX, older than gate 8, on `main` too): `purge_deleted` returns with files of an old segment still in the
  folder. Test: `crates/core/tests/purge_leaves_review.rs`, a normal build. On `main` (803fddf5) 185 of 1,200 purges.
- 2: a second purge says "done" after a first one that could not remove the old pack file.
- 3: one damaged pack stops the purge of every other pack.
- Bug 18 of the builder has a test now: `a_drop_between_the_snapshot_of_a_round_and_its_commit`. It passes.
