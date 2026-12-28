# meta.json at a small commit: 0 whole reads, not 10

What: the work of a commit of one span, before (83d9ad6f) and after the change. `meta.json` lists the segments of an index, and it also holds the whole schema. A small commit made the schema from it 10 times, only to look at the segments. Now it reads the segments alone. And the merge rule is no longer asked about an empty list of uncommitted segments.

| for each commit | before | after |
|---|---:|---:|
| whole reads of `meta.json` | 10 | 0 |
| calls of the merge rule (test, spans and traces) | 4 + 4 | 2 + 2 |
| instructions (callgrind), new store | 62.94 million | 53.89 million |
| instructions, 8 finished segments | 72.44 million | 63.39 million |

Times, the middle of 7 runs (lowest to highest), 500 commits of one span each:

| for each commit | before | after |
|---|---:|---:|
| the merge rule | 1.92 ms (1.91 to 1.98) | 0.62 ms (0.60 to 0.65) |
| the commit of the span index | 1.69 ms (1.67 to 1.74) | 1.14 ms (1.09 to 1.17) |
| new readers, spans | 0.41 ms (0.41 to 0.43) | 0.29 ms (0.28 to 0.30) |
| new readers, traces | 0.35 ms (0.34 to 0.35) | 0.24 ms (0.23 to 0.25) |
| CPU time of the program (user) | 15.7 ms (15.4 to 16.5) | 14.7 ms (14.0 to 15.2) |
| time on the clock | 11.5 ms (9.4 to 11.9) | 9.7 ms (7.5 to 10.7) |

- The ranges of the clock overlap here. With 71 finished segments (3 runs) they do not: 14.8 ms (13.8 to 15.3) before, 12.8 ms (12.5 to 13.4) after.
- The bytes of `meta.json` and of every other file are the same. The rule is still asked about the committed list, also an empty one: that call gives the room of an ended merge back.

Files:

- `measure.txt`: the raw lines and tables of the run on GitHub (4 CPUs, Linux). `../measure.rs` and `../run.py` made it.
- `plants.txt`: five bugs put in on purpose (`../plants.py`); the tests fail with each.
- `tests.txt`: the test suites and the crash test, with the link of the run.
- `measure-main.txt`: the same cases again on the main of 2026-12-28, each change against the main just before it. Counts and memory only, because a time from a shared machine is no result. In words: F-compute-2 in `docs/FINDINGS.md`.

Limits: one kind of machine, a shared one; made-up spans; no write log (`Durability::None`), so no disk flush is in the times. Not measured: macOS, a server with real traffic.
