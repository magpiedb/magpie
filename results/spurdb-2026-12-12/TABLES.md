# SpurDB 0.1.0 and Magpie 0.1.0, 2026-12-12: every table of `bench/spurdb/report.py`

The text to read with it: section F145 of `docs/FINDINGS.md`. The times of a question are "median / p95" in ms.

### `long`: local disk, 4 CPUs

| | SpurDB Iceberg | SpurDB Parquet | Magpie | Magpie, 3 indexing threads | Magpie, pieces on | Magpie, pieces on, 2 threads | Magpie against SpurDB |
|---|---:|---:|---:|---:|---:|---:|---|
| Load, MB/s of OTLP | 571.7 | 573.5 | 40.4 | 62.7 | 37.8 | 47.0 | **loss, 14x** |
| Load, spans/s | 173,881 | 174,435 | 12,296 | 19,068 | 11,507 | 14,304 | **loss, 14x** |
| Steady load of 300 s, MB/s | 577.0 | 597.8 | 39.6 | - | 41.8 | - | **loss, 15x** |
| First request until every span is found, s | 25.9 | 23.9 | 337.1 | 217.7 | 359.7 | 289.2 | **loss, 14x** |
| Connections (the best tried) | 1,024 | 1,024 | 32 | 32 | 32 | 32 |  |
| CPUs used during the load | 3.80 | 3.85 | 2.41 | 3.81 | 2.85 | 3.56 |  |
| CPU seconds per GB of OTLP | 6.6 | 6.6 | 60.4 | 61.9 | 76.2 | 76.4 | **loss, 9.2x** |
| Written to the disk until quiet, MB | 3,252 | 3,246 | 29,439 | 31,373 | 27,987 | 29,504 | **loss, 9.1x** |
| Peak memory of the process alone, MB | 5,616 | 5,433 | 1,636 | 1,865 | 1,236 | 1,390 | win, 3.3x |
| Peak memory with its files in the page cache, MB | 9,153 | 8,861 | 7,025 | 7,441 | 5,878 | 6,040 | win, 1.3x |
| Live bytes at rest, MB | 3,244.3 | 3,243.3 | 4,623.7 | 4,973.4 | 3,988.4 | 4,137.5 | **loss, 1.4x** |
| All bytes at rest, MB | 3,244.9 | 3,243.3 | 4,623.8 | 4,973.5 | 3,988.4 | 4,137.5 | **loss, 1.4x** |
| One whole trace by id, warm | 119 / 162 | 247 / 315 | 7.67 / 12.6 | 9.50 / 18.2 | 7.58 / 13.1 | 9.07 / 16.8 | win, 16x |
| Count of the spans with a rare word, warm | 2,960 / 2,990 | 2,970 / 2,980 | 0.16 / 0.18 | 0.16 / 0.21 | 0.19 / 0.23 | 0.22 / 0.27 | win, 18,272x |
| 50 newest spans with a common word, warm | 500 / 510 | 550 / 570 | 1.14 / 1.18 | 1.26 / 1.32 | 1.36 / 1.39 | 1.28 / 1.34 | win, 440x |
| Count of an exact phrase, warm | 2,970 / 3,000 | 3,000 / 3,090 | 0.50 / 0.53 | 0.45 / 0.47 | 1.09 / 1.15 | 1.21 / 1.28 | win, 5,893x |
| 50 newest traces of one user, warm | 100.0 / 130 | 130 / 140 | 1.72 / 1.82 | 1.58 / 1.65 | 1.59 / 1.68 | 1.56 / 1.60 | win, 58x |
| Tokens per model, last day, warm | 200 / 210 | 240 / 260 | 0.33 / 0.36 | 0.29 / 0.34 | 0.40 / 0.45 | 0.31 / 0.33 | win, 608x |
| Traces: a tool failed and a given model ran, warm | 180 / 190 | 200 / 220 | 1.55 / 1.59 | 1.97 / 2.04 | 1.50 / 1.55 | 1.96 / 1.98 | win, 116x |
| Count of tool calls with a common word, last day, warm | 930 / 940 | 950 / 990 | 1.87 / 1.89 | 2.31 / 2.34 | 2.84 / 2.88 | 2.59 / 2.63 | win, 498x |
| One whole trace by id, cold | 270 / 331 | 394 / 481 | 26.1 / 31.2 | 26.5 / 36.2 | 24.3 / 29.8 | 32.0 / 39.5 | win, 10x |
| Count of the spans with a rare word, cold | 3,270 / 3,350 | 3,270 / 3,360 | 29.8 / 47.3 | 24.2 / 38.3 | 125 / 125 | 108 / 164 | win, 110x |
| 50 newest spans with a common word, cold | 640 / 650 | 780 / 830 | 8.35 / 8.45 | 9.84 / 10.0 | 13.5 / 19.0 | 12.8 / 12.9 | win, 77x |
| Count of an exact phrase, cold | 3,290 / 3,360 | 3,210 / 3,300 | 42.9 / 53.3 | 35.3 / 35.4 | 393 / 394 | 433 / 433 | win, 75x |
| 50 newest traces of one user, cold | 300 / 350 | 280 / 340 | 6.84 / 6.90 | 6.03 / 6.07 | 7.23 / 7.28 | 7.62 / 8.77 | win, 41x |
| Tokens per model, last day, cold | 320 / 350 | 380 / 450 | 2.22 / 2.34 | 2.87 / 2.94 | 2.22 / 2.28 | 2.92 / 2.98 | win, 144x |
| Traces: a tool failed and a given model ran, cold | 380 / 410 | 340 / 390 | 3.91 / 3.97 | 6.71 / 6.78 | 3.84 / 3.90 | 6.54 / 6.58 | win, 87x |
| Count of tool calls with a common word, last day, cold | 1,140 / 1,200 | 1,180 / 1,230 | 54.8 / 54.9 | 27.7 / 27.8 | 109 / 110 | 91.1 / 91.4 | win, 21x |

