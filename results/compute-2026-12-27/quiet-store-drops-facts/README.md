# A store with no write for 15 minutes: 5.6 MB, not 195 MB

**Not complete.** The last 5 lines of the change (`give_back` in `Writer::rest`) have no memory measurement yet, and two groups of core tests did not run to their end. See "Open".

What: the memory of one store without pieces after 15 quiet minutes, before (83d9ad6f) and after the change. A store keeps facts of the spans of its traces (up to 500,000 spans), so that the next commit need not read them. A store with no traffic kept them for ever. Now they go after 15 quiet minutes, when each write is in a commit.

| bytes that the program holds (an allocator that counts), 3 runs | before | after |
|---|---:|---:|
| 100,000 spans, under traffic | 55.9 MB | 55.9 MB |
| 100,000 spans, quiet | 56.0 MB | 5.5 MB |
| 500,000 spans, under traffic | 195.3 MB | 195.3 MB |
| 500,000 spans, quiet | 195.3 MB | 5.6 MB |

- **The resident memory did not go down in that run**: 590.7 MB before, 590.3 MB after, with 500,000 spans. The allocator of Linux (glibc) keeps freed memory. So the change now calls `give_back`, which the bulk load has already. What that gives is not measured yet.
- The price: the first commit for an old trace after a quiet time reads the facts of that trace from the index (100 facts for a trace of 100 spans). The time of that commit: 5.2 ms (4.6 to 6.9), before 4.6 ms (4.5 to 7.5), with 100,000 spans. The ranges overlap.
- Instructions of a commit of one span: 62.9 million before and after.

Open:

- `core (rest)`: never green for this branch. One run stopped at `packed.rs` (next point), so the test files after it did not run. The other run was cancelled in the queue.
- `core (model_2)`: green without the last 5 lines, cancelled with them.
- The measurement with the last 5 lines: cancelled in the queue.

From a review that read the code (nothing of it was run):

- Fixed: a store with a write in no commit looked at its caches every minute for ever.
- Not seen to fail, for the list ANU-81: a saved-sum key or a trace id of more than 65,530 bytes is not in the index as a term. A new open has this limit today. With this change a store that rested has it too.
- An `upsert` of a new span to an old trace after a rest asks for a delete that finds nothing. The answers are the same; the number of the commit goes up by one more.

`packed.rs` `every_postings_file_is_packed_and_reads_back` ("no merge ran") fails sometimes, also without this change: 13 of 300 runs before, 17 of 300 after, 10 at a time (`flaky-packed-test.txt`).

Files (`memory-not-given-back`: the change without its last 5 lines):

- `measure-memory-not-given-back.txt`: the raw lines and tables (GitHub, 4 CPUs, Linux). `../measure.rs` and `../run.py` made it; `measure.rs` now also calls `give_back` before the first reading of the memory.
- `plants.txt`: three bugs put in on purpose (`../plants.py`); the tests fail with each. The final code.
- `tests.txt`: the final code. `tests-memory-not-given-back.txt`: the run before it.

Limits: one kind of machine, a shared one; made-up spans; no write log (`Durability::None`); a "minute" of 50 ms. Not measured: macOS, a server with real traffic.
