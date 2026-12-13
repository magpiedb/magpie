# The same load with less work (ANU-140): raw results

The finding is F160 in `docs/FINDINGS.md`, the decisions are D612 to D618 in `docs/PLAN.md`. One line of JSON per run: counts, times and sizes only, never a text of a data set.

| file | what | made by |
|---|---|---|
| `runs.jsonl` | 60 loads in 5 rounds: main (`151a9203`) next to the new code, 6 data sets, no write log; Q1 to Q8 after each load and again after its merges | `scripts/rounds.sh` |
| `write-log.jsonl` | 48 loads in 3 rounds, main `ee5f987e` next to this code on it (`main2`, `final2`): the write log on the disk, and two sets without it | `scripts/rounds.sh` |
| `laptop.jsonl` | 40 loads on a laptop (Apple M-series, 10 CPUs), 4 data sets, 5 rounds, the two builds in turn: main `395db0dd` next to `948e917d`, no write log | `magpie-bench ingest <data> <store> zstd9-b1048576` |
| `import.jsonl` | `magpie-server import` of three sets, 3 rounds; `digest` is the count and the sum of the hashes of the lines that the new store exports | `scripts/import.sh` |
| `tables.txt` | the tables of F160 from `runs.jsonl` and `write-log.jsonl` | `node scripts/table.mjs runs.jsonl main final`, `node scripts/table.mjs write-log.jsonl main2 final2` |
| `steps.jsonl` | the changes one after the other: main, the merge, the texts that repeat, the table of the terms; 3 loads each | `scripts/rounds.sh` |
| `server-live.jsonl`, `lib-live.jsonl` | live writes: a server (the write log on the disk), and the library with small commits (no write log) | `scripts/live.sh` |
| `tries.jsonl` | the loads while the code was built, one per cell: the first versions (`t1-`, `t2-`), and how much room the kept texts need (`u1-`, `u2-`; `T_LIMIT=16` is the sixteenth that was chosen) | `scripts/rounds.sh` with a scratch build that reads the numbers from the environment |
| `profile/` | `perf` of a load, the share of the CPU time by kind of thread and function | `scripts/profile.sh` |
| `two-versions.json` | stores of this code and of the published 0.1.0 (PyPI), each read, written on, merged and purged by the other one: the same answers | `scripts/two_versions.py` |
| `plant/` | the planted bugs, and what found each | `plant/plant.py` |
| `crash/` | the crash test with chats (`none-1.json` ..) and with the usual texts (`plain-none-1.json` ..) | `scripts/crash.sh`, and `magpie-stress crash --n 40 --seed <1, 2> --durability <none, os, disk>` |
| `machine.txt`, `cleanup-proof.txt` | the machine and the programs, and that nothing of it is left | `bench/ec2/fair.sh` |

To run it again: a machine from `bench/ec2/fair.sh up` (m7gd.4xlarge), the repository in `/mnt/nvme/magpie` with the data sets (`bench/gen.mjs`, `bench/real`), the programs in `/mnt/nvme/bin` (`magpie-bench` and `magpie-server` of each commit, as `main`, `main-server`, `final`, `final-server`), then the scripts; each says its arguments in its first lines. They use the helpers of `results/anu131-groups/scripts/`.