### `swe`: local disk, 4 CPUs

| | SpurDB Iceberg | SpurDB Parquet | Magpie | Magpie, 3 indexing threads | Magpie, pieces on | Magpie, pieces on, 2 threads | Magpie against SpurDB |
|---|---:|---:|---:|---:|---:|---:|---|
| Load, MB/s of OTLP | 246.5 | 426.3 | 49.1 | 82.4 | 45.2 | 61.0 | **loss, 8.7x** |
| Load, spans/s | 74,982 | 129,661 | 14,925 | 25,053 | 13,748 | 18,558 | **loss, 8.7x** |
| First request until every span is found, s | 7.3 | 3.0 | 26.6 | 15.5 | 28.0 | 20.6 | **loss, 9.0x** |
| Connections (the best tried) | 256 | 512 | 32 | 32 | 32 | 32 |  |
| CPUs used during the load | 1.74 | 3.16 | 1.95 | 3.76 | 2.60 | 3.51 |  |
| CPU seconds per GB of OTLP | 7.5 | 7.4 | 47.5 | 51.4 | 60.7 | 63.3 | **loss, 6.5x** |
| Written to the disk until quiet, MB | 251 | 249 | 1,845 | 2,042 | 1,827 | 1,975 | **loss, 7.4x** |
| Peak memory of the process alone, MB | 1,728 | 2,419 | 1,078 | 1,176 | 1,043 | 1,164 | win, 1.6x |
| Peak memory with its files in the page cache, MB | 2,257 | 2,858 | 1,701 | 1,849 | 1,586 | 1,712 | win, 1.3x |
| Live bytes at rest, MB | 246.3 | 247.3 | 348.2 | 402.2 | 312.2 | 328.4 | **loss, 1.4x** |
| All bytes at rest, MB | 246.6 | 247.3 | 348.2 | 402.2 | 312.3 | 328.4 | **loss, 1.4x** |
| One whole trace by id, warm | 131 / 166 | 182 / 225 | 2.98 / 4.87 | - | 3.45 / 5.91 | - | win, 44x |
| Count of the spans with a rare word, warm | 390 / 410 | 400 / 410 | 0.13 / 0.16 | - | 0.16 / 0.22 | - | win, 3,000x |
| 50 newest spans with a common word, warm | 50.0 / 100.0 | 130 / 140 | 1.05 / 1.08 | - | 0.99 / 1.04 | - | win, 48x |
| Count of an exact phrase, warm | 400 / 410 | 400 / 410 | 0.18 / 0.19 | - | 0.29 / 0.33 | - | win, 2,273x |
| 50 newest traces of one user, warm | 100.0 / 120 | 130 / 140 | 0.73 / 0.79 | - | 0.58 / 0.63 | - | win, 137x |
| Tokens per model, last day, warm | 50.0 / 69.9 | 130 / 140 | 0.56 / 0.58 | - | 0.41 / 0.43 | - | win, 89x |
| Traces: a tool failed and a given model ran, warm | 100 / 150 | 130 / 140 | 1.43 / 1.46 | - | 1.48 / 1.50 | - | win, 70x |
| Count of tool calls with a common word, last day, warm | 150 / 150 | 200 / 200 | 0.58 / 0.62 | - | 0.37 / 0.42 | - | win, 257x |
| One whole trace by id, cold | 161 / 190 | 274 / 370 | 8.87 / 12.0 | - | 11.5 / 14.2 | - | win, 18x |
| Count of the spans with a rare word, cold | 600 / 680 | 560 / 620 | 14.5 / 14.6 | - | 35.8 / 49.9 | - | win, 39x |
| 50 newest spans with a common word, cold | 110 / 120 | 320 / 370 | 7.01 / 7.11 | - | 8.14 / 8.27 | - | win, 16x |
| Count of an exact phrase, cold | 629 / 680 | 552 / 630 | 19.9 / 20.1 | - | 59.5 / 59.8 | - | win, 28x |
| 50 newest traces of one user, cold | 310 / 350 | 300 / 390 | 2.55 / 2.60 | - | 2.22 / 2.29 | - | win, 117x |
| Tokens per model, last day, cold | 110 / 120 | 300 / 380 | 2.92 / 2.98 | - | 2.31 / 2.35 | - | win, 38x |
| Traces: a tool failed and a given model ran, cold | 330 / 370 | 310 / 360 | 3.11 / 3.22 | - | 3.53 / 3.61 | - | win, 100x |
| Count of tool calls with a common word, last day, cold | 200 / 220 | 380 / 450 | 17.0 / 17.1 | - | 32.6 / 32.7 | - | win, 12x |

