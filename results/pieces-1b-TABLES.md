# The pieces search made cheaper, and ready to be timed (ANU-72, step 1b)

Made by `node bench/magpie/pieces-table1b.mjs` from `results/pieces-1b-*.json` (runs of `bench/magpie/pieces1b.sh`) and `results/pieces-real-*.json` (step 1). One machine. Bytes and counts; **no time was measured**.
The pieces index is a throw-away Tantivy index (the store was not changed). "Control" is the same program with every text on its span, as today. A total is the span index plus the traces index of today's store of the same data (`disk-parts-*.json`, the files that the tables of step 1 used).

The configs (each runs every needle on the same index, and every answer is compared with a scan of the raw texts):

| Config | What |
|---|---|
| `step1` | ANU-72 step 1 as it was counted: one trace list for pieces and spans, two column values for each piece, a pair of queries for each border place, step 2 by trace with every recipe read whole |
| `a` | step 1 with change (a) alone: the trace term of spans in a field of its own, so step 2 reads spans only |
| `b` | step 1 with change (b) alone: the border of a phrase from its rarest word |
| `a+b` | (a) and (b) |
| `trace` | (a), (b), and a recipe test that stops at the first value that decides it |
| `piece` | (b); step 1 reads one column value for each piece (its number); step 2 by piece: the list `piece -> spans` (r_piece) of each piece that matches |
| `scan` | as `piece`, but step 2 by scan: every span of each segment, its recipe tested until a value decides |
| `new` | the proposal: step 2 by piece, or by scan when the lists of the pieces that match would be longer than 3 values for each span; step 1 only in the segments that overlap in time |

## 1. Store bytes / raw bytes

"All fields": the index as it was built, with the fields of every config. "Proposal": without `s_trace`, which only step 2 by trace reads. The control of step 1 was built before schema 9 (ANU-71: two more columns on each span); "control, now" is the control of this run.

| Data set | Settings | Control, step 1 | Control, now | With pieces, step 1 | With pieces, step 1b: all fields | **With pieces, step 1b: the proposal** | Proposal minus step 1 | Proposal / control of step 1 |
|---|---|---|---|---|---|---|---|---|
| heavy | zstd 3, 16 KB blocks | 0.728 | 0.728 | 0.215 | 0.217 | **0.217** | 0.18 points | 0.30 |
| heavy | zstd 9, 1 MB blocks | 0.424 | n/a | 0.176 | 0.177 | **0.177** | 0.16 points | 0.42 |
| small | zstd 3, 16 KB blocks | 0.542 | 0.542 | 0.448 | 0.453 | **0.452** | 0.39 points | 0.83 |
| small | zstd 9, 1 MB blocks | 0.457 | n/a | 0.394 | 0.398 | **0.397** | 0.33 points | 0.87 |
| real-swe-smith | zstd 3, 16 KB blocks | 0.437 | 0.437 | 0.348 | 0.351 | **0.350** | 0.27 points | 0.80 |
| real-swe-smith | zstd 9, 1 MB blocks | 0.332 | n/a | 0.277 | 0.279 | **0.279** | 0.22 points | 0.84 |
| real-wildchat | zstd 3, 16 KB blocks | 0.719 | 0.719 | 0.693 | 0.699 | **0.697** | 0.39 points | 0.97 |
| real-wildchat | zstd 9, 1 MB blocks | 0.618 | n/a | 0.605 | 0.610 | **0.608** | 0.34 points | 0.98 |
| real-swe-smith-full-history | zstd 3, 16 KB blocks | 0.430 | 0.430 | 0.041 | 0.041 | **0.041** | 0.04 points | 0.10 |
| real-swe-smith-full-history | zstd 9, 1 MB blocks | 0.247 | n/a | 0.033 | 0.033 | **0.033** | 0.04 points | 0.13 |
| real-lmcache | zstd 3, 16 KB blocks | 0.494 | 0.494 | 0.036 | 0.037 | **0.037** | 0.06 points | 0.07 |
| real-lmcache | zstd 9, 1 MB blocks | 0.269 | n/a | 0.027 | 0.028 | **0.028** | 0.06 points | 0.10 |
| real-lmcache-new | zstd 3, 16 KB blocks | 0.501 | 0.501 | 0.440 | 0.444 | **0.443** | 0.33 points | 0.88 |
| real-lmcache-new | zstd 9, 1 MB blocks | 0.373 | n/a | 0.329 | 0.332 | **0.332** | 0.29 points | 0.89 |

## 2. The fields of the search, in bytes (zstd 3, 16 KB blocks; these fields are not in the doc store, so they are the same with other settings)

Step 1 had: the column `p_ord` (the number of a piece inside its trace), one trace term `p_trace` on pieces and on spans, and recipe values with 20 bits for the run length. Step 1b has: the column `p_num` (one counter for the whole index), the column `p_len` (the positions of a piece), `p_trace` on pieces, `s_trace` on spans (not in the proposal), the terms `r_piece` on spans (one for each piece that a span names), and recipe values with 8 bits for the run length.

