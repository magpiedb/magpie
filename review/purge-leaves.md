FIX PARTLY (the repair is in; the planted bugs, the whole suites and the docs are open)

# A purge leaves files of an old segment

## Counts before (origin/main e40d0230, Linux, 4 cores, 8 stores at once)

| build | command | result |
|---|---|---|
| normal | `cargo test --release -p magpiedb --test purge_leaves -- --nocapture` | 127 of 800 purges left a file (69 with no commit before) |
| `--features pieces-off-default` | the same | 134 of 800 (67 with no commit before) |

The test is `crates/core/tests/purge_leaves.rs`, taken from `origin/claude/review-pack-gate8`.
