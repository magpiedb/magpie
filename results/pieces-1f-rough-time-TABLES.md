# Search times of step 1f against today, next to step 1e (ANU-72, step 1f): ROUGH CLOCKS, NOT TIMED RESULTS

Made by `node bench/magpie/pieces-time-table.mjs 1f rough` from `results/pieces-1f-rough-time-*.json` and `results/pieces-1f-rough-words-*.json` (runs of `bench/magpie/pieces1f-time.sh`).
**A busy machine: other programs were running (the files say so in `timed_result`). These numbers are for the direction of the work only. Do not quote them as times.** Data sets: heavy, small, real-swe-smith, real-wildchat, real-lmcache-new, real-lmcache, real-swe-smith-full-history.
Each time is the median of the warm runs of one needle; a cell is from the sums over the needles of a kind.
A cell: time with pieces / time today, for `the index and the search of step 1e (a stitch of 8 positions for every seam)` / `the index and the search of step 1f`. Above 1: slower than today. Both are of one session, each with its own control index (the two controls are the same spans). The kinds that start with `1f:` are needles of step 1f; the index of step 1e has them too in this run (`kinds-1f`).

## The 50 newest spans that match

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 0.39 / 0.56 | 0.85 / 0.87 | 0.76 / 0.92 | 0.91 / 1.03 | 0.9 / 1 | 0.49 / 0.5 | 0.46 / 0.36 |
| 1d: from an own piece into a pointer piece | 0.74 / 0.63 | 0.94 / 0.89 | 0.93 / 0.9 | 0.99 / 1.42 | 0.85 / 1 | 0.46 / 0.52 | 0.34 / 0.3 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 1.27 / 1.18 | 1.66 / 1.51 | 1.05 / 1.13 | 1.15 / 1.26 | 1.27 / 1.32 | 1.32 / 1.36 | 1.03 / 0.99 |
| 1d: over the border of two pointer pieces | 0.71 / 0.65 | 0.9 / 0.96 | 0.89 / 0.89 | 0.94 / 1.02 | 0.95 / 1.07 | 0.31 / 0.33 | 0.48 / 0.44 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 0.37 / 0.3 | 0.53 / 0.77 | 0.8 / 0.78 | 0.95 / 0.86 | 0.81 / 1 | 0.23 / 0.12 | 0.28 / 0.16 |
| 1d: three words from inside a pointer piece | 0.62 / 0.76 | 0.91 / 0.95 | 1.13 / 0.97 | 0.98 / 0.93 | 1.13 / 0.97 | 0.59 / 0.44 | 0.35 / 0.19 |
| 1e: eight words before a seam and one after | 0.84 / 1 | 0.87 / 0.97 | 0.77 / 0.96 | 0.87 / 0.93 | 0.92 / 0.98 | 0.49 / 0.35 | 0.48 / 0.33 |
| 1e: one word before a seam and eight after | 0.84 / 0.95 | 0.86 / 0.87 | 0.97 / 1.03 | 0.89 / 0.95 | 0.99 / 0.89 | 0.35 / 0.16 | 0.51 / 0.31 |
| 1e: over a seam of two pieces whose numbers follow each other | - / - | 0.77 / 0.86 | 0.97 / 0.89 | 0.96 / 0.97 | 1.17 / 0.98 | 0.48 / 0.31 | 0.38 / 0.24 |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words | 0.96 / - | 1.01 / - | 0.86 / 0.76 | 1.05 / 0.81 | 1.17 / 1.19 | 0.39 / 0.36 | 0.22 / 0.24 |
| 1f: 5 positions over a seam | 0.7 / 0.85 | 0.86 / 0.93 | 1.02 / 0.99 | 0.93 / 1.02 | 1.08 / 0.92 | 0.48 / 0.42 | 0.57 / 0.35 |
| 1f: 6 positions over a seam | 0.8 / 0.65 | 0.83 / 0.89 | 0.93 / 0.89 | 0.88 / 1.09 | 1.04 / 0.87 | 0.61 / 0.64 | 0.59 / 0.26 |
| 1f: 7 positions over a seam | 0.86 / 0.88 | 0.86 / 0.91 | 0.95 / 0.91 | 0.89 / 1.06 | 0.94 / 0.82 | 0.6 / 0.47 | 0.61 / 0.24 |
| 1f: 8 positions over a seam | 0.83 / 0.84 | 0.92 / 0.85 | 0.82 / 0.97 | 0.91 / 1.16 | 0.95 / 0.42 | 0.39 / 0.35 | 0.43 / 0.23 |
| 1f: 9 positions over a seam | 0.84 / 0.89 | 0.85 / 0.93 | 0.9 / 0.98 | 0.94 / 0.92 | 1.02 / 0.99 | 0.42 / 0.33 | 0.6 / 0.23 |
| 1f: 9 positions over a seam, the first or the last word changed | 0.76 / 0.88 | 0.82 / 0.76 | 0.75 / 0.8 | 0.81 / 0.85 | 0.92 / 0.87 | 0.35 / 0.11 | 0.27 / 0.08 |
| 1f: over a seam that an earlier span of the trace has | 0.41 / 0.45 | 0.85 / 0.93 | 0.87 / 0.86 | 0.95 / 0.96 | 0.98 / 1 | 0.43 / 0.45 | 0.35 / 0.21 |
| letters inside a word | 1.47 / 0.97 | 1.88 / 0.87 | 1.3 / 0.78 | 1.37 / 0.98 | 1.24 / 0.88 | 1.41 / 0.88 | 1.38 / 0.82 |
| phrase: 10 positions or more (the bad case of step 1) | 1.23 / 1.16 | 1.55 / 1.45 | 1.14 / 1.06 | 1.16 / 1.19 | 1.15 / 1.26 | 0.14 / 0.14 | 0.29 / 0.27 |
| phrase: every match inside a piece or inline | 0.56 / 0.55 | 0.92 / 0.97 | 1.24 / 1.17 | 0.92 / 0.93 | 1.18 / 1.17 | 0.4 / 0.34 | 0.28 / 0.24 |
| phrase: found only over a border in some span | 0.84 / 0.82 | 1.19 / 1.13 | 1.11 / 1.15 | 0.98 / 0.98 | 1.08 / 1.11 | 0.16 / 0.14 | 0.4 / 0.34 |
| phrase: not in the data | 0.65 / 0.65 | 0.8 / 0.77 | 0.76 / 0.93 | 0.97 / 0.9 | 0.99 / 1.01 | 0.19 / 0.12 | 0.26 / 0.19 |
| phrase: over a cut, one word changed (new in step 1b) | 0.61 / 0.57 | 0.83 / 0.8 | 0.76 / 0.83 | 0.88 / 0.86 | 0.96 / 1.02 | 0.1 / 0.06 | 0.17 / 0.11 |
| phrase: some matches over a border | - / - | - / - | 1.17 / 1.09 | 0.95 / 0.94 | 1.07 / 0.99 | 0.85 / 0.7 | 0.34 / 0.26 |
| phrase: three words from three texts (new in step 1c) | 0.47 / 0.42 | 0.92 / 0.78 | 0.88 / 0.94 | 0.79 / 0.75 | 0.93 / 0.97 | 0.14 / 0.07 | 0.23 / 0.13 |
| two words | 1 / 0.98 | 1.03 / 1.13 | 1.08 / 0.99 | 0.98 / 0.98 | 1.05 / 0.98 | 1.13 / 0.99 | 1.01 / 0.96 |
| word: common (0.1% to 50%) | 1.01 / 0.99 | 1.01 / 0.89 | 0.99 / 0.97 | 0.99 / 0.98 | 0.99 / 1 | 1 / 1.07 | 1.01 / 1.03 |
| word: in most spans (50% or more) | 1.04 / 0.97 | 1.16 / 1.04 | 1.01 / 0.92 | 1.12 / 1 | 1.02 / 1 | 1 / 0.99 | 1 / 1 |
| word: not in the data | 1.03 / 0.77 | 0.93 / 1.11 | 1.02 / 0.82 | 1.04 / 1.06 | 0.71 / 1.04 | 1.22 / 1.11 | 1.04 / 1.07 |
| word: rare (under 0.1% of spans) | 1.02 / 0.95 | 1.14 / 1.12 | 0.99 / 0.99 | 1 / 0.99 | 1.01 / 1.04 | 1.01 / 1.05 | 1 / 1.01 |