| Data set | Step 1: p_ord | Step 1: p_trace lists + words | Step 1: recipes | p_num | p_len | p_trace lists + words | s_trace lists + words (not kept) | r_piece lists | r_piece word list | Recipes | r_piece bytes per piece named / per piece | Proposal fields, % of raw | Step 1 fields, % of raw |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| heavy | 1,304,037 | 1,855,894 | 3,825,635 | 254,059 | 1,549,430 | 1,611,682 | 182,501 | 6,103,080 | 2,155,959 | 2,457,387 | 1.48 / 2.05 | 0.30 | 0.15 |
| small | 895,930 | 2,054,952 | 6,704,675 | 303,950 | 1,288,381 | 1,370,466 | 1,049,422 | 3,734,123 | 1,746,873 | 4,654,085 | 2.07 / 1.79 | 1.16 | 0.85 |
| real-swe-smith | 872,364 | 1,409,223 | 2,856,315 | 175,757 | 1,050,350 | 987,863 | 350,504 | 2,368,866 | 1,231,097 | 2,022,129 | 2.26 / 1.82 | 0.66 | 0.43 |
| real-wildchat | 774,153 | 2,146,034 | 2,791,363 | 218,929 | 1,234,238 | 1,740,620 | 1,312,460 | 2,555,275 | 1,338,670 | 2,086,630 | 2.61 / 1.67 | 1.02 | 0.64 |
| real-swe-smith-full-history | 1,042,920 | 1,402,163 | 23,998,970 | 215,005 | 1,239,845 | 1,063,899 | 409,364 | 12,739,422 | 1,979,654 | 14,265,027 | 1.05 / 2.51 | 0.26 | 0.22 |
| real-lmcache | 190,681 | 211,764 | 3,461,343 | 43,363 | 220,637 | 190,298 | 53,902 | 2,488,957 | 347,336 | 2,074,375 | 1.07 / 2.54 | 0.21 | 0.15 |
| real-lmcache-new | 160,897 | 219,282 | 431,351 | 32,864 | 189,515 | 192,018 | 50,276 | 392,772 | 219,308 | 309,239 | 2.43 / 1.80 | 0.75 | 0.45 |

## 3. Counted steps of a search: with pieces / today

Steps = list entries + positions + words of word lists walked + piece column values + trace list entries + piece list entries + scan list entries + recipe values, summed over the needles of a kind. The rule is at the top of `bench/magpie/src/pieces/join.rs`. A look-up of a word in a word list is **not** a step; the last column counts them. "Step 1, its file": the ratio in `results/pieces-real-*.json`; the config `step1` of this run must give the same number (same needles, same rule). "a+b, sorted runs": not built; what the recipe tests would read if a span also kept its pieces as sorted runs (idea d). Not a time.

Note on "two words": the two words are two queries joined by AND. Tantivy does not ask the second query for a segment where the first has no span, so step 2 of that word does not run there. Step 1 of ANU-72 ran both parts in full. So `step1` of this run can be under "Step 1, its file" for this kind (it is, on data sets with more than one segment); today's steps are counted in full in both. Note on "+N steps now" for other kinds: a recipe value now has 8 bits for the length of a run, so a run of more than 256 pieces is two values (`real-swe-smith`: 4 runs more of 535,774).

### heavy

341 needles, 8 segments. `new` chose the scan for 12 needles.

| Kind of needle | Needles | Steps today | Step 1, its file | `step1` | `a` | `b` | `a+b` | `trace` | `piece` | `scan` | `new` | a+b, sorted runs | Look-ups: today / `piece` / `new` |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 21 | 92 | x163.4 | x163.4 | x83.1 | x163.4 | x83.1 | x79.7 | x2.37 | x241669.6 | x2.37 | x31.6 | 336 / 567 / 567 |
| word: common (0.1% to 50%) | 24 | 393,215 | x45.7 | x45.7 | x23.9 | x45.7 | x23.9 | x15.7 | x2.10 | x57.2 | x2.10 | x11.6 | 384 / 140,240 / 140,240 |
| word: in most spans (50% or more) | 7 | 1,069,282 | x20.1 | x20.1 | x13.3 | x20.1 | x13.3 | x8.30 | x12.5 | x6.19 | x6.19 | x10.5 | 112 / 2,250,081 / 224 |
| two words | 15 | 906,827 | x31.8 | x31.8 | x17.1 | x31.8 | x17.1 | x10.3 | x3.96 | x29.5 | x3.47 | x9.56 | 480 / 607,920 / 334,227 |
| letters inside a word | 7 | 12,761,429 | x1.75 | x1.75 | x1.23 | x1.75 | x1.23 | x0.89 | x0.97 | x0.85 | x0.75 | x1.02 | 0 / 1,171,469 / 217,745 |
| phrase: every match inside a piece or inline | 88 | 20,731,816 | x0.17 | x0.17 | x0.16 | x0.12 | x0.12 | x0.12 | x0.11 | x4.50 | x0.11 | x0.12 | 5,752 / 27,436 / 27,436 |
| phrase: found only over a border in some span | 89 | 8,475,110 | x0.90 | x0.90 | x0.88 | x0.12 | x0.11 | x0.11 | x0.10 | x11.2 | x0.10 | x0.10 | 22,880 / 44,107 / 44,107 |
| phrase: not in the data | 45 | 971,061 | x0.74 | x0.74 | x0.71 | x0.45 | x0.42 | x0.42 | x0.42 | x12.4 | x0.42 | x0.42 | 2,784 / 12,399 / 12,399 |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 1,542,453 | none | x0.44 | x0.42 | x0.26 | x0.24 | x0.24 | x0.24 | x9.15 | x0.24 | x0.24 | 2,560 / 10,346 / 10,346 |

### small

343 needles, 2 segments. `new` chose the scan for 0 needles.

