# Search times with pieces against today: step 1b, W, W with the first filter (ANU-72, step 1c)

Made by `node bench/magpie/pieces-time-table.mjs 1c` from `results/pieces-time-1c-*.json` (runs of `bench/magpie/pieces1c-time.sh` with `RUNS=all`: every long text as pieces; script and order of the runs: `results/pieces-time-1c-run.sh`, `-run.log`).
One machine, AC power, nothing else running, one thread, throw-away indexes (not a store). Each time is the median of 7 warm runs of one needle; a cell is from the sums over the needles of a kind.
A cell: time with pieces / time today, for `the search of step 1b` / `W` (the words of the pieced texts in a list on the span) / `W with the first filter of a phrase`. Above 1: slower than today.

## The 50 newest spans that match

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| letters inside a word | 1.18 / 1.29 / 1.26 | 3.03 / 1.91 / 1.93 | 1.05 / 1.1 / 1.1 | 1.15 / 1.13 / 1.13 | 0.97 / 1.1 / 1.11 | 0.77 / 1.09 / 1.09 | 0.82 / 1.09 / 1.09 |
| phrase: 10 positions or more (the bad case of step 1) | 1.49 / 1.49 / 2.15 | 4.83 / 4.86 / 5.44 | 2.17 / 2.19 / 2.31 | 2.82 / 2.79 / 2.91 | 2.28 / 2.24 / 1.9 | 0.15 / 0.15 / 0.16 | 0.28 / 0.28 / 0.32 |
| phrase: every match inside a piece or inline | 1.82 / 1.82 / 2.02 | 3.61 / 3.64 / 3.64 | 2.87 / 2.87 / 2.46 | 3.05 / 3.06 / 3.2 | 2.52 / 2.52 / 2.13 | 0.64 / 0.64 / 0.68 | 0.66 / 0.66 / 0.81 |
| phrase: found only over a border in some span | 1.87 / 1.87 / 2.29 | 4.5 / 4.53 / 4.82 | 3.26 / 3.27 / 2.94 | 3.06 / 3.06 / 3.2 | 3.04 / 3.02 / 2.49 | 0.34 / 0.34 / 0.35 | 0.77 / 0.78 / 0.98 |
| phrase: not in the data | 5.11 / 5.08 / 5.51 | 7.25 / 7.25 / 7.38 | 2.33 / 2.35 / 2.56 | 3.55 / 3.54 / 3.9 | 4.4 / 4.33 / 4.82 | 1.55 / 1.55 / 1.67 | 0.69 / 0.69 / 0.84 |
| phrase: over a cut, one word changed (new in step 1b) | 4.42 / 4.34 / 4.77 | 8.33 / 8.37 / 8.53 | 2.87 / 2.9 / 3.4 | 3.34 / 3.36 / 3.63 | 9.72 / 9.76 / 7.49 | 0.85 / 0.85 / 0.92 | 0.48 / 0.48 / 0.61 |
| phrase: some matches over a border | - / - / - | - / - / - | 2.45 / 2.43 / 2.34 | 3.31 / 3.35 / 3.5 | 3.04 / 2.98 / 2.49 | 0.95 / 0.95 / 0.99 | 0.93 / 0.93 / 1.24 |
| phrase: three words from three texts (new in step 1c) | 3.64 / 3.59 / 3.89 | 10.17 / 10.22 / 3.24 | 1.78 / 1.79 / 2.13 | 3.37 / 3.4 / 2.98 | 3.58 / 3.63 / 3.33 | 0.23 / 0.24 / 0.33 | 0.74 / 0.75 / 0.87 |
| two words | 27.53 / 1.07 / 1.09 | 34.57 / 0.98 / 0.97 | 32.21 / 0.99 / 0.99 | 29.8 / 1.07 / 1.06 | 13.92 / 1 / 1 | 6.88 / 1.15 / 1.15 | 13.5 / 1.04 / 1.04 |
| word: common (0.1% to 50%) | 14.31 / 1.18 / 1.16 | 18.42 / 1.05 / 1.04 | 17.12 / 1.08 / 1.07 | 13.02 / 1.14 / 1.13 | 5 / 1.02 / 1.02 | 2.4 / 1.03 / 1.04 | 6.4 / 1.11 / 1.1 |
| word: in most spans (50% or more) | 16.8 / 1.14 / 1.14 | 27.77 / 1.13 / 1.14 | 25.95 / 1.04 / 1.03 | 4.9 / 1.29 / 1.29 | 15.59 / 1.02 / 1.02 | 5.21 / 1.03 / 1.03 | 11.62 / 1.07 / 1.07 |
| word: not in the data | 2.89 / 2.8 / 2.79 | 1.13 / 1.13 / 1.1 | 2.26 / 2.26 / 2.27 | 2.12 / 2.08 / 2.1 | 1.83 / 1.83 / 1.83 | 1.35 / 1.34 / 1.38 | 1.5 / 1.44 / 1.44 |
| word: rare (under 0.1% of spans) | 1.85 / 1.74 / 1.73 | 2.61 / 1.02 / 1.03 | 1.52 / 1.08 / 1.08 | 1.77 / 1.08 / 1.08 | 1.12 / 1.05 / 1.04 | 1.07 / 1.05 / 1.04 | 1.15 / 1.09 / 1.08 |

