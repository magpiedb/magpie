# Pieces, step 1f: what the pointers and the seams of step 1e cost, by class (ANU-72)

Made by `node bench/magpie/pieces-classes-table.mjs` from `results/pieces-1f-classes-*.json` (counts of `magpie-bench pieces-classes`: one pass over each data file with the cutter, no index) and the bytes of `results/pieces-1e-*.json` (the index of step 1e: a stitch of 8 positions for every seam).

**The bytes here are ESTIMATES**: a count of words times the mean bytes of one word in that part of the index of step 1e. They say where to look. The rules that came from them are measured with real indexes (`results/pieces-1f-TABLES.md`). The recipe values of a pointer are not in the estimate (all recipes together are 0.05 to 0.38% of the raw bytes in step 1e). Two more things this estimate does not hold, both found by the real indexes: (1) the stored text that a pointer saves (with zstd 9 and 1 MB blocks a repeat inside a block costs little: 4.5% of its bytes on `small`); (2) the cost of a GAP on the positions: a pointer run between two own pieces makes a gap of 4,096 positions, and every word after it then has a large position (on `small`: 0.8% of the raw bytes for 13,683 gaps).

A RUN is the pointer pieces of a text that follow each other with no own piece between them. A SEAM is two pieces that follow each other in a text and are not next to each other in the own text of one span. A seam is FIRST when no earlier text of the trace and hour has the same two pieces one after the other.

## 1. Seams: how many are the first of their two pieces

| Data set | Seams | First seams | Share | Between two pointer pieces: all / first | From a pointer piece to an own piece: all / first | From an own piece to a pointer piece: all / first | Words of the stitches, 8 positions: all seams | first seams | 4 positions, first seams |
|---|---|---|---|---|---|---|---|---|---|
| heavy | 738,069 | 200,409 | 27.2% | 537,660 / 0 | 101,721 / 101,721 | 98,688 / 98,688 | 11,809,016 | 3,206,456 | 1,603,256 |
| small | 649,117 | 297,286 | 45.8% | 351,831 / 0 | 262,470 / 262,470 | 34,816 / 34,816 | 10,342,556 | 4,713,260 | 2,368,977 |
| real-swe-smith | 154,173 | 126,016 | 81.7% | 33,940 / 5,783 | 15,327 / 15,327 | 104,906 / 104,906 | 2,457,192 | 2,009,942 | 1,008,228 |
| real-wildchat | 45,426 | 44,730 | 98.5% | 802 / 106 | 41,184 / 41,184 | 3,440 / 3,440 | 721,531 | 710,431 | 356,758 |
| real-lmcache-new | 16,335 | 14,493 | 88.7% | 2,348 / 506 | 2,057 / 2,057 | 11,930 / 11,930 | 260,859 | 231,503 | 115,978 |
| real-lmcache | 888,028 | 48,563 | 5.5% | 840,799 / 1,334 | 30,076 / 30,076 | 17,153 / 17,153 | 14,213,825 | 777,071 | 388,758 |
| real-swe-smith-full-history | 6,326,101 | 360,708 | 5.7% | 5,974,082 / 8,689 | 209,425 / 209,425 | 142,594 / 142,594 | 101,432,489 | 5,774,430 | 2,890,142 |

The seam counts are those of step 1e (`results/pieces-1e-TABLES.md`). A seam that is not the first is a repeat of a seam that an earlier span has: its stitch has the same words. In a trace where each call holds its history, call n has the seams of call n - 1 again.

## 2. Mean bytes of one word in the index of step 1e (zstd 3 and 16 KB blocks for the store; the index parts do not depend on that)

| Data set | One word of own text (span list and position) | One word of a words field (span list) | One word of a stitch (span list and position) | One pointer term (list and word list) |
|---|---|---|---|---|
| heavy | 3.15 | 1.10 | 3.66 | 2.91 |
| small | 3.07 | 1.62 | 3.37 | 5.28 |
| real-swe-smith | 2.06 | 1.34 | 2.56 | 8.28 |
| real-wildchat | 2.31 | 1.69 | 3.65 | 11.76 |
| real-lmcache-new | 2.08 | 1.41 | 2.78 | 9.55 |
| real-lmcache | 2.14 | 0.66 | 1.80 | 1.32 |
| real-swe-smith-full-history | 2.16 | 0.94 | 1.88 | 1.33 |

## 3. The pointer runs by class: what a class saves in the index and what it costs, in % of the raw bytes (estimate)

`saves`: the words of the runs, which the index of today has with positions. `costs`: their words in the words field, their pointer terms, and the stitches of their seams (8 positions; `first seams only`: with a stitch for a first seam only). `net`: saves minus costs, with a stitch for every seam / for the first seams only. A class with a net under 0 loses bytes as pointers (bold). Classes with under 0.005% on every side are left out.

### heavy