| Kind of needle | Needles | Steps today | Step 1, its file | `step1` | `a` | `b` | `a+b` | `trace` | `piece` | `scan` | `new` | a+b, sorted runs | Look-ups: today / `piece` / `new` |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 19 | 11,106 | x14.1 | x14.1 | x10.2 | x14.1 | x10.2 | x9.03 | x1.97 | x3944.2 | x1.97 | x8.68 | 76 / 5,518 / 5,518 |
| word: common (0.1% to 50%) | 38 | 2,632,691 | x10.5 | x10.5 | x7.81 | x10.5 | x7.81 | x6.66 | x2.28 | x32.5 | x2.28 | x6.79 | 152 / 1,351,478 / 1,351,478 |
| word: in most spans (50% or more) | 2 | 1,329,116 | x6.49 | x6.49 | x5.02 | x6.49 | x5.02 | x3.86 | x2.40 | x3.56 | x2.40 | x4.42 | 8 / 704,122 / 704,122 |
| two words | 15 | 1,121,582 | x7.35 | x7.35 | x5.74 | x7.35 | x5.74 | x4.84 | x2.73 | x62.3 | x2.73 | x5.17 | 120 / 734,929 / 734,929 |
| letters inside a word | 7 | 2,906,995 | x3.59 | x3.59 | x2.93 | x3.59 | x2.93 | x2.63 | x1.58 | x6.53 | x1.58 | x2.69 | 0 / 464,755 / 464,755 |
| phrase: every match inside a piece or inline | 103 | 260,285 | x2.19 | x2.19 | x2.13 | x1.37 | x1.32 | x1.31 | x1.28 | x869.3 | x1.28 | x1.31 | 1,658 / 6,133 / 6,133 |
| phrase: found only over a border in some span | 72 | 132,072 | x19.0 | x19.0 | x18.9 | x1.55 | x1.45 | x1.44 | x1.36 | x1258.2 | x1.36 | x1.44 | 4,404 / 15,129 / 15,129 |
| phrase: not in the data | 42 | 109,383 | x2.23 | x2.23 | x2.20 | x1.38 | x1.35 | x1.35 | x1.34 | x233.2 | x1.34 | x1.35 | 642 / 2,160 / 2,160 |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 77,594 | none | x2.46 | x2.42 | x1.45 | x1.41 | x1.41 | x1.40 | x298.5 | x1.40 | x1.41 | 632 / 2,156 / 2,156 |

### real-swe-smith

350 needles, 2 segments. `new` chose the scan for 0 needles.

| Kind of needle | Needles | Steps today | Step 1, its file | `step1` | `a` | `b` | `a+b` | `trace` | `piece` | `scan` | `new` | a+b, sorted runs | Look-ups: today / `piece` / `new` |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 27 | 3,368 | x81.6 | x81.6 | x45.3 | x81.6 | x45.3 | x44.8 | x2.95 | x7033.0 | x2.95 | x34.6 | 108 / 2,952 / 2,952 |
| word: common (0.1% to 50%) | 30 | 1,059,862 | x24.6 (+68 steps now) | x24.6 | x14.9 | x24.6 | x14.9 | x14.4 | x3.42 | x26.4 | x3.42 | x11.9 | 120 / 1,025,977 / 1,025,977 |
| word: in most spans (50% or more) | 6 | 2,463,768 | x6.10 (+24 steps now) | x6.10 | x4.45 | x6.10 | x4.45 | x4.05 | x2.61 | x3.49 | x2.61 | x3.95 | 24 / 1,717,416 / 1,717,416 |
| two words | 15 | 3,818,104 | x10.7 (+88 steps now) | x10.7 | x6.97 | x10.7 | x6.97 | x6.59 | x2.66 | x8.28 | x2.66 | x5.83 | 120 / 2,618,621 / 2,618,621 |
| letters inside a word | 6 | 3,412,419 | x2.69 (+16 steps now) | x2.69 | x1.81 | x2.69 | x1.81 | x1.78 | x0.79 | x2.20 | x0.79 | x1.55 | 0 / 216,714 / 216,714 |
| phrase: every match inside a piece or inline | 76 | 18,797,278 | x3.31 (+32 steps now) | x3.31 | x2.95 | x2.10 | x1.75 | x1.73 | x1.39 | x4.62 | x1.39 | x1.66 | 1,224 / 503,392 / 503,392 |
| phrase: some matches over a border | 15 | 1,567,260 | x1.85 | x1.85 | x1.72 | x1.43 | x1.30 | x1.30 | x1.20 | x9.58 | x1.20 | x1.29 | 200 / 15,063 / 15,063 |
| phrase: found only over a border in some span | 87 | 19,769,562 | x3.87 (+20 steps now) | x3.87 | x3.52 | x1.79 | x1.47 | x1.45 | x1.16 | x4.99 | x1.16 | x1.41 | 5,864 / 421,481 / 421,481 |
| phrase: not in the data | 43 | 9,673,163 | x2.08 (+12 steps now) | x2.08 | x1.99 | x1.28 | x1.19 | x1.19 | x1.15 | x2.51 | x1.15 | x1.19 | 680 / 18,307 / 18,307 |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 2,453,313 | none | x2.08 | x2.04 | x1.13 | x1.09 | x1.09 | x1.08 | x6.80 | x1.08 | x1.09 | 636 / 3,619 / 3,619 |

### real-wildchat

344 needles, 2 segments. `new` chose the scan for 0 needles.

