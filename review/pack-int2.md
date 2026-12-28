INTEGRATED 8744bceb

# The second integration of the packs: gates 4, 5, 6b, the search fixes and main

The branch `claude/pack-int2`. All pack code is behind the cargo feature `test-next-format`, as before.

| mode | passed | failed | ignored |
|---|---|---|---|
| plain | 1,140 | 2 | 63 |
| `--features pieces-off-default` | 1,140 | 2 | 63 |
| `--features test-next-format` | 1,222 | 2 | 63 |
| both features | 1,222 | 2 | 63 |
| `magpie-server` | 540 | 0 | 88 |

- **The 2 failures** are the same in each core mode, and known: `a_cleanup_that_fails_does_not_hide_the_cause` and `check_only_reads_and_every_command_removes_a_leftover` of `tests/upgrade.rs`. They fail for the user root.
- **The pack tests:** 149 pass, 0 fail, in both modes of the test format (17 files `tests/pack_*.rs`).
- **One red thing is left**, from gate 5 alone: the two bindings do not compile with the test format. See "A failure of one branch alone".

## How the tests ran

```sh
cargo test --release --no-fail-fast -p magpiedb [--features ..] -- --test-threads=4
cargo test --release --no-fail-fast -p magpie-server -- --skip the_flags_of_the_login_are_checked
```

- One cloud machine, 4 CPUs, as root, Linux. One run after the other. Counts, no times.
- The two modes of the test format have `--target-dir target/test-feature-test-next-format`.
- The code is that of `b9e128e4`. The commit after it, `8744bceb`, changes three pages and no code.
- **The server:** one test waits for ever as root and is left out with `--skip` (gate 5 found it). The S3 tests print SKIPPED (86 lines): no MinIO here. That is not a pass.
- **Not run:** the Node and Python packages, `bench/magpie/run.sh`, any Mac, any timed run.

## What is joined

| branch | head | what it holds |
|---|---|---|
| `claude/pack-gate6b` (the start) | `3435c178` | a filter with a text in a store with packs |
| `claude/pack-gate5` | `8e453312` | the pack job and the publish |
| `claude/pack-gate4` | `84cf9568` | the frames that a reader keeps |
| `claude/pack-search-fixes` | `ce0e8c0a` | the fixes of the search inside packs |
| `origin/main` | `b33b601a` | 104 commits since the base of the gates |

- The common base of the three gates is `0c8107fce` (`claude/pack-int`).
- **Gate 6b did not hold all of the search fixes.** Its last two commits were missing: `1aaf65b8` (the planted bugs, one test line) and `ce0e8c0a` (its report). They are merged, with no conflict.
- A second fetch before stage 2 found no new commit on gate 4, 5, 6b or main.

## The conflicts of the three gates (stage 1)

| merge | file | both sides | how it is resolved |
|---|---|---|---|
| gate 5 | `crates/core/AGENTS.md` | each side added a page to the list of pack pages | both stay: job (gate 5), search (6a), store search (6b) |
| gate 4 | `crates/core/AGENTS.md` | gate 4 added its page to the same list | all pages stay, in the order of the gates |
| gate 4 | `src/query.rs` | one `use` line: `At` (search), `Frames` and `CALL_FRAMES` (pages) | one line with all four names |
| gate 4 | `src/store.rs`, `testing` | gate 5: the test doors of the job; gate 4: `read_packed`, `KEPT_FRAMES` | all stay; the comment of `publish_wrong` is the one of gate 5 |

Git joined every other file by itself. `store.rs` and `store/delete.rs` changed on both sides of the first merge, in other places.

## The merge of `origin/main`

**Why it was hard.** main reads stored text in a new way. A span is read in its block (`stored.rs`: `Stored`, `Parts`). `get_trace` is `owners::read_trace`. `Texts::need`, `keep_own` and `of_trace` are gone. The packs had their reads in the old way.

**The rule taken:** the structure of main, and every read of a packed span moved onto it. No reader of main lost a line, and no behaviour of a gate.