### `heavy`: local disk, 4 CPUs

| | SpurDB Iceberg | SpurDB Parquet | Magpie | Magpie, 3 indexing threads | Magpie, pieces on | Magpie, pieces on, 2 threads | Magpie against SpurDB |
|---|---:|---:|---:|---:|---:|---:|---|
| Load, MB/s of OTLP | 736.9 | 743.4 | 31.7 | 80.0 | 32.9 | 52.8 | **loss, 23x** |
| Load, spans/s | 19,618 | 19,791 | 844 | 2,129 | 876 | 1,404 | **loss, 23x** |
| First request until every span is found, s | 7.7 | 7.0 | 164.8 | 65.5 | 152.7 | 93.8 | **loss, 24x** |
| Connections (the best tried) | 64 | 64 | 32 | 32 | 32 | 32 |  |
| CPUs used during the load | 3.13 | 3.27 | 1.40 | 3.83 | 2.12 | 3.60 |  |
| CPU seconds per GB of OTLP | 4.2 | 4.1 | 50.6 | 53.5 | 68.0 | 71.0 | **loss, 12x** |
| Written to the disk until quiet, MB | 1,485 | 1,481 | 7,801 | 9,959 | 7,932 | 9,437 | **loss, 5.3x** |
| Peak memory of the process alone, MB | 3,819 | 3,887 | 3,058 | 3,150 | 2,148 | 2,362 | win, 1.2x |
| Peak memory with its files in the page cache, MB | 5,587 | 5,549 | 5,858 | 6,220 | 3,630 | 3,967 | tie |
| Live bytes at rest, MB | 1,480.0 | 1,479.1 | 1,666.2 | 2,166.2 | 1,027.6 | 1,069.8 | **loss, 1.1x** |
| All bytes at rest, MB | 1,480.4 | 1,479.1 | 1,666.3 | 2,166.3 | 1,027.7 | 1,069.9 | **loss, 1.1x** |
| One whole trace by id, warm | 230 / 270 | 270 / 297 | 2.28 / 4.42 | - | 3.01 / 4.29 | - | win, 101x |
| Count of the spans with a rare word, warm | 1,260 / 1,290 | 1,280 / 1,300 | 0.13 / 0.14 | - | 0.14 / 0.17 | - | win, 9,844x |
| 50 newest spans with a common word, warm | 110 / 120 | 130 / 150 | 1.02 / 1.06 | - | 1.21 / 1.26 | - | win, 108x |
| Count of an exact phrase, warm | 1,280 / 1,300 | 1,250 / 1,280 | 0.17 / 0.20 | - | 0.28 / 0.33 | - | win, 7,353x |
| 50 newest traces of one user, warm | 100.0 / 100 | 80.0 / 120 | 0.90 / 0.92 | - | 0.86 / 0.91 | - | win, 89x |
| Tokens per model, last day, warm | 50.0 / 50.1 | 80.0 / 120 | 0.58 / 0.61 | - | 0.72 / 0.75 | - | win, 86x |
| Traces: a tool failed and a given model ran, warm | 100.0 / 110 | 80.0 / 90.0 | 1.58 / 1.61 | - | 1.70 / 1.79 | - | win, 50x |
| Count of tool calls with a common word, last day, warm | 370 / 390 | 390 / 410 | 0.36 / 0.38 | - | 0.36 / 0.39 | - | win, 1,036x |
| One whole trace by id, cold | 255 / 284 | 373 / 448 | 6.21 / 9.41 | - | 9.85 / 13.4 | - | win, 41x |
| Count of the spans with a rare word, cold | 1,540 / 1,600 | 1,540 / 1,640 | 7.48 / 9.55 | - | 35.7 / 42.5 | - | win, 206x |
| 50 newest spans with a common word, cold | 190 / 200 | 320 / 390 | 4.77 / 4.83 | - | 17.3 / 19.7 | - | win, 40x |
| Count of an exact phrase, cold | 1,540 / 1,590 | 1,540 / 1,589 | 7.96 / 8.03 | - | 90.6 / 92.9 | - | win, 193x |
| 50 newest traces of one user, cold | 270 / 320 | 250 / 350 | 3.29 / 3.53 | - | 3.29 / 3.41 | - | win, 76x |
| Tokens per model, last day, cold | 110 / 120 | 280 / 350 | 2.97 / 3.62 | - | 2.95 / 3.00 | - | win, 37x |
| Traces: a tool failed and a given model ran, cold | 280 / 330 | 270 / 340 | 3.31 / 3.46 | - | 4.29 / 4.38 | - | win, 82x |
| Count of tool calls with a common word, last day, cold | 460 / 480 | 620 / 700 | 7.62 / 14.4 | - | 25.0 / 25.3 | - | win, 60x |

