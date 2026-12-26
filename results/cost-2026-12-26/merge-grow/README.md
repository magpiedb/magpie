# The grow rule of the merges (D703)

The merge rule now passes over the oldest segment of a merge that would give less than 1.5 times its documents (`crates/core/src/merge.rs`, `merge_run`).

- **old**: commit 145a3cb7. **both**: the new code. **spans**: the new code with `GROW_TRACES = false`, so `traces/` keeps the old rule.
- Machine: a cloud VM, 4 CPUs, 16 GB, Linux, shared with other work. The load average is in each row. Made-up text, one run for each number, except the queries (two).

## Bytes and CPU under a steady load (`live.py`, `live.jsonl`)

A commit each 0.5 s for 360 s. All sides get the same spans at the same time. MB sent to the disk (`write_bytes` of the process) and CPU seconds.

| store at the start | spans/s | old | both | spans |
|---|---:|---:|---:|---:|
| 20,000 spans | 2 | 1,133 MB, 27.0 s | 131 MB, 12.9 s | 132 MB, 12.8 s |
| 20,000 spans | 20 | 1,384 MB, 37.7 s | 199 MB, 20.7 s | 256 MB, 24.0 s |
| 20,000 spans | 200 | 1,424 MB, 72.4 s | 732 MB, 61.6 s | 819 MB, 67.7 s |
| 3,015,000 spans | 20 | 551 MB, 32.9 s | 210 MB, 20.8 s | 378 MB, 29.1 s |

Segments, average and max, in the same runs:

| store, spans/s | spans index: old, both | `traces/`: old, both, spans |
|---|---|---|
| 20,000, 2 | 4.2 (9), 6.3 (11) | 4.9 (8), 4.9 (7), 4.9 (8) |
| 20,000, 20 | 4.3 (9), 6.3 (11) | 4.0 (7), 5.6 (9), 4.1 (7) |
| 20,000, 200 | 6.9 (13), 7.3 (15) | 4.4 (8), 5.2 (10), 4.4 (9) |
| 3,015,000, 20 | 11.0 (14), 12.3 (17) | 14.0 (17), 15.5 (20), 14.1 (17) |

## S3 (`s3.py`, `s3.jsonl`)

20 spans/s for 360 s, a local MinIO behind a proxy that counts.

| | old | both | spans |
|---|---:|---:|---:|
| uploaded MB | 824.2 | 71.8 | 103.9 |
| PUT requests | 2,247 | 2,236 | 2,146 |
| GETs of a read-only server that starts, mean of 6 starts | 52 | 86 | 70 |

**The PUT count does not fall:** each merge still makes the same number of files, only smaller ones. The start of a reader needs more GETs, because there are more segments.

## Queries on 3 M spans while 20 spans/s come in (`queries.py`, `queries.jsonl`)

One side at a time, 240 s each, 716 to 839 rounds, in the order old, both, spans and then the other way round. Milliseconds, p50 / p95, first order then second.

| query | old | both | spans |
|---|---|---|---|
| **20 pages of traces** | 64.7 / 74.5, 59.4 / 71.9 | **85.8 / 105.9, 80.8 / 101.7** | 61.1 / 71.1, 67.1 / 74.8 |
| **list of errors** | 2.89 / 3.86, 2.63 / 3.58 | **3.20 / 4.30, 3.05 / 4.04** | 2.69 / 3.57, 2.99 / 3.84 |
| **phrase** | 4.7 / 218, 4.4 / 220 | **8.3 / 225, 7.9 / 218** | **7.9 / 219, 8.5 / 229** |
| contains | 17.6 / 33.6, 16.5 / 34.7 | 19.2 / 38.3, 18.3 / 36.9 | 18.0 / 36.1, 19.4 / 38.1 |
| contains, count | 75.3 / 107.3, 74.2 / 103.0 | 80.3 / 110.6, 78.3 / 107.5 | 78.2 / 105.6, 81.3 / 113.8 |
| word | 1.97 / 8.36, 1.70 / 7.99 | 2.11 / 8.32, 1.96 / 7.45 | 1.98 / 7.56, 2.21 / 9.04 |
| list of traces | 2.97 / 3.90, 2.60 / 3.58 | 2.35 / 3.28, 2.15 / 3.05 | 2.66 / 3.63, 3.00 / 3.79 |
| newest spans | 1.77 / 4.83, 1.55 / 4.57 | 1.39 / 4.30, 1.26 / 3.51 | 1.28 / 3.39, 1.39 / 3.72 |

The other six queries differ by less than the two runs of one side do.

