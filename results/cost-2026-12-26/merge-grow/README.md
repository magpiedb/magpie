# The grow rule of the merges (D703)

The merge rule passes over the oldest segment of a merge that would give less than 1.5 times its documents (`crates/core/src/merge.rs`, `merge_run`). Never over a segment with a deleted span. In the span index only: `traces/` keeps the old rule (`GROW_TRACES = false`).

- **old**: commit 145a3cb7. **new**: commit 56b96243.
- Machine: a cloud VM, 4 CPUs, 16 GB, Linux. Made-up text, one run for each number, except the queries (two).
- The runs of servers (`live`, `s3`, `queries`) had the machine alone: load average under 1.3, in each row. The runs that count commits (`deleted`, `twice`, `phrase`) ran next to tests and builds: use their counts, not their times.

## Gains and losses

| what | old | new |
|---|---|---|
| to the disk, 2 / 20 / 200 spans/s, 6 minutes | 1,084 / 1,385 / 1,486 MB | 138 / 247 / 848 MB |
| CPU of the same runs | 25.3 / 37.5 / 67.1 s | 12.6 / 23.5 / 60.6 s |
| the same on 3 M spans, 20 spans/s | 541 MB, 30.3 s | 397 MB, 26.1 s |
| uploaded to S3, 20 spans/s | 824.0 MB, 2,152 PUTs | 107.1 MB, 1,929 PUTs |
| deleted spans on the disk | seconds with few new spans | the same (table below) |
| **each span written twice, 20 spans/s** | 1,456 MB, 75.3 s | **1,454 MB, 75.5 s: no gain** |
| **span segments, average, 20 spans/s** | 4.1 | **6.3** |
| **phrase, p50** | 4.1, 3.3 ms | **6.8, 6.9 ms** |
| **contains, p50; its count, p50** | 14.0, 12.6; 71.4, 68.8 ms | **14.8, 15.0; 75.8, 76.2 ms** |
| **GETs of a reader that starts, mean of 6** | 45 | **63** |
| 20 pages, list of errors, overlap in `traces/` | | as before |

## Bytes and CPU under a steady load (`live.py`, `live.jsonl`)

A commit each 0.5 s for 360 s. Both sides get the same spans at the same time. MB sent to the disk (`write_bytes` of the process) and CPU seconds.

| store at the start | spans/s | old | new |
|---|---:|---:|---:|
| 20,000 spans | 2 | 1,084 MB, 25.3 s | 138 MB, 12.6 s |
| 20,000 spans | 20 | 1,385 MB, 37.5 s | 247 MB, 23.5 s |
| 20,000 spans | 200 | 1,486 MB, 67.1 s | 848 MB, 60.6 s |
| 3,015,000 spans | 20 | 541 MB, 30.3 s | 397 MB, 26.1 s |
| 20,000 spans, each span twice (10 s apart) | 20 | 1,456 MB, 75.3 s | 1,454 MB, 75.5 s |

| segments, average (max) | spans index: old, new | `traces/`: old, new |
|---|---|---|
| 20,000, 2 | 4.0 (7), 6.3 (11) | 5.0 (7), 5.2 (7) |
| 20,000, 20 | 4.1 (8), 6.3 (11) | 4.0 (7), 4.1 (7) |
| 20,000, 200 | 5.7 (12), 6.4 (12) | 4.0 (7), 4.0 (7) |
| 3,015,000, 20 | 11.0 (14), 12.2 (17) | 14.1 (17), 14.1 (17) |

## Each span written twice: little or no gain (`twice.rs`, `twice.jsonl`)

A span that comes at its start and again at its end replaces the first version: a deleted document. The merge that takes the large segment also takes spans that have not ended. When they end, the segment has deleted documents again, and the next merge takes it again. The rule cannot tell an old version from a deleted span.

One hour, counted in commits, all bytes that the process wrote (MB). The store starts with one segment of 20,000 spans with nothing deleted.

| spans/s | start to end | old | new | less |
|---|---|---:|---:|---:|
| 20 | once | 9,509 | 3,184 | 67% |
| 20 | 2 s | 9,545 | 8,419 | 12% |
| 20 | 10 s | 9,597 | 8,469 | 12% |
| 20 | 60 s | 9,486 | 8,337 | 12% |
| 2 | once | 11,062 | 1,296 | 88% |
| 2 | 10 s | 10,939 | 2,750 | 75% |