### `long`: S3, 4 CPUs

| | SpurDB Iceberg | SpurDB Parquet | Magpie | Magpie against SpurDB |
|---|---:|---:|---:|---|
| Load, MB/s of OTLP | 564.1 | 557.6 | 43.2 | **loss, 13x** |
| Load, spans/s | 171,571 | 169,588 | 13,135 | **loss, 13x** |
| Steady load of 300 s, MB/s | 597.6 | 594.2 | - | - |
| First request until every span is found, s | 25.7 | 30.8 | 315.4 | **loss, 12x** |
| Connections (the best tried) | 2,048 | 2,048 | 32 |  |
| CPUs used during the load | 3.80 | 3.80 | 2.47 |  |
| CPU seconds per GB of OTLP | 6.7 | 6.8 | 57.8 | **loss, 8.7x** |
| Written to the disk until quiet, MB | 1 | 106 | 29,445 |  |
| Peak memory of the process alone, MB | 9,175 | 9,028 | 4,448 | win, 2.0x |
| Peak memory with its files in the page cache, MB | 9,717 | 9,435 | 9,768 | tie |
| Live bytes at rest, MB | 3,262.7 | 3,261.1 | 4,628.2 | **loss, 1.4x** |
| All bytes at rest, MB | 3,263.2 | 3,261.1 | 12,287.0 | **loss, 3.8x** |
| One whole trace by id, warm | 249 / 290 | 840 / 1,020 | 6.80 / 14.9 | win, 37x |
| Count of the spans with a rare word, warm | 3,410 / 3,530 | 3,780 / 3,850 | 0.17 / 0.19 | win, 20,542x |
| 50 newest spans with a common word, warm | 540 / 550 | 990 / 1,050 | 2.95 / 3.06 | win, 183x |
| Count of an exact phrase, warm | 3,430 / 3,530 | 3,820 / 3,870 | 0.49 / 0.54 | win, 7,029x |
| 50 newest traces of one user, warm | 150 / 160 | 550 / 570 | 2.46 / 2.60 | win, 61x |
| Tokens per model, last day, warm | 210 / 220 | 620 / 670 | 1.04 / 1.10 | win, 202x |
| Traces: a tool failed and a given model ran, warm | 200 / 220 | 570 / 620 | 3.10 / 3.17 | win, 64x |
| Count of tool calls with a common word, last day, warm | 980 / 1,070 | 1,380 / 1,420 | 3.26 / 3.34 | win, 301x |
| One whole trace by id, cold | 911 / 1,182 | 1,436 / 1,731 | 1,279 / 1,548 | **loss, 1.4x** |
| Count of the spans with a rare word, cold | 6,800 / 7,150 | 7,150 / 7,270 | 3,202 / 4,235 | win, 2.1x |
| 50 newest spans with a common word, cold | 1,230 / 1,680 | 1,830 / 2,770 | 565 / 684 | win, 2.2x |
| Count of an exact phrase, cold | 6,839 / 7,120 | 7,170 / 7,410 | 3,673 / 4,121 | win, 1.9x |
| 50 newest traces of one user, cold | 930 / 1,120 | 1,370 / 1,510 | 217 / 267 | win, 4.3x |
| Tokens per model, last day, cold | 520 / 570 | 990 / 1,180 | 157 / 210 | win, 3.3x |
| Traces: a tool failed and a given model ran, cold | 1,080 / 1,350 | 1,570 / 2,030 | 226 / 278 | win, 4.8x |
| Count of tool calls with a common word, last day, cold | 1,950 / 2,090 | 2,500 / 2,960 | 3,060 / 3,368 | **loss, 1.6x** |

