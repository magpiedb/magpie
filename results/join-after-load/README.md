# The merges after a load: 8 or 32 neighbours (F176)

One load of each data set with pieces off and on, its merges, and the hash of its export. A Mac (10 CPUs, 24 GB), a shared machine: bytes, counts and instructions, no times.

| file | code |
|---|---|
| `before.jsonl` | main `a80d7573` (its engine is the one of `7c14a9a1`): at most 8 neighbours in a merge |
| `no-limit.jsonl` | a try with no limit but the size of a segment, not in the product |
| `now.jsonl` | `2ccb7398`: up to 32 neighbours |

Made with `results/anu72-pieces-open-traces/scripts/mac.py`. `queries.sh` is the script of the timed queries.