| Where the run is | Pieces | Bytes of the run | Runs | MB | Saves | Words field | Pointer terms | Stitches | Stitches, first seams only | Net | Net, first seams only | Net in bytes for one run: every seam / first seams |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| the whole text | 3 to 4 | 2,048 to 4,095 | 557 | 1.9 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 767 / 767 |
| the whole text | 3 to 4 | 4,096 or more | 966 | 5.7 | 0.04 | 0.01 | 0.00 | 0.00 | 0.00 | 0.03 | 0.03 | 1333 / 1333 |
| the whole text | 5 or more | 2,048 to 4,095 | 244 | 0.9 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 782 / 782 |
| the whole text | 5 or more | 4,096 or more | 6,853 | 65.9 | 0.46 | 0.15 | 0.00 | 0.00 | 0.00 | 0.31 | 0.31 | 2177 / 2177 |
| the start of the text | 1 | 256 to 511 | 2,582 | 1.0 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 26 / 26 |
| the start of the text | 2 | 4,096 or more | 135 | 0.7 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 1197 / 1197 |
| the start of the text | 3 to 4 | 2,048 to 4,095 | 564 | 1.9 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 722 / 722 |
| the start of the text | 3 to 4 | 4,096 or more | 990 | 5.9 | 0.04 | 0.01 | 0.00 | 0.00 | 0.00 | 0.03 | 0.03 | 1299 / 1300 |
| the start of the text | 5 or more | 2,048 to 4,095 | 228 | 0.8 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 736 / 736 |
| the start of the text | 5 or more | 4,096 or more | 47,412 | 2707.4 | 19.10 | 5.05 | 0.14 | 0.72 | 0.06 | 13.19 | 13.85 | 13239 / 13904 |
| the end of the text | 1 | 1,024 to 2,047 | 482 | 0.7 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 330 / 330 |
| the end of the text | 1 | 2,048 to 4,095 | 647 | 1.8 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 655 / 655 |
| the end of the text | 2 | 1,024 to 2,047 | 744 | 1.2 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 340 / 340 |
| the end of the text | 2 | 2,048 to 4,095 | 1,910 | 5.6 | 0.04 | 0.01 | 0.00 | 0.00 | 0.00 | 0.03 | 0.03 | 678 / 678 |
| the end of the text | 2 | 4,096 or more | 666 | 3.5 | 0.03 | 0.01 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 1284 / 1284 |
| the end of the text | 3 to 4 | 1,024 to 2,047 | 554 | 1.0 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 372 / 372 |
| the end of the text | 3 to 4 | 2,048 to 4,095 | 4,781 | 15.0 | 0.11 | 0.03 | 0.00 | 0.01 | 0.01 | 0.07 | 0.07 | 728 / 728 |
| the end of the text | 3 to 4 | 4,096 or more | 5,083 | 30.1 | 0.21 | 0.05 | 0.00 | 0.01 | 0.01 | 0.15 | 0.15 | 1432 / 1432 |
| the end of the text | 5 or more | 2,048 to 4,095 | 1,354 | 4.7 | 0.03 | 0.01 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 808 / 808 |
| the end of the text | 5 or more | 4,096 or more | 32,338 | 291.0 | 2.05 | 0.50 | 0.02 | 0.04 | 0.04 | 1.50 | 1.50 | 2203 / 2203 |
| between two own pieces | 1 | 1,024 to 2,047 | 499 | 0.8 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 269 / 269 |
| between two own pieces | 1 | 2,048 to 4,095 | 688 | 1.9 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 583 / 583 |
| between two own pieces | 2 | 1,024 to 2,047 | 738 | 1.2 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 288 / 288 |
| between two own pieces | 2 | 2,048 to 4,095 | 1,930 | 5.7 | 0.04 | 0.01 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 615 / 615 |
| between two own pieces | 2 | 4,096 or more | 652 | 3.5 | 0.02 | 0.01 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 1228 / 1228 |
| between two own pieces | 3 to 4 | 1,024 to 2,047 | 460 | 0.8 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 310 / 310 |
| between two own pieces | 3 to 4 | 2,048 to 4,095 | 4,673 | 14.7 | 0.10 | 0.03 | 0.00 | 0.01 | 0.01 | 0.07 | 0.07 | 665 / 665 |
| between two own pieces | 3 to 4 | 4,096 or more | 5,391 | 31.7 | 0.22 | 0.06 | 0.00 | 0.01 | 0.01 | 0.15 | 0.15 | 1357 / 1357 |
| between two own pieces | 5 or more | 2,048 to 4,095 | 1,261 | 4.4 | 0.03 | 0.01 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 744 / 744 |
| between two own pieces | 5 or more | 4,096 or more | 32,356 | 291.2 | 2.05 | 0.51 | 0.02 | 0.08 | 0.08 | 1.45 | 1.45 | 2134 / 2134 |
| **all runs** | | | | | 24.74 | 6.47 | 0.19 | 0.91 | 0.25 | 17.17 | 17.84 | |

### small