| Kind of needle | Needles | Steps today | Step 1, its file | `step1` | `a` | `b` | `a+b` | `trace` | `piece` | `scan` | `new` | a+b, sorted runs | Look-ups: today / `piece` / `new` |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 25 | 2,766 | x15.2 | x15.2 | x8.39 | x15.2 | x8.39 | x7.94 | x2.89 | x8525.0 | x2.89 | x7.70 | 100 / 2,484 / 2,484 |
| word: common (0.1% to 50%) | 35 | 2,269,435 | x8.11 | x8.11 | x5.84 | x8.11 | x5.84 | x5.63 | x3.52 | x17.2 | x3.52 | x5.62 | 140 / 2,366,433 / 2,366,433 |
| word: in most spans (50% or more) | 1 | 464,219 | x3.32 | x3.32 | x2.33 | x3.32 | x2.33 | x2.09 | x1.38 | x2.98 | x1.38 | x2.15 | 4 / 85,387 / 85,387 |
| two words | 15 | 2,033,548 | x8.19 | x8.19 | x5.90 | x8.19 | x5.90 | x5.68 | x3.59 | x16.6 | x3.59 | x5.66 | 120 / 2,176,468 / 2,176,468 |
| letters inside a word | 6 | 9,799,806 | x1.26 | x1.26 | x1.13 | x1.26 | x1.13 | x1.12 | x1.01 | x1.55 | x1.01 | x1.11 | 0 / 385,481 / 385,481 |
| phrase: every match inside a piece or inline | 81 | 1,811,490 | x2.90 | x2.90 | x2.87 | x1.25 | x1.22 | x1.22 | x1.21 | x34.8 | x1.21 | x1.22 | 1,333 / 9,651 / 9,651 |
| phrase: some matches over a border | 4 | 260,107 | x1.42 | x1.42 | x1.38 | x1.31 | x1.26 | x1.26 | x1.22 | x16.3 | x1.22 | x1.26 | 52 / 1,814 / 1,814 |
| phrase: found only over a border in some span | 92 | 4,323,748 | x3.31 | x3.31 | x3.27 | x1.04 | x1.00 | x1.00 | x0.98 | x21.9 | x0.98 | x1.00 | 4,453 / 35,157 / 35,157 |
| phrase: not in the data | 42 | 1,180,371 | x2.09 | x2.09 | x2.08 | x1.03 | x1.02 | x1.02 | x1.01 | x12.7 | x1.01 | x1.02 | 627 / 3,936 / 3,936 |
| phrase: over a cut, one word changed (new in step 1b) | 38 | 1,018,081 | none | x2.32 | x2.31 | x0.99 | x0.99 | x0.99 | x0.99 | x17.4 | x0.99 | x0.99 | 579 / 2,783 / 2,783 |

### real-swe-smith-full-history

353 needles, 19 segments. `new` chose the scan for 20 needles.

| Kind of needle | Needles | Steps today | Step 1, its file | `step1` | `a` | `b` | `a+b` | `trace` | `piece` | `scan` | `new` | a+b, sorted runs | Look-ups: today / `piece` / `new` |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 22 | 3,842 | x72.9 | x72.9 | x67.2 | x72.9 | x67.2 | x28.8 | x2.04 | x38919.5 | x2.04 | x18.0 | 836 / 1,630 / 1,630 |
| word: common (0.1% to 50%) | 35 | 1,083,973 | x51.1 (+50 steps now) | x51.1 | x46.2 | x51.1 | x46.2 | x15.1 | x3.25 | x189.0 | x3.25 | x16.2 | 1,330 / 190,725 / 190,725 |
| word: in most spans (50% or more) | 7 | 3,089,780 | x19.6 (+30 steps now) | x19.6 | x17.8 | x19.6 | x17.8 | x4.39 | x11.8 | x3.80 | x3.80 | x11.2 | 266 / 2,413,149 / 532 |
| two words | 15 | 6,031,134 | x29.5 (-5,819,953 steps now) | x28.5 | x25.8 | x28.5 | x25.8 | x5.93 | x10.6 | x14.1 | x4.05 | x14.2 | 1,140 / 3,974,279 / 408,642 |
| letters inside a word | 6 | 8,892,072 | x3.24 (+10 steps now) | x3.24 | x2.97 | x3.24 | x2.97 | x1.25 | x0.97 | x3.46 | x1.18 | x1.74 | 0 / 228,339 / 75,049 |
| phrase: every match inside a piece or inline | 70 | 572,829,992 | x0.11 (+15 steps now) | x0.11 | x0.10 | x0.09 | x0.08 | x0.04 | x0.03 | x0.82 | x0.03 | x0.05 | 10,614 / 297,186 / 297,186 |
| phrase: some matches over a border | 21 | 217,284,068 | x0.21 (+10 steps now) | x0.21 | x0.20 | x0.18 | x0.16 | x0.12 | x0.08 | x0.72 | x0.08 | x0.12 | 2,766 / 178,791 / 178,791 |
| phrase: found only over a border in some span | 88 | 839,425,564 | x0.21 (+55 steps now) | x0.21 | x0.19 | x0.12 | x0.11 | x0.08 | x0.07 | x0.76 | x0.08 | x0.09 | 39,010 / 1,133,837 / 805,073 |
| phrase: not in the data | 44 | 151,105,833 | x0.08 | x0.08 | x0.08 | x0.04 | x0.04 | x0.04 | x0.04 | x0.98 | x0.04 | x0.04 | 6,114 / 52,648 / 52,648 |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 183,658,896 | none | x0.05 | x0.04 | x0.03 | x0.03 | x0.03 | x0.03 | x0.69 | x0.03 | x0.03 | 5,457 / 101,760 / 101,760 |

