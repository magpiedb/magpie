# New readers after a commit: only what is new is opened

What: the work of a commit of one span in a store with many finished segments, before (83d9ad6f) and after the change. After each commit the store makes new readers. They opened every segment again. Now they keep the segments that did not change.

| segments opened by the readers after one commit | before | after |
|---|---:|---:|
| 8 finished span segments (test `commit_cost.rs`, spans and traces) | 18 | 2 to 4 |

It is more than 1, because the traces index replaces its commit record and its sums at each commit. So one more segment there has a new delete.

Times of a commit, the middle of 7 runs (8 and 71 segments) or 3 runs (300 and 753):

| finished segments | new readers, spans | new readers, traces | CPU time of the program (user) | time on the clock |
|---:|---:|---:|---:|---:|
| 8 | 0.55 → 0.37 ms | 0.38 → 0.32 ms | 14.5 → 14.3 ms | 11.9 → 11.9 ms |
| 71 | 1.70 → 0.71 ms | 0.47 → 0.36 ms | 24.9 → 23.3 ms | 13.6 → 13.7 ms |
| 300 | 5.19 → 1.47 ms | 0.47 → 0.36 ms | 24.4 → 20.4 ms | 16.2 → 11.9 ms |
| 753 | 13.0 → 3.3 ms | 0.60 → 0.37 ms | 42.7 → 30.8 ms | 30.8 → 19.6 ms |

- With 8 and 71 segments the whole commit shows no win on the clock: the ranges overlap. With 300 and 753 they do not overlap.
- Instructions of a commit (callgrind): 72.4 → 71.1 million with 8 segments, 156.3 → 149.9 million with 71.
- One segment costs about 17 us to open here. F140 says 57 to 94 us, on another machine and with other data.

Files:

- `measure.txt`: the raw lines and tables of the run on GitHub (4 CPUs, Linux). `../measure.rs` and `../run.py` made it. The code of that run and the code of the commit differ in the place of one test counter.
- `plants.txt`: three bugs put in on purpose (`../plants.py`); the tests fail with each.
- `tests.txt`: the test suites and the crash test, with the link of the run.

Limits: one kind of machine, a shared one; made-up spans, small segments; no write log (`Durability::None`), so no disk flush is in the times. Not measured: macOS, a folder on a slow disk, a server with real traffic.
