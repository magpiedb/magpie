# Search times of step 1d against today, next to step 1b and W (ANU-72, step 1d)

Made by `node bench/magpie/pieces-time-table.mjs 1d` from `results/pieces-time-1d-*.json` (runs of `bench/magpie/pieces1d-time.sh`) and, for step 1b and W, from `results/pieces-time-1c-*-all-1b.json` and `-all-w.json`.
One machine, AC power, nothing else running, one thread, throw-away indexes (not a store). Each time is the median of 7 warm runs of one needle; a cell is from the sums over the needles of a kind.
A cell: time with pieces / time today, for `step 1b` / `W of step 1c` / `step 1d`. Above 1: slower than today. Each ratio has the "today" of its own session: the first two are from the session of step 1c, so compare them with the third with care (AGENTS.md, rule 2). The kinds that start with `1d:` are new needles: only step 1d has them.

## The 50 newest spans that match

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | - / - / 2.18 | - / - / 3.86 | - / - / 3.67 | - / - / 2.33 | - / - / 4.34 | - / - / 2.25 | - / - / 4.82 |
| 1d: from an own piece into a pointer piece | - / - / 2.39 | - / - / 2.91 | - / - / 3.78 | - / - / 2.05 | - / - / 4.27 | - / - / 0.94 | - / - / 1.32 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | - / - / 1.6 | - / - / 2.02 | - / - / 2.24 | - / - / 1.79 | - / - / 2.28 | - / - / 1.17 | - / - / 1.26 |
| 1d: over the border of two pointer pieces | - / - / 2.06 | - / - / 3.11 | - / - / 3.28 | - / - / 1.9 | - / - / 4.86 | - / - / 2.41 | - / - / 5.27 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | - / - / 29.26 | - / - / 6.14 | - / - / 4.83 | - / - / 3.15 | - / - / 17.25 | - / - / 1.21 | - / - / 1.44 |
| 1d: three words from inside a pointer piece | - / - / 1.58 | - / - / 2.91 | - / - / 3.25 | - / - / 1.83 | - / - / 2.28 | - / - / 0.66 | - / - / 1.43 |
| letters inside a word | 1.18 / 1.29 / 1.6 | 3.03 / 1.91 / 1.9 | 1.05 / 1.1 / 1.24 | 1.15 / 1.13 / 1.36 | 0.97 / 1.1 / 1.24 | 0.77 / 1.09 / 1.41 | 0.82 / 1.09 / 1.39 |
| phrase: 10 positions or more (the bad case of step 1) | 1.49 / 1.49 / 1.5 | 4.83 / 4.86 / 2.02 | 2.17 / 2.19 / 2.06 | 2.82 / 2.79 / 1.79 | 2.28 / 2.24 / 5.93 | 0.15 / 0.15 / 0.41 | 0.28 / 0.28 / 0.61 |
| phrase: every match inside a piece or inline | 1.82 / 1.82 / 1.74 | 3.61 / 3.64 / 2.66 | 2.87 / 2.87 / 2.46 | 3.05 / 3.06 / 2.08 | 2.52 / 2.52 / 2.24 | 0.64 / 0.64 / 0.71 | 0.66 / 0.66 / 0.83 |
| phrase: found only over a border in some span | 1.87 / 1.87 / 1.48 | 4.5 / 4.53 / 2.28 | 3.26 / 3.27 / 2.73 | 3.06 / 3.06 / 1.93 | 3.04 / 3.02 / 3.72 | 0.34 / 0.34 / 0.78 | 0.77 / 0.78 / 1.08 |
| phrase: not in the data | 5.11 / 5.08 / 2.86 | 7.25 / 7.25 / 5.05 | 2.33 / 2.35 / 3.73 | 3.55 / 3.54 / 2.58 | 4.4 / 4.33 / 3.84 | 1.55 / 1.55 / 2.65 | 0.69 / 0.69 / 0.95 |
| phrase: over a cut, one word changed (new in step 1b) | 4.42 / 4.34 / 2.71 | 8.33 / 8.37 / 5.36 | 2.87 / 2.9 / 4.79 | 3.34 / 3.36 / 2.47 | 9.72 / 9.76 / 9.68 | 0.85 / 0.85 / 2.14 | 0.48 / 0.48 / 0.86 |
| phrase: some matches over a border | - / - / - | - / - / - | 2.45 / 2.43 / 2.93 | 3.31 / 3.35 / 1.56 | 3.04 / 2.98 / 1.83 | 0.95 / 0.95 / 1.33 | 0.93 / 0.93 / 1.1 |
| phrase: three words from three texts (new in step 1c) | 3.64 / 3.59 / 2.36 | 10.17 / 10.22 / 6 | 1.78 / 1.79 / 4.25 | 3.37 / 3.4 / 2.38 | 3.58 / 3.63 / 3.95 | 0.23 / 0.24 / 0.38 | 0.74 / 0.75 / 1.2 |
| two words | 27.53 / 1.07 / 1.01 | 34.57 / 0.98 / 1 | 32.21 / 0.99 / 0.99 | 29.8 / 1.07 / 0.98 | 13.92 / 1 / 0.99 | 6.88 / 1.15 / 1.13 | 13.5 / 1.04 / 1.01 |
| word: common (0.1% to 50%) | 14.31 / 1.18 / 1 | 18.42 / 1.05 / 1 | 17.12 / 1.08 / 0.99 | 13.02 / 1.14 / 0.99 | 5 / 1.02 / 0.99 | 2.4 / 1.03 / 1 | 6.4 / 1.11 / 1.02 |
| word: in most spans (50% or more) | 16.8 / 1.14 / 1 | 27.77 / 1.13 / 1.11 | 25.95 / 1.04 / 1 | 4.9 / 1.29 / 1.12 | 15.59 / 1.02 / 0.99 | 5.21 / 1.03 / 1 | 11.62 / 1.07 / 1.01 |
| word: not in the data | 2.89 / 2.8 / 1.03 | 1.13 / 1.13 / 1.08 | 2.26 / 2.26 / 1.04 | 2.12 / 2.08 / 1.03 | 1.83 / 1.83 / 1.17 | 1.35 / 1.34 / 1.03 | 1.5 / 1.44 / 1.04 |
| word: rare (under 0.1% of spans) | 1.85 / 1.74 / 1.01 | 2.61 / 1.02 / 1 | 1.52 / 1.08 / 1 | 1.77 / 1.08 / 1 | 1.12 / 1.05 / 1 | 1.07 / 1.05 / 1.01 | 1.15 / 1.09 / 1.01 |

