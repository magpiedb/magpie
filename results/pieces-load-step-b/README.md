# The work of a load with pieces, part by part, and four changes (F226, 2026-12-28)

The files `*.txt` are counts of instructions, with no times, on a laptop with other work on it. `run14/`,
`run15/` and `run16/` are races on the same laptop when it was quiet.

| File | What it has |
|---|---|
| `counts-d757.txt` | the parts of a load on five sets, before and after D757 |
| `answers-d757.txt` | the answers, the segments and the bytes on disk with D757 |
| `run14/` | the race of D757, 20:08 to 20:16, 3 rounds, on AC power: `p0` is ffb1b1db (the engine of `main`), `p1` is 4a95a859 (D757). `off/` and `on/`: pieces off and on. The medians: `python3 results/pieces-first-load-ab/sum-two.py results/pieces-load-step-b/run14/on` |
| `run15/` | the race of D758, 20:32 to 20:40, as `run14/`: `p0` is 4a95a859 (D757), `p1` is 6dfb6a1e (D758) |
| `counts-d758.txt` | the parts of a load on five sets, before and after D758 |
| `answers-d758.txt` | the answers, the segments and the bytes on disk with D758 |
| `run16/` | the race of D759, 21:24 to 21:32, as `run14/`: `p0` is 6dfb6a1e (D758), `p1` is a51553d2 (D759) |
| `counts-d759.txt` | the parts of a load on five sets, before and after D759 |
| `answers-d759.txt` | the answers, the segments and the bytes on disk with D759 |
| `counts-d760.txt` | the parts of a load on five sets, before and after D760 |
| `languages-d760.txt` | loads of made-up chats in five scripts, before and after D760, pieces off and on. `langset.py` makes them |
| `answers-d760.txt` | the answers, the segments and the bytes on disk with D760 |
| `hostile-d760.txt` | the table of `hostile-d757.txt` again, with D760 |
| `groups-and-memory.txt` | the most groups at once and the peak memory of each load of the three races |
| `memory-stages.txt` | what each stage of a load of `real-wildchat` holds at the peak, 12 runs |
| `hostile-d757.txt` | the cutter on 18 hostile and plain texts of 1 MB and 4 MB, before and after D757 |

The real sets are private. The files hold counts, times and sizes, and no text of a data set.
