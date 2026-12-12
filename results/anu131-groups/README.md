# The groups of a bulk load (ANU-131): raw results

The findings are F-G-1 (the result) and F-G-2 (how large a group should be) in `docs/FINDINGS.md`; the decisions are D-G-1 to D-G-12 in `docs/PLAN.md`. One line of JSON per run: counts, times and sizes only, never a text of a data set.

| file | what | made by |
|---|---|---|
| `WINS.md` | every place that Magpie holds in F105 and the README, written before the code | `scripts/wins.mjs` |
| `calibration.jsonl` | the size of a group and the number of workers, one load per cell (F-G-2) | `scripts/lib.sh` (`one`) with limits of the test hook |
| `runs.jsonl` | 72 loads in 3 rounds: main before and after D531 to D550, and the groups (commit `7a456922`), with the write log off and on; Q1 to Q8 after each | `scripts/rounds.sh` |
| `gate.txt`, `loads.txt` | the tables over all rounds: `runs.jsonl` here and in `rebased/`, `last/`, `log-limit/` and `final/` | `scripts/gate.mjs`, `scripts/table.mjs` |
| `rebased/` | one more round, Q4 over 1,000 traces, and live writes, with the code rebased on main `2855c2f3` (commit `d6efbe9a`) | `scripts/rounds.sh`, `traces.sh`, `live.sh` |
| `last/` | the last code (commit `58fc8367`) against main `2855c2f3`: two rounds, the imports, the open after a hard stop, live writes, 4 and 8 CPUs | `scripts/rounds.sh`, `import.sh`, `replay.sh`, `live.sh`, `cpus.sh` |
| `log-limit/` | commit `d8b930b9` (a load with a write log also commits by text and facts together): the open after a hard stop, and one round with the write log on | `scripts/replay.sh`, `rounds.sh` |
| `final/` | the final code (commit `60a15cc7` before the last rebase: the open after a hard stop gives memory back), on main `6bcc29fb`: the open after a hard stop, one round with the write log on (`small`, `real-wildchat`), one with it off (the groups only) | the same |
| `import.jsonl`, `replay.jsonl`, `server-live.jsonl`, `lib-live.jsonl` | the same parts with commit `7a456922`: an import went over its memory limit there (fixed after it, D-G-12) | the same |
| `segments.jsonl` | how many span files cover one moment after an import (not timed) | `scripts/segments.sh` |
| `fair/` | DuckDB, Tantivy, SQLite, Quickwit and OpenObserve on the same machine, the same day | `bench/run-fair.sh` |
| `plant/` | the planted bugs, and what found each | `plant/plant.py` |
| `crash/` | the crash test with groups | `magpie-stress crash --n 40 --seed <1, 2> --durability <none, os, disk>` |
| `machine.txt`, `cleanup-proof.txt` | the machine, and that nothing of it is left | `bench/ec2/fair.sh` |

To run it again: a machine from `bench/ec2/fair.sh up` (m7gd.4xlarge), the repository in `/mnt/nvme/magpie` with the data sets (`bench/gen.mjs`, `bench/real`), the programs in `/mnt/nvme/bin` (`magpie-bench` and `magpie-server` of each commit, as `main2`, `main2-server`, `groups`, `groups-server`), then the scripts in `scripts/`; each says its arguments in its first lines. `node results/anu131-groups/scripts/rest.mjs <folder>` prints the tables of everything that is not a round.
