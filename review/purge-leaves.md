FIX DONE adb2e23a

# A purge leaves files of an old segment

Branch `claude/fix-purge-leaves`, from `origin/main` e40d0230. One Linux machine, 4 cores, 15 GB. Made-up texts only. No timed run.

## Counts before

The test of the reviewer as it was (a look 500 ms after the purge, span index only), on `origin/main` e40d0230:

| Build | Purges that left a file | With no commit before the delete |
|---|---|---|
| normal | 127 of 800 | 69 |
| `--features pieces-off-default` | 134 of 800 | 67 |

Command: `cargo test --release -p magpiedb --test purge_leaves -- --nocapture`, at commit b898c84b.

## Which files, and what they hold

A scratch test planted the word `zqxjkvwpfy` in the input of one deleted trace. It ran 200 purges and 20 left files. All were in the span index, none in `traces/`.

| What was left | In how many of 20 | Has the planted word |
|---|---|---|
| The old segment, with its `.del` file (7 files) | 15 | yes, in all 15 |
| The new segment of the merge that lost (4 to 6 files) | 20 | no, in the 17 that could be read |

The word was looked up in the term dictionary of `input`, in a copy of the left files opened with `internals::open_index`. So the packed files were read through the store's own reader, not as raw bytes.

Three new segments could not be read: the merge was still writing them at the first look. With and without a commit before the delete: both halves fail alike.

The new segment had no deleted word in this test, because its merge began after the delete. A merge that began before a delete copies the text that the delete then removes. That case was not built.

## The cause, with its proof

Trace lines in `segment_updater.rs` (start of a merge, end of a merge, each garbage collection with the segments still alive) gave this order in every bad purge of a run of 48 purges (7 bad):

1. The commit of the purge lets the merge rule start a merge of segment A.
2. The purge starts its own merge of A. Tantivy does not look if A is in a merge.
3. The merge of the purge ends first and is taken. Its garbage collection finds A still alive: the other merge holds it.
4. `purge_end` collects once more. A is still alive. The purge returns.
5. The other merge ends as not taken. `end_merge` of Tantivy 0.27 returns before its garbage collection.

So the files of A, and the new segment of the merge that lost, stayed with no collection to come. Lines of one case:

```
PL start merge ["35090091"]
PL start merge ["35090091"]
PL end merge ["35090091"] -> Some("20a65962"): ok
PL gc alive=["35090091", "a32fefb9", "20a65962"] deleted=Some([])
PL gc alive=["35090091", "a32fefb9", "20a65962"] deleted=Some([])
PL end merge ["35090091"] -> Some("a32fefb9"): LOST
```

A second, smaller hole showed in the same lines. A collection right after a lost merge still found its new segment alive: the merge thread held a `SegmentMeta` of it until it woke up.

Not the cause: a reader of the store. A reader holds no `SegmentMeta`, so it never stops the collection (`segment_reader.rs` has none). The directory of our layers (`disk.rs`) plays no part either.

## When the files went, before the repair (point 3)

Each line after the first was seen on 5 bad stores of the scratch test, the first on all 20:

| What happened next | Files left |
|---|---|
| 3 s with no call | all still there |
| `commit()` with no write | all still there |
| a write and `commit()` | 0 |
| `close()` | all still there |
| the next open by a writer | 0 |
| drop, then a read-only open | all still there |
| a second `purge_deleted` | 0 |

So: the next commit that has a write removed them, or the next open by a writer, or a second purge. A `close` did not. A store that stayed open with no write kept them for ever, and so did a closed store.

## The repair

Two places, both needed (planted bugs P1 to P3 below).

- Our Tantivy, `end_merge` (`segment_updater.rs`): a merge that is not taken collects the garbage too, in the same step, after every `SegmentMeta` of the merge is dropped. The step itself makes the meta that it gives back, so the merge thread holds none.
- The store, `Writer::purge_end` (`store/delete.rs`): it asks `IndexWriter::lost_merges` (new, our Tantivy) for both indexes. While a merge runs that holds a segment which is in no list, the answer is "ask again". Then one more collection, then the readers move, as before.

The wait is on the thread of the caller (`Store::purge_deleted` asks again after 1 to 50 ms). The writer thread goes on with the writes.

Why no lost merge comes after the look: only a purge starts a second merge of a segment, and it has waited for all its own merges. The merge rule never takes a segment that is in a merge.

## A reader that a user holds

An `Export` that began before the delete is such a reader. The purge does not wait for it and does not break it (`an_export_in_use_keeps_its_files_until_it_is_dropped`):

- The purge returns `Ok`, and the folder names no file of an old segment.
- The export gives all 40 spans of its commit, also the 5 deleted ones.
- The process holds the removed files until the export is dropped. On Linux their bytes stay on the disk until then.

The docs of `purge_deleted` say this now: drop every export before a purge that must be complete. A running query is the same case for its short time, and was in the docs.

## Counts after

The test is stricter now: it looks at once (no 500 ms), in both index folders, and for removed files that the process still holds open or mapped (`/proc/self/maps`, `/proc/self/fd`).

| Build | Purges that left or held a file |
|---|---|
| normal | 0 of 4,160 |
| `--features pieces-off-default` | 0 of 4,160 |

Command: `PURGE_LEAVES=520 cargo test --release -p magpiedb --test purge_leaves -- --nocapture`, at commit b7ebf972. The later commits changed a doc comment, tests and docs only.

`a_merge_that_lost_leaves_no_file` (`crates/tantivy/tests/magpie_changes.rs`) makes the two merges of one segment with Tantivy alone, 40 times, and reads the folder.