## The count of the spans that match

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| letters inside a word | 1.18 / 1.29 / 1.26 | 3.15 / 1.96 / 1.98 | 1.05 / 1.1 / 1.09 | 1.16 / 1.13 / 1.13 | 0.98 / 1.1 / 1.11 | 0.76 / 1.09 / 1.1 | 0.82 / 1.09 / 1.09 |
| phrase: 10 positions or more (the bad case of step 1) | 1.48 / 1.49 / 2.24 | 6.12 / 6.11 / 6.9 | 2.74 / 2.82 / 3 | 4.4 / 4.38 / 4.62 | 2.64 / 2.62 / 2.13 | 0.13 / 0.13 / 0.15 | 0.24 / 0.24 / 0.29 |
| phrase: every match inside a piece or inline | 1.93 / 1.93 / 2.21 | 8.77 / 8.64 / 8.7 | 3.39 / 3.37 / 2.86 | 5.6 / 5.72 / 6.13 | 3.5 / 3.48 / 2.84 | 0.55 / 0.55 / 0.59 | 0.62 / 0.62 / 0.78 |
| phrase: found only over a border in some span | 1.97 / 1.98 / 2.52 | 8.18 / 8.15 / 8.82 | 3.92 / 3.96 / 3.53 | 4.57 / 4.59 / 4.88 | 4.49 / 4.49 / 3.5 | 0.31 / 0.31 / 0.33 | 0.76 / 0.76 / 0.97 |
| phrase: not in the data | 5.78 / 5.71 / 6.32 | 9.69 / 9.69 / 9.86 | 2.36 / 2.37 / 2.61 | 3.92 / 3.99 / 4.43 | 4.99 / 4.93 / 5.38 | 1.55 / 1.55 / 1.67 | 0.66 / 0.67 / 0.82 |
| phrase: over a cut, one word changed (new in step 1b) | 4.85 / 4.85 / 5.44 | 11.64 / 11.58 / 11.78 | 3.09 / 3.07 / 3.73 | 3.73 / 3.8 / 4.22 | 10.65 / 10.87 / 8.45 | 0.84 / 0.85 / 0.91 | 0.46 / 0.46 / 0.59 |
| phrase: some matches over a border | - / - / - | - / - / - | 3.93 / 3.94 / 3.69 | 5.54 / 5.64 / 5.85 | 8 / 7.82 / 6.31 | 0.94 / 0.94 / 0.98 | 0.92 / 0.93 / 1.24 |
| phrase: three words from three texts (new in step 1c) | 3.76 / 3.8 / 4.17 | 14.64 / 14.61 / 4.31 | 1.79 / 1.78 / 2.15 | 3.66 / 3.67 / 3.16 | 3.75 / 3.68 / 3.37 | 0.22 / 0.23 / 0.32 | 0.73 / 0.74 / 0.86 |
| two words | 126.09 / 0.94 / 0.97 | 131.7 / 0.88 / 0.89 | 71.88 / 0.89 / 0.88 | 118.82 / 1.03 / 1.02 | 79.08 / 0.91 / 0.91 | 42.28 / 1.45 / 1.46 | 29.54 / 0.93 / 0.94 |
| word: common (0.1% to 50%) | 258.76 / 0.88 / 0.89 | 152.9 / 0.91 / 0.9 | 211.58 / 0.86 / 0.87 | 174.82 / 0.86 / 0.89 | 238.15 / 0.96 / 0.96 | 69.91 / 1.07 / 1.08 | 66.44 / 1 / 1.05 |
| word: in most spans (50% or more) | 63.25 / 0.81 / 0.81 | 83.76 / 1.18 / 1.2 | 77.16 / 0.9 / 0.89 | 14178.5 / 356 / 362 | 106.56 / 0.91 / 0.92 | 32.39 / 0.89 / 0.94 | 32.41 / 0.91 / 0.92 |
| word: not in the data | 3 / 1.67 / 2 | 1 / 1 / 1 | 1 / 1 / 1 | 1.2 / 1 / 1 | 1 / 1 / 1 | 2 / 1.8 / 1.8 | 3.33 / 1.33 / 1.33 |
| word: rare (under 0.1% of spans) | 3.54 / 1.45 / 1.44 | 212.88 / 1.61 / 1.57 | 89.48 / 1.37 / 1.38 | 108.42 / 1.57 / 1.53 | 10.43 / 1.84 / 1.97 | 4 / 1.38 / 1.42 | 6.53 / 1.33 / 1.38 |

