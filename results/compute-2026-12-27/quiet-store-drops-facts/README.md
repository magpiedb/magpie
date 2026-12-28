# A store with no write for 15 minutes: 79 MB of the system, not 534 MB

What: the memory of one store after 15 quiet minutes, before (970796d5, release 0.4.0) and after the change. A store keeps facts of the spans of its traces (up to 500,000 spans), so that the next commit need not read them. A store with no traffic kept them for ever. Now they go after 15 quiet minutes, when each write is in a commit.

The middle of 3 runs (`measure.txt`):

| After 15 quiet minutes | before | after |
|---|---:|---:|
| 500,000 spans, with pieces: memory of the system | 533.8 MB | 79.2 MB |
| 500,000 spans, no pieces: memory of the system | 489.0 MB | 81.2 MB |
| 100,000 spans, with pieces: memory of the system | 154.7 MB | 53.2 MB |
| 500,000 spans: bytes that the program holds | 195.3 MB | 5.6 MB |
| 100,000 spans: bytes that the program holds | 56.0 MB | 5.5 MB |

- Under traffic nothing changes: 195.3 MB held and about 502 MB of the system, before and after (500,000 spans, with pieces).
- The memory of the system goes down because the change calls `give_back`, which the bulk load has already. Without that call it stayed at 590 MB (`measure-memory-not-given-back.txt`): the allocator of Linux (glibc) keeps freed memory.
- The price: the first commit for an old trace after a quiet time reads the facts of that trace from the index (100 facts for a trace of 100 spans). That commit took 9.2 ms (8.0 to 9.4), before 5.2 ms (4.7 to 5.8), with 100,000 spans. With 500,000 spans: 8.5 ms (8.4 to 9.9), before 8.1 ms (4.9 to 8.2).
- Instructions of a commit of one span: 62.9 million before and after.

From a review that read the code (nothing of it was run):

- Fixed: a store with a write in no commit looked at its caches every minute for ever.
- Not seen to fail, on the list ANU-81: a saved-sum key or a trace id of more than 65,530 bytes is not in the index as a term. A new open has this limit today. With this change a store that rested has it too.
- An `upsert` of a new span to an old trace after a rest asks for a delete that finds nothing. The answers are the same; the number of the commit goes up by one more.

`packed.rs` `every_postings_file_is_packed_and_reads_back` ("no merge ran") fails sometimes, also without this change: 13 of 300 runs before, 17 of 300 after, 10 at a time (`flaky-packed-test.txt`).

Files:

- `measure.txt`: the raw lines and tables (GitHub, 4 CPUs, Linux). `../measure.rs` and `../run.py` made it.
- `measure-memory-not-given-back.txt`: the first measurement, on 83d9ad6f, of the change without `give_back`.
- `plants.txt`: three bugs put in on purpose (`../plants.py`); the tests fail with each.
- `tests.txt`: a test run of the change on 83d9ad6f; its groups `core (rest)` and `core (model_2)` were cancelled in the queue. The CI of the pull request runs all groups. `tests-memory-not-given-back.txt`: the run before it.
- `measure-main.txt`: the same cases again on the main of 2026-12-28, each change against the main just before it. Counts and memory only, because a time from a shared machine is no result. In words: F-compute-3 in `docs/FINDINGS.md`.
- `plants-main.txt`: nine bugs put in on purpose, on main, also those for the three new tests; the tests fail with each.

Limits: one kind of machine, a shared one; made-up spans; no write log (`Durability::None`); a "minute" of 50 ms. Not measured: macOS, a server with real traffic.
