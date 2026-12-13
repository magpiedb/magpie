# The memory of `get_trace` with pieces on (F-R-1, D-R-1), 2026-12-13

Counts and bytes only, no times: the machine (AWS m8gd.16xlarge, Linux) had other jobs. "Peak" is the most bytes that the call had allocated at one time, as the program asks for them. Every answer was compared with what was written.

- `stress.jsonl`: the two big traces of `magpie-stress bigtrace`, 100,000 spans, pieces off and on. Made by `stress.py`.
- `trace_memory.jsonl`: the seven traces of `crates/core/tests/trace_memory.rs` at 4,000, 25,000 and 100,000 spans, with the other reads of big answers (`other_peaks`). The command is at the top of that file.
- `finish-early.jsonl`: the part of the plan that was left out, at 4,000 spans. `documents_that_waited`: the documents with a pointer that were not ready when they were read (in `changes 1 and 2` every one waits). The code of these runs is not in the repository.
- `planted.jsonl`: the planted bugs, made by `plant.py`.

`code`: `before` is `ee5f987e`; the changes are the three commits after it (1: exact length, 2: only the pieces that another document needs, 3: a piece goes at the last text that needs it).