## The count of the spans that match

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | - / - / 2.97 | - / - / 6.67 | - / - / 6.5 | - / - / 5.17 | - / - / 21.55 | - / - / 2.38 | - / - / 5.02 |
| 1d: from an own piece into a pointer piece | - / - / 3.49 | - / - / 7.82 | - / - / 9.78 | - / - / 7.07 | - / - / 16.37 | - / - / 0.92 | - / - / 1.37 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | - / - / 1.71 | - / - / 2.29 | - / - / 2.71 | - / - / 1.98 | - / - / 2.82 | - / - / 1.28 | - / - / 1.33 |
| 1d: over the border of two pointer pieces | - / - / 2.89 | - / - / 7.43 | - / - / 7.58 | - / - / 4.9 | - / - / 18.24 | - / - / 2.59 | - / - / 5.69 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | - / - / 34.04 | - / - / 8.14 | - / - / 6.55 | - / - / 4.24 | - / - / 20.03 | - / - / 1.22 | - / - / 1.46 |
| 1d: three words from inside a pointer piece | - / - / 1.84 | - / - / 8.07 | - / - / 4.47 | - / - / 2.88 | - / - / 5.14 | - / - / 0.59 | - / - / 1.47 |
| letters inside a word | 1.18 / 1.29 / 1.6 | 3.15 / 1.96 / 1.96 | 1.05 / 1.1 / 1.25 | 1.16 / 1.13 / 1.37 | 0.98 / 1.1 / 1.23 | 0.76 / 1.09 / 1.42 | 0.82 / 1.09 / 1.39 |
| phrase: 10 positions or more (the bad case of step 1) | 1.48 / 1.49 / 1.58 | 6.12 / 6.11 / 2.32 | 2.74 / 2.82 / 2.61 | 4.4 / 4.38 / 2.22 | 2.64 / 2.62 / 7.42 | 0.13 / 0.13 / 0.4 | 0.24 / 0.24 / 0.59 |
| phrase: every match inside a piece or inline | 1.93 / 1.93 / 2.03 | 8.77 / 8.64 / 6.02 | 3.39 / 3.37 / 2.9 | 5.6 / 5.72 / 3.66 | 3.5 / 3.48 / 3.05 | 0.55 / 0.55 / 0.64 | 0.62 / 0.62 / 0.81 |
| phrase: found only over a border in some span | 1.97 / 1.98 / 1.64 | 8.18 / 8.15 / 3.63 | 3.92 / 3.96 / 3.3 | 4.57 / 4.59 / 2.67 | 4.49 / 4.49 / 5.7 | 0.31 / 0.31 / 0.77 | 0.76 / 0.76 / 1.08 |
| phrase: not in the data | 5.78 / 5.71 / 3.46 | 9.69 / 9.69 / 6.73 | 2.36 / 2.37 / 3.88 | 3.92 / 3.99 / 3.01 | 4.99 / 4.93 / 4.38 | 1.55 / 1.55 / 2.66 | 0.66 / 0.67 / 0.95 |
| phrase: over a cut, one word changed (new in step 1b) | 4.85 / 4.85 / 3.28 | 11.64 / 11.58 / 7.49 | 3.09 / 3.07 / 5.46 | 3.73 / 3.8 / 2.92 | 10.65 / 10.87 / 10.92 | 0.84 / 0.85 / 2.15 | 0.46 / 0.46 / 0.85 |
| phrase: some matches over a border | - / - / - | - / - / - | 3.93 / 3.94 / 5.18 | 5.54 / 5.64 / 2.09 | 8 / 7.82 / 3.92 | 0.94 / 0.94 / 1.38 | 0.92 / 0.93 / 1.1 |
| phrase: three words from three texts (new in step 1c) | 3.76 / 3.8 / 2.67 | 14.64 / 14.61 / 8.66 | 1.79 / 1.78 / 4.39 | 3.66 / 3.67 / 2.62 | 3.75 / 3.68 / 4.14 | 0.22 / 0.23 / 0.38 | 0.73 / 0.74 / 1.21 |
| two words | 126.09 / 0.94 / 1.05 | 131.7 / 0.88 / 0.99 | 71.88 / 0.89 / 1.01 | 118.82 / 1.03 / 0.97 | 79.08 / 0.91 / 1.01 | 42.28 / 1.45 / 1.66 | 29.54 / 0.93 / 1.02 |
| word: common (0.1% to 50%) | 258.76 / 0.88 / 1.14 | 152.9 / 0.91 / 1 | 211.58 / 0.86 / 0.98 | 174.82 / 0.86 / 0.97 | 238.15 / 0.96 / 1.07 | 69.91 / 1.07 / 1.19 | 66.44 / 1 / 1.15 |
| word: in most spans (50% or more) | 63.25 / 0.81 / 1.03 | 83.76 / 1.18 / 1.26 | 77.16 / 0.9 / 0.99 | 14178.5 / 356 / 376 | 106.56 / 0.91 / 1 | 32.39 / 0.89 / 1.02 | 32.41 / 0.91 / 1 |
| word: not in the data | 3 / 1.67 / 2 | 1 / 1 / 1 | 1 / 1 / 1 | 1.2 / 1 / 1 | 1 / 1 / 1 | 2 / 1.8 / 2 | 3.33 / 1.33 / 1.4 |
| word: rare (under 0.1% of spans) | 3.54 / 1.45 / 1.57 | 212.88 / 1.61 / 1.49 | 89.48 / 1.37 / 1.58 | 108.42 / 1.57 / 1.57 | 10.43 / 1.84 / 1.78 | 4 / 1.38 / 1.67 | 6.53 / 1.33 / 1.53 |

