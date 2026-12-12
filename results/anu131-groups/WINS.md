# The places that Magpie holds (the gate of the groups, ANU-131)

Written on 2026-12-12, BEFORE any code of the groups: a faster load must not cost one of these places.

Made by `node results/anu131-groups/scripts/wins.mjs` from the result files of F105 (`results/fair/`, `results/fair-latest/`,
`results/fair-doris/`, machine `m7gd.4xlarge-2026-12-05`): every column of the race, for every data set, where Magpie is first
or second. The README and the docs site show the same runs; this list has every disk size (W: all files of the folder, A: the
bytes that the disk allocated, L: live files, exact sizes only) and both the median (p50) and the slowest of the 7 runs (p99).
The README counts only first places, with the p50, and L for the disk.

**Memory has no place.** The race did not measure the memory of the other engines, and the README claims nothing about it. Magpie's own
peak of F105 (`peak_rss_bytes` of the bench process, mapped files included) is the number to compare with: 1.15 GB on `small`, 1.02 GB on `real-wildchat`, 0.76 GB on `heavy`.

**The tight ones** (less than 10% room): `heavy` Q8 p50 (2.1%: the 2% win of the README), `heavy` A (2.6%), `small` A and L (4.6%),
`heavy` Q1 p50 (6.1%, a second place), `real-wildchat` Q1 p50 (7.7%, a second place), `small` W (8.8%), `real-wildchat` W and L (9.8%).
The times of SQLite, DuckDB and LanceDB have a step of 0.001 ms in their files.

### small: 11 first places, 4 second places, of 20 columns

| column | place | Magpie | the next engine (the place is lost at this value) | room |
|---|---|---:|---|---:|
| disk W MB | 1 of 16 | 451.8 | chdb 491.5 | +8.8% |
| disk A MB | 1 of 16 | 451.9 | quickwit 472.6 | +4.6% |
| disk L MB | 1 of 9 | 451.7 | quickwit 472.5 | +4.6% |
| Q1 p50 ms | 2 of 16 | 0.01185 | sqlite 0.01600 | +35.0% |
| Q1 p99 ms | 2 of 16 | 0.01920 | sqlite 0.04500 | +134.4% |
| Q2 p50 ms | 1 of 16 | 1.32 | tantivy 1.74 | +32.1% |
| Q2 p99 ms | 1 of 16 | 1.46 | tantivy 1.85 | +26.2% |
| Q3 p50 ms | 2 of 16 | 0.10166 | sqlite 0.12500 | +23.0% |
| Q3 p99 ms | 2 of 16 | 0.12134 | sqlite 0.14400 | +18.7% |
| Q6 p50 ms | 1 of 14 | 0.30468 | duckdb 4.00 | +1213.2% |
| Q6 p99 ms | 1 of 14 | 0.32217 | duckdb 4.14 | +1183.8% |
| Q7 p50 ms | 1 of 16 | 1.21 | chdb 23.38 | +1829.3% |
| Q7 p99 ms | 1 of 16 | 1.26 | duckdb 32.74 | +2496.0% |
| Q8 p50 ms | 1 of 16 | 0.96596 | tantivy 1.11 | +14.6% |
| Q8 p99 ms | 1 of 16 | 1.07 | tantivy 1.19 | +11.5% |

Not first and not second: load s (11 of 16), Q4 p50 ms (6 of 16), Q4 p99 ms (6 of 16), Q5 p50 ms (5 of 16), Q5 p99 ms (5 of 16).

### real-wildchat: 7 first places, 4 second places, of 20 columns

| column | place | Magpie | the next engine (the place is lost at this value) | room |
|---|---|---:|---|---:|
| disk W MB | 1 of 13 | 523.5 | chdb 575.0 | +9.8% |
| disk L MB | 2 of 7 | 523.5 | chdb 575.0 | +9.8% |
| Q1 p50 ms | 2 of 13 | 0.01114 | sqlite 0.01200 | +7.7% |
| Q2 p50 ms | 1 of 13 | 0.83166 | tantivy 2.82 | +239.3% |
| Q2 p99 ms | 1 of 13 | 0.88254 | tantivy 2.91 | +229.4% |
| Q6 p50 ms | 1 of 11 | 0.46630 | tantivy 2.36 | +406.6% |
| Q6 p99 ms | 1 of 11 | 0.50758 | tantivy 2.39 | +371.3% |
| Q7 p50 ms | 2 of 12 | 0.10003 | lancedb 0.78000 | +679.7% |
| Q7 p99 ms | 2 of 12 | 0.11449 | lancedb 0.80000 | +598.8% |
| Q8 p50 ms | 1 of 13 | 0.00764 | tantivy 0.01096 | +43.4% |
| Q8 p99 ms | 1 of 13 | 0.00976 | tantivy 0.01267 | +29.9% |

