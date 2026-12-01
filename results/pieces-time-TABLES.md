# Search times with pieces against today (ANU-72, step 1b)

Made by `node bench/magpie/pieces-time-table.mjs` from `results/pieces-time-*.json` (runs of `magpie-bench pieces-time`; the order of the runs: `results/pieces-time-run.log`).
One machine, AC power, nothing else running, one thread, throw-away indexes (not a store). Each time is the median of 7 warm runs of one needle; a cell is the sum over the needles of a kind.
Ratio = time with pieces / time today: above 1, pieces are slower. `auto` is the rule of step 1b (two rounds); `piece` and `scan` are the two ways of step 2, each forced.
Count: the number of spans that match. Spans: the 50 newest spans that match. Traces: the count and the 50 newest traces with a span that matches.

## heavy

126502 spans, 9000 traces, 8 segments today, 8 with pieces, 341 needles.

| Kind of search | Needles | Spans: today, ms each | Spans: pieces, ms each | Count: ratio (r1 / r2) | Spans: ratio (r1 / r2) | Traces: ratio (r1 / r2) | Spans, `piece` forced | Spans, `scan` forced | Spans: worst needle |
|---|---|---|---|---|---|---|---|---|---|
| letters inside a word | 7 | 50.529 | 60.151 | 1.19 / 1.19 | 1.19 / 1.19 | 1.19 / 1.18 | 1.61 | 1.03 | 1.47 |
| phrase: 10 positions or more (the bad case of step 1) | 25 | 0.641 | 0.977 | 1.51 / 1.51 | 1.52 / 1.51 | 1.47 / 1.47 | 1.51 | 12.33 | 9.33 |
| phrase: every match inside a piece or inline | 88 | 0.389 | 0.710 | 1.93 / 1.94 | 1.83 / 1.82 | 1.84 / 1.85 | 1.82 | 17.85 | 8.73 |
| phrase: found only over a border in some span | 89 | 0.405 | 0.767 | 2 / 2 | 1.89 / 1.89 | 1.9 / 1.89 | 1.89 | 19.92 | 9.33 |
| phrase: not in the data | 45 | 0.116 | 0.597 | 5.81 / 5.73 | 5.14 / 5.07 | 4.61 / 4.55 | 5.09 | 21.45 | 13.26 |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 0.126 | 0.554 | 4.85 / 4.9 | 4.39 / 4.4 | 3.89 / 3.89 | 4.37 | 24.73 | 12.62 |
| two words | 15 | 0.779 | 21.452 | 126.22 / 125.23 | 27.53 / 26.84 | 40.87 / 40.32 | 32.64 | 27.58 | 46.31 |
| word: common (0.1% to 50%) | 24 | 0.633 | 9.028 | 263.28 / 263.98 | 14.25 / 14.39 | 22.62 / 22.65 | 14.39 | 16.94 | 25.56 |
| word: in most spans (50% or more) | 7 | 1.091 | 17.941 | 65.77 / 66.34 | 16.44 / 16.55 | 19.06 / 19.03 | 63.29 | 16.81 | 27.84 |
| word: not in the data | 5 | 0.029 | 0.084 | 3 / 3 | 2.9 / 2.83 | 1.42 / 1.42 | 2.86 | 2.84 | 2.93 |
| word: rare (under 0.1% of spans) | 21 | 0.074 | 0.136 | 3.61 / 4.28 | 1.85 / 1.83 | 1.44 / 1.44 | 1.84 | 82.02 | 2.5 |

## small

809982 spans, 90000 traces, 2 segments today, 2 with pieces, 343 needles.