## Planted bugs

Each alone, in the repair of b7ebf972. `purge_leaves` ran 800 purges for each.

| # | The bug | Tantivy test | `purge_leaves` |
|---|---|---|---|
| P1 | `end_merge`: no collection after a merge that is not taken | fails | passes |
| P2 | `end_merge`: the merge thread holds the new `SegmentMeta` during the step | fails | fails, 17 of 800 |
| P3 | `purge_end`: no wait for the lost merges | not run | fails, 85 of 800 |
| P4 | `lost_merges`: only the traces index is asked | not run | fails, 82 of 800 |
| P5 | `schedule_lost_merges`: the test the wrong way round | passes | fails, 68 of 800 |
| P6 | `purge_end`: the readers are not loaded again | not run | fails, 800 of 800 |
| P7 | `purge_end`: the store's snapshot keeps the old searchers | not run | fails, 800 of 800 |
| P8 | `purge_deleted`: "ask again" is taken as the end | not run | fails, 96 of 800 |

P1 passes `purge_leaves` because the purge's own collection comes after the wait. The Tantivy test finds it.

## Other tests

At commit adb2e23a, Linux, as root. Both builds gave the same counts.

| Command | normal | `pieces-off-default` |
|---|---|---|
| `--test smoke --test model --test delete --test purge --test purge_leaves` | 66 passed, 0 failed | 66 passed, 0 failed |
| `cargo test --release --no-fail-fast -p magpiedb -- --test-threads=4` | 1,069 passed, 2 failed | 1,069 passed, 2 failed |

The 2 that fail are `a_cleanup_that_fails_does_not_hide_the_cause` and `check_only_reads_and_every_command_removes_a_leftover` of `tests/upgrade.rs`: the two that are known to fail for root.

Our Tantivy: `cargo test -p magpiedb-tantivy` 1,359 + 14 + 53 passed, 0 failed; the fail-point tests 5 passed.

## Text for `docs/FINDINGS.md`

```markdown
## F???. A purge returned while files with the deleted text were still in the folder; now it waits for them

**Status: MEASURED** (counts; no times). Date: 2026-12-28. Main at e40d0230, and the branch `claude/fix-purge-leaves`. One Linux machine, 4 cores.

**What was wrong.** `purge_deleted` returned `Ok` with `segments_with_deleted` 0, and files of a segment that no commit names were in the store folder. The old segment among them holds the text of the deleted traces.

| Build | Before | Now |
|---|---|---|
| normal | 127 of 800 purges | 0 of 4,160 |
| `pieces-off-default` | 134 of 800 purges | 0 of 4,160 |

**The cause.** The merge rule and the purge both merged one segment. Tantivy takes the merge that ends first. The other one kept the old files alive, and Tantivy 0.27 collected no garbage when it ended as not taken.

**How long they stayed.** Until the next commit with a write, the next open by a writer, or a second purge. Not after 3 s, not after a commit with no write, and not after `close`.

**The change (D???).** A merge that is not taken removes its files when it ends (change 21 of our Tantivy). A purge waits until no such merge runs, then collects once more.

**Tests.** `tests/purge_leaves.rs` (8 stores at once; it looks at once, in both indexes, and for removed files that the process holds) and `a_merge_that_lost_leaves_no_file` (our Tantivy). Eight planted bugs, each found.

**Limits.** Made-up spans, stores of 40 spans, Linux only. An `Export` that began before the delete keeps its files until it is dropped. A purge can now wait for a long merge that lost; that time was not measured.

**Run it.** `PURGE_LEAVES=520 cargo test --release -p magpiedb --test purge_leaves -- --nocapture`. For "before", the same at commit b898c84b (100 rounds).
```

## Line for the changelog, under Unreleased

```markdown
- **A purge now removes every file with deleted text before it returns.** Since 0.1.0, `purge_deleted` could return while such files were still in the store folder. They stayed until the next write was committed or a writer opened the store again; `close` did not remove them: [F???](docs/FINDINGS.md).
```

"Since 0.1.0" is measured: the first form of the test, on the release tags, left files in 102 of 800 purges on `v0.1.0` and in 100 of 800 on `v0.4.0`.

## What is NOT done

- No F and no D number: the texts say F??? and D???. `docs/FINDINGS.md`, `docs/PLAN.md` and `CHANGELOG.md` are not changed.
- Linux only. Not run on macOS or Windows. The macOS run of CI was not started. On Windows a mapped file cannot be removed: not looked at.
- The removed files that a process holds are only checked on Linux (`/proc`). Elsewhere that part of the test checks nothing.
- The wait for a lost merge has no time limit and was not measured. In a large store such a merge can run long, and the purge returns only after it. Tantivy 0.27 cannot stop a merge.
- The traces half of `lost_merges` has no test that fails without it: no left file was ever seen in `traces/` (0 of 20 bad purges). It stays for the promise.
- A merge that fails while it writes (a full disk) still leaves its part of a new segment until the next commit. Never seen to fail here, so not changed.
- The new segment of a lost merge that began BEFORE a delete would hold deleted text. The repair removes it like every other one, but no test builds that order.
- A read-only store in another process was not tested. The docs said before that it holds the old files until it moves on.
- Stores of 40 spans only, made-up text. No benchmark, no `bench/magpie/run.sh`.
- No review by another model yet, as the rule for a bug asks before a merge. Nothing is merged to `main`.
- No Linear ticket was read or written: the Linear tool did not connect in this session.
