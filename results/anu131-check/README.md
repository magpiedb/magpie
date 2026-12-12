# ANU-131: where the load spends its time (2026-12-12)

The section in words: `docs/FINDINGS.md`, "Where the load spends its time (ANU-131)". One m7gd.4xlarge, run with `bench/ec2/fair.sh`. Counts, times, sizes and hashes only: no text of a data set.

`python3 scripts/tables.py` prints every number of the section (its output: `tables.txt`).

| File | What it is |
|---|---|
| `runs.jsonl` | one line per load: binary, data set, write log on or off, the knobs, seconds (open through close), sizes W, A, L, segments, memory, CPU, how many of Q1 to Q8 were right, p50 of each query where they were timed |
| `critical-<load>.json`, `.txt` | the critical path and the state of each thread (`scripts/critical.py`); `win-*`: the fast try |
| `samples-<load>.json` | the CPU samples by thread role, stage and kind of work (`scripts/samples.py`) |
| `replay-<load>.json` | the best possible speedup (`scripts/replay.py`) |
| `stages/<load>.tsv.xz` | the stage times the replay reads, from the start of the load. To run it again: `mkdir t; xz -dc stages/small-none.tsv.xz > t/stages.tsv; cp samples-small-none-cpu.json t/samples.json; python3 scripts/replay.py t` |
| `short-wait.txt` | the path of one trace with other limits for a short wait |
| `digest.jsonl` | the export of the store of main and of the try as a digest: every span the same |
| `rivals.jsonl`, `harness.txt` | the F105 harness on this machine: two rivals, and Magpie at the F105 commit |
| `binaries.sha256`, `machine.env`, `thp.txt`, `cleanup-proof.txt` | the builds, the machine, its huge page setting, the proof that nothing of the run is left |

Labels of `runs.jsonl`: `base` main `32da972b`; `f105` the commit of F105; `probe` the timestamps alone; `<set>-none`, `-disk` both recorders at once (not used: 5.7% slower on `small`); `-cpu`, `-sched` one recorder; `scan`, `second`, `third`, `lean`, `more`, `merge` first looks; `final` and `win` the rounds of main and the try in turn. `w8-g128-r4`: 8 workers, groups of 128 MiB of text, 4 reading threads.

How to run it again, on the machine: `scripts/build.sh` to `build5.sh` (the builds; the try code is the branch `t3/anu131-try`), `base.sh`, `traces2.sh`, `traces3.sh`, `scan.sh <list>`, `digest.sh`, `harness.sh`, `rivals.sh`. `probe.py` puts the timestamps into a copy of Tantivy 0.27.0, the engine and the bench.
