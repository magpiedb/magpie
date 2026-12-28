# New readers after a commit: only what is new is opened

What: the work of a commit of one span in a store with many finished segments, before and after the change. After each commit the store makes new readers. They opened every segment again. Now they keep the segments that did not change.

Measured on the main of 2026-12-28 (0bd5615a). "Before" is the same code with the old `reload` in its three places. For each commit, the middle of 7 runs (8 and 71 segments) or 3 runs (300 and 753):

| finished segments | segments opened, before | now | instructions, before | now |
|---:|---:|---:|---:|---:|
| 8 | 19.8 | 3.3 | 55.9 million | 54.6 million |
| 71 | 85.9 | 3.2 | 140.4 million | 132.5 million |
| 300 | 313.1 | 3.3 | 113.1 million | 86.9 million |
| 753 | 768.7 | 3.3 | 219.4 million | 154.5 million |

- The count no longer grows with the store. It is more than 1, because the traces index replaces its commit record and its sums at each commit, so one more segment there has a new delete.
- The instructions are of one long run less one short run (callgrind). Compare them in a row, not between rows: why 71 segments need more than 300 was not looked at.

## The times of the first measurement: a direction, no result

From 2026-12-27, before (83d9ad6f) and after, on a shared machine of GitHub. A time counts only from a quiet machine, and there it was not measured.

The middle of 7 runs (8 and 71 segments) or 3 runs (300 and 753):

| finished segments | new readers, spans | new readers, traces | CPU time of the program (user) | time on the clock |
|---:|---:|---:|---:|---:|
| 8 | 0.55 → 0.37 ms | 0.38 → 0.32 ms | 14.5 → 14.3 ms | 11.9 → 11.9 ms |
| 71 | 1.70 → 0.71 ms | 0.47 → 0.36 ms | 24.9 → 23.3 ms | 13.6 → 13.7 ms |
| 300 | 5.19 → 1.47 ms | 0.47 → 0.36 ms | 24.4 → 20.4 ms | 16.2 → 11.9 ms |
| 753 | 13.0 → 3.3 ms | 0.60 → 0.37 ms | 42.7 → 30.8 ms | 30.8 → 19.6 ms |

With 8 and 71 segments the whole commit shows no win on the clock: the ranges overlap. With 300 and 753 they do not overlap.

## Files

- `measure-main.txt`: the raw lines of the counts on the main of 2026-12-28. In words: F225 in `docs/FINDINGS.md`.
- `packed-300-runs.txt`: 300 runs of `every_postings_file_is_packed_and_reads_back` on main and on this change, 10 at a time: 0 failed on each.
- `measure.txt`: the raw lines and tables of the first run on GitHub (4 CPUs, Linux). `../measure.rs` and `../run.py` made it. The code of that run and the code of the commit differ in the place of one test counter.
- `plants.txt`: three bugs put in on purpose (`../plants.py`); the tests fail with each.
- `tests.txt`: the test suites and the crash test, with the link of the run.

Limits: one kind of machine, a shared one; made-up spans, small segments; no write log (`Durability::None`), so no disk flush is in the times. Not measured: macOS, a folder on a slow disk, a server with real traffic.