### real-lmcache

351 needles, 4 segments. `new` chose the scan for 36 needles.

| Kind of needle | Needles | Steps today | Step 1, its file | `step1` | `a` | `b` | `a+b` | `trace` | `piece` | `scan` | `new` | a+b, sorted runs | Look-ups: today / `piece` / `new` |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 26 | 579 | x66.4 | x66.4 | x55.8 | x66.4 | x55.8 | x39.0 | x2.53 | x43506.5 | x2.53 | x21.6 | 208 / 456 / 456 |
| word: common (0.1% to 50%) | 31 | 143,175 | x55.5 | x55.5 | x48.9 | x55.5 | x48.9 | x21.6 | x3.00 | x182.9 | x3.00 | x18.7 | 248 / 26,451 / 26,451 |
| word: in most spans (50% or more) | 7 | 409,852 | x21.1 | x21.1 | x18.8 | x21.1 | x18.8 | x4.48 | x13.9 | x4.11 | x4.11 | x12.1 | 56 / 353,683 / 112 |
| two words | 15 | 877,203 | x28.8 (-1,159,962 steps now) | x27.5 | x24.4 | x27.5 | x24.4 | x5.65 | x11.4 | x14.4 | x4.07 | x14.6 | 240 / 553,691 / 19,992 |
| letters inside a word | 6 | 2,793,694 | x2.63 | x2.63 | x2.37 | x2.63 | x2.37 | x0.75 | x1.41 | x0.95 | x0.71 | x1.63 | 0 / 134,983 / 8,022 |
| phrase: every match inside a piece or inline | 75 | 209,053,611 | x0.13 | x0.13 | x0.12 | x0.10 | x0.09 | x0.04 | x0.03 | x0.33 | x0.03 | x0.05 | 2,348 / 83,756 / 28,941 |
| phrase: some matches over a border | 15 | 53,926,562 | x0.37 | x0.37 | x0.34 | x0.27 | x0.24 | x0.15 | x0.14 | x0.36 | x0.20 | x0.19 | 398 / 164,181 / 14,810 |
| phrase: found only over a border in some span | 85 | 1,151,656,672 | x0.10 | x0.10 | x0.09 | x0.07 | x0.06 | x0.06 | x0.05 | x0.09 | x0.05 | x0.06 | 9,414 / 242,347 / 208,810 |
| phrase: not in the data | 46 | 115,681,251 | x0.11 | x0.11 | x0.10 | x0.10 | x0.09 | x0.09 | x0.08 | x0.18 | x0.08 | x0.09 | 1,378 / 27,367 / 27,367 |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 120,409,486 | none | x0.09 | x0.08 | x0.08 | x0.07 | x0.07 | x0.06 | x0.16 | x0.06 | x0.07 | 1,219 / 28,838 / 28,838 |

### real-lmcache-new

350 needles, 1 segments. `new` chose the scan for 0 needles.

| Kind of needle | Needles | Steps today | Step 1, its file | `step1` | `a` | `b` | `a+b` | `trace` | `piece` | `scan` | `new` | a+b, sorted runs | Look-ups: today / `piece` / `new` |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 28 | 401 | x81.9 | x81.9 | x41.9 | x81.9 | x41.9 | x41.3 | x2.71 | x8873.1 | x2.71 | x32.3 | 56 / 399 / 399 |
| word: common (0.1% to 50%) | 29 | 144,917 | x32.8 | x32.8 | x18.2 | x32.8 | x18.2 | x17.6 | x3.61 | x27.2 | x3.61 | x14.5 | 58 / 154,986 / 154,986 |
| word: in most spans (50% or more) | 7 | 415,613 | x7.31 | x7.31 | x5.31 | x7.31 | x5.31 | x4.91 | x3.47 | x4.00 | x3.47 | x4.80 | 14 / 423,370 / 423,370 |
| two words | 15 | 537,329 | x14.5 | x14.5 | x8.87 | x14.5 | x8.87 | x8.50 | x3.33 | x8.91 | x3.33 | x7.44 | 60 / 505,444 / 505,444 |
| letters inside a word | 6 | 1,351,155 | x1.69 | x1.69 | x1.25 | x1.69 | x1.25 | x1.22 | x0.83 | x1.26 | x0.83 | x1.14 | 0 / 106,754 / 106,754 |
| phrase: every match inside a piece or inline | 74 | 6,378,773 | x2.71 | x2.71 | x2.45 | x1.54 | x1.27 | x1.26 | x1.03 | x2.37 | x1.03 | x1.22 | 632 / 204,318 / 204,318 |
| phrase: some matches over a border | 11 | 821,203 | x2.53 | x2.53 | x2.06 | x1.87 | x1.41 | x1.40 | x1.05 | x2.74 | x1.05 | x1.35 | 80 / 8,811 / 8,811 |
| phrase: found only over a border in some span | 91 | 12,595,477 | x2.29 | x2.29 | x2.03 | x1.35 | x1.04 | x1.04 | x0.85 | x1.75 | x0.85 | x1.02 | 3,018 / 114,547 / 114,547 |
| phrase: not in the data | 44 | 2,051,401 | x0.91 | x0.91 | x0.82 | x0.59 | x0.50 | x0.50 | x0.49 | x1.11 | x0.49 | x0.50 | 348 / 2,233 / 2,233 |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 1,945,353 | none | x3.40 | x2.93 | x2.51 | x2.04 | x2.04 | x1.86 | x2.86 | x1.86 | x2.04 | 320 / 23,841 / 23,841 |