## The count of the spans that match

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 0.2 / 0.27 | 0.68 / 0.69 | 0.76 / 0.81 | 0.92 / 0.93 | 1.01 / 1.06 | 0.43 / 0.41 | 0.43 / 0.33 |
| 1d: from an own piece into a pointer piece | 0.52 / 0.51 | 0.83 / 0.68 | 0.83 / 0.84 | 0.86 / 0.92 | 1.07 / 1.15 | 0.36 / 0.22 | 0.23 / 0.15 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 1.33 / 1.48 | 1.54 / 1.51 | 1.09 / 1.12 | 1.12 / 1.38 | 1.38 / 1.45 | 1.51 / 1.67 | 1.03 / 1 |
| 1d: over the border of two pointer pieces | 0.46 / 0.44 | 0.75 / 0.69 | 0.69 / 0.73 | 1.01 / 0.66 | 0.86 / 1.28 | 0.2 / 0.25 | 0.42 / 0.4 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 0.24 / 0.22 | 0.49 / 0.62 | 0.77 / 0.81 | 0.85 / 1 | 0.84 / 0.79 | 0.21 / 0.11 | 0.26 / 0.14 |
| 1d: three words from inside a pointer piece | 0.37 / 0.44 | 0.97 / 0.67 | 1.07 / 0.93 | 0.88 / 0.97 | 1.25 / 0.97 | 0.53 / 0.36 | 0.3 / 0.13 |
| 1e: eight words before a seam and one after | 0.75 / 0.78 | 0.84 / 0.71 | 0.53 / 0.71 | 0.87 / 0.8 | 0.81 / 0.93 | 0.45 / 0.27 | 0.44 / 0.23 |
| 1e: one word before a seam and eight after | 0.73 / 0.83 | 0.77 / 0.63 | 0.97 / 0.81 | 0.94 / 0.84 | 1.06 / 0.72 | 0.25 / 0.08 | 0.46 / 0.26 |
| 1e: over a seam of two pieces whose numbers follow each other | - / - | 0.74 / 0.56 | 0.85 / 0.67 | 0.9 / 0.82 | 1.08 / 0.98 | 0.38 / 0.15 | 0.35 / 0.2 |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words | 0.89 / - | 0.97 / - | 0.83 / 0.7 | 0.87 / 0.77 | 1.08 / 1.45 | 0.08 / 0.07 | 0.11 / 0.11 |
| 1f: 5 positions over a seam | 0.49 / 0.59 | 0.69 / 0.7 | 1.05 / 0.78 | 0.88 / 0.83 | 0.96 / 1.19 | 0.42 / 0.36 | 0.54 / 0.31 |
| 1f: 6 positions over a seam | 0.61 / 0.52 | 0.73 / 0.72 | 0.89 / 0.7 | 0.74 / 0.79 | 0.97 / 0.85 | 0.56 / 0.6 | 0.56 / 0.18 |
| 1f: 7 positions over a seam | 0.74 / 0.71 | 0.64 / 0.82 | 0.86 / 0.89 | 0.72 / 0.78 | 0.91 / 0.95 | 0.55 / 0.41 | 0.58 / 0.2 |
| 1f: 8 positions over a seam | 0.72 / 0.89 | 0.79 / 0.79 | 0.7 / 0.9 | 0.75 / 0.92 | 0.79 / 1.06 | 0.34 / 0.3 | 0.38 / 0.19 |
| 1f: 9 positions over a seam | 0.73 / 0.88 | 0.74 / 0.75 | 0.75 / 0.74 | 0.75 / 0.7 | 0.78 / 0.94 | 0.36 / 0.29 | 0.57 / 0.16 |
| 1f: 9 positions over a seam, the first or the last word changed | 0.7 / 0.8 | 0.73 / 0.68 | 0.65 / 0.71 | 0.7 / 0.66 | 0.73 / 0.77 | 0.35 / 0.1 | 0.22 / 0.06 |
| 1f: over a seam that an earlier span of the trace has | 0.23 / 0.23 | 0.76 / 0.69 | 0.76 / 0.81 | 1.08 / 0.98 | 1.05 / 0.87 | 0.36 / 0.35 | 0.27 / 0.12 |
| letters inside a word | 1.63 / 1 | 2.01 / 0.94 | 1.24 / 0.81 | 1.37 / 0.97 | 1.27 / 0.83 | 1.45 / 0.86 | 1.38 / 0.82 |
| phrase: 10 positions or more (the bad case of step 1) | 1.28 / 1.28 | 1.46 / 1.45 | 0.95 / 1.15 | 1.18 / 1.33 | 1.18 / 1.22 | 0.12 / 0.12 | 0.24 / 0.23 |
| phrase: every match inside a piece or inline | 0.41 / 0.37 | 0.72 / 0.69 | 1.32 / 1.18 | 0.9 / 0.88 | 1.34 / 1.29 | 0.27 / 0.2 | 0.22 / 0.17 |
| phrase: found only over a border in some span | 0.79 / 0.77 | 1.24 / 1.22 | 1.27 / 1.1 | 0.98 / 0.97 | 1.16 / 1.18 | 0.12 / 0.11 | 0.37 / 0.3 |
| phrase: not in the data | 0.53 / 0.49 | 0.8 / 0.74 | 0.92 / 0.86 | 0.91 / 0.88 | 1.02 / 0.95 | 0.18 / 0.1 | 0.24 / 0.16 |
| phrase: over a cut, one word changed (new in step 1b) | 0.48 / 0.48 | 0.79 / 0.72 | 0.82 / 0.79 | 0.95 / 0.87 | 1.07 / 1.01 | 0.09 / 0.05 | 0.15 / 0.09 |
| phrase: some matches over a border | - / - | - / - | 0.56 / 1.16 | 0.99 / 0.91 | 1.02 / 1.05 | 0.84 / 0.67 | 0.3 / 0.22 |
| phrase: three words from three texts (new in step 1c) | 0.37 / 0.39 | 0.76 / 0.64 | 0.92 / 0.93 | 0.81 / 0.87 | 1.03 / 0.95 | 0.13 / 0.06 | 0.22 / 0.12 |
| two words | 1.04 / 1.05 | 1.02 / 1 | 0.96 / 1.03 | 0.96 / 0.98 | 0.94 / 0.9 | 1.69 / 1.08 | 1.01 / 1.03 |
| word: common (0.1% to 50%) | 1.14 / 1.19 | 1.04 / 0.88 | 1.02 / 0.89 | 0.98 / 0.98 | 1.17 / 1.15 | 1.21 / 1.09 | 1.14 / 1.24 |
| word: in most spans (50% or more) | 1.01 / 1.07 | 1.33 / 0.81 | 0.99 / 0.98 | 381 / 0.5 | 1.05 / 1.02 | 1.01 / 1.04 | 1.01 / 1.02 |
| word: not in the data | 1 / 1.71 | 1 / 1 | 1.5 / 1.17 | 1 / 1 | 1.4 / 1.2 | 2 / 2 | 1.67 / 1.67 |
| word: rare (under 0.1% of spans) | 1.3 / 0.67 | 1.57 / 1.69 | 1.45 / 1.67 | 1.63 / 1.58 | 1.85 / 1.83 | 1.66 / 1.57 | 1.59 / 1.77 |

