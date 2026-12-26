# The list of managed files is written once per new segment

What: the disk flushes of a small OTLP batch, and the time until it can be found, before (7fd73487) and after the change. The commit of a batch makes a new segment in each of the two indexes. Tantivy wrote and flushed `.managed.json` for each of the six files of a segment; now once for the six.

| flushes per batch (strace, 20 batches of 5 spans) | before | after |
|---|---:|---:|
| the list `.managed.json` | 14.4 | 3.4 |
| segment files | 14.2 | 14.2 |
| folders and other | 4.6 | 4.6 |
| `meta.json` | 2.2 | 2.2 |
| write log | 2.0 | 2.0 |
| all | 37.4 | 26.4 (-29%) |

| SIMULATED time added to every flush | searchable after, before (p50) | after (p50) | less |
|---|---:|---:|---:|
| 0 ms | 514.7 ms | 513.1 ms | 1.6 ms (the ranges overlap) |
| 1 ms | 539.0 ms | 531.7 ms | 7.3 ms |
| 3 ms | 577.5 ms | 560.2 ms | 17.3 ms |

- About 500 ms of each time is the wait of the commit timer, which did not change.
- The answer to a write is NOT faster: 4.9 and 5.0 ms (p50) with 3 ms added. It waits for the write log only.
- Crash test (`crash.json`): 45 kills plain and 45 with pieces, `--durability disk`: no accepted write lost.

Command (about 1.5 to 2 minutes for each round; needs Linux, strace, gcc):

```sh
python3 time.py <old magpie-server> <new magpie-server> 2 > counts.json
```

Files: `time.py`, `slow.c` (adds the simulated time), `counts.json`, `crash.json`.

Limits: one Linux machine with 4 cores (a cloud VM), one other agent on it; made-up spans; 30 batches per time. The slow disk is simulated by a sleep after each flush. Not measured: macOS, a real slow disk, a big load.