The rows of the steady load of SpurDB Parquet could not be counted after it: that rate is NOT checked.

### `long`: local disk, 8 CPUs

| | SpurDB Iceberg | SpurDB Parquet | Magpie | Magpie, 4 indexing threads | Magpie, 6 indexing threads | Magpie, pieces on | Magpie, pieces on, 4 threads | Magpie against SpurDB |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| Load, MB/s of OTLP | 1,003.8 | 1,047.5 | 45.6 | 113.5 | 112.8 | 49.4 | 71.4 | **loss, 23x** |
| Load, spans/s | 305,306 | 318,599 | 13,870 | 34,516 | 34,315 | 15,014 | 21,713 | **loss, 23x** |
| Steady load of 300 s, MB/s | 1,123.4 | 1,137.2 | 45.2 | - | - | - | - | **loss, 25x** |
| First request until every span is found, s | 16.2 | 13.3 | 298.2 | 120.0 | 120.9 | 275.7 | 191.0 | **loss, 22x** |
| Connections (the best tried) | 2,048 | 2,048 | 32 | 32 | 32 | 32 | 32 |  |
| CPUs used during the load | 7.06 | 7.54 | 2.49 | 7.03 | 7.39 | 3.27 | 6.03 |  |
| CPU seconds per GB of OTLP | 6.9 | 6.8 | 55.2 | 63.1 | 66.5 | 66.7 | 85.8 | **loss, 8.1x** |
| Written to the disk until quiet, MB | 3,359 | 3,351 | 29,662 | 31,795 | 32,986 | 27,350 | 33,924 | **loss, 8.9x** |
| Peak memory of the process alone, MB | 10,532 | 10,622 | 1,540 | 1,914 | 2,092 | 1,141 | 1,456 | win, 6.8x |
| Peak memory with its files in the page cache, MB | 14,186 | 14,166 | 7,143 | 8,049 | 8,069 | 5,651 | 6,465 | win, 2.0x |
| Live bytes at rest, MB | 3,350.2 | 3,348.0 | 4,614.0 | 5,150.6 | 5,198.0 | 3,985.8 | 4,249.1 | **loss, 1.4x** |
| All bytes at rest, MB | 3,350.8 | 3,348.0 | 4,614.1 | 5,150.6 | 5,198.1 | 3,985.9 | 4,249.2 | **loss, 1.4x** |
| One whole trace by id, warm | 260 / 401 | 305 / 390 | 7.00 / 13.0 | - | - | 6.50 / 15.7 | - | win, 37x |
| Count of the spans with a rare word, warm | 1,550 / 1,570 | 1,580 / 1,590 | 0.16 / 0.18 | - | - | 0.21 / 0.24 | - | win, 9,810x |
| 50 newest spans with a common word, warm | 320 / 330 | 370 / 390 | 1.35 / 1.40 | - | - | 1.24 / 1.27 | - | win, 238x |
| Count of an exact phrase, warm | 1,550 / 1,560 | 1,600 / 1,610 | 0.43 / 0.46 | - | - | 1.19 / 1.28 | - | win, 3,621x |
| 50 newest traces of one user, warm | 100.0 / 100.0 | 120 / 140 | 1.74 / 1.81 | - | - | 1.76 / 1.86 | - | win, 58x |
| Tokens per model, last day, warm | 100.0 / 140 | 180 / 180 | 0.37 / 0.42 | - | - | 0.32 / 0.38 | - | win, 272x |
| Traces: a tool failed and a given model ran, warm | 150 / 160 | 140 / 180 | 1.53 / 1.58 | - | - | 1.54 / 1.58 | - | win, 92x |
| Count of tool calls with a common word, last day, warm | 510 / 520 | 560 / 570 | 2.74 / 2.78 | - | - | 2.83 / 2.86 | - | win, 186x |

### `long`: the questions after a compaction of the Iceberg table, local disk, 4 CPUs

