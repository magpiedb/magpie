
## small: 809982 spans, 3 segments
| kind | queries | count on/off before | after | newest 50 before | after | 4 threads before | after | not the same (before, after) | calls of one exercise (mean) | candidates of one exercise before | after | to holds before | after | refused by the check | segments from the word |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word | 12 | 5.47 | **4.53** | 1.24 | 0.99 | 2.16 | 2.05 | 0, 0 | 58.5 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 4 words inside a piece | 12 | 0.99 | **2.29** | 1.14 | 1.07 | 0.82 | 1.61 | 0, 0 | 15.2 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 6 words over a cut | 12 | 1.66 | **1.75** | 1.29 | 1.48 | 1.35 | 1.34 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 10 to 20 words inside a piece | 12 | 1.46 | **0.93** | 1.63 | 1.18 | 1.47 | 1.40 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 10 to 20 words over a cut | 12 | 2.98 | **1.92** | 1.47 | 1.98 | 2.58 | 2.32 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase over two cuts (a whole piece and words on both sides) | 12 | 1.22 | **1.34** | 1.59 | 1.36 | 1.94 | 2.00 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word | 12 | 1.11 | **1.21** | 1.22 | 1.25 | 1.18 | 1.17 | 0, 0 | 61.6 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| prefix of one word | 12 | 1.79 | **2.10** | 1.17 | 1.06 | 1.10 | 1.50 | 0, 0 | 57.2 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of several words (gate 5: the scan) | 2 | 454.01 | **469.51** | 917.34 | 910.52 | 1037.91 | 1014.54 | 0, 0 | 9.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| word, with the trace id of its span | 12 | 0.40 | **0.55** | 0.91 | 0.96 | 0.93 | 1.13 | 0, 0 | 15.0 | 152.5 | 152.5 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 6 words over a cut, with the trace id of its span | 12 | 0.97 | **0.40** | 1.03 | 0.99 | 1.25 | 0.49 | 0, 0 | 15.0 | 157.5 | 157.5 | 21.2 | 21.2 | 22.5 | 0.0 |
| phrase of 10 to 20 words over a cut, with the trace id of its span | 12 | 1.16 | **0.76** | 1.25 | 0.76 | 0.84 | 0.59 | 0, 0 | 15.0 | 155.0 | 155.0 | 20.0 | 20.0 | 20.0 | 0.0 |
| phrase of 2 to 6 words over a cut, with the hour of its span | 12 | 2.06 | **1.55** | 1.30 | 1.37 | 1.61 | 1.78 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 6 words over a cut, with the user id of its span | 12 | 1.75 | **1.04** | 1.18 | 1.22 | 1.45 | 1.52 | 0, 0 | 15.0 | 284.5 | 322.1 | 17.5 | 31.2 | 63.6 | 41.1 |
| phrase of 2 to 6 words over a cut, with the trace id of another span (a miss) | 12 | 0.37 | **0.54** | 0.80 | 0.79 | 0.70 | 0.66 | 0, 0 | 15.0 | 115.0 | 115.0 | 0.0 | 0.0 | 31.2 | 0.0 |
| phrase of 2 to 6 words over a cut with a word that is nowhere, with the trace id of its span (a near miss) | 12 | 0.76 | **0.69** | 0.91 | 1.11 | 0.76 | 0.81 | 0, 0 | 15.0 | 157.5 | 157.5 | 0.0 | 0.0 | 33.8 | 0.0 |
| word, with the user id of its span | 12 | 2.19 | **2.55** | 1.04 | 1.21 | 1.49 | 1.66 | 0, 0 | 18.8 | 2598.6 | 2598.6 | 0.0 | 0.0 | 0.0 | 8.8 |
| word, with the hour of its span | 12 | 1.75 | **1.25** | 1.21 | 1.27 | 1.08 | 1.19 | 0, 0 | 16.9 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 10 to 20 words over a cut, with the user id of its span | 12 | 2.00 | **0.98** | 1.76 | 1.22 | 1.74 | 1.05 | 0, 0 | 15.0 | 92.2 | 131.2 | 20.0 | 36.2 | 20.0 | 43.8 |
| phrase of 10 to 20 words over a cut, with the hour of its span | 12 | 1.81 | **1.44** | 2.00 | 1.85 | 1.54 | 1.04 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word, with the trace id of its span | 12 | 1.23 | **1.23** | 1.20 | 1.32 | 1.27 | 1.22 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word, with the user id of its span | 12 | 1.04 | **1.09** | 1.20 | 1.18 | 1.11 | 1.27 | 0, 0 | 24.9 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word, with the hour of its span | 12 | 1.12 | **1.03** | 1.11 | 1.21 | 1.13 | 1.07 | 0, 0 | 23.3 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |

## real-swe-smith: 341370 spans, 4 segments
| kind | queries | count on/off before | after | newest 50 before | after | 4 threads before | after | not the same (before, after) | calls of one exercise (mean) | candidates of one exercise before | after | to holds before | after | refused by the check | segments from the word |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word | 12 | 1.51 | **2.57** | 1.20 | 1.14 | 1.64 | 1.60 | 0, 0 | 64.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 4 words inside a piece | 12 | 1.04 | **1.30** | 1.15 | 1.31 | 1.07 | 1.18 | 0, 0 | 19.5 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 6 words over a cut | 12 | 0.80 | **1.23** | 1.05 | 1.13 | 0.66 | 1.69 | 0, 0 | 19.5 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 10 to 20 words inside a piece | 12 | 2.30 | **2.27** | 1.54 | 1.26 | 1.85 | 1.05 | 0, 0 | 15.8 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 10 to 20 words over a cut | 12 | 6.76 | **5.31** | 3.20 | 1.95 | 3.93 | 3.96 | 0, 0 | 19.1 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase over two cuts (a whole piece and words on both sides) | 12 | 0.93 | **1.12** | 1.11 | 1.16 | 1.14 | 1.13 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word | 12 | 0.87 | **0.72** | 0.92 | 0.89 | 0.92 | 0.86 | 0, 0 | 64.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| prefix of one word | 12 | 1.49 | **1.23** | 1.40 | 1.31 | 1.43 | 1.69 | 0, 0 | 64.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of several words (gate 5: the scan) | 2 | 150.22 | **253.10** | 213.09 | 342.07 | 235.78 | 325.29 | 0, 0 | 9.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| word, with the trace id of its span | 12 | 0.56 | **0.61** | 0.95 | 1.60 | 0.55 | 1.74 | 0, 0 | 17.0 | 1920.8 | 1920.8 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 6 words over a cut, with the trace id of its span | 12 | 1.18 | **1.19** | 1.03 | 0.88 | 1.17 | 0.89 | 0, 0 | 15.2 | 1325.3 | 1325.3 | 45.7 | 45.7 | 376.6 | 0.0 |
| phrase of 10 to 20 words over a cut, with the trace id of its span | 12 | 2.19 | **2.52** | 1.41 | 1.53 | 1.29 | 1.74 | 0, 0 | 15.0 | 1138.8 | 1138.8 | 76.2 | 76.2 | 365.0 | 1.2 |
| phrase of 2 to 6 words over a cut, with the hour of its span | 12 | 1.22 | **1.61** | 0.89 | 1.61 | 0.88 | 0.90 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 6 words over a cut, with the user id of its span | 12 | 4.85 | **4.44** | 3.43 | 1.93 | 3.69 | 3.63 | 0, 0 | 15.8 | 2106.0 | 3304.7 | 33.6 | 71.6 | 734.0 | 15.0 |
| phrase of 2 to 6 words over a cut, with the trace id of another span (a miss) | 12 | 0.15 | **0.13** | 0.58 | 0.27 | 0.31 | 0.36 | 0, 0 | 15.0 | 1021.2 | 1021.2 | 1.2 | 1.2 | 246.2 | 0.0 |
| phrase of 2 to 6 words over a cut with a word that is nowhere, with the trace id of its span (a near miss) | 12 | 0.49 | **0.52** | 0.70 | 0.87 | 0.90 | 0.66 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| word, with the user id of its span | 12 | 0.90 | **0.93** | 0.65 | 0.85 | 1.18 | 1.79 | 0, 0 | 23.8 | 15082.9 | 15082.9 | 0.0 | 0.0 | 0.0 | 2.7 |
| word, with the hour of its span | 12 | 1.07 | **0.87** | 1.19 | 1.07 | 1.39 | 1.08 | 0, 0 | 19.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 10 to 20 words over a cut, with the user id of its span | 12 | 4.46 | **2.88** | 2.10 | 1.32 | 1.88 | 2.15 | 0, 0 | 15.0 | 3181.9 | 3560.8 | 27.5 | 30.0 | 892.0 | 15.0 |
| phrase of 10 to 20 words over a cut, with the hour of its span | 12 | 2.65 | **2.29** | 1.86 | 2.13 | 2.41 | 2.97 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word, with the trace id of its span | 12 | 0.91 | **0.85** | 0.88 | 0.92 | 0.90 | 0.79 | 0, 0 | 17.2 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word, with the user id of its span | 12 | 0.93 | **0.81** | 0.91 | 0.83 | 0.87 | 0.89 | 0, 0 | 29.8 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word, with the hour of its span | 12 | 0.84 | **0.86** | 0.84 | 0.87 | 0.83 | 0.87 | 0, 0 | 27.6 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |

