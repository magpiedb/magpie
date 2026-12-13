# The end of the upgrade in place (ANU-118): raw results

The findings: F-U-1 (the 12 points of the last review, the crash run), F-U-2 (a store in a bucket), F-U-3 (time, memory, disk) in `docs/FINDINGS.md`. The decisions: D-U-1 to D-U-15 in `docs/PLAN.md`. Counts, times and sizes only, never a text of a data set.

| file | what | made by |
|---|---|---|
| `upgrades.jsonl` | one line for each measured `magpie-server upgrade`, a cold disk each time: wall and CPU time, peak memory, peak disk, what the room check asked for, the spans, and how many of the 8 checked queries were right on the new store | `scripts/final.sh`, `extra.sh` (`one` in `scripts/lib.sh`, `sample.py`) |
| `auto.jsonl` | a server with `--upgrade auto`: the first answer, when each step began, the first answer 200, the first write that was taken | `scripts/auto.py` |
| `tune.jsonl` | the threads of the walk: 1 to 16 on the same store | `scripts/tune.sh` |
| `loads.jsonl` | the peak memory of a normal load of the same data, for the stop rule of the design | `scripts/extra.sh` |
| `cpus.jsonl` | the same upgrades held to 4 and to 2 CPUs | `scripts/extra.sh` |
| `containers.jsonl` | the same upgrades in control groups with 1 to 8 GB of memory and no swap | `scripts/containers.sh` |
| `before-the-check-in-pieces.jsonl` | the large store with the program before D-U-16: 6.8 GB of memory | `scripts/final.sh` of an earlier commit |
| `full-disk.txt` | an upgrade on a volume with no room, and on one that another program fills meanwhile | `scripts/full-disk.sh` |
| `undo.jsonl` | undo and finalize of the large store | `scripts/extra.sh` |
| `table.py` | prints the tables of F-U-3 from these files | |
| `check-scale12m.json` | the queries of `bench/scale` on the large store after its upgrade, each answer checked against the generator | `scripts/final.sh` |
| `owner.txt` | point 9 as root on Linux, with the fix and without it | `scripts/owner.sh` |
| `s3-kills.json` | 300 kills of a writer that upgrades a store in a bucket (MinIO) | `crates/server/tests/s3/upgrade.rs` |
| `plant.py` | the 33 planted bugs; the result is `../planted-bugs-anu118-finish.jsonl` | itself |
| `planted-bugs-of-the-gates-before.jsonl` | the bugs of the gates C, R, L and N planted again in the code of this branch | `../anu118/plant.py` |
| `s3-planted-again.jsonl` | the 15 older planted bugs of the S3 code, in this branch | `crates/server/tests/s3-planted.sh` |
| `machine.txt`, `cleanup-proof.txt` | the machine, and that nothing of it is left | `bench/ec2/fair.sh` |

The crash run of two builds: `../stress-upgrade-crash-anu118-finish-two-builds-{os,disk,pieces-os}.json`.

**The programs.** `main`: main at `151a9203` with the test format 15 (gates L to C, and the bulk loads of ANU-131). `new`: this branch at `a6860583` with the test format 15 (`tune.jsonl` and `before-the-check-in-pieces.jsonl`: at `835a584a`, before D-U-16). The old stores: made by the normal build (format 14). The sets: `small` (809,982 spans, 1.2 GB of lines), `heavy` (126,502 spans, long texts) and `real-swe-smith` (real agent runs) of `bench/`; `scale12m`: 12 million spans of `bench/scale`, 5 KB of text each. `small-tail`, `heavy-tail`: the same data, but the load was killed, so all of it is in the write log and nothing in a commit. `small-both`: `small` in commits, and a write log on top.

To run it again: `USER_DATA=results/anu118-finish/scripts/user-data.sh NO_DATA=1 bench/ec2/fair.sh up`, the repository in `/mnt/nvme/magpie`, then `scripts/build.sh`, `first.sh`, `tune.sh`, `final.sh`, `extra.sh`, `last.sh` on the machine.
