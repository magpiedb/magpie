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
| 1 | the check passes runs in the wrong order | `c1_runs_that_go_back_by_a_step_near_2_64`, `d_changed_files` | the commit "finding 1" | the same two tests pass, in a release and in a debug build |

### 1. Runs in the wrong order

- **Seen to fail.** Four made files (a word, a common key, a key that is not common, a popular block): the reader refused, `check_named` and `check` with the right source said yes.
- **In a debug build** the unfixed check stopped: `check.rs:575: attempt to add with overflow`.
- **The root.** The reader and the check each added the steps of RUNS by themselves. The check's sum wrapped at 64 bits.
- **The fix.** `format::next_run` is the one place that reads a step of RUNS. The reader (`read::list`) and the check (`list_1`, `list_n`, `blocks`) call it. Neither side adds a run number itself any more.
- **The same for the two numbers of a longer key.** `format::next_pair` reads x and y for both sides. Two made files: a step of 2^64 - 1 for x, and for y.