| Kind of search | Needles | Spans: today, ms each | Spans: pieces, ms each | Count: ratio (r1 / r2) | Spans: ratio (r1 / r2) | Traces: ratio (r1 / r2) | Spans, `piece` forced | Spans, `scan` forced | Spans: worst needle |
|---|---|---|---|---|---|---|---|---|---|
| letters inside a word | 7 | 14.487 | 43.573 | 3.12 / 3.13 | 3.01 / 2.98 | 2.95 / 2.87 | 3 | 3.54 | 5.07 |
| phrase: 10 positions or more (the bad case of step 1) | 23 | 0.165 | 0.815 | 6.2 / 6.23 | 4.95 / 4.91 | 3.07 / 3.07 | 4.89 | 128.58 | 11 |
| phrase: every match inside a piece or inline | 103 | 0.069 | 0.249 | 8.71 / 8.7 | 3.62 / 3.61 | 1.88 / 1.87 | 3.63 | 257.99 | 16.43 |
| phrase: found only over a border in some span | 72 | 0.114 | 0.520 | 8.29 / 8.3 | 4.55 / 4.55 | 2.62 / 2.63 | 4.54 | 187.43 | 11.96 |
| phrase: not in the data | 42 | 0.027 | 0.198 | 9.6 / 9.65 | 7.25 / 7.2 | 1.89 / 1.88 | 7.21 | 210.91 | 19.91 |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 0.025 | 0.206 | 11.64 / 11.54 | 8.36 / 8.3 | 1.95 / 1.95 | 8.29 | 219.58 | 18.8 |
| two words | 15 | 0.468 | 16.050 | 131.67 / 133.16 | 34.29 / 34.49 | 37.83 / 38.13 | 34.59 | 105.16 | 66.72 |
| word: common (0.1% to 50%) | 38 | 0.790 | 14.523 | 152.84 / 151.81 | 18.38 / 18.42 | 14.03 / 14.06 | 18.42 | 34.02 | 34.03 |
| word: in most spans (50% or more) | 2 | 2.588 | 70.250 | 82.38 / 81.17 | 27.14 / 27.33 | 19.17 / 19.31 | 27.35 | 13.62 | 30.81 |
| word: not in the data | 5 | 0.008 | 0.009 | 1 / 1 | 1.13 / 1.13 | 1.05 / 1.06 | 1.13 | 1.13 | 1.13 |
| word: rare (under 0.1% of spans) | 19 | 0.527 | 1.383 | 209.04 / 212.16 | 2.62 / 2.61 | 2.99 / 2.99 | 2.62 | 41.89 | 3.02 |

## real-swe-smith

341370 spans, 6026 traces, 2 segments today, 2 with pieces, 350 needles.

| Kind of search | Needles | Spans: today, ms each | Spans: pieces, ms each | Count: ratio (r1 / r2) | Spans: ratio (r1 / r2) | Traces: ratio (r1 / r2) | Spans, `piece` forced | Spans, `scan` forced | Spans: worst needle |
|---|---|---|---|---|---|---|---|---|---|
| letters inside a word | 6 | 34.354 | 36.000 | 1.05 / 1.02 | 1.05 / 1.02 | 1.04 / 1.02 | 1.04 | 0.95 | 1.22 |
| phrase: 10 positions or more (the bad case of step 1) | 25 | 0.391 | 0.877 | 2.85 / 2.81 | 2.25 / 2.21 | 2.54 / 2.53 | 2.2 | 23.23 | 5.79 |
| phrase: every match inside a piece or inline | 76 | 1.744 | 5.000 | 3.38 / 3.41 | 2.87 / 2.87 | 3.11 / 3.14 | 2.88 | 6.28 | 7.77 |
| phrase: found only over a border in some span | 87 | 1.251 | 4.089 | 3.95 / 4 | 3.27 / 3.28 | 3.59 / 3.62 | 3.27 | 9.35 | 7.78 |
| phrase: not in the data | 43 | 0.589 | 1.369 | 2.37 / 2.35 | 2.32 / 2.35 | 2.28 / 2.3 | 2.34 | 7.44 | 17.29 |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 0.199 | 0.566 | 3.01 / 2.98 | 2.84 / 2.94 | 2.86 / 2.81 | 2.86 | 19.9 | 8.43 |
| phrase: some matches over a border | 15 | 0.765 | 1.858 | 3.93 / 4.04 | 2.43 / 2.44 | 3.15 / 3.24 | 2.46 | 15.44 | 13.81 |
| two words | 15 | 1.342 | 43.364 | 71.98 / 72.11 | 32.3 / 32.32 | 40.49 / 40.75 | 32 | 19.79 | 63.56 |
| word: common (0.1% to 50%) | 30 | 0.711 | 12.177 | 212.71 / 213.22 | 17.13 / 17.22 | 26.92 / 27.1 | 17.06 | 16.51 | 35.15 |
| word: in most spans (50% or more) | 6 | 2.058 | 52.974 | 76.8 / 76.85 | 25.73 / 25.82 | 29.78 / 29.95 | 25.72 | 9.57 | 37.06 |
| word: not in the data | 5 | 0.024 | 0.054 | 1 / 1.2 | 2.25 / 2.2 | 1.38 / 1.38 | 2.25 | 2.22 | 2.25 |
| word: rare (under 0.1% of spans) | 27 | 0.472 | 0.724 | 71.64 / 88.64 | 1.53 / 1.53 | 2.67 / 2.69 | 1.53 | 17.12 | 2.01 |

