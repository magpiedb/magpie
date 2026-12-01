# Search times of step 1f against today, next to step 1e (ANU-72, step 1f)

Made by `node bench/magpie/pieces-time-table.mjs 1f` from `results/pieces-1f-time-*.json` and `results/pieces-1f-words-*.json` (runs of `bench/magpie/pieces1f-time.sh`).
One machine, AC power, nothing else running, one thread, throw-away indexes (not a store).
Each time is the median of the warm runs of one needle; a cell is from the sums over the needles of a kind.
A cell: time with pieces / time today, for `the index and the search of step 1e (a stitch of 8 positions for every seam)` / `the index and the search of step 1f`. Above 1: slower than today. Both are of one session, each with its own control index (the two controls are the same spans). The kinds that start with `1f:` are needles of step 1f; the index of step 1e has them too in this run (`kinds-1f`).

## The 50 newest spans that match

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 0.39 / 0.54 | 0.86 / 0.85 | 0.88 / 0.87 | 0.95 / 1 | 1.01 / 0.99 | 0.5 / 0.51 | 0.46 / 0.38 |
| 1d: from an own piece into a pointer piece | 0.74 / 0.66 | 0.93 / 0.87 | 0.93 / 0.88 | 0.98 / 0.97 | 0.98 / 1.03 | 0.46 / 0.54 | 0.34 / 0.3 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 1.26 / 1.35 | 1.46 / 1.38 | 1.05 / 1.07 | 1.1 / 1.2 | 1.28 / 1.28 | 1.35 / 1.37 | 1.03 / 1 |
| 1d: over the border of two pointer pieces | 0.71 / 0.6 | 0.9 / 0.9 | 0.86 / 0.89 | 0.98 / 0.95 | 0.97 / 1.05 | 0.31 / 0.34 | 0.49 / 0.46 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 0.37 / 0.32 | 0.56 / 0.42 | 0.79 / 0.86 | 0.94 / 0.93 | 0.93 / 1 | 0.23 / 0.12 | 0.28 / 0.16 |
| 1d: three words from inside a pointer piece | 0.61 / 0.74 | 0.95 / 0.9 | 1.06 / 0.98 | 0.97 / 0.96 | 1.13 / 1 | 0.6 / 0.46 | 0.35 / 0.2 |
| 1e: eight words before a seam and one after | 0.83 / 0.86 | 0.86 / 0.89 | 0.8 / 0.93 | 0.86 / 0.92 | 0.95 / 0.97 | 0.51 / 0.34 | 0.49 / 0.34 |
| 1e: one word before a seam and eight after | 0.83 / 0.86 | 0.87 / 0.85 | 0.95 / 0.94 | 0.87 / 0.96 | 1.02 / 0.9 | 0.36 / 0.16 | 0.48 / 0.33 |
| 1e: over a seam of two pieces whose numbers follow each other | - / - | 0.87 / 0.81 | 0.96 / 0.86 | 0.91 / 0.97 | 1.01 / 0.96 | 0.49 / 0.32 | 0.38 / 0.25 |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words | 0.93 / - | 1 / - | 0.87 / 0.83 | 0.95 / 0.96 | 1.09 / 1.14 | 0.39 / 0.37 | 0.22 / 0.25 |
| 1f: 5 positions over a seam | 0.7 / 0.83 | 0.87 / 0.86 | 1.02 / 0.95 | 0.95 / 0.95 | 1 / 1.06 | 0.49 / 0.41 | 0.58 / 0.36 |
| 1f: 6 positions over a seam | 0.79 / 0.75 | 0.89 / 0.88 | 0.93 / 0.88 | 0.86 / 0.97 | 0.98 / 0.97 | 0.61 / 0.64 | 0.59 / 0.26 |
| 1f: 7 positions over a seam | 0.85 / 0.86 | 0.89 / 0.9 | 0.96 / 0.94 | 0.89 / 0.97 | 0.98 / 0.97 | 0.6 / 0.47 | 0.61 / 0.25 |
| 1f: 8 positions over a seam | 0.82 / 0.85 | 0.88 / 0.87 | 0.85 / 0.94 | 0.91 / 0.96 | 0.92 / 0.94 | 0.41 / 0.34 | 0.43 / 0.24 |
| 1f: 9 positions over a seam | 0.83 / 0.85 | 0.86 / 0.86 | 0.89 / 0.95 | 0.87 / 0.93 | 0.94 / 1.03 | 0.44 / 0.31 | 0.61 / 0.23 |
| 1f: 9 positions over a seam, the first or the last word changed | 0.74 / 0.8 | 0.74 / 0.71 | 0.75 / 0.81 | 0.79 / 0.83 | 0.82 / 0.9 | 0.36 / 0.11 | 0.27 / 0.08 |
| 1f: over a seam that an earlier span of the trace has | 0.43 / 0.45 | 0.89 / 0.88 | 0.86 / 0.89 | 0.95 / 0.97 | 1 / 1 | 0.49 / 0.44 | 0.35 / 0.22 |
| letters inside a word | 1.59 / 1 | 1.91 / 0.95 | 1.25 / 0.86 | 1.37 / 1 | 1.23 / 0.87 | 1.42 / 0.92 | 1.38 / 0.84 |
| phrase: 10 positions or more (the bad case of step 1) | 1.21 / 1.24 | 1.42 / 1.38 | 1.02 / 1.03 | 1.12 / 1.16 | 1.16 / 1.16 | 0.15 / 0.14 | 0.3 / 0.28 |
| phrase: every match inside a piece or inline | 0.56 / 0.55 | 0.9 / 0.89 | 1.13 / 1.13 | 0.93 / 0.93 | 1.19 / 1.17 | 0.41 / 0.36 | 0.28 / 0.25 |
| phrase: found only over a border in some span | 0.83 / 0.83 | 1.14 / 1.15 | 1.09 / 1.1 | 0.97 / 0.98 | 1.09 / 1.13 | 0.16 / 0.14 | 0.41 / 0.34 |
| phrase: not in the data | 0.63 / 0.62 | 0.81 / 0.78 | 0.89 / 0.89 | 0.9 / 0.9 | 0.98 / 1 | 0.19 / 0.12 | 0.26 / 0.2 |
| phrase: over a cut, one word changed (new in step 1b) | 0.61 / 0.59 | 0.83 / 0.81 | 0.76 / 0.75 | 0.82 / 0.85 | 1.02 / 1.06 | 0.1 / 0.06 | 0.18 / 0.12 |
| phrase: some matches over a border | - / - | - / - | 1.04 / 1.04 | 0.95 / 0.96 | 1.02 / 1 | 0.86 / 0.71 | 0.34 / 0.27 |
| phrase: three words from three texts (new in step 1c) | 0.47 / 0.46 | 0.81 / 0.78 | 0.92 / 0.94 | 0.84 / 0.84 | 0.94 / 0.98 | 0.14 / 0.07 | 0.23 / 0.14 |
| two words | 1.01 / 1.01 | 0.99 / 1 | 0.99 / 1 | 1 / 0.99 | 0.99 / 1 | 1.14 / 1 | 1.01 / 1.01 |
| word: common (0.1% to 50%) | 1.01 / 1.01 | 0.99 / 1 | 0.99 / 1 | 0.99 / 1 | 0.99 / 1 | 1 / 1 | 1.01 / 1.03 |
| word: in most spans (50% or more) | 1 / 1 | 1.1 / 1.11 | 0.99 / 1 | 1.12 / 0.99 | 0.99 / 1 | 1.01 / 1 | 1 / 1 |
| word: not in the data | 1.03 / 1.09 | 1.08 / 1.18 | 1.04 / 1.04 | 1.03 / 1.04 | 1.17 / 1.17 | 1.05 / 1.09 | 1.03 / 1.07 |
| word: rare (under 0.1% of spans) | 1.02 / 1.04 | 1 / 1 | 1.05 / 1 | 1 / 1 | 1 / 1 | 1 / 1 | 1.01 / 1.02 |