| | Iceberg, as loaded | Iceberg, compacted by Spark | Iceberg, compacted and sorted by trace id | Iceberg, `traces_latest` | Magpie | Magpie against SpurDB |
|---|---:|---:|---:|---:|---:|---|
| One whole trace by id, warm | 204 / 280 | 464 / 588 | 199 / 206 | 119 / 162 | 7.67 / 12.6 | win, 16x |
| Count of the spans with a rare word, warm | 2,960 / 2,990 | 9,910 / 9,930 | - | 14,810 / 16,150 | 0.16 / 0.18 | win, 18,272x |
| 50 newest spans with a common word, warm | 500 / 510 | 1,640 / 1,650 | - | 1,060 / 1,150 | 1.14 / 1.18 | win, 440x |
| Count of an exact phrase, warm | 2,970 / 3,000 | 9,920 / 9,990 | - | 15,130 / 16,340 | 0.50 / 0.53 | win, 5,893x |
| 50 newest traces of one user, warm | 100.0 / 130 | 110 / 130 | 110 / 110 | 730 / 750 | 1.72 / 1.82 | win, 58x |
| Tokens per model, last day, warm | 200 / 210 | 220 / 220 | 220 / 220 | 430 / 460 | 0.33 / 0.36 | win, 608x |
| Traces: a tool failed and a given model ran, warm | 180 / 190 | 190 / 200 | 160 / 160 | 1,010 / 1,060 | 1.55 / 1.59 | win, 103x |
| Count of tool calls with a common word, last day, warm | 930 / 940 | 3,130 / 3,160 | - | 2,200 / 2,270 | 1.87 / 1.89 | win, 498x |
| One whole trace by id, cold | 270 / 331 | 561 / 741 | 206 / 260 | - | 26.1 / 31.2 | win, 7.9x |
| Count of the spans with a rare word, cold | 3,270 / 3,350 | 10,220 / 10,260 | - | - | 29.8 / 47.3 | win, 110x |
| 50 newest spans with a common word, cold | 640 / 650 | 1,830 / 1,870 | - | - | 8.35 / 8.45 | win, 77x |
| Count of an exact phrase, cold | 3,290 / 3,360 | 10,210 / 10,250 | - | - | 42.9 / 53.3 | win, 77x |
| 50 newest traces of one user, cold | 300 / 350 | 190 / 200 | 170 / 180 | - | 6.84 / 6.90 | win, 25x |
| Tokens per model, last day, cold | 320 / 350 | 280 / 280 | 270 / 270 | - | 2.22 / 2.34 | win, 121x |
| Traces: a tool failed and a given model ran, cold | 380 / 410 | 250 / 260 | 210 / 220 | - | 3.91 / 3.97 | win, 54x |
| Count of tool calls with a common word, last day, cold | 1,140 / 1,200 | 3,440 / 3,480 | - | - | 54.8 / 54.9 | win, 21x |

### Every load: the engine, its setting, the rate (median of the passes)