## real-wildchat

454445 spans, 119714 traces, 2 segments today, 2 with pieces, 344 needles.

| Kind of search | Needles | Spans: today, ms each | Spans: pieces, ms each | Count: ratio (r1 / r2) | Spans: ratio (r1 / r2) | Traces: ratio (r1 / r2) | Spans, `piece` forced | Spans, `scan` forced | Spans: worst needle |
|---|---|---|---|---|---|---|---|---|---|
| letters inside a word | 6 | 88.943 | 102.558 | 1.16 / 1.15 | 1.15 / 1.15 | 1.15 / 1.15 | 1.15 | 1.08 | 1.34 |
| phrase: 10 positions or more (the bad case of step 1) | 25 | 0.280 | 0.777 | 4.43 / 4.38 | 2.78 / 2.81 | 2.15 / 2.14 | 2.8 | 35.9 | 8.99 |
| phrase: every match inside a piece or inline | 81 | 0.196 | 0.604 | 5.76 / 5.69 | 3.08 / 3.09 | 2.07 / 2.08 | 3.07 | 36.82 | 19.44 |
| phrase: found only over a border in some span | 92 | 0.406 | 1.244 | 4.59 / 4.59 | 3.06 / 3.06 | 2.54 / 2.54 | 3.07 | 25.98 | 12.94 |
| phrase: not in the data | 42 | 0.121 | 0.431 | 4 / 4.01 | 3.56 / 3.6 | 1.88 / 1.86 | 3.55 | 28.96 | 12.77 |
| phrase: over a cut, one word changed (new in step 1b) | 38 | 0.120 | 0.401 | 3.74 / 3.71 | 3.34 / 3.32 | 1.77 / 1.77 | 3.3 | 38.33 | 12.02 |
| phrase: some matches over a border | 4 | 0.666 | 2.221 | 5.72 / 5.56 | 3.33 / 3.43 | 3.21 / 3.14 | 3.39 | 18.34 | 4.9 |
| two words | 15 | 1.356 | 40.186 | 118.95 / 118.85 | 29.65 / 30 | 32.59 / 32.71 | 29.56 | 22.53 | 66.44 |
| word: common (0.1% to 50%) | 35 | 1.499 | 19.543 | 179.81 / 175.21 | 13.03 / 12.98 | 16.04 / 15.81 | 13 | 10.45 | 17.68 |
| word: in most spans (50% or more) | 1 | 7.526 | 37.360 | 14400.5 / 13922 | 4.96 / 4.87 | 8.63 / 8.63 | 4.86 | 3.06 | 4.96 |
| word: not in the data | 5 | 0.024 | 0.052 | 1.2 / 1 | 2.15 / 2.19 | 1.05 / 1.05 | 2.15 | 2.16 | 2.17 |
| word: rare (under 0.1% of spans) | 25 | 0.405 | 0.717 | 96.79 / 114.61 | 1.77 / 1.77 | 1.74 / 1.73 | 1.78 | 21.24 | 2.77 |

