# The costs of a write with pieces (ANU-72, 2026-12-27)

One laptop, 10 CPUs, busy with other work: counts, no times. `docs/FINDINGS.md` F208 to F210.

| File | What it has |
|---|---|
| `segments.jsonl` | segments and bytes of the store after each step of a load, on and off, before and after |
| `import.jsonl` | `magpie-server import` with five values of `--memory-mb` |
| `probes.jsonl` | instructions of one `upsert` and its commit: a span or a trace that is sent again |
| `load-words.jsonl` | a load before and after the words are made side by side: instructions, segments, bytes |
| `load-real.jsonl` | three whole loads under the byte counter of gate 6: the account of the writer, who made the words, the export and the searches on and off |
| `load-phases-words.txt` | the same shares as below, before and after that change, and a try with 8 threads |
| `load-phases.txt` | where the writer thread and the caller of a load spend their time (shares of samples) |

The hashes are of the export and of answers. No file holds text of a data set.