## The count and the 50 newest traces with a span that matches

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 0.33 / 0.49 | 1.01 / 1.09 | 0.78 / 0.78 | 0.95 / 0.48 | 0.95 / 1.02 | 0.44 / 0.46 | 0.44 / 0.34 |
| 1d: from an own piece into a pointer piece | 0.67 / 0.51 | 1.03 / 1.26 | 0.88 / 0.86 | 0.97 / 1.1 | 0.8 / 1.03 | 0.38 / 0.26 | 0.26 / 0.18 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 1.28 / 1.36 | 1.26 / 1.12 | 1.09 / 1.1 | 0.91 / 1.05 | 1.22 / 1.29 | 1.48 / 1.53 | 1.02 / 0.99 |
| 1d: over the border of two pointer pieces | 0.65 / 0.53 | 0.97 / 1.2 | 0.77 / 0.82 | 0.97 / 0.93 | 0.99 / 1.14 | 0.24 / 0.28 | 0.44 / 0.41 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 0.42 / 0.35 | 0.92 / 0.42 | 0.77 / 0.85 | 0.96 / 0.92 | 0.96 / 1.05 | 0.23 / 0.12 | 0.27 / 0.14 |
| 1d: three words from inside a pointer piece | 0.54 / 0.51 | 1.06 / 1.01 | 1 / 0.95 | 0.94 / 1.11 | 1.21 / 1.01 | 0.55 / 0.39 | 0.32 / 0.15 |
| 1e: eight words before a seam and one after | 0.81 / 0.75 | 1.01 / 0.96 | 0.65 / 0.83 | 0.94 / 1.01 | 0.92 / 0.96 | 0.45 / 0.28 | 0.45 / 0.24 |
| 1e: one word before a seam and eight after | 0.81 / 0.94 | 0.97 / 1.26 | 0.97 / 0.93 | 0.95 / 1.03 | 0.96 / 0.83 | 0.28 / 0.1 | 0.47 / 0.27 |
| 1e: over a seam of two pieces whose numbers follow each other | - / - | 1 / 1.02 | 0.9 / 0.68 | 0.92 / 0.92 | 0.93 / 0.97 | 0.41 / 0.19 | 0.35 / 0.21 |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words | 0.96 / - | 0.98 / - | 0.77 / 0.74 | 1.07 / 1.1 | 1.11 / 1.16 | 0.11 / 0.1 | 0.13 / 0.13 |
| 1f: 5 positions over a seam | 0.63 / 0.73 | 0.93 / 0.94 | 1.02 / 0.92 | 0.94 / 1.02 | 0.97 / 1.08 | 0.45 / 0.38 | 0.55 / 0.32 |
| 1f: 6 positions over a seam | 0.76 / 0.77 | 1.07 / 1.19 | 0.9 / 0.8 | 1.03 / 0.98 | 0.88 / 0.86 | 0.57 / 0.63 | 0.57 / 0.2 |
| 1f: 7 positions over a seam | 0.83 / 0.69 | 1.07 / 1.03 | 0.92 / 0.97 | 0.91 / 0.97 | 0.96 / 1.47 | 0.56 / 0.42 | 0.59 / 0.21 |
| 1f: 8 positions over a seam | 0.8 / 0.79 | 0.94 / 1.03 | 0.77 / 1.01 | 1 / 1.01 | 1.15 / 0.73 | 0.35 / 0.32 | 0.39 / 0.2 |
| 1f: 9 positions over a seam | 0.82 / 0.73 | 1.03 / 0.79 | 0.83 / 0.85 | 0.97 / 1.08 | 0.89 / 1.01 | 0.4 / 0.28 | 0.58 / 0.18 |
| 1f: 9 positions over a seam, the first or the last word changed | 0.78 / 0.95 | 0.97 / 1.11 | 0.75 / 0.86 | 0.92 / 1.02 | 0.8 / 0.89 | 0.35 / 0.1 | 0.24 / 0.07 |
| 1f: over a seam that an earlier span of the trace has | 0.37 / 0.36 | 1.05 / 1 | 0.79 / 0.82 | 1.02 / 0.96 | 1.05 / 1.02 | 0.37 / 0.37 | 0.29 / 0.14 |
| letters inside a word | 1.65 / 0.98 | 1.92 / 1.03 | 1.42 / 0.79 | 1.37 / 1.12 | 1.21 / 0.82 | 1.42 / 0.89 | 1.38 / 0.83 |
| phrase: 10 positions or more (the bad case of step 1) | 1.23 / 1.25 | 1.27 / 1.19 | 0.92 / 0.99 | 0.98 / 1.06 | 1.21 / 1.1 | 0.13 / 0.12 | 0.25 / 0.24 |
| phrase: every match inside a piece or inline | 0.5 / 0.45 | 1.13 / 0.99 | 1.21 / 1.18 | 0.96 / 0.97 | 1.22 / 1.23 | 0.3 / 0.25 | 0.23 / 0.19 |
| phrase: found only over a border in some span | 0.81 / 0.8 | 1.19 / 1.12 | 1.13 / 1.13 | 0.98 / 0.98 | 1.11 / 1.1 | 0.13 / 0.12 | 0.38 / 0.32 |
| phrase: not in the data | 0.68 / 0.72 | 1.05 / 0.99 | 1.11 / 0.95 | 0.97 / 0.98 | 0.93 / 0.97 | 0.19 / 0.12 | 0.25 / 0.17 |
| phrase: over a cut, one word changed (new in step 1b) | 0.66 / 0.52 | 1.07 / 1.03 | 0.72 / 0.94 | 0.95 / 0.93 | 1.01 / 1.02 | 0.1 / 0.06 | 0.16 / 0.1 |
| phrase: some matches over a border | - / - | - / - | 1.4 / 0.99 | 0.96 / 0.93 | 1.01 / 1.06 | 0.84 / 0.7 | 0.32 / 0.23 |
| phrase: three words from three texts (new in step 1c) | 0.5 / 0.51 | 1 / 1.16 | 0.93 / 0.88 | 0.93 / 1.02 | 0.89 / 1.04 | 0.14 / 0.07 | 0.22 / 0.12 |
| two words | 0.98 / 1 | 1.03 / 1.03 | 1.06 / 1.02 | 0.98 / 0.99 | 0.97 / 1.03 | 1.26 / 1.02 | 1.01 / 1.05 |
| word: common (0.1% to 50%) | 0.98 / 1.03 | 0.99 / 0.92 | 0.98 / 1.02 | 1.06 / 0.99 | 0.99 / 1.03 | 1.01 / 1.06 | 1.01 / 1.03 |
| word: in most spans (50% or more) | 0.96 / 1.07 | 1.05 / 0.98 | 1.01 / 0.94 | 1.25 / 1 | 0.99 / 0.99 | 0.98 / 1.03 | 1 / 1.01 |
| word: not in the data | 1.02 / 1.04 | 1 / 1.05 | 1.04 / 1.01 | 0.99 / 1 | 1.07 / 1.04 | 1.05 / 1.08 | 1.06 / 1.14 |
| word: rare (under 0.1% of spans) | 1.03 / 1.18 | 1.13 / 1.43 | 1.06 / 1.03 | 1 / 1.01 | 1.11 / 1.01 | 1.05 / 1.12 | 1.06 / 1.14 |