| Where the run is | Pieces | Bytes of the run | Runs | MB | Saves | Words field | Pointer terms | Stitches | Stitches, first seams only | Net | Net, first seams only | Net in bytes for one run: every seam / first seams |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| the whole text | 1 | 256 to 511 | 68,395 | 24.6 | 0.72 | 0.37 | 0.03 | 0.00 | 0.00 | 0.31 | 0.31 | 52 / 52 |
| the whole text | 1 | 512 to 1,023 | 8,695 | 4.7 | 0.14 | 0.07 | 0.00 | 0.00 | 0.00 | 0.06 | 0.06 | 80 / 80 |
| the whole text | 2 | 256 to 511 | 6,775 | 2.8 | 0.08 | 0.04 | 0.01 | 0.00 | 0.00 | 0.03 | 0.03 | 54 / 54 |
| the whole text | 2 | 512 to 1,023 | 2,723 | 1.5 | 0.04 | 0.02 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 75 / 75 |
| the start of the text | 1 | 256 to 511 | 58,625 | 22.2 | 0.65 | 0.33 | 0.03 | 0.28 | 0.28 | 0.02 | 0.02 | 3 / 3 |
| the start of the text | 1 | 512 to 1,023 | 17,034 | 10.8 | 0.32 | 0.16 | 0.01 | 0.08 | 0.08 | 0.07 | 0.07 | 46 / 46 |
| the start of the text | 1 | 1,024 to 2,047 | 3,235 | 4.0 | 0.12 | 0.06 | 0.00 | 0.02 | 0.02 | 0.04 | 0.04 | 151 / 151 |
| the start of the text | 2 | 256 to 511 | 4,896 | 2.2 | 0.06 | 0.03 | 0.00 | 0.03 | 0.02 | **-0.00** | 0.00 | **-6** / 9 |
| the start of the text | 2 | 512 to 1,023 | 25,064 | 19.3 | 0.56 | 0.28 | 0.02 | 0.21 | 0.12 | 0.05 | 0.14 | 21 / 64 |
| the start of the text | 2 | 1,024 to 2,047 | 21,547 | 28.9 | 0.85 | 0.42 | 0.02 | 0.19 | 0.10 | 0.22 | 0.31 | 115 / 162 |
| the start of the text | 2 | 2,048 to 4,095 | 643 | 1.5 | 0.04 | 0.02 | 0.00 | 0.01 | 0.00 | 0.02 | 0.02 | 279 / 330 |
| the start of the text | 3 to 4 | 512 to 1,023 | 6,723 | 5.9 | 0.17 | 0.09 | 0.01 | 0.08 | 0.03 | **-0.00** | 0.05 | **-6** / 77 |
| the start of the text | 3 to 4 | 1,024 to 2,047 | 48,075 | 73.7 | 2.15 | 1.05 | 0.08 | 0.65 | 0.23 | 0.37 | 0.80 | 88 / 188 |
| the start of the text | 3 to 4 | 2,048 to 4,095 | 17,801 | 43.8 | 1.28 | 0.62 | 0.03 | 0.28 | 0.08 | 0.35 | 0.55 | 225 / 349 |
| the start of the text | 5 or more | 1,024 to 2,047 | 8,303 | 14.7 | 0.43 | 0.21 | 0.02 | 0.17 | 0.04 | 0.03 | 0.16 | 40 / 219 |
| the start of the text | 5 or more | 2,048 to 4,095 | 35,277 | 100.3 | 2.94 | 1.41 | 0.10 | 0.81 | 0.17 | 0.61 | 1.26 | 197 / 404 |
| the start of the text | 5 or more | 4,096 or more | 1,511 | 6.7 | 0.20 | 0.09 | 0.01 | 0.04 | 0.01 | 0.05 | 0.09 | 410 / 675 |
| the end of the text | 1 | under 256 | 20,332 | 2.1 | 0.06 | 0.03 | 0.01 | 0.09 | 0.09 | **-0.07** | **-0.07** | **-37** / **-37** |
| the end of the text | 1 | 256 to 511 | 774 | 0.2 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | **-0.00** | **-0.00** | **-13** / **-13** |
| between two own pieces | 1 | under 256 | 12,854 | 1.8 | 0.05 | 0.03 | 0.01 | 0.12 | 0.12 | **-0.10** | **-0.10** | **-89** / **-89** |
| between two own pieces | 1 | 256 to 511 | 825 | 0.2 | 0.01 | 0.00 | 0.00 | 0.01 | 0.01 | **-0.00** | **-0.00** | **-68** / **-68** |
| **all runs** | | | | | 10.87 | 5.33 | 0.39 | 3.07 | 1.40 | 2.08 | 3.75 | |

### real-swe-smith