Not first and not second: load s (6 of 13), disk A MB (3 of 13), Q1 p99 ms (3 of 13), Q3 p50 ms (3 of 13), Q3 p99 ms (3 of 13), Q4 p50 ms (3 of 13), Q4 p99 ms (3 of 13), Q5 p50 ms (3 of 13), Q5 p99 ms (3 of 13).

### heavy: 10 first places, 2 second places, of 20 columns

| column | place | Magpie | the next engine (the place is lost at this value) | room |
|---|---|---:|---|---:|
| disk W MB | 1 of 15 | 1623.8 | duckdb 1968.5 | +21.2% |
| disk A MB | 1 of 15 | 1623.9 | openobserve 1666.7 | +2.6% |
| disk L MB | 1 of 8 | 1623.7 | quickwit 1958.2 | +20.6% |
| Q1 p50 ms | 2 of 15 | 0.01602 | sqlite 0.01700 | +6.1% |
| Q2 p50 ms | 1 of 15 | 0.87567 | latest postgres 2.94 | +235.7% |
| Q2 p99 ms | 1 of 15 | 0.94498 | tantivy 3.03 | +220.3% |
| Q6 p50 ms | 1 of 13 | 0.35025 | tantivy 1.16 | +231.6% |
| Q6 p99 ms | 1 of 13 | 0.35848 | tantivy 1.24 | +246.5% |
| Q7 p50 ms | 1 of 15 | 0.89650 | tantivy 7.80 | +770.0% |
| Q7 p99 ms | 1 of 15 | 0.92939 | tantivy 8.01 | +761.7% |
| Q8 p50 ms | 1 of 15 | 0.27501 | tantivy 0.28072 | +2.1% |
| Q8 p99 ms | 2 of 15 | 0.30256 | latest postgres 1.64 | +442.0% |

Not first and not second: load s (8 of 15), Q1 p99 ms (3 of 15), Q3 p50 ms (3 of 15), Q3 p99 ms (3 of 15), Q4 p50 ms (3 of 15), Q4 p99 ms (3 of 15), Q5 p50 ms (3 of 15), Q5 p99 ms (3 of 15).

### dev: 4 first places, 10 second places, of 20 columns

| column | place | Magpie | the next engine (the place is lost at this value) | room |
|---|---|---:|---|---:|
| disk W MB | 1 of 16 | 2.00 | chdb 2.65 | +33.0% |
| disk A MB | 2 of 16 | 2.05 | chdb 2.76 | +34.6% |
| disk L MB | 1 of 9 | 1.94 | quickwit 1.95 | +0.4% |
| Q1 p50 ms | 2 of 16 | 0.00586 | sqlite 0.01200 | +104.9% |
| Q1 p99 ms | 2 of 16 | 0.00903 | sqlite 0.03400 | +276.5% |
| Q3 p50 ms | 2 of 16 | 0.01753 | sqlite 0.02000 | +14.1% |
| Q3 p99 ms | 2 of 16 | 0.02104 | sqlite 0.03200 | +52.1% |
| Q4 p50 ms | 2 of 16 | 0.03553 | sqlite 0.04900 | +37.9% |
| Q4 p99 ms | 2 of 16 | 0.03607 | sqlite 0.06100 | +69.1% |
| Q6 p50 ms | 2 of 14 | 0.07245 | sqlite 0.09200 | +27.0% |
| Q7 p50 ms | 1 of 16 | 0.06999 | tantivy 0.23125 | +230.4% |
| Q7 p99 ms | 1 of 16 | 0.07231 | tantivy 0.41634 | +475.8% |
| Q8 p50 ms | 2 of 16 | 0.02735 | sqlite 0.11300 | +313.2% |
| Q8 p99 ms | 2 of 16 | 0.03214 | sqlite 0.13100 | +307.6% |

Not first and not second: load s (3 of 16), Q2 p50 ms (3 of 16), Q2 p99 ms (3 of 16), Q5 p50 ms (3 of 16), Q5 p99 ms (3 of 16), Q6 p99 ms (3 of 14).

`real-swe-smith` has no place: the other engines never ran it (F105, "Not run, still open").