## The count and the 50 newest traces with a span that matches

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | - / - / 2.45 | - / - / 1.89 | - / - / 5.22 | - / - / 1.56 | - / - / 11.08 | - / - / 2.34 | - / - / 4.95 |
| 1d: from an own piece into a pointer piece | - / - / 2.71 | - / - / 1.57 | - / - / 6.5 | - / - / 1.55 | - / - / 9.24 | - / - / 0.92 | - / - / 1.35 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | - / - / 1.63 | - / - / 1.53 | - / - / 2.45 | - / - / 1.36 | - / - / 2.42 | - / - / 1.26 | - / - / 1.31 |
| 1d: over the border of two pointer pieces | - / - / 2.4 | - / - / 1.67 | - / - / 5.21 | - / - / 1.74 | - / - / 9.89 | - / - / 2.53 | - / - / 5.62 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | - / - / 28.62 | - / - / 1.74 | - / - / 5.49 | - / - / 1.61 | - / - / 16.63 | - / - / 1.21 | - / - / 1.45 |
| 1d: three words from inside a pointer piece | - / - / 1.67 | - / - / 1.66 | - / - / 3.97 | - / - / 1.63 | - / - / 3.52 | - / - / 0.61 | - / - / 1.46 |
| letters inside a word | 1.18 / 1.29 / 1.6 | 2.97 / 1.87 / 1.88 | 1.04 / 1.09 / 1.24 | 1.16 / 1.13 / 1.36 | 0.95 / 1.11 / 1.24 | 0.77 / 1.1 / 1.42 | 0.82 / 1.09 / 1.38 |
| phrase: 10 positions or more (the bad case of step 1) | 1.44 / 1.49 / 1.53 | 3.07 / 3.09 / 1.54 | 2.48 / 2.51 / 2.31 | 2.12 / 2.13 / 1.42 | 2.45 / 2.47 / 6.74 | 0.14 / 0.14 / 0.4 | 0.25 / 0.25 / 0.59 |
| phrase: every match inside a piece or inline | 1.85 / 1.95 / 1.88 | 1.87 / 1.92 / 1.54 | 3.27 / 3.26 / 2.68 | 2.18 / 2.08 / 1.59 | 3.14 / 3 / 2.66 | 0.59 / 0.59 / 0.66 | 0.63 / 0.63 / 0.82 |
| phrase: found only over a border in some span | 1.88 / 1.94 / 1.55 | 2.63 / 2.66 / 1.59 | 3.7 / 3.71 / 3 | 2.59 / 2.53 / 1.71 | 3.85 / 3.78 / 4.77 | 0.32 / 0.32 / 0.77 | 0.76 / 0.77 / 1.08 |
| phrase: not in the data | 4.62 / 4.69 / 2.77 | 1.89 / 1.94 / 1.56 | 2.49 / 2.48 / 3.72 | 1.97 / 1.88 / 1.58 | 4.19 / 3.8 / 3.44 | 1.56 / 1.57 / 2.64 | 0.67 / 0.67 / 0.95 |
| phrase: over a cut, one word changed (new in step 1b) | 3.94 / 4.08 / 2.63 | 1.95 / 1.99 / 1.55 | 3.17 / 3.16 / 4.76 | 1.85 / 1.77 / 1.54 | 9.5 / 8.96 / 9.42 | 0.86 / 0.86 / 2.15 | 0.46 / 0.47 / 0.86 |
| phrase: some matches over a border | - / - / - | - / - / - | 3.27 / 3.35 / 4.02 | 3.17 / 3.14 / 1.53 | 4.7 / 4.67 / 2.59 | 0.97 / 0.97 / 1.36 | 0.92 / 0.93 / 1.1 |
| phrase: three words from three texts (new in step 1c) | 3.36 / 3.46 / 2.33 | 2.1 / 2.14 / 1.6 | 1.99 / 1.99 / 4.25 | 2.37 / 2.22 / 1.75 | 3.92 / 3.46 / 3.81 | 0.26 / 0.26 / 0.38 | 0.73 / 0.74 / 1.21 |
| two words | 41.26 / 0.99 / 1.02 | 37.65 / 0.99 / 1 | 40.49 / 0.95 / 0.98 | 32.59 / 1 / 0.98 | 25.9 / 0.99 / 0.99 | 13.28 / 1.25 / 1.28 | 15.74 / 1.01 / 1 |
| word: common (0.1% to 50%) | 22.73 / 1.08 / 1 | 14.01 / 1.03 / 1 | 26.91 / 1.04 / 0.99 | 15.88 / 1.03 / 0.99 | 12.04 / 1.01 / 1 | 5.69 / 1.02 / 1.01 | 12.12 / 1.06 / 1.02 |
| word: in most spans (50% or more) | 19.42 / 1.03 / 1 | 19.61 / 1.09 / 1.08 | 30.07 / 1.01 / 1 | 8.61 / 1.3 / 1.25 | 27.93 / 1 / 1 | 9.22 / 1 / 1 | 14.05 / 1.03 / 1 |
| word: not in the data | 1.43 / 1.39 / 1.03 | 1.06 / 1.06 / 1.01 | 1.39 / 1.37 / 1.04 | 1.04 / 1.04 / 1.01 | 1.24 / 1.17 / 1 | 1.2 / 1.2 / 1.07 | 1.37 / 1.28 / 1.05 |
| word: rare (under 0.1% of spans) | 1.44 / 1.29 / 1.04 | 2.97 / 1.03 / 1 | 2.68 / 1.08 / 1.01 | 1.73 / 1.03 / 1 | 1.44 / 1.09 / 1.02 | 1.38 / 1.13 / 1.05 | 1.65 / 1.18 / 1.05 |