| Where the run is | Pieces | Bytes of the run | Runs | MB | Saves | Words field | Pointer terms | Stitches | Stitches, first seams only | Net | Net, first seams only | Net in bytes for one run: every seam / first seams |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| the whole text | 1 | 256 to 511 | 5,004 | 1.8 | 0.05 | 0.02 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 58 / 58 |
| the whole text | 1 | 512 to 1,023 | 4,062 | 2.9 | 0.07 | 0.02 | 0.00 | 0.00 | 0.00 | 0.04 | 0.04 | 130 / 130 |
| the whole text | 1 | 1,024 to 2,047 | 1,215 | 1.7 | 0.04 | 0.01 | 0.00 | 0.00 | 0.00 | 0.03 | 0.03 | 272 / 272 |
| the whole text | 1 | 2,048 to 4,095 | 163 | 0.4 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 560 / 560 |
| the whole text | 2 | 256 to 511 | 822 | 0.3 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 42 / 58 |
| the whole text | 2 | 512 to 1,023 | 2,311 | 1.7 | 0.04 | 0.01 | 0.00 | 0.01 | 0.00 | 0.02 | 0.02 | 96 / 112 |
| the whole text | 2 | 1,024 to 2,047 | 2,192 | 3.1 | 0.07 | 0.02 | 0.00 | 0.01 | 0.00 | 0.04 | 0.04 | 210 / 226 |
| the whole text | 2 | 2,048 to 4,095 | 699 | 1.9 | 0.04 | 0.01 | 0.00 | 0.00 | 0.00 | 0.03 | 0.03 | 479 / 491 |
| the whole text | 2 | 4,096 or more | 127 | 0.7 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 1198 / 1215 |
| the whole text | 3 to 4 | 512 to 1,023 | 399 | 0.3 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 82 / 132 |
| the whole text | 3 to 4 | 1,024 to 2,047 | 1,918 | 3.0 | 0.07 | 0.02 | 0.00 | 0.01 | 0.00 | 0.03 | 0.04 | 214 / 257 |
| the whole text | 3 to 4 | 2,048 to 4,095 | 1,815 | 5.1 | 0.12 | 0.03 | 0.00 | 0.01 | 0.00 | 0.07 | 0.08 | 488 / 530 |
| the whole text | 3 to 4 | 4,096 or more | 448 | 2.5 | 0.05 | 0.01 | 0.00 | 0.00 | 0.00 | 0.04 | 0.04 | 1109 / 1152 |
| the whole text | 5 or more | 2,048 to 4,095 | 779 | 2.4 | 0.05 | 0.01 | 0.00 | 0.01 | 0.00 | 0.03 | 0.04 | 504 / 599 |
| the whole text | 5 or more | 4,096 or more | 1,448 | 14.2 | 0.31 | 0.04 | 0.01 | 0.02 | 0.00 | 0.24 | 0.25 | 1968 / 2089 |
| the start of the text | 1 | 256 to 511 | 2,680 | 1.0 | 0.02 | 0.01 | 0.00 | 0.01 | 0.01 | 0.01 | 0.01 | 26 / 26 |
| the start of the text | 1 | 512 to 1,023 | 1,361 | 1.0 | 0.02 | 0.01 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 98 / 98 |
| the start of the text | 1 | 1,024 to 2,047 | 418 | 0.5 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 207 / 207 |
| the start of the text | 2 | 512 to 1,023 | 496 | 0.4 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 90 / 102 |
| the start of the text | 2 | 1,024 to 2,047 | 561 | 0.8 | 0.02 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 204 / 221 |
| the start of the text | 2 | 2,048 to 4,095 | 93 | 0.2 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 487 / 499 |
| the start of the text | 3 to 4 | 1,024 to 2,047 | 187 | 0.3 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 199 / 234 |
| the start of the text | 3 to 4 | 2,048 to 4,095 | 211 | 0.6 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 487 / 517 |
| the start of the text | 5 or more | 4,096 or more | 126 | 2.1 | 0.05 | 0.00 | 0.00 | 0.00 | 0.00 | 0.04 | 0.04 | 3848 / 3922 |
| the end of the text | 1 | under 256 | 15,303 | 1.9 | 0.05 | 0.01 | 0.01 | 0.05 | 0.05 | **-0.03** | **-0.03** | **-20** / **-20** |
| the end of the text | 1 | 256 to 511 | 10,745 | 4.0 | 0.09 | 0.02 | 0.01 | 0.04 | 0.04 | 0.03 | 0.03 | 31 / 31 |
| the end of the text | 1 | 512 to 1,023 | 9,841 | 7.1 | 0.16 | 0.03 | 0.01 | 0.03 | 0.03 | 0.09 | 0.09 | 106 / 106 |
| the end of the text | 1 | 1,024 to 2,047 | 7,019 | 10.1 | 0.25 | 0.05 | 0.00 | 0.02 | 0.02 | 0.17 | 0.17 | 286 / 286 |
| the end of the text | 1 | 2,048 to 4,095 | 1,824 | 4.7 | 0.11 | 0.02 | 0.00 | 0.01 | 0.01 | 0.08 | 0.08 | 550 / 550 |
| the end of the text | 1 | 4,096 or more | 119 | 0.6 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 1113 / 1113 |
| the end of the text | 2 | 256 to 511 | 1,439 | 0.6 | 0.01 | 0.00 | 0.00 | 0.01 | 0.00 | 0.00 | 0.00 | 30 / 37 |
| the end of the text | 2 | 512 to 1,023 | 6,095 | 4.7 | 0.11 | 0.02 | 0.01 | 0.02 | 0.02 | 0.05 | 0.06 | 105 / 109 |
| the end of the text | 2 | 1,024 to 2,047 | 8,026 | 11.9 | 0.27 | 0.05 | 0.01 | 0.03 | 0.03 | 0.18 | 0.18 | 269 / 273 |
| the end of the text | 2 | 2,048 to 4,095 | 4,025 | 10.8 | 0.25 | 0.04 | 0.01 | 0.01 | 0.01 | 0.18 | 0.18 | 540 / 543 |
| the end of the text | 2 | 4,096 or more | 589 | 3.2 | 0.07 | 0.01 | 0.00 | 0.00 | 0.00 | 0.06 | 0.06 | 1149 / 1150 |
| the end of the text | 3 to 4 | 512 to 1,023 | 754 | 0.7 | 0.02 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 113 / 139 |
| the end of the text | 3 to 4 | 1,024 to 2,047 | 4,665 | 7.3 | 0.17 | 0.03 | 0.01 | 0.02 | 0.02 | 0.11 | 0.11 | 270 / 284 |
| the end of the text | 3 to 4 | 2,048 to 4,095 | 6,617 | 19.2 | 0.43 | 0.07 | 0.02 | 0.03 | 0.02 | 0.31 | 0.32 | 563 / 573 |
| the end of the text | 3 to 4 | 4,096 or more | 2,903 | 16.9 | 0.37 | 0.06 | 0.01 | 0.01 | 0.01 | 0.29 | 0.29 | 1209 / 1214 |
| the end of the text | 5 or more | 1,024 to 2,047 | 211 | 0.4 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 317 / 367 |
| the end of the text | 5 or more | 2,048 to 4,095 | 2,150 | 6.9 | 0.16 | 0.02 | 0.01 | 0.01 | 0.01 | 0.11 | 0.12 | 620 / 648 |
| the end of the text | 5 or more | 4,096 or more | 13,622 | 163.2 | 3.58 | 0.59 | 0.10 | 0.06 | 0.05 | 2.83 | 2.84 | 2482 / 2494 |
| between two own pieces | 1 | under 256 | 1,366 | 0.2 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | **-0.01** | **-0.01** | **-53** / **-53** |
| between two own pieces | 1 | 256 to 511 | 2,524 | 0.9 | 0.02 | 0.00 | 0.00 | 0.02 | 0.02 | 0.00 | 0.00 | 3 / 3 |
| between two own pieces | 1 | 512 to 1,023 | 1,390 | 1.0 | 0.02 | 0.00 | 0.00 | 0.01 | 0.01 | 0.01 | 0.01 | 84 / 84 |
| between two own pieces | 1 | 1,024 to 2,047 | 557 | 0.8 | 0.02 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 250 / 250 |
| between two own pieces | 2 | 512 to 1,023 | 644 | 0.5 | 0.01 | 0.00 | 0.00 | 0.01 | 0.00 | 0.00 | 0.01 | 92 / 102 |
| between two own pieces | 2 | 1,024 to 2,047 | 776 | 1.1 | 0.02 | 0.00 | 0.00 | 0.01 | 0.01 | 0.02 | 0.02 | 247 / 255 |
| between two own pieces | 2 | 2,048 to 4,095 | 155 | 0.4 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 510 / 516 |
| between two own pieces | 3 to 4 | 1,024 to 2,047 | 447 | 0.7 | 0.02 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 272 / 298 |
| between two own pieces | 3 to 4 | 2,048 to 4,095 | 364 | 1.0 | 0.02 | 0.00 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 532 / 554 |
| between two own pieces | 3 to 4 | 4,096 or more | 65 | 0.4 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 1206 / 1232 |
| between two own pieces | 5 or more | 2,048 to 4,095 | 121 | 0.4 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 638 / 686 |
| between two own pieces | 5 or more | 4,096 or more | 175 | 3.1 | 0.07 | 0.00 | 0.00 | 0.00 | 0.00 | 0.06 | 0.06 | 4198 / 4332 |
| **all runs** | | | | | 7.47 | 1.31 | 0.25 | 0.53 | 0.43 | 5.39 | 5.48 | |

