VERDICT: NOT YET (the review runs; this line is set at the end)

# Review of pack gate 4: pages (`claude/pack-gate4`, `8be60aa`)

Base: `origin/claude/pack-int`. The diff: `crates/core/src/{packs,owners,query,export,diff,store}.rs`,
`tests/pack_pages.rs`, `docs/agent-pack-pages.md`. No product file is changed by this review.

Machine: a cloud container, 4 CPUs, Linux, as root. No timed run was made.

## Parts

| part | state |
|---|---|
| 1. Wrong answers | read; tests run next |
| 2. Bounds, frames opened twice, the stated miss | read; tests run next |
| 3. Errors | open |
| 4. Feature off, no pack | read |
| 5. Readers next to a publish or a merge | read |
| 6. Planted bugs | open |

## Read so far (no test yet, so no finding yet)

- `diff.rs:432-460`: the new order cannot change the answer. The second loop reads in start order what the budget left out.
- `export.rs:754`: `!pack, !row` only turns the order of the packed rows. The lines go out by row number.
- With no pack every new sort key is `(None, old key)`: the order of before.