## real-lmcache: 48034 spans, 11 segments
| kind | queries | count on/off before | after | newest 50 before | after | 4 threads before | after | not the same (before, after) | calls of one exercise (mean) | candidates of one exercise before | after | to holds before | after | refused by the check | segments from the word |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word | 12 | 2.76 | **2.52** | 1.05 | 1.42 | 1.46 | 2.07 | 0, 0 | 60.5 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 4 words inside a piece | 12 | 0.73 | **1.41** | 0.78 | 1.06 | 0.75 | 0.64 | 0, 0 | 55.1 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 6 words over a cut | 12 | 0.61 | **0.58** | 0.66 | 0.58 | 0.51 | 0.78 | 0, 0 | 33.5 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 10 to 20 words inside a piece | 12 | 1.62 | **1.46** | 1.54 | 1.67 | 1.89 | 1.95 | 0, 0 | 28.8 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 10 to 20 words over a cut | 12 | 0.25 | **0.18** | 0.26 | 0.29 | 0.28 | 0.59 | 0, 0 | 27.5 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase over two cuts (a whole piece and words on both sides) | 12 | 0.03 | **0.04** | 0.03 | 0.05 | 0.03 | 0.04 | 0, 0 | 29.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word | 12 | 0.99 | **1.02** | 0.97 | 1.13 | 1.07 | 1.17 | 0, 0 | 64.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| prefix of one word | 12 | 1.36 | **1.60** | 1.17 | 1.11 | 2.21 | 1.82 | 0, 0 | 64.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of several words (gate 5: the scan) | 2 | 302.10 | **374.26** | 344.85 | 373.65 | 510.80 | 614.57 | 0, 0 | 35.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| word, with the trace id of its span | 12 | 0.40 | **0.42** | 0.88 | 1.02 | 0.92 | 2.04 | 0, 0 | 16.9 | 1221.8 | 1221.8 | 0.0 | 0.0 | 0.0 | 1.2 |
| phrase of 2 to 6 words over a cut, with the trace id of its span | 12 | 0.31 | **0.16** | 0.66 | 0.32 | 0.50 | 1.16 | 0, 0 | 15.7 | 1006.7 | 1006.7 | 457.2 | 457.2 | 151.2 | 2.6 |
| phrase of 10 to 20 words over a cut, with the trace id of its span | 12 | 2.73 | **2.26** | 0.99 | 0.77 | 1.03 | 0.39 | 0, 0 | 15.9 | 1076.7 | 1076.7 | 504.5 | 504.5 | 107.8 | 1.2 |
| phrase of 2 to 6 words over a cut, with the hour of its span | 12 | 1.30 | **1.28** | 1.14 | 1.32 | 1.11 | 1.42 | 0, 0 | 16.2 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 2 to 6 words over a cut, with the user id of its span | 12 | 1.02 | **1.14** | 0.93 | 1.13 | 1.24 | 2.10 | 0, 0 | 16.0 | 1725.8 | 1733.7 | 620.3 | 627.1 | 400.6 | 8.1 |
| phrase of 2 to 6 words over a cut, with the trace id of another span (a miss) | 12 | 0.37 | **0.11** | 0.73 | 0.63 | 0.51 | 0.44 | 0, 0 | 15.6 | 846.6 | 846.6 | 241.3 | 241.3 | 244.0 | 0.0 |
| phrase of 2 to 6 words over a cut with a word that is nowhere, with the trace id of its span (a near miss) | 12 | 0.24 | **0.24** | 0.90 | 0.71 | 0.69 | 2.17 | 0, 0 | 15.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| word, with the user id of its span | 12 | 0.40 | **0.53** | 0.93 | 0.91 | 0.92 | 0.55 | 0, 0 | 18.4 | 2833.8 | 2833.8 | 0.0 | 0.0 | 0.0 | 4.1 |
| word, with the hour of its span | 12 | 1.19 | **1.70** | 1.08 | 1.06 | 1.07 | 2.12 | 0, 0 | 17.8 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| phrase of 10 to 20 words over a cut, with the user id of its span | 12 | 1.41 | **0.84** | 1.31 | 1.79 | 1.47 | 0.72 | 0, 0 | 16.8 | 1971.3 | 2046.6 | 725.9 | 763.0 | 443.8 | 4.0 |
| phrase of 10 to 20 words over a cut, with the hour of its span | 12 | 0.40 | **0.37** | 0.45 | 0.51 | 0.41 | 0.48 | 0, 0 | 17.5 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word, with the trace id of its span | 12 | 1.26 | **1.15** | 1.35 | 1.24 | 1.07 | 1.10 | 0, 0 | 17.3 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word, with the user id of its span | 12 | 0.98 | **0.96** | 0.98 | 0.96 | 0.86 | 1.10 | 0, 0 | 22.2 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| contains of one word, with the hour of its span | 12 | 1.25 | **1.15** | 0.98 | 1.13 | 1.00 | 1.08 | 0, 0 | 20.8 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