### real-wildchat

| Where the run is | Pieces | Bytes of the run | Runs | MB | Saves | Words field | Pointer terms | Stitches | Stitches, first seams only | Net | Net, first seams only | Net in bytes for one run: every seam / first seams |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| the whole text | 1 | 256 to 511 | 19,733 | 7.1 | 0.33 | 0.18 | 0.03 | 0.00 | 0.00 | 0.13 | 0.13 | 59 / 59 |
| the whole text | 1 | 512 to 1,023 | 10,334 | 7.3 | 0.39 | 0.17 | 0.01 | 0.00 | 0.00 | 0.21 | 0.21 | 181 / 181 |
| the whole text | 1 | 1,024 to 2,047 | 2,684 | 3.5 | 0.16 | 0.06 | 0.00 | 0.00 | 0.00 | 0.10 | 0.10 | 322 / 322 |
| the whole text | 1 | 2,048 to 4,095 | 537 | 1.4 | 0.06 | 0.02 | 0.00 | 0.00 | 0.00 | 0.04 | 0.04 | 605 / 605 |
| the whole text | 1 | 4,096 or more | 72 | 0.4 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 774 / 774 |
| the whole text | 2 | 256 to 511 | 1,911 | 0.8 | 0.04 | 0.02 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 65 / 66 |
| the whole text | 2 | 512 to 1,023 | 5,462 | 4.1 | 0.22 | 0.09 | 0.01 | 0.00 | 0.00 | 0.11 | 0.11 | 185 / 185 |
| the whole text | 2 | 1,024 to 2,047 | 3,458 | 4.8 | 0.22 | 0.09 | 0.01 | 0.00 | 0.00 | 0.13 | 0.13 | 326 / 327 |
| the whole text | 2 | 2,048 to 4,095 | 1,517 | 4.3 | 0.17 | 0.06 | 0.00 | 0.00 | 0.00 | 0.11 | 0.11 | 626 / 627 |
| the whole text | 2 | 4,096 or more | 321 | 1.7 | 0.07 | 0.02 | 0.00 | 0.00 | 0.00 | 0.05 | 0.05 | 1301 / 1301 |
| the whole text | 3 to 4 | 512 to 1,023 | 431 | 0.4 | 0.02 | 0.01 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 242 / 243 |
| the whole text | 3 to 4 | 1,024 to 2,047 | 1,678 | 2.5 | 0.11 | 0.04 | 0.01 | 0.00 | 0.00 | 0.06 | 0.06 | 323 / 324 |
| the whole text | 3 to 4 | 2,048 to 4,095 | 2,575 | 7.6 | 0.29 | 0.10 | 0.01 | 0.00 | 0.00 | 0.18 | 0.18 | 636 / 636 |
| the whole text | 3 to 4 | 4,096 or more | 1,178 | 6.6 | 0.25 | 0.06 | 0.01 | 0.00 | 0.00 | 0.18 | 0.18 | 1380 / 1380 |
| the whole text | 5 or more | 2,048 to 4,095 | 681 | 2.4 | 0.09 | 0.03 | 0.01 | 0.00 | 0.00 | 0.06 | 0.06 | 766 / 767 |
| the whole text | 5 or more | 4,096 or more | 4,347 | 47.8 | 1.74 | 0.37 | 0.05 | 0.00 | 0.00 | 1.32 | 1.32 | 2721 / 2724 |
| the start of the text | 1 | 256 to 511 | 24,131 | 9.4 | 0.38 | 0.12 | 0.03 | 0.16 | 0.16 | 0.08 | 0.08 | 30 / 30 |
| the start of the text | 1 | 512 to 1,023 | 5,299 | 3.7 | 0.14 | 0.04 | 0.01 | 0.03 | 0.03 | 0.06 | 0.06 | 104 / 104 |
| the start of the text | 1 | 1,024 to 2,047 | 2,587 | 3.0 | 0.23 | 0.05 | 0.00 | 0.02 | 0.02 | 0.16 | 0.16 | 543 / 543 |
| the start of the text | 2 | 256 to 511 | 1,810 | 0.7 | 0.03 | 0.01 | 0.00 | 0.01 | 0.01 | 0.01 | 0.01 | 27 / 27 |
| the start of the text | 2 | 512 to 1,023 | 2,022 | 1.5 | 0.07 | 0.02 | 0.01 | 0.01 | 0.01 | 0.03 | 0.03 | 144 / 144 |
| the start of the text | 2 | 1,024 to 2,047 | 2,649 | 3.0 | 0.23 | 0.05 | 0.01 | 0.02 | 0.02 | 0.16 | 0.16 | 528 / 529 |
| the start of the text | 3 to 4 | 1,024 to 2,047 | 684 | 0.8 | 0.06 | 0.01 | 0.00 | 0.00 | 0.00 | 0.04 | 0.04 | 509 / 511 |
| the start of the text | 3 to 4 | 2,048 to 4,095 | 63 | 0.2 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 644 / 664 |
| the start of the text | 5 or more | 4,096 or more | 45 | 0.4 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 1942 / 1977 |
| the end of the text | 1 | 512 to 1,023 | 184 | 0.1 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 112 / 112 |
| the end of the text | 2 | 1,024 to 2,047 | 97 | 0.1 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 288 / 292 |
| the end of the text | 3 to 4 | 2,048 to 4,095 | 51 | 0.1 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 623 / 638 |
| the end of the text | 5 or more | 4,096 or more | 46 | 0.4 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 1951 / 1966 |
| between two own pieces | 1 | 256 to 511 | 532 | 0.2 | 0.01 | 0.00 | 0.00 | 0.01 | 0.01 | **-0.00** | **-0.00** | **-28** / **-28** |
| between two own pieces | 1 | 512 to 1,023 | 281 | 0.2 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 43 / 43 |
| between two own pieces | 1 | 1,024 to 2,047 | 133 | 0.2 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 219 / 219 |
| between two own pieces | 2 | 1,024 to 2,047 | 115 | 0.2 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 228 / 235 |
| between two own pieces | 2 | 2,048 to 4,095 | 76 | 0.2 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 503 / 509 |
| between two own pieces | 3 to 4 | 2,048 to 4,095 | 78 | 0.2 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 582 / 590 |
| between two own pieces | 5 or more | 4,096 or more | 28 | 0.2 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 1500 / 1627 |
| **all runs** | | | | | 5.46 | 1.64 | 0.23 | 0.29 | 0.29 | 3.30 | 3.30 | |

