# The first load, `main` against the thread next to the caller with its smaller queue (F221, 2026-12-28)

One laptop on AC power, one session (16:55 to 17:04), 3 rounds, the two builds in turns.

| Path | What it has |
|---|---|
| `off/`, `on/` | pieces off and on. In each: `r<round>-p0` is dab44703 (`main`), `r<round>-p1` is 8296b858 (D750, D751, D752) |
| `log.txt` | the start, the end and the load of the laptop for each run |
| `heavy-alone/` | the same for `heavy` alone: 5 rounds, 17:07 to 17:14. In the first run `heavy` was 6% slower with a wide range, and here it is equal |
| `run13/` | the last race, 17:53 to 18:02, 3 rounds: `p0` is b33b601a (`main`), `p1` is ffb1b1db (the build that went to `main`) |
| `counts.txt` | instructions and peak memory: four callers at once, and the cost of the size of a record. No times |

The run and the medians: `ab-two.sh` and `sum-two.py` of `results/pieces-first-load-ab/`. The column "off" is dab44703, and "on" is 8296b858.

The real sets are private. The files hold counts, times and sizes, and no text of a data set.
