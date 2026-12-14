# Pieces that pay (ANU-72): raw results

The findings are F167 (bulk loads in groups) and F168 (only a text that repeats is cut) in `docs/FINDINGS.md`, the decisions are D644 to D655 in `docs/PLAN.md`. One line of JSON per run: counts, bytes and CPU seconds only, never a text of a data set. NO time is in these files: the machine was shared.

| file | what | made by |
|---|---|---|
| `main.jsonl` | main `d9b3ac45`: a load, its merges and the digest of its export, for 7 data sets with pieces off and on | `scripts/pwm.py` |
| `step-a.jsonl` | the same with the groups for stores with pieces (F167) | `scripts/pwm.py` |
| `crash-a.jsonl` | the crash test with pieces and groups. Two upgrade runs say `pass: false`: the tool asked for groups in the replays of an upgrade, which makes none. The last six lines are upgrade runs with the tool as it is now | `scripts/crash.sh` |
| `import-a.jsonl` | `magpie-server import` of two sets with pieces off and on, and two memory limits: the most memory of the process that is not a file, read from `/proc/<pid>/status` (`RssAnon`) | by hand |
| `plants-a.txt` | 18 planted bugs of F167 and the tests that found each | `scripts/plants-a.py` |
| `step-b.jsonl` | three loads of each set and side with the new rule of the cut (F168) | `scripts/pwm.py` |
| `log-on-b.jsonl` | five sets with the write log on (`Durability::Os`), two loads: `L` is the bytes at rest, `cut` the texts that were cut, `ptr` the texts with a pointer | `scripts/vx.py` |
| `instructions-b.jsonl` | the instructions (`callgrind`) of a load of the first part of five sets, with the write log off | `scripts/pwcg.sh` |
| `instructions-off-main.jsonl` | loads WITHOUT pieces on a Mac, main `97936cbb` against the code after the review, two rounds: instructions, peak memory footprint and CPU seconds | `/usr/bin/time -l magpie-bench ingest` |
| `held-out.jsonl` | the made-up sets and three real ones in a random order, with writes of 1, 20, 100 and 1,000 spans: `off`, `step-b`, and `cut-all` (the rule of step A) | `scripts/pwx.py`, table: `scripts/pwgrid.py` |
| `limits-cut.jsonl`, `limits-sorts.jsonl` | other limits of the rule. They were set from outside in a build for this only; the product has no such switch | `scripts/vx.py`, `scripts/pwx.py` |
| `shuffled.jsonl` | a quarter and a half of the traces of two sets, the spans in a random order: pieces off, main, step A, step B | `scripts/part.py`, `scripts/pwm.py` |
| `shuffled-small-segments.txt` | all of `small` in a random order: the documents and the deleted ones of each segment before and after the merges | by hand |
| `import-b.jsonl` | `magpie-server import` of two sets on a Mac with the code of F168: the most memory (`peak memory footprint` of `/usr/bin/time -l`), the folder right after it, and the bytes at rest of `small` (`magpie-bench merge`) | `scripts/import.py` (the sets with `kind` in place of `spanType`) |
| `crash-b.jsonl` | the crash test with pieces and the new rule: 13 runs, 332 kills | `scripts/crash.sh` |
| `plants-b.txt` | 23 planted bugs of F168 and the tests that found each | `scripts/plants-b.py` |

| script | what |
|---|---|
| `scripts/pwm.py` | `DATA=<folder of the sets> OUT=<file> SIDES="<label>=<magpie-bench>=<0 or 1> ..." python3 pwm.py <set> ...`: each load on 8 CPUs, `LANES` of them side by side |
| `scripts/pwtab.py` | the tables: `python3 pwtab.py off/on step-a.jsonl` |
| `scripts/pwcg.sh`, `scripts/pwself.py` | the instructions by function (`callgrind`) of the first part of each set |
| `scripts/plants-a.py`, `scripts/plants-b.py` | the planted bugs, in a COPY of the repository |
| `scripts/holdout.py` | makes the made-up sets (seeded: the same bytes each time) |
| `scripts/part.py` | `python3 part.py <set> <out> <n> <0 or 1>`: the spans of one trace in `n`; 1: in a random order |
| `scripts/vx.py`, `scripts/pwx.py`, `scripts/pwgrid.py` | loads of one binary with other settings, side by side; the table |
| `scripts/crash.sh` | the crash test with pieces |

The data sets: `bench/gen.mjs` (`small`, `heavy`) and `bench/real` (the others).
