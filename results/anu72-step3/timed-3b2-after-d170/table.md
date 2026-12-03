all 18 planned loads ended with 0, each data set stored the same spans in every load, and every answer of round 3 is ok

| Data set | Spans | Rounds | Off, s | On, s | On / off, s | Off peak, MiB | On peak, MiB | On / off, peak |
|---|---|---|---|---|---|---|---|---|
| `small` | 809,982 | 3 | 15.10 to 16.67 | 17.82 to 18.97 | 1.128 (1.069 to 1.257) | 1,164 to 1,165 | 1,333 to 1,337 | 1.148 (1.146 to 1.148) |
| `heavy` | 126,502 | 3 | 46.16 to 48.44 | 47.54 to 47.78 | 0.986 (0.984 to 1.031) | 841 to 850 | 970 to 982 | 1.155 (1.141 to 1.158) |
| `real-lmcache` | 48,034 | 3 | 16.97 to 17.95 | 13.54 to 13.88 | 0.790 (0.758 to 0.818) | 742 to 747 | 405 to 432 | 0.547 (0.546 to 0.578) |

Stop rule (design, change 3b-2): a load more than 20% slower (on/off > 1.20) or peak memory more than 25% up (> 1.25).