| Engine and setting | Data | Connections | MB/s | CPUs used | Passes |
|---|---|---:|---:|---:|---:|
| `spurdb-iceberg+conns512@s3` (steady) | long | 512 | 449.3 | 2.88 | 1 |
| `spurdb-iceberg+conns1024@s3` (steady) | long | 1024 | 544.3 | 3.53 | 1 |
| `spurdb-iceberg+conns2048@s3` (steady) | long | 2048 | 583.4 | 3.84 | 1 |
| `spurdb-iceberg+conns64@local` (steady) | long | 64 | 156.7 | 1.07 | 1 |
| `spurdb-iceberg+conns256@local` (steady) | long | 256 | 436.9 | 2.87 | 1 |
| `spurdb-iceberg@s3` (steady) | long | 2048 | 595.4 | 3.92 | 1 |
| `spurdb-iceberg+conns1024@local` (steady) | long | 1024 | 558.3 | 3.84 | 1 |
| `spurdb-iceberg+conns2048@local` (steady) | long | 2048 | 546.2 | 3.82 | 1 |
| `magpie+conns4@local` | swe | 4 | 48.5 | 2.01 | 1 |
| `magpie+conns8@local` | swe | 8 | 48.3 | 1.98 | 1 |
| `magpie+conns16@local` | swe | 16 | 48.9 | 1.95 | 1 |
| `magpie+conns32@local` | swe | 32 | 49.6 | 1.93 | 1 |
| `magpie+conns64@local` | swe | 64 | 48.5 | 1.94 | 1 |
| `magpie+t1@local` | swe | 32 | 49.3 | 1.95 | 1 |
| `magpie+pieces+t1@local` | swe | 32 | 47.1 | 2.63 | 1 |
| `magpie+t2@local` | swe | 32 | 75.9 | 3.47 | 1 |
| `magpie+pieces+t2@local` | swe | 32 | 61.0 | 3.51 | 2 |
| `magpie+t3@local` | swe | 32 | 82.4 | 3.76 | 2 |
| `spurdb-parquet@s3` | long | 2048 | 557.6 | 3.80 | 2 |
| `magpie+pieces+t3@local` | swe | 32 | 57.2 | 3.62 | 1 |
| `magpie+t4@local` | swe | 32 | 75.8 | 3.84 | 1 |
| `magpie+pieces+t4@local` | swe | 32 | 53.2 | 3.74 | 1 |
| `spurdb-iceberg+conns64@local` | heavy | 64 | 694.5 | 3.00 | 1 |
| `spurdb-iceberg+conns128@local` | heavy | 128 | 669.5 | 3.16 | 1 |
| `spurdb-iceberg+conns256@local` | heavy | 256 | 362.2 | 1.85 | 1 |
| `spurdb-iceberg+conns512@local` | heavy | 512 | 160.5 | 1.15 | 1 |
| `magpie@s3` | long | 32 | 43.2 | 2.47 | 1 |
| `magpie+conns8@local` | heavy | 8 | 30.8 | 1.39 | 1 |
| `magpie+conns16@local` | heavy | 16 | 30.6 | 1.44 | 1 |
| `magpie+conns32@local` | heavy | 32 | 31.7 | 1.40 | 1 |
| `spurdb-iceberg@local` | swe | 1024 | 102.2 | 0.91 | 3 |
| `spurdb-parquet@local` | swe | 1024 | 394.5 | 3.55 | 3 |
| `magpie@local` | swe | 32 | 49.0 | 1.95 | 3 |
| `magpie+pieces@local` | swe | 32 | 45.2 | 2.60 | 3 |
| `magpie+os@local` | swe | 32 | 47.9 | 1.95 | 3 |
| `spurdb-iceberg@local` | heavy | 64 | 738.1 | 3.23 | 2 |
| `spurdb-parquet@local` | heavy | 64 | 743.4 | 3.27 | 2 |
| `magpie@local` | heavy | 32 | 32.0 | 1.42 | 2 |
| `magpie+pieces@local` | heavy | 32 | 32.9 | 2.12 | 2 |
| `magpie+os@local` | heavy | 32 | 32.4 | 1.40 | 2 |
| `spurdb-iceberg@local` | long | 1024 | 573.0 | 3.88 | 1 |
| `spurdb-parquet@local` | long | 1024 | 561.5 | 3.83 | 1 |
| `magpie@local` | long | 32 | 40.4 | 2.41 | 2 |
| `magpie+pieces@local` | long | 32 | 37.8 | 2.85 | 2 |
| `spurdb-iceberg+steady@local` (steady) | long | 1024 | 575.3 | 3.86 | 1 |
| `spurdb-parquet+steady@local` (steady) | long | 1024 | 596.7 | 3.87 | 1 |
| `magpie+steady@local` (steady) | long | 32 | 40.1 | 2.42 | 1 |
| `magpie+pieces+steady@local` (steady) | long | 32 | 42.2 | 2.88 | 1 |
| `magpie+t3@local` | heavy | 32 | 80.0 | 3.83 | 1 |
| `magpie+pieces+t2@local` | heavy | 32 | 52.8 | 3.60 | 1 |
| `magpie+t3@local` | long | 32 | 62.7 | 3.81 | 1 |
| `magpie+pieces+t2@local` | long | 32 | 47.0 | 3.56 | 1 |
| `spurdb-iceberg+c8@local` (steady) | long | 4096 | 165.9 | 2.85 | 1 |
| `spurdb-parquet+c8@local` (steady) | long | 4096 | 977.5 | 7.71 | 1 |
| `spurdb-iceberg+conns512+c8@local` (steady) | long | 512 | 856.5 | 5.63 | 1 |
| `spurdb-iceberg+conns64@local` | swe | 64 | 152.3 | 1.05 | 3 |
| `spurdb-iceberg+conns1024+c8@local` (steady) | long | 1024 | 982.3 | 6.50 | 1 |
| `spurdb-iceberg+conns128@local` | swe | 128 | 217.4 | 1.48 | 3 |
| `spurdb-iceberg+conns256@local` | swe | 256 | 246.5 | 1.74 | 3 |
| `spurdb-iceberg+conns512@local` | swe | 512 | 169.0 | 1.29 | 3 |
| `spurdb-parquet+conns256@local` | swe | 256 | 406.2 | 2.82 | 3 |
| `spurdb-parquet+conns512@local` | swe | 512 | 426.3 | 3.16 | 3 |
| `spurdb-iceberg+conns2048+c8@local` (steady) | long | 2048 | 1,105.4 | 7.50 | 1 |
| `spurdb-parquet+conns1024+c8@local` (steady) | long | 1024 | 1,004.4 | 6.52 | 1 |
| `spurdb-parquet+conns2048+c8@local` (steady) | long | 2048 | 1,111.2 | 7.46 | 1 |
| `magpie+c8@local` | long | 32 | 45.6 | 2.49 | 1 |
| `magpie+pieces+c8@local` | long | 32 | 49.4 | 3.27 | 1 |
| `spurdb-parquet+pass2@local` | long | 1024 | 585.5 | 3.87 | 1 |
| `spurdb-iceberg+pass2@local` | long | 1024 | 570.4 | 3.71 | 1 |
| `magpie+t4+c8@local` | long | 32 | 113.5 | 7.03 | 1 |
| `magpie+t6+c8@local` | long | 32 | 112.8 | 7.39 | 1 |
| `magpie+pieces+t4+c8@local` | long | 32 | 71.4 | 6.03 | 1 |
| `spurdb-iceberg+c8+steady@local` (steady) | long | 2048 | 1,119.6 | 7.59 | 1 |
| `spurdb-parquet+c8+steady@local` (steady) | long | 2048 | 1,133.0 | 7.53 | 1 |
| `magpie+c8+steady@local` (steady) | long | 32 | 45.7 | 2.48 | 1 |
| `spurdb-parquet+steady@s3` (steady) | long | 2048 | 590.4 | 3.94 | 1 |

