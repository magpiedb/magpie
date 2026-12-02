# ANU-80: a cheaper record of the write log (2026-12-02)

What the numbers say: `docs/FINDINGS.md`, F64. One machine (macOS 26.5, Apple silicon, 24 GB of memory). The machine
was NOT quiet (another helper built and ran tests): no file here is a timed result. Peak memory numbers are of single
runs. `heavy` and `small` are made-up data (`bench/gen.mjs`): no file here holds text of a real data set.

- `before/`: the code of `main` at `0add860` (a record is one buffer that grows by doubling).
  - `run-cut-os-magpie-zstd9-b1048576-cut-heavy.json`: `CUT=1 MAGPIE_DURABILITY=os bench/magpie/run.sh heavy zstd9-b1048576`, the result file (`peak_rss_bytes`).
  - `probe-<case>.txt`: one load of `heavy` with the scratch bench (`probe.sh`): the sample (one every 50 ms) with the most resident memory, with the largest footprint and with the most bytes in use; the totals; the line of the load. In a sample: `live` the bytes in use (asked for and not given back), `foot` the footprint and `res` the resident memory of the process, all in MiB; `bigreallocs` how often a block was grown to 1 MiB or more; `big=[log2 of the size:count:MiB ..]` the blocks of 1 MiB and more in use.
  - `vmmap-<case>.txt`: the lines of `vmmap -summary` of the same run, of the sample (one every 6 s) with the largest `MALLOC_LARGE (empty)`.
  - Cases: `off-none` no record (the cut switch off, no log); `off-os` a log, the switch off; `cut-os` a log, the cut on; `cut-none` the spool (cut on, no log); `cut-os-nocache` as `cut-os` with `MallocLargeCache=0` (the allocator of macOS keeps no big block that was given back); `cut-os-b100`, `cut-os-b4000` as `cut-os` with batches of 100 and of 4,000 spans.
  - `alloc-bench.txt`: the buffer of a record alone, in a program that does nothing else (127 buffers of 35 to 39 MB, filled 37 KB at a time, given back): `double` as the old code, `exact` one buffer at its size at once, `chunks` blocks of 1 MiB. `noise=1`: a second thread asks for blocks of 1 MiB and gives them back.
- `after/`: the code of this change (a record in blocks of at most 1 MiB). The same files, for the cases `off-none`, `off-os`, `cut-os`, `cut-none`; the result files of `run.sh`.
- `encode-*.txt`: the making of a record alone, timed for the direction only (busy machine).
  - `encode-real.txt`: `Wal::encode` itself, the old code and the new, back to back (the test `scratch_time_of_encode` of `scratch.diff`, put into both checkouts).
  - `encode-bench-<set>-<batch>.txt`: the candidates, as copies of the code in the scratch bench (`encode-bench`): the buffer at its size, one checksum pass (`crc32fast::Hasher::combine`), a search of 8 bytes at a time for the bytes of a string that need an escape.
- `scratch.diff`: the scratch code of all of the above, against `0add860`. NOT in the product. `git apply` it on a checkout of `0add860` (it adds `crc32fast` to the bench, a counting allocator, and the commands `encode-bench` and `alloc-bench`).
- `probe.sh`: one probed load (it names the scratch checkout in `/tmp`).
- `plant.py` and `../planted-bugs-anu80.jsonl`: the planted bugs, each caught.
- `timed.sh <new> <old>`: the timed run, for a quiet machine. NOT RUN YET.