## The count of the spans that match

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 0.21 / 0.31 | 0.7 / 0.65 | 0.75 / 0.75 | 0.87 / 0.93 | 1.09 / 1.01 | 0.44 / 0.41 | 0.44 / 0.34 |
| 1d: from an own piece into a pointer piece | 0.51 / 0.41 | 0.8 / 0.64 | 0.86 / 0.8 | 0.87 / 0.89 | 0.92 / 1.15 | 0.37 / 0.22 | 0.24 / 0.15 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 1.3 / 1.44 | 1.59 / 1.45 | 1.07 / 1.1 | 1.15 / 1.31 | 1.41 / 1.4 | 1.54 / 1.58 | 1.03 / 1 |
| 1d: over the border of two pointer pieces | 0.46 / 0.35 | 0.72 / 0.71 | 0.73 / 0.75 | 0.93 / 0.87 | 0.86 / 1.21 | 0.21 / 0.26 | 0.42 / 0.41 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 0.24 / 0.22 | 0.47 / 0.42 | 0.75 / 0.8 | 0.84 / 0.82 | 0.95 / 1 | 0.21 / 0.11 | 0.27 / 0.14 |
| 1d: three words from inside a pointer piece | 0.37 / 0.46 | 0.8 / 0.74 | 1.11 / 0.96 | 0.91 / 0.91 | 1.32 / 0.98 | 0.54 / 0.36 | 0.3 / 0.14 |
| 1e: eight words before a seam and one after | 0.71 / 0.77 | 0.72 / 0.76 | 0.53 / 0.77 | 0.69 / 0.75 | 0.86 / 0.99 | 0.45 / 0.27 | 0.45 / 0.23 |
| 1e: one word before a seam and eight after | 0.69 / 0.76 | 0.73 / 0.7 | 0.95 / 0.85 | 0.71 / 0.79 | 1.03 / 0.74 | 0.27 / 0.08 | 0.47 / 0.27 |
| 1e: over a seam of two pieces whose numbers follow each other | - / - | 0.68 / 0.62 | 0.83 / 0.71 | 0.87 / 0.93 | 1.07 / 1 | 0.39 / 0.15 | 0.35 / 0.21 |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words | 0.86 / - | 1.02 / - | 0.8 / 0.69 | 0.85 / 0.85 | 1.16 / 1.21 | 0.08 / 0.07 | 0.11 / 0.1 |
| 1f: 5 positions over a seam | 0.47 / 0.64 | 0.69 / 0.69 | 1.05 / 0.9 | 0.9 / 0.82 | 1.02 / 1.24 | 0.43 / 0.36 | 0.55 / 0.32 |
| 1f: 6 positions over a seam | 0.59 / 0.56 | 0.72 / 0.7 | 0.88 / 0.79 | 0.69 / 0.88 | 1.03 / 0.91 | 0.57 / 0.6 | 0.57 / 0.18 |
| 1f: 7 positions over a seam | 0.71 / 0.73 | 0.74 / 0.75 | 0.88 / 0.87 | 0.84 / 0.84 | 0.92 / 0.94 | 0.56 / 0.39 | 0.59 / 0.2 |
| 1f: 8 positions over a seam | 0.69 / 0.73 | 0.73 / 0.73 | 0.71 / 0.84 | 0.76 / 0.81 | 0.83 / 0.86 | 0.37 / 0.3 | 0.38 / 0.19 |
| 1f: 9 positions over a seam | 0.7 / 0.74 | 0.7 / 0.73 | 0.76 / 0.85 | 0.7 / 0.74 | 0.76 / 1.04 | 0.39 / 0.26 | 0.57 / 0.17 |
| 1f: 9 positions over a seam, the first or the last word changed | 0.68 / 0.75 | 0.69 / 0.64 | 0.65 / 0.72 | 0.68 / 0.71 | 0.8 / 0.84 | 0.35 / 0.1 | 0.22 / 0.06 |
| 1f: over a seam that an earlier span of the trace has | 0.22 / 0.23 | 0.69 / 0.68 | 0.75 / 0.83 | 0.99 / 0.94 | 1.02 / 1.03 | 0.35 / 0.35 | 0.28 / 0.13 |
| letters inside a word | 1.59 / 0.99 | 1.95 / 0.95 | 1.24 / 0.85 | 1.37 / 1 | 1.25 / 0.86 | 1.42 / 0.87 | 1.38 / 0.84 |
| phrase: 10 positions or more (the bad case of step 1) | 1.24 / 1.28 | 1.54 / 1.48 | 1.02 / 1.05 | 1.19 / 1.27 | 1.2 / 1.2 | 0.13 / 0.12 | 0.25 / 0.24 |
| phrase: every match inside a piece or inline | 0.39 / 0.38 | 0.74 / 0.69 | 1.18 / 1.18 | 0.86 / 0.85 | 1.3 / 1.29 | 0.27 / 0.21 | 0.22 / 0.18 |
| phrase: found only over a border in some span | 0.77 / 0.77 | 1.29 / 1.31 | 1.14 / 1.14 | 0.96 / 0.95 | 1.16 / 1.17 | 0.13 / 0.11 | 0.37 / 0.3 |
| phrase: not in the data | 0.5 / 0.5 | 0.75 / 0.71 | 0.89 / 0.89 | 0.89 / 0.88 | 1.02 / 1.02 | 0.18 / 0.1 | 0.24 / 0.17 |
| phrase: over a cut, one word changed (new in step 1b) | 0.47 / 0.46 | 0.75 / 0.7 | 0.74 / 0.75 | 0.83 / 0.84 | 1.06 / 1.08 | 0.09 / 0.05 | 0.15 / 0.09 |
| phrase: some matches over a border | - / - | - / - | 1.07 / 1.11 | 0.85 / 0.89 | 1.12 / 1.06 | 0.85 / 0.68 | 0.31 / 0.23 |
| phrase: three words from three texts (new in step 1c) | 0.36 / 0.35 | 0.7 / 0.67 | 0.92 / 0.93 | 0.8 / 0.82 | 0.96 / 0.99 | 0.13 / 0.06 | 0.22 / 0.12 |
| two words | 1.05 / 1.06 | 1 / 1.01 | 0.99 / 0.99 | 0.98 / 0.98 | 1.02 / 1.01 | 1.66 / 1.05 | 1.02 / 1.03 |
| word: common (0.1% to 50%) | 1.12 / 1.14 | 1 / 0.88 | 0.99 / 1 | 0.98 / 0.98 | 1.08 / 1.1 | 1.23 / 1.26 | 1.15 / 1.23 |
| word: in most spans (50% or more) | 1.02 / 1.01 | 1.28 / 0.84 | 0.99 / 0.99 | 376.5 / 0.5 | 0.97 / 1 | 1.02 / 1.02 | 1.01 / 1.02 |
| word: not in the data | 2 / 2 | 1 / 1 | 1 / 1 | 1 / 1 | 1 / 1 | 2 / 1.4 | 1.67 / 1.67 |
| word: rare (under 0.1% of spans) | 1.59 / 0.96 | 1.49 / 1.67 | 1.55 / 1.7 | 1.6 / 1.69 | 2 / 2.03 | 1.55 / 1.68 | 1.61 / 1.79 |

