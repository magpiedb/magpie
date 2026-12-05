
## small: 809982 spans, 3 segments
| kind | queries | count on/off before | after | newest 50 before | after | 4 threads before | after | not the same (before, after) | calls of one exercise (mean) | candidates of one exercise before | after | to holds before | after | refused by the check | segments from the word |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word | 12 | 4.84 | **3.08** | 1.02 | 0.93 | 1.45 | 7.14 | 0, 0 | 58.5 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 4 words inside a piece | 12 | 1.27 | **1.52** | 1.39 | 2.23 | 0.98 | 1.16 | 0, 0 | 15.2 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 6 words over a cut | 12 | 1.49 | **1.41** | 1.24 | 1.52 | 1.35 | 1.20 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 10 to 20 words inside a piece | 12 | 1.54 | **1.01** | 1.18 | 2.37 | 1.27 | 1.45 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 10 to 20 words over a cut | 12 | 2.45 | **2.41** | 3.28 | 1.78 | 2.58 | 2.48 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase over two cuts (a whole piece and words on both sides) | 12 | 1.26 | **1.51** | 1.33 | 1.28 | 1.30 | 2.19 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word | 12 | 1.03 | **1.41** | 1.02 | 1.08 | 1.04 | 0.98 | 0, 0 | 61.6 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| prefix of one word | 12 | 1.85 | **1.56** | 1.85 | 0.97 | 0.85 | 1.38 | 0, 0 | 57.2 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of several words (gate 5: the scan) | 2 | 769.05 | **815.88** | 1513.17 | 1202.99 | 1163.01 | 1052.65 | 0, 0 | 9.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| word, with the trace id of its span | 12 | 0.53 | **0.56** | 1.03 | 1.12 | 1.39 | 0.98 | 0, 0 | 15.0 | 152.5 | 152.5 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 6 words over a cut, with the trace id of its span | 12 | 1.20 | **1.06** | 1.29 | 1.07 | 1.25 | 0.97 | 0, 0 | 15.0 | 157.5 | 157.5 | 43.8 | 21.2 | 22.5 | 0.0 |
| phrase of 10 to 20 words over a cut, with the trace id of its span | 12 | 1.39 | **1.00** | 0.88 | 1.25 | 1.00 | 0.53 | 0, 0 | 15.0 | 155.0 | 155.0 | 40.0 | 20.0 | 20.0 | 0.0 |
| phrase of 2 to 6 words over a cut, with the hour of its span | 12 | 2.15 | **1.52** | 1.96 | 1.36 | 1.57 | 1.37 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 6 words over a cut, with the user id of its span | 12 | 4.59 | **1.51** | 1.00 | 1.40 | 2.11 | 1.49 | 0, 0 | 15.0 | 1101.6 | 285.5 | 254.0 | 17.5 | 51.5 | 35.9 |
| phrase of 2 to 6 words over a cut, with the trace id of another span (a miss) | 12 | 1.01 | **0.47** | 0.95 | 0.66 | 0.86 | 0.72 | 0, 0 | 15.0 | 115.0 | 115.0 | 31.2 | 0.0 | 31.2 | 0.0 |
| phrase of 2 to 6 words over a cut with a word that is nowhere, with the trace id of its span (a near miss) | 12 | 0.69 | **0.79** | 0.95 | 1.08 | 0.99 | 0.91 | 0, 0 | 15.0 | 157.5 | 157.5 | 33.8 | 0.0 | 33.8 | 0.0 |
| word, with the user id of its span | 12 | 2.55 | **2.57** | 1.10 | 1.47 | 1.81 | 1.78 | 0, 0 | 18.8 | 3363.6 | 2598.6 | 0.0 | 0.0 | 0.0 | 8.8 |
| word, with the hour of its span | 12 | 1.61 | **1.06** | 1.08 | 1.10 | 1.28 | 1.25 | 0, 0 | 16.9 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 10 to 20 words over a cut, with the user id of its span | 12 | 5.53 | **1.48** | 1.75 | 1.50 | 1.42 | 1.55 | 0, 0 | 15.0 | 1254.2 | 92.2 | 247.2 | 20.0 | 15.3 | 36.8 |
| phrase of 10 to 20 words over a cut, with the hour of its span | 12 | 1.88 | **1.60** | 1.32 | 1.32 | 0.98 | 1.39 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word, with the trace id of its span | 12 | 1.22 | **1.22** | 1.21 | 1.24 | 1.26 | 1.20 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word, with the user id of its span | 12 | 1.08 | **1.17** | 1.20 | 1.04 | 1.04 | 1.07 | 0, 0 | 24.9 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word, with the hour of its span | 12 | 1.01 | **1.08** | 1.08 | 1.22 | 1.20 | 1.19 | 0, 0 | 23.3 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |

## real-swe-smith: 341370 spans, 4 segments
| kind | queries | count on/off before | after | newest 50 before | after | 4 threads before | after | not the same (before, after) | calls of one exercise (mean) | candidates of one exercise before | after | to holds before | after | refused by the check | segments from the word |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word | 12 | 2.45 | **2.73** | 1.04 | 1.13 | 3.26 | 1.54 | 0, 0 | 64.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 4 words inside a piece | 12 | 1.10 | **1.19** | 1.10 | 1.07 | 1.16 | 1.19 | 0, 0 | 19.5 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 6 words over a cut | 12 | 0.90 | **1.02** | 0.91 | 1.04 | 0.93 | 1.13 | 0, 0 | 19.5 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 10 to 20 words inside a piece | 12 | 1.56 | **2.07** | 1.20 | 1.64 | 1.61 | 1.55 | 0, 0 | 15.8 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 10 to 20 words over a cut | 12 | 4.72 | **5.29** | 3.08 | 3.28 | 3.49 | 4.66 | 0, 0 | 19.1 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase over two cuts (a whole piece and words on both sides) | 12 | 0.76 | **0.92** | 1.06 | 1.23 | 1.14 | 1.36 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word | 12 | 0.81 | **0.87** | 0.86 | 0.89 | 0.88 | 0.88 | 0, 0 | 64.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| prefix of one word | 12 | 1.45 | **1.09** | 1.25 | 1.27 | 1.50 | 1.48 | 0, 0 | 64.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of several words (gate 5: the scan) | 2 | 128.26 | **150.71** | 216.42 | 221.02 | 148.81 | 211.25 | 0, 0 | 9.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| word, with the trace id of its span | 12 | 0.65 | **0.56** | 1.06 | 0.96 | 1.02 | 0.82 | 0, 0 | 17.0 | 1920.8 | 1920.8 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 6 words over a cut, with the trace id of its span | 12 | 1.37 | **1.06** | 1.16 | 0.99 | 1.36 | 0.93 | 0, 0 | 15.2 | 1325.3 | 1325.3 | 422.2 | 45.7 | 376.6 | 0.0 |
| phrase of 10 to 20 words over a cut, with the trace id of its span | 12 | 2.09 | **2.02** | 1.35 | 1.21 | 1.27 | 1.31 | 0, 0 | 15.0 | 1227.5 | 1138.8 | 458.8 | 76.2 | 365.0 | 1.2 |
| phrase of 2 to 6 words over a cut, with the hour of its span | 12 | 1.17 | **1.28** | 0.97 | 1.19 | 1.13 | 1.22 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 6 words over a cut, with the user id of its span | 12 | 4.62 | **4.30** | 2.94 | 3.11 | 3.99 | 3.87 | 0, 0 | 15.8 | 1594.7 | 2106.0 | 359.8 | 33.6 | 455.4 | 14.7 |
| phrase of 2 to 6 words over a cut, with the trace id of another span (a miss) | 12 | 0.34 | **0.09** | 0.53 | 0.44 | 0.56 | 0.29 | 0, 0 | 15.0 | 1021.2 | 1021.2 | 247.5 | 1.2 | 246.2 | 0.0 |
| phrase of 2 to 6 words over a cut with a word that is nowhere, with the trace id of its span (a near miss) | 12 | 2.55 | **0.45** | 1.34 | 0.91 | 1.20 | 0.74 | 0, 0 | 15.0 | 915.0 | 0.0 | 215.0 | 0.0 | 0.0 | 0.0 |
| word, with the user id of its span | 12 | 1.17 | **0.80** | 1.11 | 1.04 | 0.89 | 1.27 | 0, 0 | 23.8 | 15958.9 | 15082.9 | 0.0 | 0.0 | 0.0 | 2.7 |
| word, with the hour of its span | 12 | 1.03 | **1.11** | 1.12 | 1.11 | 1.41 | 1.09 | 0, 0 | 19.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 10 to 20 words over a cut, with the user id of its span | 12 | 4.20 | **2.98** | 2.98 | 1.96 | 3.45 | 2.41 | 0, 0 | 15.0 | 1783.2 | 3185.2 | 455.6 | 27.5 | 735.9 | 14.3 |
| phrase of 10 to 20 words over a cut, with the hour of its span | 12 | 2.03 | **2.22** | 1.68 | 1.66 | 2.13 | 2.05 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word, with the trace id of its span | 12 | 0.83 | **0.88** | 0.89 | 0.87 | 0.94 | 0.88 | 0, 0 | 17.2 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word, with the user id of its span | 12 | 0.89 | **0.88** | 0.92 | 0.87 | 0.85 | 0.86 | 0, 0 | 29.8 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word, with the hour of its span | 12 | 0.91 | **0.88** | 0.95 | 0.86 | 0.96 | 0.86 | 0, 0 | 27.6 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |

## real-lmcache: 48034 spans, 11 segments
| kind | queries | count on/off before | after | newest 50 before | after | 4 threads before | after | not the same (before, after) | calls of one exercise (mean) | candidates of one exercise before | after | to holds before | after | refused by the check | segments from the word |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word | 12 | 2.11 | **2.18** | 1.17 | 1.19 | 1.43 | 1.54 | 0, 0 | 60.5 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 4 words inside a piece | 12 | 0.75 | **0.74** | 0.77 | 0.77 | 0.72 | 0.69 | 0, 0 | 55.1 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 6 words over a cut | 12 | 0.63 | **0.62** | 0.69 | 0.68 | 0.60 | 0.59 | 0, 0 | 33.5 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 10 to 20 words inside a piece | 12 | 1.48 | **1.50** | 1.40 | 1.40 | 1.71 | 1.68 | 0, 0 | 28.8 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 10 to 20 words over a cut | 12 | 0.23 | **0.24** | 0.26 | 0.29 | 0.26 | 0.28 | 0, 0 | 27.5 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase over two cuts (a whole piece and words on both sides) | 12 | 0.03 | **0.03** | 0.03 | 0.03 | 0.02 | 0.02 | 0, 0 | 29.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word | 12 | 0.97 | **0.99** | 0.98 | 1.02 | 1.12 | 1.03 | 0, 0 | 64.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| prefix of one word | 12 | 1.61 | **1.49** | 1.35 | 1.31 | 1.74 | 1.76 | 0, 0 | 64.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of several words (gate 5: the scan) | 2 | 278.90 | **314.62** | 278.25 | 308.13 | 503.43 | 559.65 | 0, 0 | 35.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| word, with the trace id of its span | 12 | 0.37 | **0.35** | 0.94 | 0.93 | 0.77 | 0.79 | 0, 0 | 16.9 | 1295.5 | 1221.8 | 0.0 | 0.0 | 0.0 | 1.2 |
| phrase of 2 to 6 words over a cut, with the trace id of its span | 12 | 0.37 | **0.33** | 0.61 | 0.59 | 0.47 | 0.45 | 0, 0 | 15.7 | 1104.5 | 1006.7 | 644.2 | 457.2 | 151.2 | 2.6 |
| phrase of 10 to 20 words over a cut, with the trace id of its span | 12 | 1.58 | **1.56** | 1.21 | 1.19 | 1.37 | 1.45 | 0, 0 | 15.9 | 1125.4 | 1076.7 | 628.5 | 504.5 | 107.8 | 1.2 |
| phrase of 2 to 6 words over a cut, with the hour of its span | 12 | 0.88 | **0.96** | 0.98 | 0.98 | 0.88 | 0.95 | 0, 0 | 16.2 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 6 words over a cut, with the user id of its span | 12 | 1.42 | **0.93** | 1.19 | 0.98 | 1.48 | 1.17 | 0, 0 | 16.0 | 2731.6 | 1721.1 | 1575.8 | 616.2 | 399.2 | 8.1 |
| phrase of 2 to 6 words over a cut, with the trace id of another span (a miss) | 12 | 0.42 | **0.23** | 0.68 | 0.57 | 0.62 | 0.41 | 0, 0 | 15.6 | 1156.6 | 846.6 | 662.8 | 241.3 | 244.0 | 0.0 |
| phrase of 2 to 6 words over a cut with a word that is nowhere, with the trace id of its span (a near miss) | 12 | 2.27 | **0.25** | 1.50 | 0.71 | 1.61 | 0.72 | 0, 0 | 15.0 | 1185.0 | 0.0 | 688.8 | 0.0 | 0.0 | 0.0 |
| word, with the user id of its span | 12 | 0.51 | **0.41** | 0.97 | 0.94 | 1.01 | 0.86 | 0, 0 | 18.4 | 3412.8 | 2833.8 | 0.0 | 0.0 | 0.0 | 4.1 |
| word, with the hour of its span | 12 | 1.11 | **1.09** | 1.03 | 1.02 | 1.00 | 1.05 | 0, 0 | 17.8 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 10 to 20 words over a cut, with the user id of its span | 12 | 1.12 | **1.47** | 1.36 | 1.19 | 1.60 | 1.51 | 0, 0 | 16.8 | 2422.2 | 1972.0 | 1340.7 | 726.2 | 442.1 | 4.0 |
| phrase of 10 to 20 words over a cut, with the hour of its span | 12 | 0.34 | **0.34** | 0.39 | 0.39 | 0.33 | 0.33 | 0, 0 | 17.5 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word, with the trace id of its span | 12 | 1.18 | **1.13** | 1.17 | 1.18 | 1.18 | 1.20 | 0, 0 | 17.3 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word, with the user id of its span | 12 | 1.07 | **1.06** | 1.07 | 1.07 | 1.08 | 1.07 | 0, 0 | 22.2 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word, with the hour of its span | 12 | 1.10 | **1.10** | 1.09 | 1.09 | 1.09 | 1.08 | 0, 0 | 20.8 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