## 4. Where the steps of a word go, with step 2 by piece

For the three kinds of one word, config `piece`: the entries of the word's list of pieces (one for each piece that has the word), one column value for each of those pieces (its number), and the entries of the lists "piece -> spans". Today: one entry for each span that has the word. "Pieces per span": pieces found / spans of the answer.

| Data set | Kind | Spans in the answers (today's steps, about) | Pieces found | Pieces per span | List entries of words | Piece column values | Piece list entries | Steps / today | Look-ups / today's steps |
|---|---|---|---|---|---|---|---|---|---|
| heavy | word: rare (under 0.1% of spans) | 92 | 63 | 0.68 | 63 | 63 | 92 | x2.37 | 6.16 |
| heavy | word: common (0.1% to 50%) | 393,215 | 139,664 | 0.36 | 140,143 | 139,664 | 546,180 | x2.10 | 0.36 |
| heavy | word: in most spans (50% or more) | 1,069,282 | 2,249,913 | 2.10 | 2,266,610 | 2,249,913 | 8,823,411 | x12.5 | 2.10 |
| small | word: rare (under 0.1% of spans) | 11,106 | 5,404 | 0.49 | 6,468 | 5,404 | 10,044 | x1.97 | 0.50 |
| small | word: common (0.1% to 50%) | 2,632,691 | 1,351,250 | 0.51 | 1,935,344 | 1,351,250 | 2,711,338 | x2.28 | 0.51 |
| small | word: in most spans (50% or more) | 1,329,116 | 704,110 | 0.53 | 960,683 | 704,110 | 1,528,823 | x2.40 | 0.53 |
| real-swe-smith | word: rare (under 0.1% of spans) | 3,368 | 2,790 | 0.83 | 2,846 | 2,790 | 4,313 | x2.95 | 0.88 |
| real-swe-smith | word: common (0.1% to 50%) | 1,059,862 | 1,025,797 | 0.97 | 1,131,273 | 1,025,797 | 1,471,987 | x3.42 | 0.97 |
| real-swe-smith | word: in most spans (50% or more) | 2,463,768 | 1,717,380 | 0.70 | 2,615,538 | 1,717,380 | 2,100,045 | x2.61 | 0.70 |
| real-wildchat | word: rare (under 0.1% of spans) | 2,766 | 2,334 | 0.84 | 2,550 | 2,334 | 3,099 | x2.89 | 0.90 |
| real-wildchat | word: common (0.1% to 50%) | 2,269,435 | 2,366,223 | 1.04 | 2,741,009 | 2,366,223 | 2,879,292 | x3.52 | 1.04 |
| real-wildchat | word: in most spans (50% or more) | 464,219 | 85,381 | 0.18 | 427,826 | 85,381 | 129,701 | x1.38 | 0.18 |
| real-swe-smith-full-history | word: rare (under 0.1% of spans) | 3,842 | 376 | 0.10 | 383 | 376 | 7,087 | x2.04 | 0.42 |
| real-swe-smith-full-history | word: common (0.1% to 50%) | 1,083,973 | 188,730 | 0.17 | 198,664 | 188,730 | 3,133,617 | x3.25 | 0.18 |
| real-swe-smith-full-history | word: in most spans (50% or more) | 3,089,780 | 2,412,750 | 0.78 | 3,240,574 | 2,412,750 | 30,686,728 | x11.8 | 0.78 |
| real-lmcache | word: rare (under 0.1% of spans) | 579 | 144 | 0.25 | 153 | 144 | 1,169 | x2.53 | 0.79 |
| real-lmcache | word: common (0.1% to 50%) | 143,175 | 26,079 | 0.18 | 26,451 | 26,079 | 377,296 | x3.00 | 0.18 |
| real-lmcache | word: in most spans (50% or more) | 409,852 | 353,599 | 0.86 | 430,173 | 353,599 | 4,893,074 | x13.9 | 0.86 |
| real-lmcache-new | word: rare (under 0.1% of spans) | 401 | 315 | 0.79 | 330 | 315 | 443 | x2.71 | 1.00 |
| real-lmcache-new | word: common (0.1% to 50%) | 144,917 | 154,899 | 1.07 | 176,881 | 154,899 | 191,894 | x3.61 | 1.07 |
| real-lmcache-new | word: in most spans (50% or more) | 415,613 | 423,349 | 1.02 | 512,172 | 423,349 | 505,730 | x3.47 | 1.02 |

## 5. A query for traces, and a count

"Traces": the traces that have a span with the word (`anySpan` with one word and nothing else). Today it reads one entry and one trace number for each span that matches. With pieces, through the spans: the search of section 3, then the trace number of each span. The short way (idea f): the trace number of each piece that matches and of each span that has the word inline; no step 2. "Count": config `piece`, where the list of a piece that is the only one of its trace that matches is not read: its length is the count (idea g). Today a count of one word alone reads no list at all when the segment has no deleted span; the rule counts its entries anyway.

| Data set | Kind | Traces: steps today | Traces: through the spans / today | Traces: the short way / today | Spans: `piece` / today | Count with list lengths / today |
|---|---|---|---|---|---|---|
| heavy | word: rare (under 0.1% of spans) | 184 | x1.69 | x0.69 | x2.37 | x1.37 |
| heavy | word: common (0.1% to 50%) | 762,900 | x1.57 | x0.37 | x2.10 | x1.75 |
| heavy | word: in most spans (50% or more) | 1,822,174 | x4.05 | x2.49 | x12.5 | x12.5 |
| heavy | letters inside a word | 13,355,376 | x0.76 | x0.59 | x0.97 | x0.97 |
| small | word: rare (under 0.1% of spans) | 22,211 | x1.49 | x0.58 | x1.97 | x1.66 |
| small | word: common (0.1% to 50%) | 5,152,300 | x1.65 | x0.75 | x2.28 | x2.10 |
| small | word: in most spans (50% or more) | 2,419,720 | x1.77 | x0.79 | x2.40 | x2.11 |
| small | letters inside a word | 3,623,753 | x1.47 | x1.06 | x1.58 | x1.55 |
| real-swe-smith | word: rare (under 0.1% of spans) | 6,515 | x2.01 | x0.87 | x2.95 | x2.71 |
| real-swe-smith | word: common (0.1% to 50%) | 2,029,704 | x2.27 | x1.11 | x3.42 | x3.39 |
| real-swe-smith | word: in most spans (50% or more) | 4,270,418 | x1.93 | x1.23 | x2.61 | x2.61 |
| real-swe-smith | letters inside a word | 3,612,875 | x0.80 | x0.66 | x0.79 | x0.79 |
| real-wildchat | word: rare (under 0.1% of spans) | 5,280 | x1.99 | x0.97 | x2.89 | x2.40 |
| real-wildchat | word: common (0.1% to 50%) | 4,054,098 | x2.41 | x1.35 | x3.52 | x3.41 |
| real-wildchat | word: in most spans (50% or more) | 918,664 | x1.20 | x0.93 | x1.38 | x1.25 |
| real-wildchat | letters inside a word | 10,089,406 | x1.00 | x0.93 | x1.01 | x1.00 |
| real-swe-smith-full-history | word: rare (under 0.1% of spans) | 7,653 | x1.52 | x0.10 | x2.04 | x1.65 |
| real-swe-smith-full-history | word: common (0.1% to 50%) | 2,136,064 | x2.14 | x0.19 | x3.25 | x2.94 |
| real-swe-smith-full-history | word: in most spans (50% or more) | 5,093,326 | x2.70 | x1.27 | x11.8 | x11.8 |
| real-swe-smith-full-history | letters inside a word | 9,423,165 | x1.17 | x0.55 | x0.97 | x0.96 |
| real-lmcache | word: rare (under 0.1% of spans) | 1,150 | x1.77 | x0.27 | x2.53 | x2.29 |
| real-lmcache | word: common (0.1% to 50%) | 281,620 | x2.02 | x0.19 | x3.00 | x2.78 |
| real-lmcache | word: in most spans (50% or more) | 662,472 | x2.93 | x1.30 | x13.9 | x13.8 |
| real-lmcache | letters inside a word | 2,946,102 | x0.73 | x0.47 | x1.41 | x1.41 |
| real-lmcache-new | word: rare (under 0.1% of spans) | 765 | x1.90 | x0.86 | x2.71 | x2.47 |
| real-lmcache-new | word: common (0.1% to 50%) | 274,929 | x2.38 | x1.29 | x3.61 | x3.59 |
| real-lmcache-new | word: in most spans (50% or more) | 698,339 | x2.47 | x1.47 | x3.47 | x3.47 |
| real-lmcache-new | letters inside a word | 1,423,187 | x0.84 | x0.71 | x0.83 | x0.83 |

## 6. The bad case of step 1: a long phrase

For each data set, the phrase needle with the highest ratio in step 1. `b` finds the border from the rarest word, with one pass over its list.

| Data set | Needle | Positions | Spans | Steps today | Steps, `step1` |  | Steps, `b` |  | Steps, `new` |  | Tantivy queries: `step1` / `new` |
|---|---|---|---|---|---|---|---|---|---|---|---|
| heavy | `made-up words` | 48 | 5 | 8,413 | 1,359,048 | x161.5 | 5,510 | x0.65 | 5,158 | x0.61 | 92 / 12 |
| small | `made-up words` | 48 | 2 | 1,108 | 1,135,337 | x1024.7 | 1,787 | x1.61 | 1,738 | x1.57 | 93 / 6 |
| real-swe-smith | `sha256:c11cd508cb7556c0` | 39 | 2 | 1,394 | 814,746 | x584.5 | 6,761 | x4.85 | 4,896 | x3.51 | 75 / 8 |
| real-wildchat | `sha256:b8d44aaabba2548c` | 43 | 1 | 281 | 664,290 | x2364.0 | 854 | x3.04 | 706 | x2.51 | 82 / 8 |
| real-swe-smith-full-history | `sha256:c0c25fd2f21cda78` | 60 | 78 | 30,738 | 4,600,058 | x149.7 | 6,074 | x0.20 | 5,042 | x0.16 | 116 / 23 |
| real-lmcache | `made-up words` | 3 | 146 | 2,016 | 29,023 | x14.4 | 28,855 | x14.3 | 7,026 | x3.49 | 6 / 9 |
| real-lmcache-new | `sha256:743115bb6d8df211` | 51 | 2 | 1,378 | 332,195 | x241.1 | 2,853 | x2.07 | 2,055 | x1.49 | 98 / 5 |

## 7. The checks

| Data set | Settings | Texts cut | Words or positions differ (C1) | Middle pieces under 8 positions (C2) | Recipes that differ after the merges | Piece lengths checked / differ | Texts read back / differ | Needles x configs | Needle runs with a wrong answer, pieces | Wrong answers of the control | Benchmark checks | Stop |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| heavy | zstd 3, 16 KB blocks | 194,181 | 0 | 0 | 0 | 1,050,937 / 0 | 400 / 0 | 341 x 8 | 0 | 0 | Q1 ok, Q12 ok, Q2 ok, Q3 ok | none |
| heavy | zstd 9, 1 MB blocks | 194,181 | 0 | 0 | 0 | 1,050,937 / 0 | 400 / 0 | no queries | n/a | n/a | n/a | none |
| small | zstd 3, 16 KB blocks | 914,622 | 0 | 0 | 0 | 974,502 / 0 | 400 / 0 | 343 x 8 | 0 | 0 | Q1 ok, Q12 ok, Q2 ok, Q3 ok | none |
| small | zstd 9, 1 MB blocks | 914,622 | 0 | 0 | 0 | 974,502 / 0 | 400 / 0 | no queries | n/a | n/a | n/a | none |
| real-swe-smith | zstd 3, 16 KB blocks | 382,268 | 0 | 0 | 0 | 674,847 / 0 | 400 / 0 | 350 x 8 | 0 | 0 | Q1 ok, Q2 ok, Q3 ok | none |
| real-swe-smith | zstd 9, 1 MB blocks | 382,268 | 0 | 0 | 0 | 674,847 / 0 | 400 / 0 | no queries | n/a | n/a | n/a | none |
| real-wildchat | zstd 3, 16 KB blocks | 501,323 | 0 | 0 | 0 | 800,002 / 0 | 400 / 0 | 344 x 8 | 0 | 0 | Q1 ok, Q2 ok, Q3 ok | none |
| real-wildchat | zstd 9, 1 MB blocks | 501,323 | 0 | 0 | 0 | 800,002 / 0 | 400 / 0 | no queries | n/a | n/a | n/a | none |
| real-swe-smith-full-history | zstd 3, 16 KB blocks | 427,551 | 0 | 0 | 0 | 788,471 / 0 | 400 / 0 | 353 x 8 | 0 | 0 | none | none |
| real-swe-smith-full-history | zstd 9, 1 MB blocks | 427,551 | 0 | 0 | 0 | 788,471 / 0 | 400 / 0 | no queries | n/a | n/a | n/a | none |
| real-lmcache | zstd 3, 16 KB blocks | 67,274 | 0 | 0 | 0 | 136,787 / 0 | 400 / 0 | 351 x 8 | 0 | 0 | Q1 ok, Q2 ok, Q3 ok | none |
| real-lmcache | zstd 9, 1 MB blocks | 67,274 | 0 | 0 | 0 | 136,787 / 0 | 400 / 0 | no queries | n/a | n/a | n/a | none |
| real-lmcache-new | zstd 3, 16 KB blocks | 62,725 | 0 | 0 | 0 | 121,737 / 0 | 400 / 0 | 350 x 8 | 0 | 0 | Q1 ok, Q2 ok, Q3 ok | none |
| real-lmcache-new | zstd 9, 1 MB blocks | 62,725 | 0 | 0 | 0 | 121,737 / 0 | 400 / 0 | no queries | n/a | n/a | n/a | none |

Planted bugs (`bench/magpie/pieces-planted.sh`, on `dev` with its segments in time order and commits inside traces; `results/pieces-planted-bugs-step1b.jsonl`):

| Bug | Caught | By | Needles with a wrong answer, by config |
|---|---|---|---|
| `none` | no bug: exit 0 | - | - |
| `end-mark-early` | yes | the run | a+b 54, a 79, b 54, new 50, piece 54, scan 54, step1 79, trace 54 |
| `left-without-end-mark` | yes | the run | a+b 4, a 10, b 4, new 2, piece 4, scan 4, step1 10, trace 4 |
| `right-without-start-mark` | yes | the run | a+b 5, a 10, b 5, new 5, piece 5, scan 5, step1 10, trace 5 |
| `no-run-border` | yes | the run | a+b 56, a 56, b 56, new 56, piece 56, scan 56, step1 56, trace 56 |
| `no-middle` | yes | the run | a+b 10, a 24, b 10, new 14, piece 10, scan 10, step1 24, trace 10 |
| `recipe-order` | yes | the run | a+b 56, a 56, b 56, new 56, piece 56, scan 56, step1 56, trace 56 |
| `cut-inside-word` | yes | the run, the test `cut_rules` | a+b 66, a 66, b 66, new 66, piece 66, scan 66, step1 66, trace 66 |
| `cut-after-backslash` | yes | the test `cut_rules` | - |
| `seven-words` | yes | the test `cut_rules` | - |
| `anchor-border-early` | yes | the run | a+b 45, b 45, new 51, piece 45, scan 45, trace 45 |
| `anchor-no-own-words` | yes | the run | a+b 13, b 13, new 8, piece 13, scan 13, trace 13 |
| `piece-join-no-test` | yes | the run | new 33, piece 29 |
| `lazy-input-only` | yes | the run | scan 141, trace 144 |
| `window-without-the-hour` | yes | the run | new 16 |