| file | both sides | how it is resolved |
|---|---|---|
| `src/owners.rs` | main: `Owners`, `texts_of`, `exact`, `read_trace`. Packs: `packed`, `packed_texts`, frames | `Texts::new` takes `Owners` and the packs. `texts_of` gives both texts of a packed row, so `exact` and `SpanReader` read it |
| `src/owners.rs`, `read_trace` | main: one pass over the documents of a trace. Packs: packed spans by pack and row | the live spans as main reads them, then the packed ones by pack and row. Each frame is unpacked once |
| `src/query.rs`, `count` | main: the ask scope of a text. Packs: the packs of the snapshot | both |
| `src/query.rs`, a page | main: `Stored` and `Parts`. Packs: no document is read for a packed span | both: the packed rows after the live ones |
| `src/query.rs`, `stored_texts` | main: a closure `starts` in document order. Packs: packed rows by pack and row | `starts` sorts by `Texts::place`: live first, then pack and row |
| `src/query.rs`, copies of a page | main: `texts.exact`. Packs: the frames go on to the previews | `exact`, and the frames are handed on |
| `src/export.rs` | main: `SpanReader` with no readers of its own, `blocks`. Packs: `place`, `back`, the packs | all of it |
| `src/store.rs` | main: `readers()`, `reload_changed`, `exact`. Packs: the packs of the commit, `show()` | both in each of the 5 places |
| `scan.rs`, `scan_reference.rs`, `why/read.rs`, `query/list_reference.rs` | main: `Owners::Commit`. Packs: one more argument | both |
| `tests/model.rs` | one option line each | both lines |
| `docs/PLAN.md` | main: rows D738, D739 and three sections. Packs: the section of gate 3 | the rows and sections of main, then gate 3 |

**Three changes outside a conflict**, which the merge needed to compile or to keep a rule:

- `src/stored.rs`: `Parts::has_text`. A packed document with a text of its own is refused (rule I4). The old check read the document; the new readers have `Parts` only.
- `src/store/pack_job.rs`: the job reads with `Owners::Commit`. `keep_few_stores` is gone on main: the unpacked blocks are those of the searcher, with one limit (D721).
- `tests/model.rs`: one new `Cfg` of main gets `packs: false`.

**What changed for a reader of a packed span.** `get_trace` of a damaged trace can name another damage first: the live spans are read before the packed ones. With copies, `SpanReader` reads a document twice, as on main. The kept frames give the row the second time.

## What the join broke, and the repair

| what | why | the repair |
|---|---|---|
| `step_12_a_text_condition_does_not_read_a_packed_span_yet` (`tests/pack_job.rs`) failed | gate 5 held the state before gate 6b: a text finds no packed span | now `step_12_a_text_condition_reads_a_packed_span`: each kind of text, inside `not` too, gives the count of the control |
| `docs/agents/check-split.py` failed: the root `AGENTS.md` had 12,361 bytes, limit 12,288 | main made one step longer, the packs added a row | the row of the pack is out. The row of the engine leads to `crates/core/AGENTS.md`, which names every pack page |
| two pack pages named `Texts::of_trace` and `Texts::need` | main removed them | the pages say `read_trace` |

`docs/agents/check-split.py` and `docs/agents/check-walls.py` pass.

## A failure of one branch alone

**Gate 5: the bindings do not compile with the test format.** `cargo check --workspace --all-targets --features test-next-format` fails in `bindings/node/src/lib.rs:369` and `bindings/python/src/lib.rs:308`. Both name every field of `Options`, and gate 5 adds `pack_after` behind the feature.

- Without the feature the whole workspace compiles.
- With the feature and `--exclude magpie-node --exclude magpie-python` it compiles.
- Not repaired here: the join did not make it. A binding cannot see a feature of the core, so the builder of gate 5 must decide how.

## `pack-trial/` stays

The task: remove it if no build, test or doc of the product needs it. One thing needs it, so it is not removed.

- **No build:** it is no member of the workspace.
- **No test at run time:** the tests read the files of `testdata/packs/`. They name the trial in comments only.
- **One script needs it:** `testdata/packs/make.py` imports `pack-trial/writer.py` and runs `pack-trial/spec.py`. It makes the pack files of `tests/pack_read.rs` again. `docs/agents/commands.md` gives the command.
- **Pages name it:** `pack-design.md` (the second reader and writer), `agent-pack.md`, `agent-pack-write.md`, `agent-pack-search.md`. `pack-join.md` says that it leaves before a merge to `main`.

**For the merge to main:** move `writer.py`, `spec.py` and what they import next to `make.py`. Then the folder can go.

## The tests of the two reviews

Taken as test files, with the tests that pass:

| file | from | tests |
|---|---|---|
| `tests/pack_pages_review.rs` | `review/pack-gate4-tests.patch` | `hard_texts_are_those_of_the_control`, `readers_next_to_publishes` |
| `tests/pack_job_review.rs` | `review/pack-gate5-probes.patch` | `review_a_stop_between_the_two_commits_after_a_publish` (with its child), `review_small_pages_over_a_store_with_packed_and_live_traces`, `review_a_load_with_groups_and_drops_next_to_the_thread_of_the_jobs` |

One line changed: a `BulkLimits` of the gate 5 file gets the field `pieces_bytes` of main.

Left out, because each shows an open finding:

