# The end of the upgrade in place (ANU-118): raw results

The findings: F-U-1 (the 12 points of the last review, the crash run), F-U-2 (a store in a bucket), F-U-3 (time, memory, disk) in `docs/FINDINGS.md`. The decisions: D-U-1 to D-U-17 in `docs/PLAN.md`. Counts, times and sizes only, never a text of a data set.

| file | what | made by |
|---|---|---|
| `upgrades.jsonl` | one line for each measured `magpie-server upgrade`, a cold disk each time: wall and CPU time, peak memory, peak disk, what the room check asked for, the spans, and how many of the 8 checked queries were right on the new store. `bin`: `main`, `new` or `merged` (below) | `scripts/final.sh`, `merged.sh`, `rest.sh` (`one` in `scripts/lib.sh`, `sample.py`) |
| `auto.jsonl` | a server with `--upgrade auto`: the first answer, when each step began, the first answer 200, the first write that was taken | `scripts/auto.py` |
| `tune.jsonl` | the threads of the walk: 1 to 16 on the same store | `scripts/tune.sh` |
| `loads.jsonl` | the peak memory of a normal load of the same data, for the stop rule of the design (no `bin`: the program `new`) | `scripts/loads.sh`, `merged2.sh` |
| `cpus.jsonl` | the same upgrades held to 4 and to 2 CPUs | `scripts/extra.sh`, `merged2.sh` |
| `containers.jsonl` | the same upgrades in control groups with 1 to 8 GB of memory and no swap; `rc` -9: killed for its memory | `scripts/containers.sh` |
| `open-small.txt` | the OLDER server on the store with the long write log, in 1, 1.5 and 2 GB | `scripts/open-small.sh` |
| `before-the-check-in-pieces.jsonl` | the large store with the program before D-U-16: 6.8 GB of memory | `scripts/final.sh` of an earlier commit |
| `full-disk.txt` | an upgrade on a volume with no room, and on one that another program fills meanwhile | `scripts/full-disk.sh` |
| `undo.jsonl` | undo and finalize of the large store | `scripts/extra.sh`, `merged2.sh` |
| `table.py` | prints the tables of F-U-3 from these files | |
| `check-scale12m.json`, `check-scale12m-merged.json` | the queries of `bench/scale` on the large store after its upgrade, each answer checked against the generator | `scripts/final.sh`, `merged.sh` |
| `owner.txt` | point 9 as root on Linux, with the fix and without it | `scripts/owner.sh` |
| `s3-kills.json` | 300 kills of a writer that upgrades a store in a bucket (MinIO) | `crates/server/tests/s3/upgrade.rs` |
| `plant.py` | the 34 planted bugs; the result is `../planted-bugs-anu118-finish.jsonl` | itself |
| `planted-bugs-of-the-gates-before.jsonl` | the bugs of the gates C, R, L and N planted again in the code of this branch | `../anu118/plant.py` |
| `disk-full-planted-again.jsonl` | 13 of the older planted bugs of the full disk (F98), those of the room rule, in this branch on Linux | `../disk-full/plant.py` |
| `s3-planted-again.jsonl` | the 15 older planted bugs of the S3 code, in this branch | `crates/server/tests/s3-planted.sh` |
| `machine.txt`, `cleanup-proof.txt` | the machine and the hashes of the programs, and that nothing of it is left | `bench/ec2/fair.sh` |

The crash run of two builds: `../stress-upgrade-crash-anu118-finish-two-builds-{os,disk,pieces-os}.json`, and after the merge of main `../stress-upgrade-crash-anu118-finish-merged-{os,disk,pieces-os}.json`.

**The programs.** `main`: main at `151a9203` with the test format 15 (gates L to C, and the bulk loads of ANU-131). `new`: this branch at `a6860583` with the test format 15, before the merge of main `d9b3ac45`. `merged`: this branch after that merge, at `f306c6a6`, so with our own Tantivy and the loads of F160: the code of now (the program of `tune.jsonl` is `cc3d19f3`, that of `before-the-check-in-pieces.jsonl` is `835a584a`, both before D-U-16). The old stores: made by the normal build (format 14). The sets: `small` (809,982 spans, 1.2 GB of lines), `heavy` (126,502 spans, long texts) and `real-swe-smith` (real agent runs) of `bench/`; `scale12m`: 12 million spans of `bench/scale`, 5 KB of text each. `small-tail`, `heavy-tail`: the same data, but the load was killed, so all of it is in the write log and nothing in a commit. `small-both`: `small` in commits, and a write log on top.

To run it again: `USER_DATA=results/anu118-finish/scripts/user-data.sh NO_DATA=1 bench/ec2/fair.sh up`, the repository in `/mnt/nvme/magpie`, then `scripts/build.sh`, `first.sh`, `tune.sh`, `final.sh`, `extra.sh`, `last.sh`, `merged.sh`, `merged2.sh`, `open-small.sh`, `rest.sh` on the machine.