### real-lmcache-new

| Where the run is | Pieces | Bytes of the run | Runs | MB | Saves | Words field | Pointer terms | Stitches | Stitches, first seams only | Net | Net, first seams only | Net in bytes for one run: every seam / first seams |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| the whole text | 1 | 256 to 511 | 503 | 0.2 | 0.03 | 0.01 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 45 / 45 |
| the whole text | 1 | 512 to 1,023 | 286 | 0.2 | 0.03 | 0.01 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 130 / 130 |
| the whole text | 1 | 1,024 to 2,047 | 119 | 0.2 | 0.02 | 0.01 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 242 / 242 |
| the whole text | 1 | 2,048 to 4,095 | 28 | 0.1 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 401 / 401 |
| the whole text | 2 | 512 to 1,023 | 181 | 0.1 | 0.02 | 0.01 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 91 / 113 |
| the whole text | 2 | 1,024 to 2,047 | 267 | 0.4 | 0.06 | 0.02 | 0.00 | 0.01 | 0.00 | 0.03 | 0.04 | 229 / 241 |
| the whole text | 2 | 2,048 to 4,095 | 84 | 0.2 | 0.03 | 0.01 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 479 / 489 |
| the whole text | 3 to 4 | 1,024 to 2,047 | 242 | 0.4 | 0.06 | 0.02 | 0.00 | 0.01 | 0.00 | 0.03 | 0.03 | 215 / 254 |
| the whole text | 3 to 4 | 2,048 to 4,095 | 180 | 0.5 | 0.08 | 0.02 | 0.00 | 0.01 | 0.00 | 0.05 | 0.06 | 508 / 551 |
| the whole text | 3 to 4 | 4,096 or more | 31 | 0.1 | 0.02 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 785 / 824 |
| the whole text | 5 or more | 2,048 to 4,095 | 47 | 0.2 | 0.02 | 0.01 | 0.00 | 0.00 | 0.00 | 0.01 | 0.02 | 533 / 613 |
| the whole text | 5 or more | 4,096 or more | 63 | 0.6 | 0.09 | 0.02 | 0.00 | 0.00 | 0.00 | 0.06 | 0.07 | 1834 / 1917 |
| the start of the text | 1 | 256 to 511 | 266 | 0.1 | 0.01 | 0.00 | 0.00 | 0.01 | 0.01 | 0.00 | 0.00 | 6 / 6 |
| the start of the text | 1 | 512 to 1,023 | 110 | 0.1 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 94 / 94 |
| the start of the text | 1 | 1,024 to 2,047 | 34 | 0.0 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 201 / 201 |
| the start of the text | 2 | 512 to 1,023 | 76 | 0.1 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 68 / 80 |
| the start of the text | 2 | 1,024 to 2,047 | 43 | 0.1 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 226 / 231 |
| the start of the text | 3 to 4 | 2,048 to 4,095 | 14 | 0.0 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 451 / 490 |
| the start of the text | 5 or more | 4,096 or more | 7 | 0.0 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 1299 / 1337 |
| the end of the text | 1 | under 256 | 1,420 | 0.2 | 0.04 | 0.01 | 0.01 | 0.03 | 0.03 | **-0.02** | **-0.02** | **-23** / **-23** |
| the end of the text | 1 | 256 to 511 | 1,432 | 0.5 | 0.09 | 0.02 | 0.01 | 0.04 | 0.04 | 0.02 | 0.02 | 23 / 23 |
| the end of the text | 1 | 512 to 1,023 | 1,430 | 1.0 | 0.17 | 0.04 | 0.01 | 0.04 | 0.04 | 0.08 | 0.08 | 103 / 103 |
| the end of the text | 1 | 1,024 to 2,047 | 859 | 1.2 | 0.19 | 0.04 | 0.00 | 0.02 | 0.02 | 0.12 | 0.12 | 258 / 258 |
| the end of the text | 1 | 2,048 to 4,095 | 184 | 0.5 | 0.07 | 0.01 | 0.00 | 0.00 | 0.00 | 0.05 | 0.05 | 511 / 511 |
| the end of the text | 1 | 4,096 or more | 28 | 0.1 | 0.02 | 0.00 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 987 / 987 |
| the end of the text | 2 | 256 to 511 | 90 | 0.0 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 28 / 33 |
| the end of the text | 2 | 512 to 1,023 | 637 | 0.5 | 0.08 | 0.02 | 0.01 | 0.02 | 0.02 | 0.04 | 0.04 | 105 / 110 |
| the end of the text | 2 | 1,024 to 2,047 | 897 | 1.3 | 0.21 | 0.05 | 0.01 | 0.02 | 0.02 | 0.13 | 0.13 | 255 / 259 |
| the end of the text | 2 | 2,048 to 4,095 | 467 | 1.2 | 0.20 | 0.04 | 0.00 | 0.01 | 0.01 | 0.15 | 0.15 | 557 / 559 |
| the end of the text | 2 | 4,096 or more | 46 | 0.2 | 0.03 | 0.01 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 964 / 964 |
| the end of the text | 3 to 4 | 512 to 1,023 | 44 | 0.0 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 110 / 118 |
| the end of the text | 3 to 4 | 1,024 to 2,047 | 516 | 0.8 | 0.13 | 0.03 | 0.01 | 0.01 | 0.01 | 0.08 | 0.08 | 278 / 284 |
| the end of the text | 3 to 4 | 2,048 to 4,095 | 754 | 2.1 | 0.35 | 0.07 | 0.01 | 0.02 | 0.02 | 0.25 | 0.25 | 587 / 593 |
| the end of the text | 3 to 4 | 4,096 or more | 257 | 1.6 | 0.23 | 0.04 | 0.01 | 0.01 | 0.01 | 0.19 | 0.19 | 1285 / 1292 |
| the end of the text | 5 or more | 2,048 to 4,095 | 193 | 0.6 | 0.09 | 0.02 | 0.01 | 0.01 | 0.00 | 0.06 | 0.07 | 594 / 608 |
| the end of the text | 5 or more | 4,096 or more | 1,196 | 15.1 | 2.24 | 0.41 | 0.07 | 0.04 | 0.03 | 1.73 | 1.74 | 2582 / 2593 |
| between two own pieces | 1 | 256 to 511 | 277 | 0.1 | 0.01 | 0.00 | 0.00 | 0.01 | 0.01 | **-0.00** | **-0.00** | **-15** / **-15** |
| between two own pieces | 1 | 512 to 1,023 | 160 | 0.1 | 0.02 | 0.00 | 0.00 | 0.01 | 0.01 | 0.01 | 0.01 | 70 / 70 |
| between two own pieces | 1 | 1,024 to 2,047 | 51 | 0.1 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 200 / 200 |
| between two own pieces | 1 | 2,048 to 4,095 | 14 | 0.0 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 567 / 567 |
| between two own pieces | 2 | 512 to 1,023 | 51 | 0.0 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 81 / 86 |
| between two own pieces | 2 | 1,024 to 2,047 | 78 | 0.1 | 0.02 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 235 / 237 |
| between two own pieces | 2 | 2,048 to 4,095 | 17 | 0.0 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 490 / 490 |
| between two own pieces | 3 to 4 | 1,024 to 2,047 | 39 | 0.1 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 231 / 247 |
| between two own pieces | 3 to 4 | 2,048 to 4,095 | 50 | 0.1 | 0.02 | 0.00 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 574 / 579 |
| between two own pieces | 3 to 4 | 4,096 or more | 170 | 1.1 | 0.21 | 0.01 | 0.00 | 0.01 | 0.01 | 0.18 | 0.18 | 1902 / 1904 |
| between two own pieces | 5 or more | 2,048 to 4,095 | 24 | 0.1 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 617 / 628 |
| between two own pieces | 5 or more | 4,096 or more | 456 | 4.4 | 0.78 | 0.06 | 0.02 | 0.03 | 0.02 | 0.68 | 0.68 | 2661 / 2671 |
| **all runs** | | | | | 5.86 | 1.05 | 0.21 | 0.41 | 0.36 | 4.19 | 4.23 | |

