all 18 planned loads ended with 0, each data set stored the same spans in every load, and every answer of round 3 is ok

| Data set | Spans | Rounds | Off, s | On, s | On / off, s | Off peak, MiB | On peak, MiB | On / off, peak |
|---|---|---|---|---|---|---|---|---|
| `small` | 809,982 | 3 | 16.21 to 17.50 | 18.45 to 19.71 | 1.103 (1.054 to 1.216) | 1,185 to 1,198 | 1,358 to 1,371 | 1.153 (1.133 to 1.155) |
| `heavy` | 126,502 | 3 | 47.71 to 47.80 | 80.35 to 85.78 | 1.694 (1.681 to 1.798) | 870 to 880 | 929 to 933 | 1.068 (1.061 to 1.068) |
| `real-lmcache` | 48,034 | 3 | 17.36 to 17.42 | 45.01 to 45.26 | 2.598 (2.593 to 2.599) | 745 to 778 | 376 to 380 | 0.505 (0.486 to 0.510) |

Stop rule (design, change 3b-2): a load more than 20% slower (on/off > 1.20) or peak memory more than 25% up (> 1.25).