- **The gain of the last rows is of the start only.** It lasts until a merge joins the large clean segment with new spans. In the run of `live.py` the store started with three segments: the first merge joined them with new spans, and there was no gain at all.
- It is never worse than before in these runs.

## S3 (`s3.py`, `s3.jsonl`)

20 spans/s for 360 s, a local MinIO behind a proxy that counts.

| | old | new |
|---|---:|---:|
| uploaded MB | 824.0 | 107.1 |
| PUT requests | 2,152 | 1,929 |
| GETs of a read-only server that starts, mean of 6 starts (range) | 45 (32 to 58) | 63 (25 to 122) |
| MB of such a start, mean | 1.3 | 2.8 |

**The PUT count falls by 10% only:** each merge still makes the same number of files, but smaller ones.

## How long a deleted span stays on the disk with no purge (`deleted.rs`, `deleted.jsonl`)

A store of 20,000 spans, then small commits. Each 10th commit deletes one trace by chance. One commit stands for 0.5 s. "Gone" is when the segment that held the spans goes.

| spans/s, time | side | gone: number, p50, max | still there at the end: number, longest |
|---|---|---|---|
| 2, 60 min | old | 669, 1.5 s, 3.0 s | 0 |
| 2, 60 min | new | 669, 1.0 s, 3.0 s | 0 |
| 20, 60 min | old | 629, 10.0 s, 1,720.5 s | 68, 355 s |
| 20, 60 min | new | 629, 5.5 s, 1,720.5 s | 68, 355 s |
| 200, 30 min | old | 287, 240.5 s, 906.0 s | 72, 375 s |
| 200, 30 min | new | 331, 276.0 s, 1,096.0 s | 28, 140 s |

- **At 2 and 20 spans/s as before or faster.** At 200 the p50 is 15% and the max 21% longer, and fewer are left at the end: the merges of large segments come at other moments.
- Without the exception, 582 of 669 were still there after an hour at 2 spans/s: `deleted-no-exception.jsonl`, the first run, with the `deleted.rs` that saw a merge one commit late.
- The two sides never had a fixed limit: a segment of more than about 47,000 spans waits for neighbours of its size, or for a purge.
- These numbers differ from the first version of this page: `deleted.rs` now waits until each merge has ended. Before, it saw a merge one commit late.
- **`traces/`:** a summary holds previews of the input and the output (up to 200 characters each). It keeps the old rule, so the summary of a deleted trace goes as before. That was not timed apart.

## Queries on 3 M spans while 20 spans/s come in (`queries.py`, `queries.jsonl`)

One side at a time, 240 s each, 881 to 965 rounds, in the order old, new and then new, old. Milliseconds, p50 / p95, first order then second.

| query | old | new |
|---|---|---|
| **phrase** | 4.14 / 208.6, 3.34 / 200.9 | **6.82 / 206.1, 6.92 / 206.2** |
| **contains** | 14.0 / 31.0, 12.6 / 28.1 | **14.8 / 32.3, 15.0 / 32.1** |
| **contains, count** | 71.4 / 79.2, 68.8 / 75.0 | **75.8 / 83.6, 76.2 / 83.8** |
| word | 1.51 / 7.10, 1.36 / 6.41 | 1.59 / 6.27, 1.58 / 6.52 |
| 20 pages of traces | 53.5 / 66.2, 46.9 / 56.0 | 51.7 / 62.2, 51.4 / 59.8 |
| list of errors | 2.41 / 3.41, 2.16 / 2.83 | 2.35 / 3.14, 2.34 / 3.12 |
| list of traces | 2.36 / 3.36, 2.06 / 2.72 | 2.27 / 3.11, 2.27 / 3.11 |
| newest spans | 1.31 / 3.93, 1.21 / 3.44 | 1.09 / 3.28, 1.06 / 2.49 |

- The second run of old was the fastest in nearly all rows, also in those of `traces/`, which this change does not touch. So 10% is the noise between two runs.
- **Slower:** the phrase (p50 1.6 to 2.1 times), and by 6% to 19% `contains` and its count. **Faster:** the newest spans, by 12% to 17%.

## Why the phrase is slower (`phrase.py`, `phrase.rs`, `phrase.jsonl`)