## The count and the 50 newest traces with a span that matches

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 0.33 / 0.5 | 0.97 / 0.96 | 0.79 / 0.8 | 0.88 / 0.98 | 1.03 / 1.03 | 0.45 / 0.44 | 0.45 / 0.35 |
| 1d: from an own piece into a pointer piece | 0.66 / 0.57 | 0.98 / 0.97 | 0.9 / 0.84 | 0.97 / 0.98 | 0.92 / 1.09 | 0.39 / 0.27 | 0.26 / 0.18 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 1.27 / 1.37 | 1.23 / 1.19 | 1.06 / 1.07 | 1.05 / 1.09 | 1.3 / 1.32 | 1.5 / 1.53 | 1.02 / 0.99 |
| 1d: over the border of two pointer pieces | 0.62 / 0.5 | 0.97 / 0.97 | 0.77 / 0.83 | 0.98 / 0.97 | 0.91 / 1.11 | 0.24 / 0.28 | 0.44 / 0.42 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 0.39 / 0.34 | 0.83 / 0.48 | 0.76 / 0.83 | 0.99 / 0.97 | 0.94 / 0.99 | 0.23 / 0.12 | 0.27 / 0.15 |
| 1d: three words from inside a pointer piece | 0.52 / 0.65 | 0.98 / 0.97 | 1.07 / 0.95 | 0.95 / 0.96 | 1.22 / 0.96 | 0.56 / 0.39 | 0.32 / 0.16 |
| 1e: eight words before a seam and one after | 0.79 / 0.83 | 0.96 / 0.96 | 0.67 / 0.85 | 0.96 / 0.97 | 0.9 / 0.96 | 0.47 / 0.29 | 0.47 / 0.26 |
| 1e: one word before a seam and eight after | 0.78 / 0.82 | 0.96 / 0.95 | 0.95 / 0.89 | 0.96 / 0.97 | 1.01 / 0.82 | 0.29 / 0.1 | 0.47 / 0.28 |
| 1e: over a seam of two pieces whose numbers follow each other | - / - | 0.96 / 0.95 | 0.88 / 0.75 | 0.97 / 0.98 | 1.01 / 0.98 | 0.41 / 0.19 | 0.36 / 0.22 |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words | 0.94 / - | 1 / - | 0.79 / 0.75 | 0.99 / 0.98 | 1.12 / 1.16 | 0.11 / 0.1 | 0.13 / 0.13 |
| 1f: 5 positions over a seam | 0.61 / 0.77 | 0.96 / 0.96 | 1.01 / 0.89 | 0.98 / 0.98 | 1 / 1.12 | 0.45 / 0.37 | 0.56 / 0.33 |
| 1f: 6 positions over a seam | 0.72 / 0.69 | 0.97 / 0.96 | 0.88 / 0.82 | 0.95 / 0.99 | 0.95 / 0.94 | 0.58 / 0.62 | 0.57 / 0.21 |
| 1f: 7 positions over a seam | 0.8 / 0.82 | 0.97 / 0.97 | 0.91 / 0.89 | 0.97 / 0.98 | 0.94 / 0.94 | 0.57 / 0.41 | 0.6 / 0.22 |
| 1f: 8 positions over a seam | 0.78 / 0.82 | 0.96 / 0.96 | 0.75 / 0.91 | 0.97 / 0.98 | 0.87 / 0.9 | 0.38 / 0.31 | 0.39 / 0.21 |
| 1f: 9 positions over a seam | 0.78 / 0.81 | 0.96 / 0.96 | 0.8 / 0.87 | 0.96 / 0.97 | 0.88 / 1.04 | 0.4 / 0.27 | 0.58 / 0.18 |
| 1f: 9 positions over a seam, the first or the last word changed | 0.76 / 0.81 | 0.95 / 0.94 | 0.75 / 0.82 | 0.96 / 0.96 | 0.83 / 0.86 | 0.36 / 0.1 | 0.24 / 0.07 |
| 1f: over a seam that an earlier span of the trace has | 0.34 / 0.35 | 0.97 / 0.96 | 0.81 / 0.85 | 0.98 / 0.99 | 1.03 / 0.98 | 0.38 / 0.37 | 0.29 / 0.14 |
| letters inside a word | 1.6 / 1 | 1.87 / 0.95 | 1.25 / 0.86 | 1.36 / 1 | 1.24 / 0.86 | 1.42 / 0.91 | 1.38 / 0.84 |
| phrase: 10 positions or more (the bad case of step 1) | 1.22 / 1.25 | 1.21 / 1.19 | 1.02 / 1.03 | 1.07 / 1.09 | 1.18 / 1.19 | 0.13 / 0.13 | 0.25 / 0.24 |
| phrase: every match inside a piece or inline | 0.48 / 0.47 | 0.97 / 0.96 | 1.15 / 1.15 | 0.97 / 0.97 | 1.23 / 1.26 | 0.31 / 0.25 | 0.24 / 0.2 |
| phrase: found only over a border in some span | 0.8 / 0.8 | 1.06 / 1.06 | 1.11 / 1.12 | 0.98 / 0.98 | 1.12 / 1.14 | 0.14 / 0.12 | 0.38 / 0.31 |
| phrase: not in the data | 0.65 / 0.65 | 0.98 / 0.97 | 0.87 / 0.89 | 0.96 / 0.97 | 1 / 1 | 0.19 / 0.12 | 0.25 / 0.18 |
| phrase: over a cut, one word changed (new in step 1b) | 0.62 / 0.62 | 0.98 / 0.98 | 0.77 / 0.8 | 0.96 / 0.97 | 1.04 / 1.02 | 0.1 / 0.06 | 0.16 / 0.1 |
| phrase: some matches over a border | - / - | - / - | 1.06 / 1.08 | 0.97 / 0.96 | 1.07 / 1.04 | 0.85 / 0.7 | 0.32 / 0.24 |
| phrase: three words from three texts (new in step 1c) | 0.48 / 0.47 | 0.98 / 0.97 | 0.92 / 0.92 | 0.92 / 0.92 | 0.96 / 0.96 | 0.14 / 0.07 | 0.22 / 0.13 |
| two words | 1.01 / 1.01 | 1 / 1 | 0.98 / 0.99 | 0.98 / 0.99 | 1.02 / 1 | 1.27 / 1.01 | 1.01 / 1.02 |
| word: common (0.1% to 50%) | 1 / 1.01 | 0.99 / 1 | 0.99 / 0.99 | 0.99 / 1 | 1.01 / 0.99 | 1.01 / 1.02 | 1.02 / 1.04 |
| word: in most spans (50% or more) | 0.91 / 1 | 1.08 / 1.08 | 0.99 / 1 | 1.26 / 1 | 1 / 1.01 | 1.01 / 1.01 | 1 / 1.01 |
| word: not in the data | 1.02 / 1.06 | 1 / 1.01 | 1.01 / 1.04 | 1 / 1 | 1.08 / 1.09 | 1.07 / 1.07 | 1.05 / 1.14 |
| word: rare (under 0.1% of spans) | 1.03 / 1.06 | 1 / 1 | 1.06 / 1.01 | 1 / 1 | 1.03 / 1.04 | 1.04 / 1.1 | 1.06 / 1.13 |