## real-lmcache-new

48034 spans, 767 traces, 1 segments today, 1 with pieces, 350 needles.

| Kind of search | Needles | Spans: today, ms each | Spans: pieces, ms each | Count: ratio (r1 / r2) | Spans: ratio (r1 / r2) | Traces: ratio (r1 / r2) | Spans, `piece` forced | Spans, `scan` forced | Spans: worst needle |
|---|---|---|---|---|---|---|---|---|---|
| letters inside a word | 6 | 14.514 | 14.157 | 0.97 / 0.98 | 0.98 / 0.97 | 0.97 / 0.97 | 0.97 | 0.82 | 1.37 |
| phrase: 10 positions or more (the bad case of step 1) | 24 | 0.537 | 1.231 | 2.67 / 2.58 | 2.29 / 2.24 | 2.47 / 2.44 | 2.28 | 3.93 | 6.56 |
| phrase: every match inside a piece or inline | 74 | 0.621 | 1.562 | 3.46 / 3.47 | 2.51 / 2.5 | 3 / 3.01 | 2.51 | 3.25 | 7.59 |
| phrase: found only over a border in some span | 91 | 0.526 | 1.605 | 4.54 / 4.46 | 3.05 / 3.01 | 3.79 / 3.77 | 3.03 | 4.37 | 8.14 |
| phrase: not in the data | 44 | 0.035 | 0.154 | 5.02 / 4.91 | 4.36 / 4.25 | 3.82 / 3.8 | 4.33 | 11.48 | 19.4 |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 0.071 | 0.686 | 10.76 / 10.56 | 9.61 / 9.56 | 9.07 / 8.87 | 9.51 | 12.88 | 64.64 |
| phrase: some matches over a border | 11 | 0.530 | 1.601 | 7.69 / 8.02 | 3.02 / 3.03 | 4.7 / 4.62 | 3.01 | 4.45 | 9.29 |
| two words | 15 | 0.635 | 8.853 | 80.43 / 79.01 | 13.95 / 13.81 | 25.93 / 25.71 | 13.87 | 6.92 | 20.02 |
| word: common (0.1% to 50%) | 29 | 0.515 | 2.600 | 247.03 / 235.65 | 5.05 / 5 | 12.21 / 11.95 | 5.03 | 3.84 | 10.9 |
| word: in most spans (50% or more) | 7 | 0.712 | 10.980 | 109.49 / 105.68 | 15.42 / 15.37 | 27.51 / 27.53 | 15.4 | 5.17 | 21 |
| word: not in the data | 5 | 0.006 | 0.011 | 1 / 1 | 1.9 / 1.87 | 1.25 / 1.17 | 1.77 | 1.9 | 2 |
| word: rare (under 0.1% of spans) | 28 | 0.129 | 0.146 | 7.35 / 10.83 | 1.13 / 1.12 | 1.44 / 1.44 | 1.12 | 8.57 | 1.37 |

## real-lmcache

48034 spans, 767 traces, 4 segments today, 4 with pieces, 351 needles.