### real-lmcache

| Where the run is | Pieces | Bytes of the run | Runs | MB | Saves | Words field | Pointer terms | Stitches | Stitches, first seams only | Net | Net, first seams only | Net in bytes for one run: every seam / first seams |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| the whole text | 5 or more | 4,096 or more | 601 | 69.5 | 0.86 | 0.03 | 0.00 | 0.04 | 0.00 | 0.78 | 0.82 | 32930 / 34456 |
| the start of the text | 5 or more | 4,096 or more | 23,279 | 2176.2 | 26.75 | 1.13 | 0.10 | 0.94 | 0.03 | 24.58 | 25.49 | 26663 / 27649 |
| the end of the text | 1 | 256 to 511 | 1,463 | 0.5 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 75 / 75 |
| the end of the text | 1 | 512 to 1,023 | 1,458 | 1.1 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 177 / 177 |
| the end of the text | 1 | 1,024 to 2,047 | 885 | 1.2 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 360 / 360 |
| the end of the text | 1 | 2,048 to 4,095 | 195 | 0.5 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 652 / 652 |
| the end of the text | 2 | 512 to 1,023 | 688 | 0.5 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 189 / 193 |
| the end of the text | 2 | 1,024 to 2,047 | 950 | 1.4 | 0.02 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 374 / 378 |
| the end of the text | 2 | 2,048 to 4,095 | 482 | 1.3 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 722 / 724 |
| the end of the text | 3 to 4 | 1,024 to 2,047 | 576 | 0.9 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 409 / 415 |
| the end of the text | 3 to 4 | 2,048 to 4,095 | 832 | 2.4 | 0.03 | 0.00 | 0.00 | 0.00 | 0.00 | 0.03 | 0.03 | 773 / 779 |
| the end of the text | 3 to 4 | 4,096 or more | 280 | 1.7 | 0.02 | 0.00 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 1555 / 1560 |
| the end of the text | 5 or more | 2,048 to 4,095 | 246 | 0.8 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 816 / 836 |
| the end of the text | 5 or more | 4,096 or more | 1,312 | 15.9 | 0.17 | 0.01 | 0.00 | 0.00 | 0.00 | 0.16 | 0.16 | 3097 / 3109 |
| between two own pieces | 1 | 512 to 1,023 | 775 | 0.6 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 167 / 167 |
| between two own pieces | 1 | 1,024 to 2,047 | 411 | 0.6 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 387 / 387 |
| between two own pieces | 2 | 1,024 to 2,047 | 536 | 0.8 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 406 / 407 |
| between two own pieces | 2 | 2,048 to 4,095 | 216 | 0.6 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 760 / 761 |
| between two own pieces | 3 to 4 | 1,024 to 2,047 | 308 | 0.5 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 426 / 431 |
| between two own pieces | 3 to 4 | 2,048 to 4,095 | 355 | 1.0 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 786 / 791 |
| between two own pieces | 3 to 4 | 4,096 or more | 213 | 1.4 | 0.02 | 0.00 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 2001 / 2003 |
| between two own pieces | 5 or more | 4,096 or more | 846 | 17.4 | 0.20 | 0.00 | 0.00 | 0.01 | 0.00 | 0.19 | 0.20 | 5667 / 5880 |
| **all runs** | | | | | 28.25 | 1.19 | 0.11 | 1.01 | 0.06 | 25.93 | 26.89 | |