## Step 1f: ms for one needle (the 50 newest spans), today and with step 1f

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 0.183 / 0.099 | 0.057 / 0.048 | 0.504 / 0.439 | 0.203 / 0.202 | 0.241 / 0.239 | 2.700 / 1.366 | 9.730 / 3.664 |
| 1d: from an own piece into a pointer piece | 0.208 / 0.138 | 0.057 / 0.049 | 0.629 / 0.553 | 0.264 / 0.257 | 0.265 / 0.272 | 1.084 / 0.585 | 2.700 / 0.821 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 0.363 / 0.489 | 0.165 / 0.228 | 0.243 / 0.260 | 0.169 / 0.202 | 0.097 / 0.124 | 0.690 / 0.946 | 1.517 / 1.515 |
| 1d: over the border of two pointer pieces | 0.234 / 0.140 | 0.063 / 0.056 | 0.406 / 0.360 | 0.233 / 0.221 | 0.161 / 0.169 | 4.735 / 1.604 | 8.543 / 3.891 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 0.219 / 0.071 | 1.591 / 0.672 | 0.285 / 0.245 | 0.119 / 0.111 | 0.027 / 0.027 | 1.773 / 0.214 | 5.627 / 0.923 |
| 1d: three words from inside a pointer piece | 0.178 / 0.132 | 0.074 / 0.067 | 1.056 / 1.031 | 0.429 / 0.410 | 0.307 / 0.306 | 3.534 / 1.621 | 9.527 / 1.874 |
| 1e: eight words before a seam and one after | 0.194 / 0.168 | 0.078 / 0.069 | 0.276 / 0.258 | 0.147 / 0.136 | 0.200 / 0.194 | 4.828 / 1.648 | 3.226 / 1.105 |
| 1e: one word before a seam and eight after | 0.195 / 0.169 | 0.074 / 0.063 | 0.287 / 0.269 | 0.234 / 0.224 | 0.360 / 0.325 | 4.558 / 0.741 | 6.445 / 2.096 |
| 1e: over a seam of two pieces whose numbers follow each other | - | 0.064 / 0.052 | 0.270 / 0.231 | 0.106 / 0.103 | 0.046 / 0.044 | 1.954 / 0.634 | 11.867 / 2.910 |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words | - | - | 0.286 / 0.238 | 0.120 / 0.115 | 0.274 / 0.311 | 1.305 / 0.481 | 2.689 / 0.660 |
| 1f: 5 positions over a seam | 0.163 / 0.136 | 0.056 / 0.048 | 0.321 / 0.307 | 0.127 / 0.121 | 0.233 / 0.248 | 5.987 / 2.454 | 8.894 / 3.221 |
| 1f: 6 positions over a seam | 0.181 / 0.136 | 0.066 / 0.058 | 0.523 / 0.459 | 0.147 / 0.144 | 0.206 / 0.200 | 5.604 / 3.568 | 5.362 / 1.412 |
| 1f: 7 positions over a seam | 0.171 / 0.148 | 0.067 / 0.060 | 0.233 / 0.219 | 0.217 / 0.210 | 0.277 / 0.268 | 3.818 / 1.777 | 10.423 / 2.569 |
| 1f: 8 positions over a seam | 0.172 / 0.147 | 0.069 / 0.060 | 0.229 / 0.216 | 0.138 / 0.132 | 0.284 / 0.268 | 8.164 / 2.795 | 10.588 / 2.529 |
| 1f: 9 positions over a seam | 0.206 / 0.176 | 0.073 / 0.063 | 0.318 / 0.303 | 0.131 / 0.121 | 0.477 / 0.494 | 6.786 / 2.113 | 7.151 / 1.674 |
| 1f: 9 positions over a seam, the first or the last word changed | 0.140 / 0.112 | 0.045 / 0.032 | 0.083 / 0.067 | 0.057 / 0.048 | 0.071 / 0.064 | 2.274 / 0.239 | 6.565 / 0.518 |
| 1f: over a seam that an earlier span of the trace has | 0.320 / 0.144 | 0.065 / 0.057 | 0.592 / 0.525 | 0.212 / 0.207 | 0.156 / 0.156 | 2.856 / 1.270 | 4.880 / 1.067 |
| letters inside a word | 51.591 / 51.504 | 14.597 / 13.832 | 34.482 / 29.495 | 88.925 / 88.786 | 14.663 / 12.723 | 19.765 / 18.101 | 73.004 / 61.610 |
| phrase: 10 positions or more (the bad case of step 1) | 0.490 / 0.606 | 0.165 / 0.228 | 0.311 / 0.320 | 0.218 / 0.252 | 0.294 / 0.340 | 15.822 / 2.252 | 7.008 / 1.963 |
| phrase: every match inside a piece or inline | 0.392 / 0.217 | 0.069 / 0.061 | 1.738 / 1.962 | 0.194 / 0.180 | 0.628 / 0.734 | 2.392 / 0.853 | 6.786 / 1.686 |
| phrase: found only over a border in some span | 0.405 / 0.335 | 0.114 / 0.131 | 1.248 / 1.370 | 0.405 / 0.396 | 0.531 / 0.598 | 14.135 / 2.014 | 10.717 / 3.606 |
| phrase: not in the data | 0.118 / 0.074 | 0.028 / 0.022 | 0.583 / 0.520 | 0.120 / 0.108 | 0.035 / 0.034 | 1.110 / 0.134 | 2.651 / 0.528 |
| phrase: over a cut, one word changed (new in step 1b) | 0.127 / 0.075 | 0.025 / 0.020 | 0.191 / 0.143 | 0.116 / 0.099 | 0.070 / 0.074 | 1.724 / 0.099 | 3.512 / 0.406 |
| phrase: some matches over a border | - | - | 0.764 / 0.795 | 0.670 / 0.642 | 0.533 / 0.534 | 6.023 / 4.279 | 11.052 / 3.006 |
| phrase: three words from three texts (new in step 1c) | 0.189 / 0.086 | 0.023 / 0.018 | 0.903 / 0.846 | 0.232 / 0.195 | 0.146 / 0.143 | 1.795 / 0.131 | 7.415 / 1.002 |
| two words | 0.781 / 0.791 | 0.467 / 0.468 | 1.331 / 1.329 | 1.342 / 1.326 | 0.642 / 0.642 | 0.649 / 0.651 | 2.503 / 2.524 |
| word: common (0.1% to 50%) | 0.632 / 0.636 | 0.790 / 0.793 | 0.711 / 0.709 | 1.493 / 1.493 | 0.524 / 0.525 | 0.544 / 0.543 | 0.801 / 0.821 |
| word: in most spans (50% or more) | 1.085 / 1.087 | 2.573 / 2.869 | 2.057 / 2.047 | 7.567 / 7.519 | 0.720 / 0.720 | 0.763 / 0.763 | 2.240 / 2.251 |
| word: not in the data | 0.029 / 0.032 | 0.008 / 0.009 | 0.024 / 0.025 | 0.024 / 0.025 | 0.006 / 0.007 | 0.019 / 0.021 | 0.095 / 0.102 |
| word: rare (under 0.1% of spans) | 0.076 / 0.079 | 0.532 / 0.532 | 0.474 / 0.474 | 0.403 / 0.404 | 0.132 / 0.132 | 0.231 / 0.232 | 0.595 / 0.605 |