| Kind of search | Needles | Spans: today, ms each | Spans: pieces, ms each | Count: ratio (r1 / r2) | Spans: ratio (r1 / r2) | Traces: ratio (r1 / r2) | Spans, `piece` forced | Spans, `scan` forced | Spans: worst needle |
|---|---|---|---|---|---|---|---|---|---|
| letters inside a word | 6 | 20.086 | 15.337 | 0.75 / 0.76 | 0.76 / 0.77 | 0.76 / 0.76 | 0.98 | 0.8 | 0.8 |
| phrase: 10 positions or more (the bad case of step 1) | 25 | 35.232 | 5.302 | 0.14 / 0.14 | 0.15 / 0.15 | 0.14 / 0.14 | 0.15 | 0.2 | 1.87 |
| phrase: every match inside a piece or inline | 75 | 2.522 | 1.578 | 0.54 / 0.55 | 0.63 / 0.64 | 0.56 / 0.58 | 0.67 | 2.05 | 2.17 |
| phrase: found only over a border in some span | 85 | 14.740 | 5.126 | 0.33 / 0.33 | 0.35 / 0.35 | 0.33 / 0.33 | 0.35 | 0.47 | 2.99 |
| phrase: not in the data | 46 | 1.155 | 1.805 | 1.56 / 1.62 | 1.56 / 1.62 | 1.56 / 1.62 | 1.63 | 2.56 | 13.2 |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 1.808 | 1.556 | 0.86 / 0.88 | 0.86 / 0.89 | 0.86 / 0.89 | 0.89 | 1.54 | 7.89 |
| phrase: some matches over a border | 15 | 6.207 | 5.758 | 0.92 / 0.93 | 0.93 / 0.95 | 0.92 / 0.94 | 1.09 | 1.48 | 1.84 |
| two words | 15 | 0.666 | 4.530 | 43.55 / 42 | 6.81 / 6.89 | 13.25 / 13.42 | 16.27 | 10.64 | 11.83 |
| word: common (0.1% to 50%) | 31 | 0.557 | 1.336 | 70.5 / 70.18 | 2.4 / 2.4 | 5.7 / 5.78 | 2.4 | 8.91 | 6.02 |
| word: in most spans (50% or more) | 7 | 0.783 | 4.058 | 33.94 / 32.42 | 5.19 / 5.2 | 9.24 / 9.34 | 15.18 | 5.15 | 5.9 |
| word: not in the data | 5 | 0.020 | 0.027 | 2 / 2 | 1.38 / 1.35 | 1.2 / 1.19 | 1.34 | 1.36 | 1.42 |
| word: rare (under 0.1% of spans) | 26 | 0.232 | 0.253 | 3.7 / 4 | 1.09 / 1.07 | 1.37 / 1.36 | 1.06 | 13.66 | 1.66 |

## real-swe-smith-full-history

341370 spans, 6026 traces, 19 segments today, 19 with pieces, 353 needles.

| Kind of search | Needles | Spans: today, ms each | Spans: pieces, ms each | Count: ratio (r1 / r2) | Spans: ratio (r1 / r2) | Traces: ratio (r1 / r2) | Spans, `piece` forced | Spans, `scan` forced | Spans: worst needle |
|---|---|---|---|---|---|---|---|---|---|
| letters inside a word | 6 | 74.352 | 60.398 | 0.81 / 0.81 | 0.81 / 0.82 | 0.81 / 0.82 | 0.81 | 1.14 | 1.02 |
| phrase: 10 positions or more (the bad case of step 1) | 25 | 13.630 | 3.827 | 0.25 / 0.25 | 0.28 / 0.28 | 0.25 / 0.25 | 0.28 | 2.6 | 6.48 |
| phrase: every match inside a piece or inline | 70 | 6.857 | 4.524 | 0.62 / 0.62 | 0.66 / 0.66 | 0.63 / 0.63 | 0.66 | 5.39 | 5.52 |
| phrase: found only over a border in some span | 88 | 10.797 | 8.453 | 0.76 / 0.77 | 0.78 / 0.78 | 0.77 / 0.77 | 0.77 | 4.26 | 6.48 |
| phrase: not in the data | 44 | 2.657 | 1.847 | 0.67 / 0.67 | 0.7 / 0.69 | 0.68 / 0.68 | 0.7 | 6.93 | 10.22 |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 3.563 | 1.735 | 0.46 / 0.46 | 0.49 / 0.49 | 0.47 / 0.47 | 0.49 | 4.96 | 8.3 |
| phrase: some matches over a border | 21 | 11.161 | 10.415 | 0.92 / 0.92 | 0.93 / 0.93 | 0.93 / 0.92 | 0.94 | 5.05 | 2.99 |
| two words | 15 | 2.537 | 33.896 | 29.59 / 32.03 | 13.36 / 14.03 | 15.57 / 16 | 27.04 | 21.96 | 23.24 |
| word: common (0.1% to 50%) | 35 | 0.802 | 5.133 | 70.99 / 67.87 | 6.4 / 6.38 | 12.08 / 12.05 | 6.41 | 46.21 | 14.62 |
| word: in most spans (50% or more) | 7 | 2.235 | 25.721 | 32.71 / 32.64 | 11.51 / 11.52 | 13.87 / 13.89 | 33.12 | 11.48 | 15.3 |
| word: not in the data | 5 | 0.094 | 0.141 | 3.33 / 3.13 | 1.51 / 1.51 | 1.39 / 1.4 | 1.51 | 1.52 | 1.52 |
| word: rare (under 0.1% of spans) | 22 | 0.591 | 0.679 | 6.79 / 6.8 | 1.15 / 1.14 | 1.66 / 1.65 | 1.14 | 40.96 | 1.36 |

