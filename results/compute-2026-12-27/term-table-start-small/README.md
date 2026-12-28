# The term table of a small commit: 32 KB at the start, not 4 MB

What: the work of a commit of one span, before (83d9ad6f) and after the change. Each segment that is written has a hash table of its terms. It had 2^19 places from the start (4 MB), and a commit makes one for each of the two indexes, fills it and looks at every place. Now it starts with 2^12 places and doubles, as it did before for a larger load.

500 commits of one span each, the middle of 7 runs (lowest to highest):

| for each commit | before | after |
|---|---:|---:|
| instructions (callgrind) | 62.89 million | 55.38 million |
| bytes asked for (an allocator that counts) | 64.4 MB | 56.1 MB |
| CPU time of the program (user) | 14.3 ms (14.0 to 14.8) | 12.7 ms (12.4 to 13.1) |
| CPU time of the system | 5.6 ms (2.1 to 7.2) | 2.4 ms (1.9 to 4.4) |
| time on the clock | 10.2 ms (7.6 to 11.3) | 7.0 ms (6.7 to 8.4) |

The last two rows have ranges that overlap: read them as a direction, not as a number.

What does not change (a load of 100,000 spans):

| | before | after |
|---|---:|---:|
| CPU time of the program (user) | 5,568 ms | 5,547 ms |
| time on the clock | 2,916 ms | 2,903 ms |
| instructions for each span (a load of 20,000) | 494,756 | 495,256 |
| finished segments | 2 | 2 |

- The table still counts as 4 MB when the writer asks if a segment is full. So a load ends its segments at the same document, and the files have the same bytes. The test `a_load_ends_its_segments_where_tantivy_ends_them` compares them with the published Tantivy.

Files:

- `measure.txt`: the raw lines and tables of the run on GitHub (4 CPUs, Linux). `../measure.rs` and `../run.py` made it.
- `plants.txt`: three bugs put in on purpose (`../plants.py`); the tests fail with each.
- `tests.txt`: the test suites and the crash test, with the link of the run.
- `measure-main.txt`: the same cases again on the main of 2026-12-28, each change against the main just before it. Counts and memory only, because a time from a shared machine is no result. In words: F-compute-2 in `docs/FINDINGS.md`.

Limits: one kind of machine, a shared one; made-up spans; no write log (`Durability::None`), so no disk flush is in the times. Not measured: macOS, a server with real traffic.
