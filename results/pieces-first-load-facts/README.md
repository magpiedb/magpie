# The first load, before and after the facts share their memory with the pieces (F218, 2026-12-28)

One laptop on AC power, one session, 3 rounds, the two builds in turns. The laptop had started 16 minutes before, and a scan of the system used about half a CPU for a part of the run.

| Path | What it has |
|---|---|
| `off/`, `on/` | pieces off and on. In each: `r<round>-p0` is dd6acd3e, `r<round>-p1` is 45dfd630 |
| `log.txt` | the start, the end and the load of the laptop for each run |

The run and the medians: `ab-two.sh` and `sum-two.py` of `results/pieces-first-load-ab/`. The column "off" is dd6acd3e, and "on" is 45dfd630.

The real sets are private. The files hold counts, times and sizes, and no text of a data set.
