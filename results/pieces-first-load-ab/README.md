# The first load, main against the words side by side (F216, 2026-12-27)

One laptop on AC power, one session, 4 rounds, the two builds in turns.

| Path | What it has |
|---|---|
| `off/`, `on/` | pieces off and on. In each: `r<round>-p0` is main at 970796d5, `r<round>-p1` is 1f5854d3 |
| `ab-two.sh` | the run |
| `sum-two.py` | the medians: `python3 sum-two.py on`. Its column "off" is main, and "on" is 1f5854d3 |
| `log.txt` | the start, the end and the load of the laptop for each run |

The real sets are private. The files hold counts, times and sizes, and no text of a data set.
