INTEGRATED 7017dd8e

# The integration branch of the tight pack: `claude/pack-int` (ANU-157)

- `7017dd8e` is the last commit of code: every test of this page ran on it. The commits after it change pages only.
- The branch is `origin/claude/pack-gate3` (`fee30b08`), with `origin/claude/pack-join-fixes` (`fd1d6c7a`) and
  `origin/claude/pack-search` (`4dcd3c70`) merged in. Plain merges, no rebase, no squash. No text conflict.
- `origin/main` (`1f5854d3`) is inside already: gate 3 was made from it.
- Two callers did not build after the merges. Both are fixed at the caller. No rule is changed.
- One test failed once in one mode and passes alone: a race of the test, not of the merged code (below).

One cloud machine, 4 CPUs, Linux, root. Counts, no times.

## Test counts

Each mode: `cargo test --release -p magpiedb <features> --no-fail-fast -- --test-threads=4`, with a target folder
of its own.

| mode | features | passed | failed | ignored |
|---|---|---|---|---|
| normal build, pieces on | none | 1,109 | 2 | 60 |
| normal build, pieces off | `--features pieces-off-default` | 1,109 | 2 | 60 |
| test format, pieces on | `--features test-next-format` | 1,125 | 2 | 60 |
| test format, pieces off | `--features test-next-format,pieces-off-default` | 1,124 | 3 | 60 |
| the server | `cargo test --release -p magpie-server --no-fail-fast -- --skip the_flags_of_the_login_are_checked` | 538 | 0 | 3 |

- `cargo check --workspace --all-targets`: no error.
- **The 2 failures of every mode** are `a_cleanup_that_fails_does_not_hide_the_cause` and
  `check_only_reads_and_every_command_removes_a_leftover` of `tests/upgrade.rs`. They fail for root (known).
- **The server:** 1 test was left out by `--skip` (it waits for ever as root, known). 86 lines say SKIPPED: the S3
  tests, no MinIO here. That is not a pass.
- **`the_bytes_of_the_trial` passes** in every mode: no byte of the format changed.
- **The tests of the three branches, in the test format:** `pack_docs` 15, `pack_rule` 1, `pack_review` 18 (9
  ignored: slow), `pack_search` 9, `pack_read` 12, `pack_write` 13 (2 ignored), `pack_join` 4. All pass.
- **Each row is 105 test binaries**, with the unit tests and the doc tests.
- **The two rows "pieces off" are sums of three runs each.** The tool that ran my script stopped it after two hours,
  in the middle of `pack_write` (normal build) and of `pack_review` (test format). So the test files from there on
  ran in a second command (`--test <name>` for each), and the doc tests in a third (`--doc`). No file ran twice.

### The one other failure

`nothing_private_reaches_the_store` (`tests/mask.rs`) failed once, in the mode "test format, pieces off":

```
crates/core/tests/mask.rs:356: OpenReadError(FileDoesNotExist(".../magpie-mask-pointers-masked-Os-1351/<segment>.fast"))
```

- **What it is.** `segments_with_term` of the test lists the segments of a store that is OPEN, then opens each.
  A merge of the store removed one segment between the two steps.
- **Why it is not of the merged code.** `tests/mask.rs` is the file of `origin/main`, byte for byte
  (`git diff origin/main -- crates/core/tests/mask.rs` is empty). No pack exists in that test.
- **It passes alone:** the same test binary, 6 runs of 6. It passed in the three other modes.
- **When it failed** three builds and two test runs worked on the 4 CPUs.
- **Not fixed here.** I could not make it fail again, and a fix of a bug that was not seen to fail is against the
  rules. For the owner of the test: read the segments again when a file is gone
  (`crates/core/AGENTS.md`, "A test that reads every file of an open store").

## The changes after the merges

| commit | file | change | why |
|---|---|---|---|
| `7017dd8e` | `crates/core/src/store/publish.rs` | the test publish gives `check::check` the number of rows that it packed | `check::check` takes the rows of the source since the join fixes. A row of the job that the pack has not is `Differs` |
| `7017dd8e` | `crates/core/tests/pack_search.rs` | the random packs name `room: SHAPE.room` | `Shape` has the field `room` since the join fixes. The table says: leave it at `ROOM` |
| `2c274655` | `crates/core/docs/agent-pack-write.md` | the form of `check::check`, `Fault::Limit`, the one reading of `format.rs`, the room, `finish` and a file that is there | the join fixes named these lines as no longer true, and could not change them |
| `2c274655` | `crates/core/AGENTS.md` | the list of pages names `pack-join-fixes.md` and `agent-pack-search.md` | the search page said that the file did not name it |

**The table "In short, for the builders of the store part", row by row:**

| what changed | state on this branch |
|---|---|
| `check::check` takes the number of rows of the source | done in the test publish (`publish.rs`). The other caller, the tool `examples/pack-check.rs`, was changed by the join fixes |
| the check can say `Fault::Limit` | the test publish maps every fault but `Io` to a refusal with its text. Nothing is published, the file is removed |
| `Writer::finish` refuses a path that has a file | the test publish makes a random name (`packs::file_name`) and has one try. An error of `finish` leaves the other file |
| `Made::lists_over_room`, `Made::common_left_out` | NOT shown: the status is gate 5. The test publish does not give them to its caller |
| `Shape::room` | `SHAPE` has `ROOM`. `pack_docs.rs` and `pack_search.rs` leave it there |
| a pack with no longer lists, or few common keys | the search stays right: `the_packs_of_the_second_writer..` has a file with lists left out, and the random packs have depth 1 |
| a rule of form | no rule of form was added here |

## Decisions

| id | the question | taken | why |
|---|---|---|---|
| D-pack-int-1 | Which number does the test publish give the check: the rows of the file, or the rows that it packed? | The rows that it packed (`rows_of.len()`) | The number must not come from the file that is checked. A trace that the writer left out has no row in either |
| D-pack-int-2 | The stale lines of `agent-pack-write.md` | Changed here, only where the join fixes named them | The next builders read this page first. The numbers of its memory table are left: not measured again |
| D-pack-int-3 | The race of `tests/mask.rs` | Explained, not fixed | Not seen to fail again. Not a file of the pack |

## What is NOT done

- **Not run:** the Node and Python packages, `bench/magpie/run.sh`, the crash test, the S3 tests, a debug build.
- **`agent-pack.md`** still names `Unpacked` and `Walk` under `read.rs` only. `format.rs` has `opened`, `directory`,
  `table`, `parse`, `Names`, `unpack` too (`pack-join-fixes.md` says so).
- **The memory table of `agent-pack-write.md`** has the numbers of before the join fixes. The new ones are in
  `pack-join-fixes.md`.
- **`results/pack-gate1/plant.py`, `results/pack-join/plant.py`, `results/pack-gate3/plant.py`,
  `results/pack-search/plant.py`:** not run on this branch.
- **No store uses the search yet** (gate 6b). `a_text_condition_reads_no_packed_span_yet` still passes.