### SIGKILL 10 times during a load

| Engine | Offered MB/s | Spans accepted | Accepted and not found | Rows stored more than once | Rows in the table with one row per span | Start after a kill, s (least to most) |
|---|---:|---:|---:|---:|---:|---|
| `magpie@local` | 25.0 | 707,826 | 0 | 0 | 707,826 | 0.23 to 0.62 |
| `spurdb-iceberg@local` | 25.0 | 792,802 | 0 | 1,759 | 792,802 | 0.52 to 0.92 |
| `spurdb-parquet@local` | 25.0 | 770,428 | 0 | 1,387 | 770,428 | 0.38 to 0.54 |
| `spurdb-iceberg@s3` | 25.0 | 892,242 | 0 | 2,732 | 892,242 | 1.09 to 3.46 |
| `spurdb-iceberg@local` | full speed | 13,362,020 | 0 | 476,129 | 13,362,020 | 0.60 to 0.85 |
| `magpie+pieces@local` | 25.0 | 712,120 | 0 | 0 | 712,120 | 0.31 to 0.66 |
| `magpie@local` | full speed | 1,538,144 | 0 | 0 | 1,538,144 | 3.50 to 4.82 |

### Time from the 200 until the span is found (20 spans, one at a time)

| Engine | Load beside it | Request until the 200, median ms | Found after the 200, median ms | p95 ms | Sum of the two medians, ms |
|---|---|---:|---:|---:|---:|
| `magpie@local` | none | 0.51 | 519 | 520 | 520 |
| `magpie@local` | 25.0 MB/s | 0.50 | 442 | 732 | 443 |
| `spurdb-iceberg@local` | none | 254 | 716 | 1,688 | 970 |
| `spurdb-iceberg@local` | 25.0 MB/s | 164 | 1,487 | 2,661 | 1,651 |
| `spurdb-parquet@local` | none | 253 | 126 | 129 | 379 |
| `spurdb-parquet@local` | 25.0 MB/s | 152 | 176 | 222 | 328 |
| `spurdb-iceberg@s3` | none | 313 | 1,248 | 2,173 | 1,561 |
| `spurdb-iceberg@s3` | 25.0 MB/s | 204 | 2,323 | 3,536 | 2,527 |
| `spurdb-parquet@s3` | none | 285 | 453 | 520 | 738 |
| `magpie@s3` | none | 0.59 | 504 | 913 | 504 |
| `magpie@s3` | 25.0 MB/s | 751 | 4,116 | 5,484 | 4,868 |
| `spurdb-parquet@s3` | none | 283 | 450 | 495 | 732 |
| `spurdb-parquet@s3` | 25.0 MB/s (refused after 16 spans) | 157 | 2,088 | 3,280 | 2,245 |