A list of the newest 50 searches the segments from the newest on, in rounds of 1, 2, 4 and 8 segments (`top_by_time` in `query.rs`). It stops after the round that has the 50 rows. This phrase is in about 1 of 27 spans, so it needs about the newest 1,350.

The same 480 commits on both sides, one search after each:

| segments searched | searches, old | searches, new | average, old | average, new |
|---|---:|---:|---|---|
| 3 | 121 | 29 | 2.1 ms, 11,800 spans | 1.6 ms, 5,800 spans |
| 7 | 274 | 265 | 5.8 ms, 53,300 spans | 6.0 ms, 47,600 spans |
| 14 or 15 | 85 | 186 | 250 ms, 3.0 M spans | 147 ms, 1.7 M spans |

- **A round costs the same on both sides.** The new rule leaves 2 to 4 more small segments at the new end, so the search ends less often after 3 segments and more often after 15.
- **The price is in the last segments of a round, which nobody needs.** When the rows end in the 8th segment, the round also searches the 7 after it: all 3 M spans. The old rule does this too, in 18% of the searches; the new one in 39%.
- The mean of all 480 searches is 48 ms (old) and 60 ms (new), on a busy machine.
- **Not fixed here.** In the merge rule the only fix is fewer small segments, which gives the gain back. The fix is in `top_by_time`: a round that also looks at the size of the segments. That would help the old rule as much.

## Do two segments cover the same time? (an earlier run: `overlap.py`, `overlap.jsonl`, `scale-6m-segments.json`)

The sides there: `both` had the rule in both indexes, `spans` in the span index only, as the final code.

- **Spans, live load of 20 and 200 spans/s:** 1.0 segments cover one moment, never 2, on all sides.
- **`traces/`, the same load:** 1.01 on all sides.
- **`traces/`, with one trace that started long ago and still gets spans:** 1.20 old, **2.07 both**, 1.08 spans. Each commit writes its summary again, so each small segment covers all the time since its start, until a merge.
- **A load of 6 M spans of 1 KB** (`magpie-scale run`, then `segments`): old and new are equal. Spans: 80 segments, 1.025. `traces/`: 13 segments, 1.0. The 1.025 is not from this change.

## The planted bugs

Each was put into a copy of the code. The tests that failed, of 26 in `merge.rs` and `a_deleted_span_leaves_the_disk_with_few_new_spans` in `tests/delete.rs`:

| bug | tests that fail |
|---|---|
| none | 0 |
| no exception for a deleted span | `the_grow_rule_passes_over_one_large_old_segment_and_never_over_a_deleted_span`, `a_deleted_span_leaves_the_disk_with_few_new_spans` |
| the exception only from 30% deleted on | the same two |
| passes over the biggest segment | `commits_in_bursts_do_not_pile_up_segments` (2,479 segments, not 25: `bursts.txt`) and 2 more |
| the rule also in `join_among` | `the_merges_after_a_load` and 1 more |
| no rule | `small_commits_do_not_write_a_growing_segment_again_and_again` and 4 more |
| not in `purge_plan` | `a_purge_follows_the_grow_rule` |
| `purge_plan` does not clear `take` | **none: no test covers it** |

With `GROW_TRACES = true` the 26 tests also pass; they then check `traces/` too.

## Run it again

```sh
# about a minute, the old binary against the new one
python3 live.py /tmp/grow-work 20 40 old=<magpie-server> new=<magpie-server>
TWICE=10 python3 live.py <work folder> 20 360 old=... new=...   # each span at its start and 10 s later
python3 big.py <magpie-server> <new store> 3000000       # 10 minutes, 10 GB free for a time, 2.7 GB in the end
STORE=<that store> python3 live.py <work folder on the same disk> 20 360 old=... new=...
python3 queries.py <that store> <work folder on the same disk> 20 240 old=... new=...
python3 phrase.py <that store> <work folder on the same disk> 480 old=<example phrase> new=<example phrase>
python3 s3.py <minio> <work folder> 20 360 old=... new=...
OLD_TRACE=1 python3 overlap.py <work folder> 200 150 <magpie-scale> old=... new=...
```

`deleted.rs`, `twice.rs` and `phrase.rs` say at their top how to build them.

## Limits

- One machine, made-up text. Loads of 6 minutes, or of an hour counted in commits, not of days.
- `overlap.jsonl` and `scale-6m-segments.json` are from the version before the exception. They were not run again.
- Not measured: many tenants, a load with pieces on, and the time of queries on S3.