### real-swe-smith-full-history

| Where the run is | Pieces | Bytes of the run | Runs | MB | Saves | Words field | Pointer terms | Stitches | Stitches, first seams only | Net | Net, first seams only | Net in bytes for one run: every seam / first seams |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| the whole text | 5 or more | 4,096 or more | 4,280 | 428.5 | 1.03 | 0.04 | 0.00 | 0.09 | 0.00 | 0.90 | 0.98 | 25232 / 27615 |
| the start of the text | 1 | 2,048 to 4,095 | 687 | 1.8 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 719 / 719 |
| the start of the text | 2 | 2,048 to 4,095 | 1,222 | 3.4 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 745 / 772 |
| the start of the text | 3 to 4 | 2,048 to 4,095 | 1,673 | 5.1 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 809 / 853 |
| the start of the text | 3 to 4 | 4,096 or more | 723 | 3.8 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 1393 / 1456 |
| the start of the text | 5 or more | 4,096 or more | 158,468 | 10224.0 | 24.61 | 1.44 | 0.11 | 1.44 | 0.04 | 21.63 | 23.03 | 16427 / 17487 |
| the end of the text | 1 | under 256 | 16,030 | 2.0 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 6 / 6 |
| the end of the text | 1 | 256 to 511 | 11,249 | 4.2 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 72 / 72 |
| the end of the text | 1 | 512 to 1,023 | 10,307 | 7.5 | 0.02 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 166 / 166 |
| the end of the text | 1 | 1,024 to 2,047 | 7,300 | 10.5 | 0.03 | 0.00 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 373 / 373 |
| the end of the text | 1 | 2,048 to 4,095 | 1,893 | 4.9 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 678 / 678 |
| the end of the text | 2 | 512 to 1,023 | 6,552 | 5.0 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 170 / 174 |
| the end of the text | 2 | 1,024 to 2,047 | 8,460 | 12.5 | 0.03 | 0.00 | 0.00 | 0.00 | 0.00 | 0.03 | 0.03 | 365 / 368 |
| the end of the text | 2 | 2,048 to 4,095 | 4,216 | 11.3 | 0.03 | 0.00 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 681 / 684 |
| the end of the text | 2 | 4,096 or more | 606 | 3.3 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 1373 / 1374 |
| the end of the text | 3 to 4 | 1,024 to 2,047 | 5,136 | 8.1 | 0.02 | 0.00 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 378 / 390 |
| the end of the text | 3 to 4 | 2,048 to 4,095 | 7,044 | 20.4 | 0.05 | 0.00 | 0.00 | 0.00 | 0.00 | 0.04 | 0.04 | 723 / 731 |
| the end of the text | 3 to 4 | 4,096 or more | 3,045 | 17.7 | 0.04 | 0.00 | 0.00 | 0.00 | 0.00 | 0.04 | 0.04 | 1472 / 1477 |
| the end of the text | 5 or more | 2,048 to 4,095 | 2,518 | 8.1 | 0.02 | 0.00 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 796 / 824 |
| the end of the text | 5 or more | 4,096 or more | 14,961 | 176.4 | 0.40 | 0.03 | 0.00 | 0.01 | 0.00 | 0.37 | 0.37 | 2956 / 2973 |
| between two own pieces | 1 | 256 to 511 | 6,901 | 2.6 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 46 / 46 |
| between two own pieces | 1 | 512 to 1,023 | 5,483 | 4.0 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 149 / 149 |
| between two own pieces | 1 | 1,024 to 2,047 | 2,662 | 3.7 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 340 / 340 |
| between two own pieces | 2 | 512 to 1,023 | 3,426 | 2.6 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 160 / 164 |
| between two own pieces | 2 | 1,024 to 2,047 | 3,806 | 5.5 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 348 / 352 |
| between two own pieces | 2 | 2,048 to 4,095 | 1,372 | 3.7 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 699 / 703 |
| between two own pieces | 3 to 4 | 1,024 to 2,047 | 2,636 | 4.1 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 370 / 389 |
| between two own pieces | 3 to 4 | 2,048 to 4,095 | 2,613 | 7.3 | 0.02 | 0.00 | 0.00 | 0.00 | 0.00 | 0.02 | 0.02 | 711 / 729 |
| between two own pieces | 3 to 4 | 4,096 or more | 516 | 2.8 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 1359 / 1378 |
| between two own pieces | 5 or more | 2,048 to 4,095 | 1,076 | 3.3 | 0.01 | 0.00 | 0.00 | 0.00 | 0.00 | 0.01 | 0.01 | 775 / 825 |
| between two own pieces | 5 or more | 4,096 or more | 2,183 | 46.8 | 0.11 | 0.00 | 0.00 | 0.01 | 0.00 | 0.10 | 0.11 | 5462 / 5810 |
| **all runs** | | | | | 26.62 | 1.54 | 0.12 | 1.59 | 0.09 | 23.38 | 24.88 | |

## 4. What it says

- Many stitches of step 1e are repeats. The first seams are 27% (`heavy`) and 46% (`small`) of all seams, 82% to 98% on the three real data sets where a call holds its new messages only, and under 6% where each call holds its whole history. A stitch for the first seam only takes the rest away.
- The words fields are the largest cost of the pointers on every data set. This step does not change them.
- The classes that lose bytes as pointers are the runs of under 256 bytes at the end of a text and between two own pieces, and (with a stitch for every seam) some runs of under 512 bytes at the start of a text. They are few bytes in this estimate. The real indexes say more: a run between two own pieces also makes a gap (see the note at the top).

