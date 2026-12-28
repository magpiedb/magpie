# The first load, before and after one thread next to the caller makes its writes (F221, 2026-12-28)

One laptop on BATTERY power, one session (15:43 to 15:52), 3 rounds, the two builds in turns.

| Path | What it has |
|---|---|
| `off/`, `on/` | pieces off and on. In each: `r<round>-p0` is 98b3926d, `r<round>-p1` is 373ff25e |
| `log.txt` | the start, the end and the load of the laptop for each run |
| `memory.txt` | a later run: the peak memory after the queue got its own limit (D752). Its times are for direction only |

The run and the medians: `ab-two.sh` and `sum-two.py` of `results/pieces-first-load-ab/`. The column "off" is 98b3926d, and "on" is 373ff25e.

The real sets are private. The files hold counts, times and sizes, and no text of a data set.