## Step 1f: ms for one needle (the 50 newest spans), today and with step 1f

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 0.192 / 0.108 | 0.069 / 0.060 | 0.552 / 0.505 | 0.276 / 0.284 | 0.256 / 0.255 | 3.057 / 1.539 | 10.009 / 3.636 |
| 1d: from an own piece into a pointer piece | 0.225 / 0.142 | 0.073 / 0.065 | 0.712 / 0.638 | 0.465 / 0.661 | 0.288 / 0.287 | 1.216 / 0.632 | 2.711 / 0.819 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 0.457 / 0.541 | 0.233 / 0.351 | 0.258 / 0.292 | 0.240 / 0.301 | 0.102 / 0.135 | 0.798 / 1.087 | 1.514 / 1.498 |
| 1d: over the border of two pointer pieces | 0.271 / 0.177 | 0.077 / 0.074 | 0.441 / 0.394 | 0.448 / 0.456 | 0.171 / 0.183 | 5.496 / 1.836 | 8.783 / 3.837 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 0.240 / 0.072 | 1.889 / 1.451 | 0.330 / 0.257 | 0.163 / 0.141 | 0.029 / 0.029 | 2.014 / 0.245 | 5.867 / 0.921 |
| 1d: three words from inside a pointer piece | 0.183 / 0.140 | 0.095 / 0.089 | 1.234 / 1.200 | 0.991 / 0.926 | 0.321 / 0.312 | 4.102 / 1.813 | 9.823 / 1.842 |
| 1e: eight words before a seam and one after | 0.195 / 0.195 | 0.090 / 0.088 | 0.295 / 0.282 | 0.188 / 0.175 | 0.214 / 0.210 | 5.469 / 1.887 | 3.300 / 1.094 |
| 1e: one word before a seam and eight after | 0.198 / 0.187 | 0.084 / 0.073 | 0.315 / 0.324 | 0.329 / 0.313 | 0.395 / 0.352 | 5.119 / 0.815 | 6.670 / 2.086 |
| 1e: over a seam of two pieces whose numbers follow each other | - | 0.080 / 0.068 | 0.278 / 0.247 | 0.134 / 0.130 | 0.048 / 0.047 | 2.178 / 0.682 | 12.130 / 2.902 |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words | - | - | 0.329 / 0.251 | 0.181 / 0.147 | 0.337 / 0.400 | 1.394 / 0.505 | 2.686 / 0.657 |
| 1f: 5 positions over a seam | 0.176 / 0.150 | 0.073 / 0.068 | 0.340 / 0.336 | 0.173 / 0.178 | 0.340 / 0.312 | 6.732 / 2.802 | 9.123 / 3.227 |
| 1f: 6 positions over a seam | 0.215 / 0.140 | 0.089 / 0.080 | 0.582 / 0.519 | 0.175 / 0.192 | 0.283 / 0.247 | 6.203 / 3.949 | 5.436 / 1.410 |
| 1f: 7 positions over a seam | 0.171 / 0.150 | 0.095 / 0.086 | 0.289 / 0.262 | 0.294 / 0.312 | 0.451 / 0.371 | 4.119 / 1.956 | 10.735 / 2.552 |
| 1f: 8 positions over a seam | 0.181 / 0.151 | 0.099 / 0.084 | 0.245 / 0.238 | 0.174 / 0.203 | 1.055 / 0.440 | 8.962 / 3.143 | 10.899 / 2.550 |
| 1f: 9 positions over a seam | 0.216 / 0.192 | 0.093 / 0.087 | 0.369 / 0.360 | 0.177 / 0.162 | 0.577 / 0.573 | 7.414 / 2.431 | 7.329 / 1.677 |
| 1f: 9 positions over a seam, the first or the last word changed | 0.141 / 0.124 | 0.056 / 0.043 | 0.091 / 0.073 | 0.076 / 0.064 | 0.077 / 0.067 | 2.394 / 0.258 | 6.728 / 0.517 |
| 1f: over a seam that an earlier span of the trace has | 0.337 / 0.151 | 0.081 / 0.075 | 0.713 / 0.610 | 0.294 / 0.283 | 0.164 / 0.164 | 3.030 / 1.376 | 5.028 / 1.076 |
| letters inside a word | 65.744 / 64.010 | 39.076 / 33.838 | 42.695 / 33.246 | 122.346 / 120.448 | 16.696 / 14.669 | 22.662 / 19.892 | 74.823 / 61.643 |
| phrase: 10 positions or more (the bad case of step 1) | 0.574 / 0.668 | 0.225 / 0.326 | 0.361 / 0.383 | 0.262 / 0.313 | 0.344 / 0.432 | 18.811 / 2.664 | 7.169 / 1.954 |
| phrase: every match inside a piece or inline | 0.457 / 0.251 | 0.087 / 0.084 | 1.988 / 2.319 | 0.204 / 0.190 | 0.677 / 0.790 | 2.847 / 0.968 | 7.522 / 1.840 |
| phrase: found only over a border in some span | 0.459 / 0.379 | 0.150 / 0.170 | 1.484 / 1.706 | 0.426 / 0.416 | 0.591 / 0.657 | 16.829 / 2.373 | 11.246 / 3.839 |
| phrase: not in the data | 0.126 / 0.082 | 0.037 / 0.028 | 0.720 / 0.672 | 0.133 / 0.119 | 0.040 / 0.041 | 1.259 / 0.152 | 2.744 / 0.529 |
| phrase: over a cut, one word changed (new in step 1b) | 0.135 / 0.076 | 0.032 / 0.026 | 0.215 / 0.178 | 0.189 / 0.162 | 0.075 / 0.077 | 1.990 / 0.111 | 3.702 / 0.408 |
| phrase: some matches over a border | - | - | 0.973 / 1.064 | 0.739 / 0.697 | 0.580 / 0.572 | 7.254 / 5.042 | 11.646 / 3.023 |
| phrase: three words from three texts (new in step 1c) | 0.213 / 0.089 | 0.027 / 0.021 | 1.081 / 1.020 | 0.561 / 0.419 | 0.158 / 0.153 | 2.132 / 0.153 | 7.850 / 1.017 |
| two words | 0.853 / 0.836 | 0.710 / 0.804 | 1.555 / 1.547 | 1.382 / 1.352 | 0.689 / 0.675 | 0.695 / 0.685 | 2.660 / 2.543 |
| word: common (0.1% to 50%) | 0.659 / 0.654 | 1.399 / 1.245 | 0.764 / 0.742 | 1.545 / 1.522 | 0.553 / 0.555 | 0.563 / 0.600 | 0.800 / 0.824 |
| word: in most spans (50% or more) | 1.156 / 1.120 | 4.168 / 4.332 | 2.537 / 2.333 | 7.853 / 7.878 | 0.742 / 0.740 | 0.795 / 0.785 | 2.257 / 2.258 |
| word: not in the data | 0.052 / 0.040 | 0.011 / 0.012 | 0.031 / 0.025 | 0.024 / 0.025 | 0.010 / 0.011 | 0.020 / 0.022 | 0.095 / 0.102 |
| word: rare (under 0.1% of spans) | 0.083 / 0.079 | 0.684 / 0.763 | 0.500 / 0.495 | 0.418 / 0.414 | 0.145 / 0.150 | 0.237 / 0.248 | 0.594 / 0.602 |

