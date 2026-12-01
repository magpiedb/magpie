# Search times of step 1e against today, next to step 1d (ANU-72, step 1e)

Made by `node bench/magpie/pieces-time-table.mjs 1e` from `results/pieces-time-1e-*.json` (runs of `bench/magpie/pieces1e-time.sh`) and `results/pieces-time-1d-*.json` (F54).
One machine, AC power, nothing else running, one thread, throw-away indexes (not a store). Each time is the median of 7 warm runs of one needle; a cell is from the sums over the needles of a kind.
A cell: time with pieces / time today, for `step 1d in its own session (F54, the index with no stitches)` / `the search of step 1d on the index of step 1e, in the session of step 1e` / `step 1e`. Above 1: slower than today. Compare the second with the third: they have the "today" of one session (AGENTS.md, rule 2). The kinds that start with `1e:` are new needles: the files of F54 do not have them.

## The 50 newest spans that match

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 2.18 / 14.03 / 0.38 | 3.86 / 4 / 0.86 | 3.67 / 3.45 / 0.87 | 2.33 / 2 / 0.94 | 4.34 / 4.91 / 1.01 | 2.25 / 2.55 / 0.49 | 4.82 / 3.99 / 0.46 |
| 1d: from an own piece into a pointer piece | 2.39 / 2.43 / 0.72 | 2.91 / 3.06 / 0.93 | 3.78 / 3.41 / 0.92 | 2.05 / 1.97 / 0.99 | 4.27 / 2.16 / 0.97 | 0.94 / 1.15 / 0.45 | 1.32 / 1.23 / 0.33 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 1.6 / 1.55 / 1.25 | 2.02 / 2.1 / 1.44 | 2.24 / 1.97 / 1.05 | 1.79 / 1.79 / 1.09 | 2.28 / 2.4 / 1.26 | 1.17 / 0.87 / 1.32 | 1.26 / 1.25 / 1.02 |
| 1d: over the border of two pointer pieces | 2.06 / 2.1 / 0.69 | 3.11 / 3.27 / 0.9 | 3.28 / 4.49 / 0.86 | 1.9 / 2.08 / 0.98 | 4.86 / 4.01 / 0.96 | 2.41 / 2.35 / 0.31 | 5.27 / 4.12 / 0.48 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 29.26 / 11.85 / 0.36 | 6.14 / 11.9 / 0.54 | 4.83 / 6.27 / 0.79 | 3.15 / 3.35 / 0.95 | 17.25 / 26.39 / 0.96 | 1.21 / 2.04 / 0.22 | 1.44 / 1.25 / 0.28 |
| 1d: three words from inside a pointer piece | 1.58 / 1.87 / 0.6 | 2.91 / 2.45 / 0.95 | 3.25 / 4.14 / 1.06 | 1.83 / 1.92 / 0.95 | 2.28 / 3.4 / 1.13 | 0.66 / 1.1 / 0.59 | 1.43 / 0.88 / 0.35 |
| 1e: eight words before a seam and one after | - / 1.95 / 0.82 | - / 2.61 / 0.84 | - / 3.45 / 0.8 | - / 2.34 / 0.85 | - / 5.56 / 0.95 | - / 1.68 / 0.49 | - / 2.2 / 0.48 |
| 1e: one word before a seam and eight after | - / 2.19 / 0.81 | - / 2.63 / 0.86 | - / 2.45 / 0.96 | - / 2.32 / 0.87 | - / 2.21 / 1.02 | - / 0.9 / 0.35 | - / 2.36 / 0.5 |
| 1e: over a seam of two pieces whose numbers follow each other | - / - / - | - / 3.41 / 0.85 | - / 3.89 / 0.95 | - / 3.66 / 0.94 | - / 3.24 / 1 | - / 2.63 / 0.48 | - / 2.81 / 0.38 |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words | - / 2.55 / 0.91 | - / 3.59 / 0.96 | - / 2.82 / 0.87 | - / 2.56 / 0.92 | - / 3.76 / 1.09 | - / 0.76 / 0.38 | - / 1.05 / 0.22 |
| letters inside a word | 1.6 / 1.59 / 1.56 | 1.9 / 1.91 / 1.9 | 1.24 / 1.24 / 1.24 | 1.36 / 1.36 / 1.36 | 1.24 / 1.23 / 1.23 | 1.41 / 1.41 / 1.42 | 1.39 / 1.39 / 1.38 |
| phrase: 10 positions or more (the bad case of step 1) | 1.5 / 1.48 / 1.21 | 2.02 / 2.07 / 1.4 | 2.06 / 1.95 / 1.01 | 1.79 / 1.78 / 1.11 | 5.93 / 6.03 / 1.14 | 0.41 / 0.41 / 0.15 | 0.61 / 0.62 / 0.29 |
| phrase: every match inside a piece or inline | 1.74 / 1.76 / 0.55 | 2.66 / 2.7 / 0.9 | 2.46 / 2.48 / 1.13 | 2.08 / 2.06 / 0.92 | 2.24 / 2.25 / 1.17 | 0.71 / 0.71 / 0.4 | 0.83 / 0.84 / 0.28 |
| phrase: found only over a border in some span | 1.48 / 1.51 / 0.82 | 2.28 / 2.3 / 1.13 | 2.73 / 2.74 / 1.1 | 1.93 / 1.93 / 0.96 | 3.72 / 3.76 / 1.08 | 0.78 / 0.79 / 0.16 | 1.08 / 1.09 / 0.41 |
| phrase: not in the data | 2.86 / 2.96 / 0.62 | 5.05 / 5.15 / 0.79 | 3.73 / 3.75 / 0.88 | 2.58 / 2.52 / 0.93 | 3.84 / 3.92 / 0.97 | 2.65 / 2.7 / 0.19 | 0.95 / 0.94 / 0.26 |
| phrase: over a cut, one word changed (new in step 1b) | 2.71 / 2.84 / 0.59 | 5.36 / 5.54 / 0.82 | 4.79 / 4.87 / 0.75 | 2.47 / 2.47 / 0.82 | 9.68 / 10.21 / 1.02 | 2.14 / 2.16 / 0.1 | 0.86 / 0.87 / 0.17 |
| phrase: some matches over a border | - / - / - | - / - / - | 2.93 / 2.93 / 1.04 | 1.56 / 1.59 / 0.91 | 1.83 / 1.86 / 1.01 | 1.33 / 1.33 / 0.86 | 1.1 / 1.09 / 0.34 |
| phrase: three words from three texts (new in step 1c) | 2.36 / 2.48 / 0.46 | 6 / 6.18 / 0.8 | 4.25 / 4.3 / 0.92 | 2.38 / 2.41 / 0.84 | 3.95 / 4.1 / 0.95 | 0.38 / 0.38 / 0.14 | 1.2 / 1.24 / 0.23 |
| two words | 1.01 / 1 / 1 | 1 / 1 / 1 | 0.99 / 0.99 / 0.99 | 0.98 / 0.98 / 0.98 | 0.99 / 0.99 / 0.99 | 1.13 / 1.13 / 1.13 | 1.01 / 1.01 / 1.01 |
| word: common (0.1% to 50%) | 1 / 0.99 / 1 | 1 / 1 / 1 | 0.99 / 0.99 / 0.99 | 0.99 / 0.99 / 0.99 | 0.99 / 0.99 / 0.99 | 1 / 1 / 1 | 1.02 / 1.01 / 1.02 |
| word: in most spans (50% or more) | 1 / 1 / 1 | 1.11 / 1.11 / 1.1 | 1 / 1 / 1 | 1.12 / 1.12 / 1.12 | 0.99 / 0.99 / 1 | 1 / 1 / 1 | 1.01 / 1 / 1 |
| word: not in the data | 1.03 / 1.02 / 1.03 | 1.08 / 1.08 / 1.15 | 1.04 / 1.01 / 1.03 | 1.03 / 1.03 / 1.03 | 1.17 / 1.17 / 1.17 | 1.03 / 1.02 / 1.05 | 1.04 / 1.03 / 1.03 |
| word: rare (under 0.1% of spans) | 1.01 / 1.02 / 1.02 | 1 / 1 / 1 | 1 / 1 / 1 | 1 / 1 / 0.99 | 1 / 1 / 1 | 1.01 / 1 / 1 | 1.01 / 1.01 / 1 |

