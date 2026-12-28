STAGE 1 PARTLY dba71e25b

# The second integration of the packs: gates 4, 5, 6b and the search fixes

The branch `claude/pack-int2`. This is stage 1: the three gates joined, the pack tests run. Stage 2 comes next on the same branch: the merge of `origin/main`, the four whole modes.

**PARTLY, for one test.** `step_12_a_text_condition_does_not_read_a_packed_span_yet` of `tests/pack_job.rs` fails. It is no fault of the code: see "The pack tests".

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

## The pack tests

Every `tests/pack_*.rs` file (15), on `dba71e25b`. One cloud machine, 4 CPUs, as root. Counts, no times.

```sh
cargo test --release --no-fail-fast -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test pack_docs ... --test pack_write -- --test-threads=4
```

| passed | failed | ignored |
|---|---|---|
| 142 | 1 | 13 |

| file | passed | failed |
|---|---|---|
| `pack_docs` | 15 | 0 |
| `pack_job` | 27 | 1 |
| `pack_job_check` | 1 | 0 |
| `pack_job_race` | 1 | 0 |
| `pack_job_stops` | 2 | 0 |
| `pack_join` | 4 | 0 |
| `pack_pages` | 14 | 0 |
| `pack_read` | 12 | 0 |
| `pack_review` | 18 | 0 |
| `pack_rule` | 1 | 0 |
| `pack_search` | 9 | 0 |
| `pack_search_review` | 14 | 0 |
| `pack_store_search` | 9 | 0 |
| `pack_store_search_l1` | 2 | 0 |
| `pack_write` | 13 | 0 |

**The one failure is the join itself.** Gate 5 had no search of packs. Its test of step 12 holds that state: a text condition finds the live spans only. Gate 6b reads the packed spans, so the count is now the right one, and the test fails.

**The repair is in stage 2.** The test will ask what its own comment says the join must ask: each kind of text condition, inside `not` too, gives the count of the control.

## What the builders must know now

- `claude/pack-gate6b` does not hold the last two commits of `claude/pack-search-fixes` (`1aaf65b8`, `ce0e8c0a`): the result of its planted bugs, one test line, its report. Stage 2 merges them.
- The merge of `origin/main` has conflicts in 10 files. main reads stored text in a new way (`stored.rs`, `read_trace`, `Owners`). The reads of packed spans must move onto it. Stage 2 does it.
