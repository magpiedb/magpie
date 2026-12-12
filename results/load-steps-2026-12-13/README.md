# Which commit made the load slower, and what the fix gives (F157)

A laptop (Apple M5, 10 cores, 24 GB, AC power), 2026-12-13, 01:20 to 02:40 IST. Each load: a new store, `zstd9-b1048576`, no write log, `pieces` off, the clock from open through close, the answers not checked here (F153 and F155 check them). The builds ran in turn, in another order each round; each load waited for a 1-minute load under 3.5 and no build. The store of the laptop's own traces was stopped.

- `runs.jsonl`: one line per load: the part, the build, the data set, the round, the seconds, the commits, the segments, the bytes on the disk, the peak memory (with the files that are mapped), and for the live loads the time of a commit. The logs of `magpie-bench` are not here, because they name every file of a store.
- `log-limit.jsonl`: 20 loads with a write log (`MAGPIE_DURABILITY=os`), `side` and `fixlog` (main `151a9203` and the commit of F158), 5 rounds in turn.
- `tables.txt`: `python3 scripts/table.py runs.jsonl`.
- `scripts/`: `prep.sh` (the builds), `points.txt` (the commits), `run.sh` (the loads), `live.sh` (the live loads), `collect.py` (logs to `runs.jsonl`), `table.py`. The shell scripts have the folders of that laptop in them.

| build | code |
|---|---|
| `base` | `v0.1.0` (`057a1bcc`) |
| `p1` to `p6` | the commits of `points.txt`, in the order of `main` |
| `new` | `main` at `213f4bfc` |
| `newside` | `new` and the commit "A commit ends the segments of both indexes side by side" |
| `groups` | the bulk loads in groups (D598 to D609), on `new` |
| `side` | `groups` and the same commit |

Part `steps`: `real-wildchat`, 5 to 6 rounds. Part `fix`: `real-wildchat` and `small`, 6 rounds. Part `live`: `magpie-bench live` of `small` (1.62 million upserts, a commit after every 2,000), 5 rounds.