## The count of the spans that match

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 2.97 / 17.56 / 0.19 | 6.67 / 7.74 / 0.69 | 6.5 / 5.79 / 0.76 | 5.17 / 2.8 / 0.91 | 21.55 / 20.84 / 1.1 | 2.38 / 2.75 / 0.43 | 5.02 / 4.16 / 0.43 |
| 1d: from an own piece into a pointer piece | 3.49 / 3.58 / 0.5 | 7.82 / 8.02 / 0.8 | 9.78 / 5.91 / 0.86 | 7.07 / 5.49 / 0.84 | 16.37 / 6.53 / 0.86 | 0.92 / 1.18 / 0.36 | 1.37 / 1.28 / 0.23 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 1.71 / 1.63 / 1.29 | 2.29 / 2.4 / 1.56 | 2.71 / 2.34 / 1.09 | 1.98 / 1.99 / 1.13 | 2.82 / 3.09 / 1.4 | 1.28 / 0.81 / 1.49 | 1.33 / 1.33 / 1.01 |
| 1d: over the border of two pointer pieces | 2.89 / 3 / 0.44 | 7.43 / 7.98 / 0.72 | 7.58 / 8.19 / 0.69 | 4.9 / 6.8 / 0.94 | 18.24 / 15 / 0.83 | 2.59 / 2.55 / 0.2 | 5.69 / 4.54 / 0.41 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 34.04 / 13.5 / 0.23 | 8.14 / 13.23 / 0.46 | 6.55 / 7.08 / 0.77 | 4.24 / 8.99 / 0.84 | 20.03 / 33.17 / 0.99 | 1.22 / 2.07 / 0.21 | 1.46 / 1.26 / 0.26 |
| 1d: three words from inside a pointer piece | 1.84 / 2.39 / 0.36 | 8.07 / 7.97 / 0.78 | 4.47 / 6.12 / 1.11 | 2.88 / 3 / 0.94 | 5.14 / 6.33 / 1.29 | 0.59 / 1.12 / 0.53 | 1.47 / 0.87 / 0.3 |
| 1e: eight words before a seam and one after | - / 2.69 / 0.7 | - / 4.18 / 0.7 | - / 6.77 / 0.53 | - / 4.15 / 0.65 | - / 16.25 / 0.81 | - / 1.75 / 0.44 | - / 2.3 / 0.45 |
| 1e: one word before a seam and eight after | - / 3.13 / 0.67 | - / 4.39 / 0.72 | - / 2.94 / 0.95 | - / 4.01 / 0.7 | - / 2.78 / 1.03 | - / 0.89 / 0.26 | - / 2.5 / 0.46 |
| 1e: over a seam of two pieces whose numbers follow each other | - / - / - | - / 7.04 / 0.66 | - / 10.09 / 0.82 | - / 5.89 / 0.93 | - / 19.34 / 1.04 | - / 2.95 / 0.38 | - / 2.92 / 0.35 |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words | - / 4.28 / 0.81 | - / 8.37 / 1 | - / 4.13 / 0.77 | - / 4.22 / 0.88 | - / 5.5 / 1.14 | - / 0.61 / 0.07 | - / 1.05 / 0.1 |
| letters inside a word | 1.6 / 1.6 / 1.6 | 1.96 / 1.95 / 1.95 | 1.25 / 1.25 / 1.26 | 1.37 / 1.37 / 1.37 | 1.23 / 1.25 / 1.24 | 1.42 / 1.42 / 1.43 | 1.39 / 1.39 / 1.38 |
| phrase: 10 positions or more (the bad case of step 1) | 1.58 / 1.56 / 1.24 | 2.32 / 2.4 / 1.52 | 2.61 / 2.46 / 1.03 | 2.22 / 2.25 / 1.18 | 7.42 / 7.58 / 1.19 | 0.4 / 0.4 / 0.13 | 0.59 / 0.59 / 0.24 |
| phrase: every match inside a piece or inline | 2.03 / 2.09 / 0.38 | 6.02 / 6.14 / 0.72 | 2.9 / 2.93 / 1.18 | 3.66 / 3.76 / 0.88 | 3.05 / 3.08 / 1.29 | 0.64 / 0.64 / 0.27 | 0.81 / 0.82 / 0.22 |
| phrase: found only over a border in some span | 1.64 / 1.67 / 0.76 | 3.63 / 3.72 / 1.27 | 3.3 / 3.32 / 1.14 | 2.67 / 2.68 / 0.94 | 5.7 / 5.75 / 1.16 | 0.77 / 0.79 / 0.13 | 1.08 / 1.09 / 0.37 |
| phrase: not in the data | 3.46 / 3.65 / 0.49 | 6.73 / 6.89 / 0.74 | 3.88 / 3.94 / 0.88 | 3.01 / 3.04 / 0.9 | 4.38 / 4.66 / 0.98 | 2.66 / 2.73 / 0.17 | 0.95 / 0.95 / 0.23 |
| phrase: over a cut, one word changed (new in step 1b) | 3.28 / 3.41 / 0.44 | 7.49 / 7.66 / 0.75 | 5.46 / 5.54 / 0.76 | 2.92 / 2.94 / 0.86 | 10.92 / 11.24 / 1.08 | 2.15 / 2.17 / 0.09 | 0.85 / 0.86 / 0.15 |
| phrase: some matches over a border | - / - / - | - / - / - | 5.18 / 5.34 / 1.1 | 2.09 / 2.24 / 0.97 | 3.92 / 3.9 / 1.1 | 1.38 / 1.37 / 0.84 | 1.1 / 1.1 / 0.3 |
| phrase: three words from three texts (new in step 1c) | 2.67 / 2.73 / 0.35 | 8.66 / 8.77 / 0.7 | 4.39 / 4.42 / 0.93 | 2.62 / 2.67 / 0.81 | 4.14 / 4.37 / 0.96 | 0.38 / 0.37 / 0.12 | 1.21 / 1.24 / 0.22 |
| two words | 1.05 / 1.05 / 1.06 | 0.99 / 1 / 1 | 1.01 / 0.99 / 0.99 | 0.97 / 0.99 / 1 | 1.01 / 0.98 / 1.01 | 1.66 / 1.66 / 1.68 | 1.02 / 1.01 / 1.01 |
| word: common (0.1% to 50%) | 1.14 / 1.12 / 1.13 | 1 / 1 / 1.01 | 0.98 / 0.99 / 0.98 | 0.97 / 0.97 / 0.97 | 1.07 / 1.1 / 1.09 | 1.19 / 1.19 / 1.22 | 1.15 / 1.15 / 1.16 |
| word: in most spans (50% or more) | 1.03 / 1.01 / 1.02 | 1.26 / 1.27 / 1.28 | 0.99 / 0.99 / 0.99 | 376 / 380.5 / 381 | 1 / 1 / 1 | 1.02 / 1.02 / 1.02 | 1 / 1.01 / 1.01 |
| word: not in the data | 2 / 2 / 2 | 1 / 1.2 / 1 | 1 / 1 / 1.2 | 1 / 1 / 1 | 1 / 1 / 1 | 2 / 2 / 2 | 1.4 / 1.67 / 1.67 |
| word: rare (under 0.1% of spans) | 1.57 / 1.59 / 1.31 | 1.49 / 1.5 / 1.49 | 1.58 / 1.52 / 1.54 | 1.57 / 1.57 / 1.68 | 1.78 / 1.87 / 1.9 | 1.67 / 1.49 / 1.59 | 1.53 / 1.63 / 1.58 |

