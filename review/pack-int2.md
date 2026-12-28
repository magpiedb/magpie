STAGE 1 COMPILES dba71e25b

# The second integration of the packs: gates 4, 5, 6b and the search fixes

The branch `claude/pack-int2`. Stage 1 only so far: the tests still run. This page gets the test results next.

## What is joined

| Branch | Head | What it holds |
|---|---|---|
| `claude/pack-gate6b` (the start) | `3435c178` | a filter with a text in a store with packs; holds `claude/pack-search-fixes` `ce0e8c0a` |
| `claude/pack-gate5` | `8e453312` | the pack job and the publish |
| `claude/pack-gate4` | `84cf9568` | the frames that a reader keeps |

The common base of the three is `0c8107fce`.

## The conflicts

| Merge | File | Both sides | How it is resolved |
|---|---|---|---|
| gate 5 | `crates/core/AGENTS.md` | each side added a page to the list of pack pages | both pages stay: job (gate 5), then search (6a), then store search (6b) |
| gate 4 | `crates/core/AGENTS.md` | gate 4 added its page to the same list | all pages stay, in the order of the gates |
| gate 4 | `crates/core/src/query.rs` | one `use` line: `At` (search), `Frames` and `CALL_FRAMES` (pages) | one line with all four names |
| gate 4 | `crates/core/src/store.rs`, `testing` | gate 5: the test doors of the job; gate 4: `read_packed`, `KEPT_FRAMES` | all stay; the comment of `publish_wrong` is the one of gate 5 (it names 101 to 106 too) |

Git joined all other files by itself. `store.rs` and `store/delete.rs` changed on both sides of the first merge, in other places.

## The compile

- `cargo check --workspace --all-targets`: passes.
- `cargo check --workspace --all-targets --features test-next-format --exclude magpie-node --exclude magpie-python`: passes.
- With the feature and the two bindings: RED, from gate 5 alone. `bindings/node/src/lib.rs:369` and `bindings/python/src/lib.rs:308` name every field of `Options`, and gate 5 adds `pack_after` behind the feature. Not repaired here: it is no fault of the join.