| probe | finding | why it is out |
|---|---|---|
| `copies_in_one_pack`, `copies_in_two_packs`, `one_copy_packed_one_live` | gate 4: 1, 2, 3 | they only print which reader opens a frame twice. Nothing is asserted |
| `review_a_store_with_enough_quiet_text_is_never_packed` | gate 5: F1 | it fails while F1 is open |
| `review_each_failed_job_leaves_its_segment_in_the_index_folder`, `review_a_job_with_too_little_text_leaves_files` | gate 5: F2 | they show the files that stay |
| `review_a_full_disk_in_the_job` | gate 5: F5 | it needs a small volume that is mounted by hand. Without it the test does nothing |
| `review_spans_with_little_text_are_read_and_never_packed` | gate 5: F7 | it fails while F7 is open |

The probes that fail were not run here: the review says so, and nothing in their code changed.

## With the feature off, the bytes of `origin/main`

`results/pack-gate3/bytes.sh <scratch folder> origin/main`, on `8744bceb`. The result is `results/pack-int2/bytes.txt`: **the same**.

**How it checks.** One made-up input is written by a normal release build of `origin/main` (`b33b601a`) and by one of this tree, with pieces on and with pieces off. This tree writes it twice, so that a difference of two runs of one build cannot hide.

- 27 of 27 segment files of the span index are the same byte for byte (SHA-256), with pieces on and with pieces off.
- Both payloads of `meta.json` and the names of all 58 files are the same.
- The answers are the same: 2,137,398 bytes (every trace, session and span).
- **The limit:** the segment files of `traces/` are compared by kind and count only. Two runs of one build differ there (gate 3). One input, one machine.

## The open SHOULD findings of the reviews

Nothing of this is repaired here. The reviews are on `claude/review-pack-gate4` (of `8be60aa`) and `claude/review-pack-gate5` (of `2aeb5440`). Both say GO ON, with no MUST FIX.

**Gate 4** (`review/pack-gate4.md`):

| # | finding |
|---|---|
| 5 | The stop rule of the gate is a time, and no time exists. A page of 50 spans of 50 runs must be timed on a quiet machine, before gate 7 builds on it |
| 6 | No test of the gate asks a preview of a packed span over 1,000 characters. The test of the review does, and it is in the tree now (`pack_pages_review.rs`). The review also asks for such sizes in `pack_pages.rs` |
| 7 | The bound of 4 MiB a call is tested for a page and an export only: not for `get_trace`, `map_spans`, the diff |
| 10 | The report was not finished (five counts). The builder wrote it after the review (`669c194a`, `84cf9568`): nobody has checked it against the finding |
| 1 | A page with copies in two packs opens 47 frames, 8 different. SHOULD for the report (say the size), LATER for the code |

**Gate 5** (`review/pack-gate5.md`):

| # | finding |
|---|---|
| F1 | A store with enough quiet text is never packed: the rule of D-pack-5-13 keeps only the count of the candidates |
| F2 | A job that does not publish leaves its segment in the index folder until the next commit or open |
| F3 | `Packer::recent` grows with every written trace, for ever, when no job asks. With `pack_after: None` too |
| F4 | The list of candidates holds every old document of the store, and the segment writer of the job has no limit of memory |
| F5 | The job asks for free disk once. Its spill is the whole text, and can take the volume under the reserve |
| F7 | Old spans with little text are read by every job and never packed: 524,288 rows come before 16 MiB |
| B10 | No test holds that the thread keeps `pack_after`: every test has `Duration::ZERO`. Six more planted bugs are not caught (B1, B4 to B8) |

The review of gate 5 wants F1 to F5, F7 and the test of B10 before `pack_after` is a public option (gate 10).

## What the next builders must know

- **A new reader of stored text** takes `Texts::new(fs, Owners::.., limit, counts, packs)`. With `Parts`, ask `texts_of` or `start`: both know a packed span. A reader that calls `Parts::text` alone gives an empty text for a packed span.
- **`tests/model.rs` still leaves text queries out** of the cases with packs (`asks_text` in `run_case` and `apply_delete`, the skip of `check_cut_needles`). The page of gate 5 asks gate 6b to remove them. Not done here: it is no conflict.
- **The race test of the jobs has no text query** (the same page). Not added here.
- **The compatibility number 15 names two formats** (gate 5, F8, LATER): the test format of main and the one with packs.
- **No time was measured**, and no real data set was read.

## The record of stage 1

`STAGE 1 PARTLY dba71e25b`: the three gates joined and compiled; the pack tests ran with 142 passed, 1 failed, 13 ignored. The one failure was the test of step 12 above. The two missing commits of the search fixes and the merge of main were named there for stage 2.