## The slowest phrase kind of each data set

| | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| the 50 newest spans, step 1e | 1.27 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.66 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.24 (phrase: every match inside a piece or inline) | 1.16 (phrase: 10 positions or more (the bad case of step 1)) | 1.27 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.32 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.03 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) |
| the 50 newest spans, step 1f | 1.18 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.51 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.17 (phrase: every match inside a piece or inline) | 1.42 (1d: from an own piece into a pointer piece) | 1.32 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.36 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 0.99 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) |
| the count, step 1e | 1.33 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.54 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.32 (phrase: every match inside a piece or inline) | 1.18 (phrase: 10 positions or more (the bad case of step 1)) | 1.38 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.51 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.03 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) |
| the count, step 1f | 1.48 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.51 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.18 (phrase: every match inside a piece or inline) | 1.38 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.45 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.67 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) |

## One word, and letters inside a word: the query of steps 1d and 1e, and the query of step 1f, back to back on the index of step 1f

A cell: time / time today, for `the query of steps 1d and 1e` / `the query of step 1f`; in brackets the ms of today, summed over the needles. One word, steps 1d and 1e: the union of four lists. Step 1f (`Word`): the same union, but the lengths of the lists say when every span of a segment has the word (today Tantivy does that for a list as long as its segment), and when the count is a sum of two lengths. Letters inside a word, steps 1d and 1e: four regex queries. Step 1f (`Inside`): one walk of the word list of each text field. `step 1f on the control`: the query of step 1f on the index of today: the same walk of two word lists as today, but with the keys (Tantivy asks for none), and a look-up in an empty words field for each word with the letters.

| | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| word: common (0.1% to 50%), the count | 1.16 / 1.35 (0.771) | 1.07 / 0.9 (3.705) | 0.99 / 1 (1.66) | 0.98 / 1.01 (4.731) | 0.98 / 1 (0.301) | 1.21 / 1.27 (0.336) | 1.15 / 1.21 (2.238) |
| word: common (0.1% to 50%), the 50 newest spans | 1 / 0.99 (15.922) | 1.03 / 1 (34.416) | 0.97 / 0.97 (22.886) | 1.03 / 0.98 (77.771) | 1 / 1.03 (15.559) | 1 / 1 (17.113) | 1.01 / 1.02 (27.929) |
| word: in most spans (50% or more), the count | 1.04 / 1.16 (1.929) | 1.15 / 0.89 (2.169) | 0.98 / 0.97 (4.166) | 444 / 0.5 (0.002) | 0.95 / 0.94 (0.747) | 1.03 / 1 (0.717) | 1.02 / 1.02 (5.242) |
| word: in most spans (50% or more), the 50 newest spans | 0.86 / 0.9 (9.069) | 1.12 / 1.02 (6.422) | 0.99 / 0.98 (14.339) | 1.31 / 1.04 (10.573) | 1.01 / 1.02 (5.281) | 0.99 / 0.99 (5.471) | 1.01 / 1 (15.853) |
| word: not in the data, the count | 2 / 2 (0.005) | 1.33 / 1 (0.006) | 1 / 1 (0.005) | 1.56 / 1 (0.009) | 1 / 1 (0.005) | 2 / 2 (0.005) | 1.67 / 1.67 (0.015) |
| word: not in the data, the 50 newest spans | 1.54 / 0.79 (0.2) | 1 / 1.04 (0.045) | 1.02 / 1.03 (0.125) | 1.03 / 1.05 (0.252) | 1.17 / 1.17 (0.03) | 1.03 / 1.06 (0.105) | 1.03 / 1.07 (0.47) |
| word: rare (under 0.1% of spans), the count | 1.44 / 1.11 (0.061) | 1.3 / 1.42 (0.108) | 1.55 / 1.74 (0.066) | 1.49 / 1.65 (0.082) | 1.9 / 1.97 (0.031) | 1.55 / 1.62 (0.053) | 1.61 / 1.73 (0.141) |
| word: rare (under 0.1% of spans), the 50 newest spans | 1.01 / 1.06 (1.583) | 1.06 / 0.99 (11.463) | 0.97 / 0.99 (13.576) | 0.94 / 0.97 (15.387) | 1.01 / 1 (3.704) | 1 / 1 (6.068) | 1.01 / 1.02 (12.941) |
| word: in most spans: needles / of them, today has a list as long as the segment in every segment / the two lists of the pieces index sum to it | 7 / 0 / 0 | 2 / 0 / 0 | 6 / 0 / 0 | 1 / 1 / 1 | 7 / 0 / 0 | 7 / 0 / 0 | 7 / 0 / 0 |
| letters inside a word, the count | 1.49 / 0.95 (437.921) | 2.12 / 1.02 (137.461) | 1.26 / 0.8 (242.89) | 1.28 / 1.01 (748.098) | 1.27 / 0.81 (102.564) | 1.42 / 0.86 (121.355) | 1.4 / 0.84 (431.902) |
| letters inside a word: step 1f on the control / today | 0.94 | 0.95 | 0.96 | 1 | 0.9 | 0.96 | 0.99 |
| letters inside a word, the walk of the word lists alone, ms: 2 fields of the control / 4 fields of the pieces index / 2 fields of the pieces index | 555.275 / 818.286 / 553.882 | 174.183 / 341.787 / 200.832 | 299.816 / 377.383 / 230.11 | 1015.137 / 1322.036 / 993.735 | 120.648 / 142.227 / 106.093 | 147.146 / 206.463 / 125.377 | 578.001 / 793.949 / 456.972 |
| words of the words fields of all segments / of them, only the words field of their segment has them | 480,116 / 33 | 233,815 / 0 | 264,688 / 125,706 | 472,502 / 577 | 88,408 / 42,061 | 175,971 / 55,725 | 780,641 / 260,154 |

Runs with a wrong answer, all files: 0.

