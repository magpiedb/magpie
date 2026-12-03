all 27 planned loads ended with 0 and every answer is ok

| Data set | Variant | Store bytes | Store / default | Load / default | Peak / default | Q1-Q8 median / default | -one merge, s |
|---|---|---|---|---|---|---|---|
| `small` | zstd9-b1048576 | 517,883,436 | 1.0000 | 1.000 (1.000 to 1.000) | 1.000 | 1.000 (1.000 to 1.000) | 0.0 |
| `small` | zstd19-b1048576 | 509,854,984 | 0.9845 | 5.054 (4.863 to 5.190) | 1.036 | 1.021 (0.990 to 1.025) | 0.0 |
| `small` | zstd19-b1048576-one | 500,832,511 | 0.9671 | 5.341 (5.120 to 5.463) | 1.032 | 1.019 (0.967 to 1.033) | 4.4 |
| `heavy` | zstd9-b1048576 | 1,988,061,535 | 1.0000 | 1.000 (1.000 to 1.000) | 1.000 | 1.000 (1.000 to 1.000) | 0.0 |
| `heavy` | zstd19-b1048576 | 1,963,259,769 | 0.9875 | 3.593 (3.575 to 3.708) | 1.028 | 1.008 (0.979 to 1.028) | 0.0 |
| `heavy` | zstd19-b1048576-one | 1,914,250,778 | 0.9629 | 3.921 (3.895 to 4.015) | 1.040 | 0.905 (0.899 to 0.937) | 14.2 |
| `real-wildchat` | zstd9-b1048576 | 588,207,032 | 1.0000 | 1.000 (1.000 to 1.000) | 1.000 | 1.000 (1.000 to 1.000) | 0.0 |
| `real-wildchat` | zstd19-b1048576 | 573,090,120 | 0.9743 | 5.044 (5.032 to 5.064) | 0.941 | 1.067 (0.966 to 1.210) | 0.0 |
| `real-wildchat` | zstd19-b1048576-one | 556,290,241 | 0.9457 | 5.502 (5.492 to 5.514) | 0.930 | 1.234 (1.232 to 1.375) | 6.2 |

Gates (proposed, F71): load <= 1.10, query median <= 1.10, peak <= 1.15, and the store smaller. A sub-ms query ratio moves 5-15% between rounds (bench/AGENTS.md): read the span too.