## The count and the 50 newest traces with a span that matches

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| letters inside a word | 1.18 / 1.29 / 1.26 | 2.97 / 1.87 / 1.9 | 1.04 / 1.09 / 1.09 | 1.16 / 1.13 / 1.13 | 0.95 / 1.11 / 1.09 | 0.77 / 1.1 / 1.09 | 0.82 / 1.09 / 1.08 |
| phrase: 10 positions or more (the bad case of step 1) | 1.44 / 1.49 / 2.18 | 3.07 / 3.09 / 3.39 | 2.48 / 2.51 / 2.66 | 2.12 / 2.13 / 2.2 | 2.45 / 2.47 / 2.03 | 0.14 / 0.14 / 0.15 | 0.25 / 0.25 / 0.3 |
| phrase: every match inside a piece or inline | 1.85 / 1.95 / 2.1 | 1.87 / 1.92 / 1.88 | 3.27 / 3.26 / 2.65 | 2.18 / 2.08 / 2.15 | 3.14 / 3 / 2.5 | 0.59 / 0.59 / 0.62 | 0.63 / 0.63 / 0.79 |
| phrase: found only over a border in some span | 1.88 / 1.94 / 2.37 | 2.63 / 2.66 / 2.77 | 3.7 / 3.71 / 3.22 | 2.59 / 2.53 / 2.64 | 3.85 / 3.78 / 3.02 | 0.32 / 0.32 / 0.34 | 0.76 / 0.77 / 0.97 |
| phrase: not in the data | 4.62 / 4.69 / 4.96 | 1.89 / 1.94 / 1.9 | 2.49 / 2.48 / 2.55 | 1.97 / 1.88 / 1.99 | 4.19 / 3.8 / 4.11 | 1.56 / 1.57 / 1.66 | 0.67 / 0.67 / 0.83 |
| phrase: over a cut, one word changed (new in step 1b) | 3.94 / 4.08 / 4.34 | 1.95 / 1.99 / 1.97 | 3.17 / 3.16 / 3.22 | 1.85 / 1.77 / 1.89 | 9.5 / 8.96 / 6.91 | 0.86 / 0.86 / 0.92 | 0.46 / 0.47 / 0.59 |
| phrase: some matches over a border | - / - / - | - / - / - | 3.27 / 3.35 / 2.97 | 3.17 / 3.14 / 3.27 | 4.7 / 4.67 / 3.74 | 0.97 / 0.97 / 0.98 | 0.92 / 0.93 / 1.24 |
| phrase: three words from three texts (new in step 1c) | 3.36 / 3.46 / 3.64 | 2.1 / 2.14 / 1.3 | 1.99 / 1.99 / 2.12 | 2.37 / 2.22 / 1.99 | 3.92 / 3.46 / 3.22 | 0.26 / 0.26 / 0.33 | 0.73 / 0.74 / 0.87 |
| two words | 41.26 / 0.99 / 1 | 37.65 / 0.99 / 0.98 | 40.49 / 0.95 / 0.93 | 32.59 / 1 / 0.99 | 25.9 / 0.99 / 0.99 | 13.28 / 1.25 / 1.26 | 15.74 / 1.01 / 1.01 |
| word: common (0.1% to 50%) | 22.73 / 1.08 / 1.09 | 14.01 / 1.03 / 1.03 | 26.91 / 1.04 / 1.04 | 15.88 / 1.03 / 1.03 | 12.04 / 1.01 / 1.01 | 5.69 / 1.02 / 1.02 | 12.12 / 1.06 / 1.06 |
| word: in most spans (50% or more) | 19.42 / 1.03 / 1.02 | 19.61 / 1.09 / 1.09 | 30.07 / 1.01 / 1.01 | 8.61 / 1.3 / 1.29 | 27.93 / 1 / 1 | 9.22 / 1 / 1.01 | 14.05 / 1.03 / 1.03 |
| word: not in the data | 1.43 / 1.39 / 1.42 | 1.06 / 1.06 / 1.05 | 1.39 / 1.37 / 1.38 | 1.04 / 1.04 / 1.04 | 1.24 / 1.17 / 1.17 | 1.2 / 1.2 / 1.16 | 1.37 / 1.28 / 1.26 |
| word: rare (under 0.1% of spans) | 1.44 / 1.29 / 1.29 | 2.97 / 1.03 / 1.04 | 2.68 / 1.08 / 1.08 | 1.73 / 1.03 / 1.02 | 1.44 / 1.09 / 1.09 | 1.38 / 1.13 / 1.11 | 1.65 / 1.18 / 1.18 |

Runs with a wrong answer, all files: 0.