- **Slower with both:** 20 pages by 33% to 36%, the list of errors by 11% to 16%. With `spans` these two are as before.
- **Slower with both and with spans:** the phrase (p50 1.7 to 2 times, p95 about the same; the cause is not known), `contains` by 2% to 17%, its count by 4% to 10%, a word by 1% to 30%.
- **Faster:** the newest spans, and with both the list of traces by 17% to 21%.

## How long a deleted span stays on the disk with no purge (`deleted.rs`, `deleted.jsonl`)

A store of 20,000 spans, then small commits. Each 10th commit deletes one trace by chance. One commit stands for 0.5 s: the test runs faster than a server. "Gone" is when the segment that held the spans goes.

| spans/s, time | side | gone: number, p50, max | still there at the end: number, longest |
|---|---|---|---|
| 2, 60 min | old | 669, 4 s, 12.5 s | 0 |
| 2, 60 min | **new** | 87, 228.5 s, 1,062.5 s | **582, 3,600 s** |
| 20, 60 min | old | 344, 5.5 s, 138 s | 353, 1,990 s |
| 20, 60 min | new | 476, 319 s, 1,082.5 s | 221, 1,280 s |
| 200, 30 min | old | 297, 249.5 s, 944.5 s | 62, 315 s |
| 200, 30 min | new | 201, 103.5 s, 663.5 s | 158, 865 s |

- **Longer with few spans.** At 2 spans/s a segment of 20,000 spans waits for 10,000 new ones: 83 minutes by arithmetic. The old rule wrote it again every few seconds. It never gave a limit either: it left a segment alone from 47,000 spans on.
- A segment with more than 30% deleted goes as fast as before: 3.0 s and 5.0 s, before 6.0 s and 5.0 s (`large_delete_first`).
- `purge_deleted` takes everything off the disk at once, as before.

## Do two segments cover the same time? (`overlap.py`, `overlap.jsonl`, `scale-6m-segments.json`)

- **Spans, live load of 20 and 200 spans/s:** 1.0 segments cover one moment, never 2, on all sides.
- **`traces/`, the same load:** 1.01 on all sides.
- **`traces/`, with one trace that started long ago and still gets spans:** 1.20 old, **2.07 both**, 1.08 spans. Each commit writes its summary again, so each small segment covers all the time since its start, until a merge.
- **A load of 6 M spans of 1 KB** (`magpie-scale run`, then `segments`): old and new are equal. Spans: 80 segments, 1.025. `traces/`: 13 segments, 1.0. The 1.025 is not from this change.

## The planted bugs

Each was put into a copy of the code; the tests of `merge.rs` that failed:

| bug | tests that fail |
|---|---|
| none | 0 of 26 |
| passes over the biggest segment | `commits_in_bursts_do_not_pile_up_segments` (2,479 segments, now 25), `the_grow_rule_passes_over_one_large_old_segment_and_never_over_a_dead_one`, `a_purge_plans_the_second_step_too` |
| no exception for a `dead` segment | `the_grow_rule_passes_over_one_large_old_segment_and_never_over_a_dead_one` |
| the rule also in `join_among` | `the_merges_after_a_load` |
| no rule | `small_commits_do_not_write_a_growing_segment_again_and_again` and 3 more |
| not in `purge_plan` | `a_purge_follows_the_grow_rule` |

## Run it again

```sh
# about a minute, the old binary against the new one
python3 live.py /tmp/grow-work 20 40 old=<magpie-server> new=<magpie-server>
python3 big.py <magpie-server> <new store> 3000000       # 10 minutes, 10 GB free for a time, 2.7 GB in the end
STORE=<that store> python3 live.py <work folder on the same disk> 20 360 old=... new=...
python3 queries.py <that store> <work folder on the same disk> 20 240 old=... new=...
python3 s3.py <minio> <work folder> 20 360 old=... new=...
OLD_TRACE=1 python3 overlap.py <work folder> 200 150 <magpie-scale> old=... new=...
```

## Limits

- One machine, made-up text. Loads of 6 minutes, not of days.
- In the runs of `live.py` and `s3.py` one trace of the load had the id of a trace of the first store, the same on all sides. `overlap.py` found it; it is fixed in `lib.py` (`OLD_TRACE`).
- The first runs of `live.py` and `deleted.rs` ran next to tests and builds: their CPU seconds are from a busy machine. The runs on 3 M spans, the queries and S3 had a load average under 3 after the start.
- Not measured: many tenants, a load with pieces on, and the time of queries on S3.