## The count and the 50 newest traces with a span that matches

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 2.45 / 15.44 / 0.33 | 1.89 / 1.73 / 0.96 | 5.22 / 4.89 / 0.79 | 1.56 / 1.55 / 0.96 | 11.08 / 10.33 / 1.04 | 2.34 / 2.71 / 0.44 | 4.95 / 4.1 / 0.44 |
| 1d: from an own piece into a pointer piece | 2.71 / 2.78 / 0.65 | 1.57 / 1.58 / 0.98 | 6.5 / 4.74 / 0.9 | 1.55 / 1.68 / 0.98 | 9.24 / 3.64 / 0.95 | 0.92 / 1.17 / 0.38 | 1.35 / 1.26 / 0.26 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 1.63 / 1.58 / 1.24 | 1.53 / 1.55 / 1.22 | 2.45 / 2.07 / 1.05 | 1.36 / 1.34 / 1.04 | 2.42 / 2.59 / 1.29 | 1.26 / 0.81 / 1.46 | 1.31 / 1.31 / 0.99 |
| 1d: over the border of two pointer pieces | 2.4 / 2.44 / 0.6 | 1.67 / 1.74 / 0.97 | 5.21 / 6.34 / 0.8 | 1.74 / 1.92 / 0.96 | 9.89 / 8.16 / 0.94 | 2.53 / 2.49 / 0.23 | 5.62 / 4.43 / 0.43 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 28.62 / 11.71 / 0.37 | 1.74 / 4.9 / 0.85 | 5.49 / 6.66 / 0.78 | 1.61 / 1.7 / 0.98 | 16.63 / 26.32 / 0.96 | 1.21 / 2.06 / 0.22 | 1.45 / 1.25 / 0.27 |
| 1d: three words from inside a pointer piece | 1.67 / 2.12 / 0.52 | 1.66 / 1.51 / 0.98 | 3.97 / 5.16 / 1.07 | 1.63 / 1.84 / 0.96 | 3.52 / 4.79 / 1.22 | 0.61 / 1.11 / 0.55 | 1.46 / 0.87 / 0.32 |
| 1e: eight words before a seam and one after | - / 2.24 / 0.78 | - / 1.51 / 0.95 | - / 4.99 / 0.66 | - / 1.41 / 0.96 | - / 9.83 / 0.88 | - / 1.74 / 0.45 | - / 2.27 / 0.46 |
| 1e: one word before a seam and eight after | - / 2.54 / 0.76 | - / 1.53 / 0.96 | - / 2.71 / 0.95 | - / 1.36 / 0.97 | - / 2.53 / 1.02 | - / 0.89 / 0.28 | - / 2.46 / 0.47 |
| 1e: over a seam of two pieces whose numbers follow each other | - / - / - | - / 1.68 / 0.96 | - / 6.4 / 0.87 | - / 2.08 / 0.97 | - / 5.7 / 1.01 | - / 2.88 / 0.4 | - / 2.89 / 0.35 |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words | - / 2.54 / 0.93 | - / 1.37 / 1.01 | - / 3.45 / 0.82 | - / 1.43 / 0.98 | - / 4.69 / 1.11 | - / 0.66 / 0.11 | - / 1.05 / 0.12 |
| letters inside a word | 1.6 / 1.6 / 1.59 | 1.88 / 1.88 / 1.88 | 1.24 / 1.25 / 1.25 | 1.36 / 1.36 / 1.36 | 1.24 / 1.24 / 1.24 | 1.42 / 1.42 / 1.42 | 1.38 / 1.39 / 1.38 |
| phrase: 10 positions or more (the bad case of step 1) | 1.53 / 1.51 / 1.21 | 1.54 / 1.55 / 1.21 | 2.31 / 2.13 / 1.01 | 1.42 / 1.45 / 1.07 | 6.74 / 6.83 / 1.16 | 0.4 / 0.4 / 0.13 | 0.59 / 0.59 / 0.25 |
| phrase: every match inside a piece or inline | 1.88 / 1.94 / 0.48 | 1.54 / 1.55 / 0.97 | 2.68 / 2.7 / 1.16 | 1.59 / 1.58 / 0.96 | 2.66 / 2.68 / 1.23 | 0.66 / 0.66 / 0.3 | 0.82 / 0.83 / 0.23 |
| phrase: found only over a border in some span | 1.55 / 1.6 / 0.79 | 1.59 / 1.59 / 1.06 | 3 / 3.02 / 1.11 | 1.71 / 1.72 / 0.97 | 4.77 / 4.79 / 1.12 | 0.77 / 0.79 / 0.13 | 1.08 / 1.09 / 0.38 |
| phrase: not in the data | 2.77 / 2.89 / 0.65 | 1.56 / 1.56 / 0.97 | 3.72 / 3.78 / 0.88 | 1.58 / 1.61 / 0.96 | 3.44 / 3.5 / 0.98 | 2.64 / 2.73 / 0.19 | 0.95 / 0.95 / 0.25 |
| phrase: over a cut, one word changed (new in step 1b) | 2.63 / 2.76 / 0.61 | 1.55 / 1.57 / 0.98 | 4.76 / 4.89 / 0.82 | 1.54 / 1.51 / 0.96 | 9.42 / 9.78 / 1.03 | 2.15 / 2.16 / 0.1 | 0.86 / 0.87 / 0.16 |
| phrase: some matches over a border | - / - / - | - / - / - | 4.02 / 4.02 / 1.05 | 1.53 / 1.52 / 0.92 | 2.59 / 2.62 / 1.02 | 1.36 / 1.35 / 0.85 | 1.1 / 1.09 / 0.32 |
| phrase: three words from three texts (new in step 1c) | 2.33 / 2.44 / 0.46 | 1.6 / 1.59 / 0.98 | 4.25 / 4.3 / 0.92 | 1.75 / 1.75 / 0.91 | 3.81 / 3.89 / 0.95 | 0.38 / 0.38 / 0.13 | 1.21 / 1.23 / 0.22 |
| two words | 1.02 / 1 / 1.03 | 1 / 1 / 1 | 0.98 / 0.99 / 0.99 | 0.98 / 1 / 0.98 | 0.99 / 0.95 / 0.99 | 1.28 / 1.28 / 1.28 | 1 / 1 / 1.01 |
| word: common (0.1% to 50%) | 1 / 0.98 / 0.99 | 1 / 1 / 0.99 | 0.99 / 0.99 / 0.98 | 0.99 / 0.99 / 0.99 | 1 / 1 / 1.01 | 1.01 / 1.01 / 1.01 | 1.02 / 1.02 / 1.01 |
| word: in most spans (50% or more) | 1 / 0.99 / 1 | 1.08 / 1.08 / 1.08 | 1 / 0.92 / 0.99 | 1.25 / 1.26 / 1.25 | 1 / 1.01 / 1 | 1 / 1 / 1 | 1 / 1 / 1 |
| word: not in the data | 1.03 / 1.02 / 1.01 | 1.01 / 1 / 1 | 1.04 / 1.04 / 1.03 | 1.01 / 1 / 1.01 | 1 / 1.09 / 1 | 1.07 / 1.05 / 1.04 | 1.05 / 1.06 / 1.05 |
| word: rare (under 0.1% of spans) | 1.04 / 1.03 / 1.04 | 1 / 1 / 1.01 | 1.01 / 1.01 / 1.02 | 1 / 1 / 0.99 | 1.02 / 1.03 / 1.02 | 1.05 / 1.05 / 1.04 | 1.05 / 1.06 / 1.06 |