## The slowest phrase kind of each data set

| | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| the 50 newest spans, step 1e | 1.26 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.46 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.13 (phrase: every match inside a piece or inline) | 1.12 (phrase: 10 positions or more (the bad case of step 1)) | 1.28 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.35 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.03 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) |
| the 50 newest spans, step 1f | 1.35 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.38 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.13 (phrase: every match inside a piece or inline) | 1.2 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.28 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.37 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) |
| the count, step 1e | 1.3 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.59 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.18 (phrase: every match inside a piece or inline) | 1.19 (phrase: 10 positions or more (the bad case of step 1)) | 1.41 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.54 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.03 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) |
| the count, step 1f | 1.44 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.48 (phrase: 10 positions or more (the bad case of step 1)) | 1.18 (phrase: every match inside a piece or inline) | 1.31 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.4 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1.58 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) | 1 (1d: over a whole own piece, with an own piece on one side and a pointer piece on the other) |

## One word, and letters inside a word: the query of steps 1d and 1e, and the query of step 1f, back to back on the index of step 1f

A cell: time / time today, for `the query of steps 1d and 1e` / `the query of step 1f`; in brackets the ms of today, summed over the needles. One word, steps 1d and 1e: the union of four lists. Step 1f (`Word`): the same union, but the lengths of the lists say when every span of a segment has the word (today Tantivy does that for a list as long as its segment), and when the count is a sum of two lengths. Letters inside a word, steps 1d and 1e: four regex queries. Step 1f (`Inside`): one walk of the word list of each text field. `step 1f on the control`: the query of step 1f on the index of today: the same walk of two word lists as today, but with the keys (Tantivy asks for none), and a look-up in an empty words field for each word with the letters.

| | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| word: common (0.1% to 50%), the count | 1.08 / 1.14 (0.761) | 1 / 0.88 (3.445) | 0.99 / 0.99 (1.625) | 0.98 / 0.99 (3.574) | 1.1 / 1.11 (0.252) | 1.19 / 1.27 (0.335) | 1.15 / 1.22 (2.225) |
| word: common (0.1% to 50%), the 50 newest spans | 1 / 1.01 (15.026) | 1 / 1 (30.264) | 0.99 / 1 (21.613) | 0.99 / 0.99 (52.827) | 1 / 1 (15.383) | 1 / 1 (16.897) | 1.01 / 1.02 (27.971) |
| word: in most spans (50% or more), the count | 1.01 / 1.02 (1.793) | 1.28 / 0.85 (1.662) | 0.99 / 0.99 (4.024) | 376 / 0.5 (0.002) | 1 / 1.01 (0.69) | 1.04 / 1.03 (0.697) | 1.01 / 1.02 (5.188) |
| word: in most spans (50% or more), the 50 newest spans | 1 / 1 (7.582) | 1.11 / 1.11 (5.158) | 1 / 1 (12.411) | 1.12 / 1 (7.543) | 1 / 1 (5.069) | 1 / 1.01 (5.328) | 1 / 1.01 (15.619) |
| word: not in the data, the count | 2 / 2 (0.005) | 1 / 1 (0.005) | 1 / 1 (0.005) | 1 / 1 (0.005) | 1 / 1 (0.005) | 2 / 1 (0.005) | 1.67 / 1.73 (0.015) |
| word: not in the data, the 50 newest spans | 1.03 / 1.06 (0.146) | 1.1 / 1.13 (0.04) | 1.02 / 1.04 (0.125) | 1.04 / 1.04 (0.115) | 1.17 / 1.17 (0.03) | 1.06 / 1.09 (0.096) | 1.05 / 1.1 (0.472) |
| word: rare (under 0.1% of spans), the count | 1.5 / 1.17 (0.054) | 1.51 / 1.69 (0.075) | 1.51 / 1.72 (0.068) | 1.5 / 1.56 (0.062) | 2 / 2.1 (0.029) | 1.45 / 1.51 (0.053) | 1.61 / 1.76 (0.14) |
| word: rare (under 0.1% of spans), the 50 newest spans | 1.02 / 1.05 (1.553) | 1 / 1 (10.196) | 1 / 1 (13.009) | 1 / 1 (10.334) | 1.01 / 1.01 (3.746) | 1 / 1 (5.969) | 1.01 / 1.02 (12.993) |
| word: in most spans: needles / of them, today has a list as long as the segment in every segment / the two lists of the pieces index sum to it | 7 / 0 / 0 | 2 / 0 / 0 | 6 / 0 / 0 | 1 / 1 / 1 | 7 / 0 / 0 | 7 / 0 / 0 | 7 / 0 / 0 |
| letters inside a word, the count | 1.5 / 1.02 (351.991) | 1.98 / 0.93 (96.732) | 1.24 / 0.81 (202.913) | 1.33 / 1.01 (524.887) | 1.28 / 0.87 (85.362) | 1.43 / 0.87 (114.682) | 1.39 / 0.84 (434.511) |
| letters inside a word: step 1f on the control / today | 1.02 | 0.92 | 0.99 | 1.06 | 0.97 | 0.97 | 0.99 |
| letters inside a word, the walk of the word lists alone, ms: 2 fields of the control / 4 fields of the pieces index / 2 fields of the pieces index | 460.446 / 689.305 / 460.087 | 117.938 / 229.779 / 117.257 | 258.047 / 317.856 / 197.244 | 750.916 / 985.364 / 751.012 | 102.513 / 121.744 / 84.475 | 141.548 / 198.1 / 117.601 | 574.888 / 791.057 / 455.172 |
| words of the words fields of all segments / of them, only the words field of their segment has them | 480,116 / 33 | 233,815 / 0 | 264,688 / 125,706 | 472,502 / 577 | 88,408 / 42,061 | 175,971 / 55,725 | 780,641 / 260,154 |

Runs with a wrong answer, all files: 0.