## Step 1d: ms for one needle (the 50 newest spans), today and with step 1d

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 0.173 / 0.377 | 0.071 / 0.274 | 0.423 / 1.551 | 0.129 / 0.301 | 0.224 / 0.972 | 5.333 / 12.023 | 11.673 / 56.301 |
| 1d: from an own piece into a pointer piece | 0.165 / 0.395 | 0.062 / 0.182 | 0.448 / 1.697 | 0.149 / 0.306 | 0.172 / 0.735 | 1.253 / 1.182 | 4.048 / 5.351 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 0.420 / 0.672 | 0.166 / 0.336 | 0.278 / 0.622 | 0.175 / 0.314 | 0.091 / 0.208 | 0.709 / 0.833 | 1.662 / 2.087 |
| 1d: over the border of two pointer pieces | 0.193 / 0.396 | 0.066 / 0.204 | 0.490 / 1.608 | 0.290 / 0.550 | 0.135 / 0.657 | 4.534 / 10.907 | 6.577 / 34.639 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 0.211 / 6.164 | 0.029 / 0.176 | 0.250 / 1.209 | 0.082 / 0.257 | 0.062 / 1.071 | 1.842 / 2.233 | 5.525 / 7.957 |
| 1d: three words from inside a pointer piece | 0.279 / 0.440 | 0.072 / 0.209 | 0.998 / 3.240 | 0.362 / 0.663 | 0.429 / 0.980 | 3.100 / 2.049 | 7.657 / 10.966 |
| letters inside a word | 52.407 / 83.813 | 14.734 / 28.002 | 35.546 / 44.111 | 88.880 / 121.180 | 14.717 / 18.200 | 20.142 / 28.400 | 75.360 / 104.632 |
| phrase: 10 positions or more (the bad case of step 1) | 0.522 / 0.782 | 0.168 / 0.340 | 0.332 / 0.684 | 0.220 / 0.393 | 0.297 / 1.758 | 16.191 / 6.675 | 7.144 / 4.368 |
| phrase: every match inside a piece or inline | 0.394 / 0.686 | 0.070 / 0.186 | 1.747 / 4.299 | 0.197 / 0.409 | 0.627 / 1.405 | 2.456 / 1.739 | 6.896 / 5.699 |
| phrase: found only over a border in some span | 0.409 / 0.604 | 0.116 / 0.265 | 1.252 / 3.417 | 0.405 / 0.781 | 0.535 / 1.989 | 14.517 / 11.319 | 10.856 / 11.680 |
| phrase: not in the data | 0.119 / 0.340 | 0.028 / 0.140 | 0.588 / 2.196 | 0.121 / 0.311 | 0.035 / 0.136 | 1.136 / 3.012 | 2.677 / 2.551 |
| phrase: over a cut, one word changed (new in step 1b) | 0.128 / 0.348 | 0.025 / 0.134 | 0.197 / 0.941 | 0.117 / 0.289 | 0.073 / 0.705 | 1.791 / 3.829 | 3.633 / 3.115 |
| phrase: some matches over a border | - | - | 0.767 / 2.250 | 0.675 / 1.052 | 0.531 / 0.974 | 6.134 / 8.186 | 11.235 / 12.307 |
| phrase: three words from three texts (new in step 1c) | 0.193 / 0.456 | 0.023 / 0.139 | 0.913 / 3.880 | 0.237 / 0.564 | 0.149 / 0.590 | 1.879 / 0.716 | 7.597 / 9.131 |
| two words | 0.780 / 0.786 | 0.467 / 0.467 | 1.343 / 1.335 | 1.336 / 1.314 | 0.640 / 0.636 | 0.651 / 0.738 | 2.501 / 2.526 |
| word: common (0.1% to 50%) | 0.634 / 0.635 | 0.792 / 0.790 | 0.713 / 0.709 | 1.497 / 1.485 | 0.519 / 0.515 | 0.545 / 0.547 | 0.796 / 0.810 |
| word: in most spans (50% or more) | 1.082 / 1.087 | 2.579 / 2.853 | 2.062 / 2.052 | 7.504 / 8.425 | 0.719 / 0.713 | 0.770 / 0.768 | 2.235 / 2.247 |
| word: not in the data | 0.030 / 0.031 | 0.008 / 0.009 | 0.024 / 0.025 | 0.023 / 0.024 | 0.006 / 0.007 | 0.019 / 0.020 | 0.094 / 0.098 |
| word: rare (under 0.1% of spans) | 0.075 / 0.076 | 0.531 / 0.531 | 0.477 / 0.475 | 0.405 / 0.404 | 0.131 / 0.131 | 0.231 / 0.232 | 0.591 / 0.596 |

Runs with a wrong answer, all files of step 1d: 0.