## Step 1e: ms for one needle (the 50 newest spans), today and with step 1e

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 0.316 / 0.119 | 0.052 / 0.045 | 0.463 / 0.402 | 0.215 / 0.202 | 0.243 / 0.247 | 3.810 / 1.874 | 9.640 / 4.452 |
| 1d: from an own piece into a pointer piece | 0.163 / 0.117 | 0.059 / 0.054 | 0.599 / 0.550 | 0.235 / 0.232 | 0.226 / 0.219 | 2.379 / 1.078 | 4.174 / 1.389 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 0.477 / 0.595 | 0.160 / 0.230 | 0.275 / 0.290 | 0.163 / 0.177 | 0.092 / 0.117 | 0.828 / 1.091 | 1.691 / 1.717 |
| 1d: over the border of two pointer pieces | 0.204 / 0.141 | 0.069 / 0.062 | 0.522 / 0.452 | 0.312 / 0.305 | 0.174 / 0.167 | 4.043 / 1.239 | 5.136 / 2.475 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 0.196 / 0.071 | 0.093 / 0.051 | 0.563 / 0.446 | 0.081 / 0.077 | 0.047 / 0.045 | 1.095 / 0.245 | 7.478 / 2.064 |
| 1d: three words from inside a pointer piece | 0.235 / 0.142 | 0.072 / 0.068 | 0.972 / 1.027 | 0.526 / 0.502 | 0.426 / 0.481 | 4.431 / 2.596 | 9.954 / 3.447 |
| 1e: eight words before a seam and one after | 0.208 / 0.170 | 0.073 / 0.061 | 0.381 / 0.305 | 0.088 / 0.074 | 0.241 / 0.230 | 4.262 / 2.109 | 7.957 / 3.851 |
| 1e: one word before a seam and eight after | 0.197 / 0.160 | 0.075 / 0.065 | 0.751 / 0.722 | 0.077 / 0.067 | 0.367 / 0.375 | 3.701 / 1.300 | 5.622 / 2.812 |
| 1e: over a seam of two pieces whose numbers follow each other | - | 0.060 / 0.052 | 0.317 / 0.301 | 0.131 / 0.123 | 0.112 / 0.113 | 2.899 / 1.388 | 12.153 / 4.608 |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words | 0.078 / 0.071 | 0.029 / 0.028 | 0.385 / 0.336 | 0.076 / 0.070 | 0.280 / 0.305 | 1.306 / 0.492 | 3.587 / 0.788 |
| letters inside a word | 54.368 / 84.840 | 14.661 / 27.812 | 35.072 / 43.381 | 89.810 / 122.177 | 14.670 / 18.076 | 19.877 / 28.184 | 74.885 / 103.117 |
| phrase: 10 positions or more (the bad case of step 1) | 0.562 / 0.677 | 0.163 / 0.227 | 0.332 / 0.336 | 0.215 / 0.240 | 0.296 / 0.336 | 16.200 / 2.371 | 7.167 / 2.080 |
| phrase: every match inside a piece or inline | 0.399 / 0.220 | 0.069 / 0.062 | 1.762 / 1.991 | 0.197 / 0.182 | 0.628 / 0.735 | 2.428 / 0.976 | 6.884 / 1.928 |
| phrase: found only over a border in some span | 0.418 / 0.343 | 0.115 / 0.129 | 1.267 / 1.393 | 0.409 / 0.394 | 0.531 / 0.576 | 14.468 / 2.261 | 10.879 / 4.424 |
| phrase: not in the data | 0.118 / 0.073 | 0.028 / 0.022 | 0.591 / 0.519 | 0.118 / 0.110 | 0.035 / 0.034 | 1.124 / 0.212 | 2.678 / 0.696 |
| phrase: over a cut, one word changed (new in step 1b) | 0.130 / 0.077 | 0.025 / 0.020 | 0.189 / 0.141 | 0.117 / 0.096 | 0.070 / 0.072 | 1.764 / 0.174 | 3.580 / 0.615 |
| phrase: some matches over a border | - | - | 0.770 / 0.800 | 0.688 / 0.629 | 0.529 / 0.535 | 6.097 / 5.226 | 11.279 / 3.814 |
| phrase: three words from three texts (new in step 1c) | 0.194 / 0.089 | 0.023 / 0.018 | 0.909 / 0.835 | 0.232 / 0.194 | 0.147 / 0.139 | 1.817 / 0.247 | 7.527 / 1.707 |
| two words | 0.802 / 0.806 | 0.473 / 0.473 | 1.365 / 1.345 | 1.336 / 1.315 | 0.651 / 0.646 | 0.651 / 0.735 | 2.488 / 2.501 |
| word: common (0.1% to 50%) | 0.642 / 0.641 | 0.794 / 0.791 | 0.723 / 0.717 | 1.506 / 1.490 | 0.531 / 0.527 | 0.543 / 0.541 | 0.805 / 0.817 |
| word: in most spans (50% or more) | 1.089 / 1.092 | 2.591 / 2.861 | 2.079 / 2.077 | 7.582 / 8.525 | 0.726 / 0.727 | 0.763 / 0.765 | 2.250 / 2.247 |
| word: not in the data | 0.029 / 0.030 | 0.008 / 0.009 | 0.024 / 0.025 | 0.023 / 0.024 | 0.006 / 0.007 | 0.019 / 0.020 | 0.093 / 0.096 |
| word: rare (under 0.1% of spans) | 0.075 / 0.076 | 0.535 / 0.536 | 0.482 / 0.482 | 0.414 / 0.408 | 0.133 / 0.133 | 0.230 / 0.230 | 0.600 / 0.602 |

## The targets of step 1e (the list of the 50 newest spans)

On `heavy`, `small`, `real-swe-smith`, `real-wildchat`, `real-lmcache-new`: a phrase kind of the earlier steps (`phrase: ...`) at most 1.3 times today, a new kind (`1d: ...`, `1e: ...`) at most 2 times. On `real-lmcache` and `real-swe-smith-full-history`: no phrase kind above 2 times, and a kind of the earlier steps not slower than the search of step 1d (here: more than 5% over it in the same session).

Not met:
- `small`, phrase: 10 positions or more (the bad case of step 1): 1.4 (target: at most 1.3)

Runs with a wrong answer, all files of step 1e: 0.

