# The empty queue of an index writer: 0.3 MB, not 2.5 MB

What: the memory of a store that is open and gets no write, before (83d9ad6f) and after the change. An open store has two index writers. Each has a queue of 10,000 places, made in full at the open and again at each commit. A place had room for four documents (248 bytes). Now it holds a pointer to them (32 bytes).

| 100 open stores with no write, for each store | before | after |
|---|---:|---:|
| bytes that the program holds (an allocator that counts), pieces off | 5.25 MB | 0.93 MB |
| the same, pieces on | 5.25 MB | 0.93 MB |
| resident memory (`RssAnon`), pieces off | 6.0 MB | 1.8 MB |
| resident memory, pieces on | 5.7 MB | 1.6 MB |

What does not change:

| | before | after |
|---|---:|---:|
| instructions of a commit of one span | 62.9 million | 62.9 million |
| instructions of a load, for each span | 494,824 | 494,734 |
| bytes asked for by a commit of one span | 64.4 MB | 60.1 MB |

- The times of small commits and of the load are in `measure.txt`. The ranges overlap: no win and no loss.
- The queue still has 10,000 places, so a caller waits at the same document as before.

Files:

- `measure.txt`: the raw lines and tables of the run on GitHub (4 CPUs, Linux). `../measure.rs` and `../run.py` made it.
- `plants.txt`: two bugs put in on purpose (`../plants.py`); the new test fails with each.
- `tests.txt`: the test suites and the crash test, with the link of the run.
- `measure-main.txt`: the same cases again on the main of 2026-12-28, each change against the main just before it. Counts and memory only, because a time from a shared machine is no result. In words: F-compute-1 in `docs/FINDINGS.md`.
- `tenants-memory.json`: the memory of 10 and of 100 open stores on a Mac, 0.4.0 and main (`bench/tenants`).

Limits: one kind of machine, a shared one; made-up spans; no write log (`Durability::None`). Not measured: macOS, a server with real traffic.