## All data sets: spans list ratio (count ratio), round 1 of `auto`

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| letters inside a word | 1.19 (1.19) | 3.01 (3.12) | 1.05 (1.05) | 1.15 (1.16) | 0.98 (0.97) | 0.76 (0.75) | 0.81 (0.81) |
| phrase: 10 positions or more (the bad case of step 1) | 1.52 (1.51) | 4.95 (6.2) | 2.25 (2.85) | 2.78 (4.43) | 2.29 (2.67) | 0.15 (0.14) | 0.28 (0.25) |
| phrase: every match inside a piece or inline | 1.83 (1.93) | 3.62 (8.71) | 2.87 (3.38) | 3.08 (5.76) | 2.51 (3.46) | 0.63 (0.54) | 0.66 (0.62) |
| phrase: found only over a border in some span | 1.89 (2) | 4.55 (8.29) | 3.27 (3.95) | 3.06 (4.59) | 3.05 (4.54) | 0.35 (0.33) | 0.78 (0.76) |
| phrase: not in the data | 5.14 (5.81) | 7.25 (9.6) | 2.32 (2.37) | 3.56 (4) | 4.36 (5.02) | 1.56 (1.56) | 0.7 (0.67) |
| phrase: over a cut, one word changed (new in step 1b) | 4.39 (4.85) | 8.36 (11.64) | 2.84 (3.01) | 3.34 (3.74) | 9.61 (10.76) | 0.86 (0.86) | 0.49 (0.46) |
| phrase: some matches over a border | - | - | 2.43 (3.93) | 3.33 (5.72) | 3.02 (7.69) | 0.93 (0.92) | 0.93 (0.92) |
| two words | 27.53 (126.22) | 34.29 (131.67) | 32.3 (71.98) | 29.65 (118.95) | 13.95 (80.43) | 6.81 (43.55) | 13.36 (29.59) |
| word: common (0.1% to 50%) | 14.25 (263.28) | 18.38 (152.84) | 17.13 (212.71) | 13.03 (179.81) | 5.05 (247.03) | 2.4 (70.5) | 6.4 (70.99) |
| word: in most spans (50% or more) | 16.44 (65.77) | 27.14 (82.38) | 25.73 (76.8) | 4.96 (14400.5) | 15.42 (109.49) | 5.19 (33.94) | 11.51 (32.71) |
| word: not in the data | 2.9 (3) | 1.13 (1) | 2.25 (1) | 2.15 (1.2) | 1.9 (1) | 1.38 (2) | 1.51 (3.33) |
| word: rare (under 0.1% of spans) | 1.85 (3.61) | 2.62 (209.04) | 1.53 (71.64) | 1.77 (96.79) | 1.13 (7.35) | 1.09 (3.7) | 1.15 (6.79) |

Runs with a wrong answer, all files: 0.

