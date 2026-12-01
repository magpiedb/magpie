# Pieces, step 1f: one stitch for a seam of a trace, small repeats stay own text (ANU-72)

Made by `node bench/magpie/pieces-table1f.mjs` from `results/pieces-1f-*.json` and `results/pieces-1e-*.json` (step 1e, F57).
Throw-away indexes built by `magpie-bench pieces ... stay`, not a store. Bytes, counts and checked answers. **No timed results here**: the timed run is `results/pieces-1f-time-run.sh`.

The rule of the files `results/pieces-1f-<data set>.json`: a stitch of 8 positions for the first seam only, a run of pointer pieces under 512 bytes stays own text.

## 1. Bytes: store bytes / raw bytes, zstd 9 and 1 MB blocks

`today`: the control index of the run of step 1f (the same spans with their whole texts). `step 1d` and `step 1e`: from the run of step 1e (F57): the index with a stitch of 8 positions for every seam, and that index minus its stitches. `kept`: the share of the gain of step 1d (today minus step 1d) that step 1f has.

| Data set | Today | Step 1d | Step 1e | **Step 1f** | 1f minus today, points | 1e minus today, points | Kept of the gain of step 1d | The same rule with a stitch of 4 positions | minus today, points | kept | Stitches, % of raw: 1e | 1f | Seams of 1f | Stitches of 1f | Repeated pieces that stay own text | Gaps: 1e | 1f |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| heavy | 0.423 | 0.242 | 0.253 | **0.246** | -17.7 | -17.1 | 98% | 0.245 | -17.9 | 99% | 1.02 | 0.39 | 734,730 | 197,581 | 3,292 | 49,412 | 49,208 |
| small | 0.440 | 0.413 | 0.445 | **0.420** | -2.0 | 0.5 | 75% | 0.413 | -2.7 | 99% | 3.24 | 1.45 | 535,725 | 254,570 | 103,261 | 13,683 | 4 |
| real-swe-smith | 0.330 | 0.289 | 0.295 | **0.292** | -3.8 | -3.5 | 93% | 0.290 | -4.0 | 97% | 0.59 | 0.42 | 115,320 | 94,968 | 36,066 | 8,883 | 4,870 |
| real-wildchat | 0.591 | 0.577 | 0.581 | **0.578** | -1.3 | -1.0 | 90% | 0.577 | -1.3 | 96% | 0.44 | 0.18 | 16,787 | 16,343 | 29,656 | 1,728 | 914 |
| real-lmcache-new | 0.372 | 0.340 | 0.345 | **0.343** | -2.8 | -2.6 | 89% | 0.342 | -3.0 | 95% | 0.52 | 0.40 | 12,439 | 11,095 | 3,643 | 1,464 | 1,129 |
| real-lmcache | 0.268 | 0.041 | 0.051 | **0.041** | -22.7 | -21.7 | 100% | 0.041 | -22.7 | 100% | 1.03 | 0.10 | 881,082 | 47,135 | 5,218 | 6,075 | 4,230 |
| real-swe-smith-full-history | 0.247 | 0.050 | 0.066 | **0.051** | -19.6 | -18.1 | 99% | 0.050 | -19.7 | 100% | 1.61 | 0.14 | 6,267,620 | 345,622 | 46,982 | 40,318 | 27,213 |

The control index of this run is smaller than the control of the run of step 1e on: `real-lmcache-new`: 12,748 bytes (0.0071% of raw), `real-lmcache`: 27,356 bytes (0.0011% of raw). On the other data sets the two controls have the same bytes. The cause was looked for on `real-lmcache-new` only: the stored documents of the control are 20,172 bytes smaller before compression and every other file of the control has the same size; the data set has spans with an empty text; the index of step 1e built again with this code has the same bytes and the same counted work in all 22 kinds of needle as its file. That an empty text no longer has a stored value in the control is a guess from these numbers, not a thing that was looked up.

The parts of the index of step 1f, % of raw (the store with zstd 9 and 1 MB blocks; the other parts do not depend on the doc store settings), next to step 1e in brackets:

| Data set | Stored documents | Own text: span lists | Own text: positions | Words fields | Recipes, tables, pointer terms | Stitches | Rest |
|---|---|---|---|---|---|---|---|
| heavy | 8.41 (8.41) | 4.29 (4.29) | 4.25 (4.25) | 6.57 (6.59) | 0.27 (0.28) | 0.39 (1.02) | 0.44 (0.44) |
| small | 14.12 (14.00) | 9.60 (9.23) | 4.61 (5.34) | 5.10 (5.52) | 0.94 (1.06) | 1.45 (3.24) | 6.14 (6.14) |
| real-swe-smith | 8.10 (8.08) | 5.42 (5.37) | 10.48 (10.62) | 1.51 (1.55) | 0.58 (0.60) | 0.42 (0.59) | 2.69 (2.69) |
| real-wildchat | 21.67 (21.65) | 11.92 (11.79) | 14.61 (14.56) | 2.05 (2.27) | 0.69 (0.72) | 0.18 (0.44) | 6.69 (6.69) |
| real-lmcache-new | 8.67 (8.65) | 5.97 (5.93) | 13.90 (13.97) | 1.51 (1.55) | 0.57 (0.59) | 0.40 (0.52) | 3.31 (3.31) |
| real-lmcache | 0.64 (0.64) | 0.49 (0.48) | 1.17 (1.18) | 1.27 (1.27) | 0.22 (0.22) | 0.10 (1.03) | 0.27 (0.27) |
| real-swe-smith-full-history | 0.83 (0.83) | 0.62 (0.62) | 1.31 (1.32) | 1.60 (1.61) | 0.27 (0.27) | 0.14 (1.61) | 0.32 (0.32) |

## 2. The bytes of other rules (runs with no control index and no queries: `bench/magpie/pieces1f-sweep.sh`)

A cell: store bytes / raw bytes with zstd 9 and 1 MB blocks, and in brackets the points under today (today is the control of step 1e: the same index). Every text of every run was read back from the index and compared with the file.

| Stitches for | A run under these bytes stays own text | Positions of a stitch | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|---|---|
| every seam | none | 4 | - | 0.4296 (1.04) | - | - | 0.3429 (2.85) | - | - |
| the first seam | none | 3 | - | 0.4203 (1.97) | - | - | 0.3422 (2.92) | - | - |
| the first seam | none | 4 | 0.2448 (17.85) | 0.4223 (1.76) | 0.2922 (3.80) | 0.5794 (1.14) | 0.3428 (2.86) | 0.0411 (22.72) | 0.0504 (19.67) |
| the first seam | none | 5 | - | 0.4243 (1.57) | - | - | 0.3434 (2.81) | - | - |
| the first seam | none | 6 | - | 0.4262 (1.38) | - | - | 0.3439 (2.75) | - | - |
| the first seam | none | 8 | - | 0.4298 (1.02) | - | 0.5812 (0.96) | 0.3449 (2.65) | - | - |
| the first seam | 256 | 4 | 0.2448 (17.85) | 0.4139 (2.61) | 0.2914 (3.88) | 0.5788 (1.20) | 0.3427 (2.87) | 0.0411 (22.73) | - |
| the first seam | 512 | 4 | 0.2446 (17.87) | 0.4131 (2.69) | 0.2903 (3.99) | 0.5774 (1.34) | 0.3416 (2.98) | 0.0410 (22.73) | 0.0503 (19.68) |
| the first seam | 512 | 8 | - | 0.4196 (2.04) | - | - | - | - | - |
| the first seam | 1,024 | 4 | 0.2446 (17.87) | 0.4174 (2.26) | 0.2904 (3.99) | 0.5767 (1.41) | 0.3424 (2.91) | 0.0412 (22.71) | 0.0505 (19.67) |
| the first seam | 2,048 | 4 | 0.2451 (17.83) | 0.4350 (0.50) | 0.2933 (3.69) | 0.5793 (1.15) | 0.3453 (2.61) | 0.0417 (22.66) | - |

Texts that read back wrong, and runs that stopped on a check, in all these runs: 0.

Gaps and positions of the own text for the rules with a stitch of 4 positions for the first seam (a gap is 4,096 positions between two runs of own pieces of one text; every word after it has a large position, and Tantivy packs the positions of a word in blocks of 128 with the bits of the largest):

| A run under these bytes stays own text | heavy: gaps / own text positions, % of raw / stitches, % of raw | small: gaps / own text positions, % of raw / stitches, % of raw | real-swe-smith: gaps / own text positions, % of raw / stitches, % of raw | real-wildchat: gaps / own text positions, % of raw / stitches, % of raw | real-lmcache-new: gaps / own text positions, % of raw / stitches, % of raw | real-lmcache: gaps / own text positions, % of raw / stitches, % of raw | real-swe-smith-full-history: gaps / own text positions, % of raw / stitches, % of raw |
|---|---|---|---|---|---|---|---|
| none | 49,412 / 4.25 / 0.24 | 13,683 / 5.34 / 0.95 | 8,883 / 10.62 / 0.31 | 1,728 / 14.56 / 0.26 | 1,464 / 13.97 / 0.29 | 6,075 / 1.18 / 0.05 | 40,318 / 1.32 / 0.08 |
| 256 | 49,348 / 4.25 / 0.24 | 829 / 4.54 / 0.90 | 7,513 / 10.57 / 0.28 | 1,451 / 14.50 / 0.25 | 1,408 / 13.98 / 0.27 | 5,262 / 1.18 / 0.05 | - |
| 512 | 49,208 / 4.25 / 0.23 | 4 / 4.61 / 0.81 | 4,870 / 10.48 / 0.24 | 914 / 14.61 / 0.11 | 1,129 / 13.90 / 0.23 | 4,230 / 1.17 / 0.05 | 27,213 / 1.31 / 0.08 |
| 1,024 | 48,776 / 4.25 / 0.23 | 0 / 4.98 / 0.76 | 2,782 / 10.50 / 0.20 | 541 / 14.65 / 0.04 | 914 / 13.98 / 0.19 | 3,099 / 1.18 / 0.05 | 17,779 / 1.32 / 0.08 |
| 2,048 | 47,076 / 4.28 / 0.23 | 0 / 6.62 / 0.57 | 988 / 10.77 / 0.14 | 240 / 14.90 / 0.01 | 740 / 14.28 / 0.14 | 1,830 / 1.22 / 0.05 | - |

## 3. Checks of the runs of step 1f

| Data set | Spans | Texts read back that differ | Needles | Wrong answers: today | search of step 1d | search of step 1f | Wrong counts, search of step 1f | Needles of the kinds of step 1f | Segments | STOP |
|---|---|---|---|---|---|---|---|---|---|---|
| heavy | 126,502 | 0 | 831 | 0 | 0 | 0 | 0 | 30 + 30 + 30 + 30 + 30 + 30 + 30 | 8 | none |
| small | 809,982 | 0 | 813 | 0 | 0 | 0 | 0 | 30 + 30 + 30 + 30 + 30 + 30 + 30 | 2 | none |
| real-swe-smith | 341,370 | 0 | 892 | 0 | 0 | 0 | 0 | 30 + 30 + 30 + 30 + 30 + 30 + 30 | 2 | none |
| real-wildchat | 454,445 | 0 | 881 | 0 | 0 | 0 | 0 | 30 + 30 + 30 + 30 + 30 + 30 + 30 | 2 | none |
| real-lmcache-new | 48,034 | 0 | 860 | 0 | 0 | 0 | 0 | 30 + 30 + 30 + 30 + 30 + 30 + 30 | 1 | none |
| real-lmcache | 48,034 | 0 | 864 | 0 | 0 | 0 | 0 | 30 + 30 + 30 + 30 + 30 + 30 + 30 | 4 | none |
| real-swe-smith-full-history | 341,370 | 0 | 891 | 0 | 0 | 0 | 0 | 30 + 30 + 30 + 30 + 30 + 30 + 30 | 19 | none |

Every answer (the set of spans) and every count is compared with a scan of the raw texts. The search of step 1d runs on the same index and does not read the stitches. The search of step 1f: a phrase by `one.rs` (`seam_pass` for 9 positions or fewer), one word by `Word`, letters inside a word by `Inside` (join.rs).

## 4. Counted work: steps / steps of today, `step 1e (F57)` / `step 1f`

Steps = list entries + positions + column values + recipe values + piece list entries + words of word lists walked. A look-up of a word in a word list is not a step. The first number is from the files of step 1e (its index, its search, its needles). The needles of the kinds `phrase:`, `word:`, `two words` and `letters` are the same texts in both runs (a needle can be in another kind: the kind comes from where its matches are). The needles of the kinds `1d:` and `1e:` are taken from the cut of each run, and the rule of step 1f changes which pieces are pointers: they are other needles of the same kind. The kinds `1f:` are new. A count is not a time: with a stitch of 4 positions the counted steps of the kinds `1f:` were under today and the rough clocks were 1.3 to 2.8 times today (section 5).

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 0.012 / 0.034 | 0.646 / 0.604 | 0.358 / 0.334 | 0.317 / 0.441 | 0.483 / 0.423 | 0.108 / 0.107 | 0.069 / 0.067 |
| 1d: from an own piece into a pointer piece | 0.143 / 0.048 | 0.681 / 0.505 | 0.393 / 0.297 | 0.484 / 0.407 | 0.346 / 0.418 | 0.059 / 0.044 | 0.026 / 0.012 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 1.558 / 1.441 | 2.222 / 2.398 | 0.537 / 0.539 | 1.87 / 0.644 | 0.656 / 0.517 | 0.026 / 0.026 | 0.034 / 0.092 |
| 1d: over the border of two pointer pieces | 0.022 / 0.029 | 0.665 / 0.622 | 0.382 / 0.368 | 0.452 / 0.295 | 0.324 / 0.489 | 0.043 / 0.067 | 0.066 / 0.094 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 0.017 / 0.037 | 0.317 / 0.195 | 0.379 / 0.315 | 0.456 / 0.472 | 0.338 / 0.261 | 0.021 / 0.01 | 0.027 / 0.011 |
| 1d: three words from inside a pointer piece | 0.036 / 0.086 | 0.68 / 0.631 | 0.576 / 0.477 | 0.418 / 0.445 | 0.684 / 0.505 | 0.083 / 0.056 | 0.057 / 0.022 |
| 1e: eight words before a seam and one after | 0.235 / 0.211 | 0.688 / 0.653 | 0.187 / 0.27 | 0.472 / 0.38 | 0.267 / 0.353 | 0.073 / 0.073 | 0.084 / 0.036 |
| 1e: one word before a seam and eight after | 0.123 / 0.161 | 0.686 / 0.635 | 0.601 / 0.376 | 0.591 / 0.432 | 0.459 / 0.272 | 0.021 / 0.008 | 0.043 / 0.027 |
| 1e: over a seam of two pieces whose numbers follow each other | - / - | 0.655 / 0.495 | 0.273 / 0.223 | 0.531 / 0.634 | 0.332 / 0.263 | 0.065 / 0.04 | 0.055 / 0.034 |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words | 0.185 / - | 0.878 / - | 0.337 / 0.233 | 0.377 / 0.593 | 0.482 / 0.483 | 0.01 / 0.008 | 0.013 / 0.008 |
| 1f: 5 positions over a seam | - / 0.135 | - / 0.621 | - / 0.421 | - / 0.609 | - / 0.54 | - / 0.115 | - / 0.095 |
| 1f: 6 positions over a seam | - / 0.057 | - / 0.651 | - / 0.348 | - / 0.58 | - / 0.32 | - / 0.18 | - / 0.035 |
| 1f: 7 positions over a seam | - / 0.146 | - / 0.648 | - / 0.39 | - / 0.413 | - / 0.282 | - / 0.089 | - / 0.033 |
| 1f: 8 positions over a seam | - / 0.129 | - / 0.637 | - / 0.424 | - / 0.436 | - / 0.269 | - / 0.055 | - / 0.025 |
| 1f: 9 positions over a seam | - / 0.153 | - / 0.647 | - / 0.444 | - / 0.602 | - / 0.411 | - / 0.054 | - / 0.025 |
| 1f: 9 positions over a seam, the first or the last word changed | - / 0.16 | - / 0.631 | - / 0.14 | - / 0.358 | - / 0.193 | - / 0.004 | - / 0.004 |
| 1f: over a seam that an earlier span of the trace has | - / 0.01 | - / 0.607 | - / 0.386 | - / 0.558 | - / 0.355 | - / 0.047 | - / 0.013 |
| letters inside a word | 1.305 / 1 | 1.571 / 1 | 1.246 / 1 | 1.331 / 1 | 1.208 / 1 | 1.259 / 1 | 1.352 / 1 |
| phrase: every match inside a piece or inline | 0.055 / 0.052 | 0.633 / 0.61 | 0.742 / 0.745 | 0.463 / 0.467 | 0.708 / 0.716 | 0.033 / 0.023 | 0.021 / 0.015 |
| phrase: found only over a border in some span | 0.095 / 0.093 | 0.931 / 0.922 | 0.586 / 0.583 | 0.558 / 0.568 | 0.812 / 0.815 | 0.047 / 0.043 | 0.06 / 0.043 |
| phrase: not in the data | 0.139 / 0.132 | 0.661 / 0.635 | 0.368 / 0.369 | 0.441 / 0.443 | 0.155 / 0.155 | 0.017 / 0.009 | 0.026 / 0.015 |
| phrase: over a cut, one word changed (new in step 1b) | 0.079 / 0.075 | 0.651 / 0.623 | 0.364 / 0.365 | 0.406 / 0.409 | 0.404 / 0.405 | 0.015 / 0.008 | 0.019 / 0.008 |
| phrase: some matches over a border | - / - | - / - | 0.574 / 0.576 | 0.847 / 0.855 | 0.421 / 0.422 | 0.19 / 0.113 | 0.051 / 0.035 |
| phrase: three words from three texts (new in step 1c) | 0.022 / 0.021 | 0.669 / 0.642 | 0.578 / 0.582 | 0.444 / 0.454 | 0.522 / 0.53 | 0.021 / 0.011 | 0.035 / 0.016 |
| two words | 1 / 1 | 1 / 1 | 1 / 1 | 1 / 1 | 1 / 1 | 1 / 1 | 1 / 1 |
| word: common (0.1% to 50%) | 1 / 1 | 1 / 1 | 1 / 1 | 1 / 1 | 1 / 1 | 1 / 1 | 1 / 1 |
| word: in most spans (50% or more) | 1 / 1 | 1 / 1 | 1 / 1 | 1 / 1 | 1 / 1 | 1 / 1 | 1 / 1 |
| word: not in the data | - / - | - / - | - / - | - / - | - / - | - / - | - / - |
| word: rare (under 0.1% of spans) | 1 / 1 | 1 / 1 | 1 / 1 | 1 / 1 | 1 / 1 | 1 / 1 | 1 / 1 |

What the search of step 1f did for the phrases, sums over all phrase kinds: matches in the stitches and candidates of the phrases of 10 positions or more / tests (of those candidates; with a stitch of under 8 positions also of the words that a stitch does not hold) / lists "piece -> spans" read / recipe values read. The recipe values are the cost of a span that has a seam and no stitch for it: its recipe is read to see that the two pieces follow each other. Where each call holds its whole history the recipes are long:

| | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| step 1f | 578 / 159 / 861 / 25,837 | 456 / 90 / 613 / 3,806 | 7,509 / 540 / 112,278 / 108,554 | 1,812 / 326 / 6,840 / 9,249 | 15,318 / 243 / 61,259 / 79,806 | 427,921 / 27,699 / 656,967 / 92,134,602 | 283,880 / 7,029 / 748,009 / 111,785,394 |

Look-ups of a word in a word list, look-ups / look-ups of today, `step 1e (F57)` / `step 1f`:

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 1.716 / 1.527 | 1.847 / 1.548 | 2.473 / 2.548 | 1.804 / 2.664 | 6.896 / 6.425 | 27.2 / 37 | 9.938 / 13.9 |
| 1d: from an own piece into a pointer piece | 1.634 / 1.504 | 1.848 / 1.807 | 5.269 / 12.1 | 2.28 / 2.595 | 7.224 / 5.738 | 27.3 / 4.797 | 6.089 / 2.146 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 2.311 / 2.614 | 2.765 / 2.668 | 1.817 / 1.905 | 2.14 / 2.009 | 2.021 / 1.981 | 2.787 / 2.746 | 1.892 / 1.815 |
| 1d: over the border of two pointer pieces | 1.651 / 1.497 | 1.86 / 1.565 | 3.38 / 6.616 | 4.442 / 1.936 | 5.904 / 10.8 | 13.4 / 32.3 | 2.757 / 18.8 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 1.746 / 1.541 | 1.907 / 1.5 | 3.025 / 1.967 | 2.111 / 1.865 | 1.942 / 1.909 | 1.762 / 1.792 | 1.822 / 1.795 |
| 1d: three words from inside a pointer piece | 1.752 / 1.501 | 1.944 / 1.583 | 64 / 55 | 3.501 / 5.139 | 36.9 / 6.217 | 145.8 / 88.2 | 16.5 / 8.73 |
| 1e: eight words before a seam and one after | 1.506 / 1.458 | 1.693 / 1.52 | 2.077 / 1.904 | 1.557 / 1.561 | 2.188 / 2.678 | 4.647 / 11.7 | 1.648 / 2.163 |
| 1e: one word before a seam and eight after | 1.599 / 1.528 | 1.764 / 1.536 | 18.9 / 2.953 | 1.546 / 1.759 | 10.8 / 5.202 | 1.767 / 3.78 | 1.669 / 3.445 |
| 1e: over a seam of two pieces whose numbers follow each other | - / - | 1.844 / 1.554 | 2.403 / 2.221 | 1.82 / 1.747 | 3.893 / 2.292 | 2.751 / 4.396 | 1.969 / 5.199 |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words | 1.656 / - | 1.902 / - | 2.465 / 2.385 | 1.72 / 2.096 | 10.3 / 8.601 | 2.229 / 2.135 | 1.987 / 1.847 |
| 1f: 5 positions over a seam | - / 1.504 | - / 1.537 | - / 2.438 | - / 1.711 | - / 4.68 | - / 53.1 | - / 7.305 |
| 1f: 6 positions over a seam | - / 1.514 | - / 1.538 | - / 2.751 | - / 1.7 | - / 2.911 | - / 66.3 | - / 5.07 |
| 1f: 7 positions over a seam | - / 1.491 | - / 1.538 | - / 2.618 | - / 1.929 | - / 3.314 | - / 17.3 | - / 5.191 |
| 1f: 8 positions over a seam | - / 1.507 | - / 1.536 | - / 2.29 | - / 1.573 | - / 2.525 | - / 39.1 | - / 4.857 |
| 1f: 9 positions over a seam | - / 1.476 | - / 1.518 | - / 3.435 | - / 1.451 | - / 8.935 | - / 24.4 | - / 3.072 |
| 1f: 9 positions over a seam, the first or the last word changed | - / 1.479 | - / 1.489 | - / 1.648 | - / 1.412 | - / 1.659 | - / 1.654 | - / 1.57 |
| 1f: over a seam that an earlier span of the trace has | - / 1.519 | - / 1.565 | - / 7.56 | - / 2.692 | - / 3.125 | - / 44.5 | - / 2.038 |
| phrase: every match inside a piece or inline | 1.682 / 1.51 | 1.859 / 1.543 | 42.7 / 33.1 | 1.786 / 1.637 | 69.2 / 54.2 | 22.7 / 22.7 | 9.978 / 9.891 |
| phrase: found only over a border in some span | 2.011 / 1.961 | 2.579 / 2.523 | 8.006 / 7.832 | 2.508 / 2.422 | 6.076 / 5.652 | 7.636 / 7.839 | 9.298 / 9.36 |
| phrase: not in the data | 1.668 / 1.486 | 1.843 / 1.495 | 1.822 / 1.803 | 1.722 / 1.596 | 1.897 / 1.865 | 1.745 / 1.709 | 1.7 / 1.668 |
| phrase: over a cut, one word changed (new in step 1b) | 1.64 / 1.48 | 1.845 / 1.506 | 1.899 / 1.893 | 1.684 / 1.568 | 1.819 / 1.797 | 1.733 / 1.691 | 1.783 / 1.756 |
| phrase: some matches over a border | - / - | - / - | 18.6 / 18.5 | 4.558 / 4.135 | 15.8 / 15.3 | 245.2 / 245.2 | 20.2 / 20.3 |
| phrase: three words from three texts (new in step 1c) | 1.696 / 1.488 | 1.863 / 1.5 | 1.877 / 1.869 | 1.775 / 1.672 | 1.933 / 1.904 | 1.858 / 1.822 | 1.892 / 1.863 |

## 5. The size of a stitch on `small` (bench/magpie/pieces1f-stitch.sh)

Each column is an index of its own, with the rule of section 1 but for the size of a stitch. The last column is the index of step 1e with a stitch of 4 positions for every seam and the search of step 1e (F57 named this case with no file). **The clocks are of a busy machine: NOT timed results.**

| | 3 positions | 4 positions | 5 positions | 6 positions | 8 positions | 4 positions, EVERY seam, search of step 1e |
|---|---|---|---|---|---|---|
| store bytes / raw bytes (zstd 9, 1 MB) | 0.4114 | 0.4131 | 0.4148 | 0.4165 | 0.4196 | 0.4296 |
| stitches, % of raw | 0.63 | 0.81 | 0.98 | 1.14 | 1.45 | 1.68 |
| wrong answers + wrong counts | 0 | 0 | 0 | 0 | 0 | 0 |
| 1e: eight words before a seam and one after: steps / steps of today | 0.809 | 0.815 | 0.82 | 0.787 | 0.653 | 2.407 |
| 1e: one word before a seam and eight after: steps / steps of today | 0.771 | 0.791 | 0.803 | 0.776 | 0.635 | 2.414 |
| 1e: over a seam of two pieces whose numbers follow each other: steps / steps of today | 0.468 | 0.473 | 0.478 | 0.484 | 0.495 | 0.598 |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words: steps / steps of today | - | - | - | - | - | 0.852 |
| 1f: 5 positions over a seam: steps / steps of today | 0.656 | 0.599 | 0.604 | 0.61 | 0.621 | 0.619 |
| 1f: 6 positions over a seam: steps / steps of today | 0.729 | 0.696 | 0.635 | 0.641 | 0.651 | 2.41 |
| 1f: 7 positions over a seam: steps / steps of today | 0.877 | 0.737 | 0.701 | 0.638 | 0.648 | 2.432 |
| 1f: 8 positions over a seam: steps / steps of today | 0.762 | 0.782 | 0.762 | 0.71 | 0.637 | 2.358 |
| 1f: 9 positions over a seam: steps / steps of today | 0.82 | 0.859 | 0.863 | 0.813 | 0.647 | 2.399 |
| 1f: 9 positions over a seam, the first or the last word changed: steps / steps of today | 0.761 | 0.782 | 0.792 | 0.762 | 0.631 | 2.377 |
| 1f: over a seam that an earlier span of the trace has: steps / steps of today | 0.578 | 0.583 | 0.59 | 0.596 | 0.607 | 0.553 |
| phrase: every match inside a piece or inline: steps / steps of today | 0.598 | 0.595 | 0.596 | 0.6 | 0.61 | 0.761 |
| phrase: found only over a border in some span: steps / steps of today | 0.935 | 0.927 | 0.919 | 0.917 | 0.922 | 1.157 |
| phrase: not in the data: steps / steps of today | 0.611 | 0.614 | 0.619 | 0.624 | 0.635 | 0.607 |
| phrase: over a cut, one word changed (new in step 1b): steps / steps of today | 0.594 | 0.601 | 0.606 | 0.613 | 0.623 | 0.595 |
| phrase: three words from three texts (new in step 1c): steps / steps of today | 0.615 | 0.621 | 0.626 | 0.631 | 0.642 | 0.615 |
| 1f: 5 positions over a seam: tests of the words that a stitch does not hold | 15 | 0 | 0 | 0 | 0 | 0 |
| 1f: 6 positions over a seam: tests of the words that a stitch does not hold | 24 | 8 | 0 | 0 | 0 | 96 |
| 1f: 7 positions over a seam: tests of the words that a stitch does not hold | 30 | 20 | 8 | 0 | 0 | 84 |
| 1f: 8 positions over a seam: tests of the words that a stitch does not hold | 35 | 25 | 18 | 6 | 0 | 95 |
| 1f: 9 positions over a seam: tests of the words that a stitch does not hold | 42 | 30 | 18 | 12 | 0 | 87 |
| 1f: 9 positions over a seam, the first or the last word changed: tests of the words that a stitch does not hold | 22 | 13 | 11 | 8 | 0 | 73 |
| 1f: over a seam that an earlier span of the trace has: tests of the words that a stitch does not hold | 0 | 0 | 0 | 0 | 0 | 0 |
| 1e: eight words before a seam and one after: the 50 newest spans, time / time today (busy machine) | - | - | - | - | - | - |
| 1e: one word before a seam and eight after: the 50 newest spans, time / time today (busy machine) | - | - | - | - | - | - |
| 1e: over a seam of two pieces whose numbers follow each other: the 50 newest spans, time / time today (busy machine) | - | - | - | - | - | - |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words: the 50 newest spans, time / time today (busy machine) | - | - | - | - | - | - |
| 1f: 5 positions over a seam: the 50 newest spans, time / time today (busy machine) | 0.99 | 0.87 | 0.87 | 0.84 | 0.84 | 0.82 |
| 1f: 6 positions over a seam: the 50 newest spans, time / time today (busy machine) | 1.14 | 1.02 | 0.84 | 0.91 | 0.88 | 1.19 |
| 1f: 7 positions over a seam: the 50 newest spans, time / time today (busy machine) | 1.11 | 1.12 | 1 | 0.91 | 0.87 | 0.82 |
| 1f: 8 positions over a seam: the 50 newest spans, time / time today (busy machine) | 1.28 | 1.22 | 1.17 | 0.98 | 0.89 | 1.13 |
| 1f: 9 positions over a seam: the 50 newest spans, time / time today (busy machine) | 1.3 | 1.23 | 1.36 | 1.22 | 0.85 | 1.26 |
| 1f: 9 positions over a seam, the first or the last word changed: the 50 newest spans, time / time today (busy machine) | 1.11 | 1.19 | 1.27 | 1.05 | 0.68 | 1.31 |
| 1f: over a seam that an earlier span of the trace has: the 50 newest spans, time / time today (busy machine) | 0.9 | 0.87 | 0.92 | 0.84 | 0.82 | 0.91 |
| phrase: every match inside a piece or inline: the 50 newest spans, time / time today (busy machine) | 0.93 | 0.9 | 0.92 | 0.9 | 0.89 | 1.12 |
| phrase: found only over a border in some span: the 50 newest spans, time / time today (busy machine) | 1.18 | 1.12 | 1.22 | 1.12 | 1.18 | 1.16 |
| phrase: not in the data: the 50 newest spans, time / time today (busy machine) | 0.84 | 0.78 | 0.81 | 0.78 | 0.81 | 0.77 |
| phrase: over a cut, one word changed (new in step 1b): the 50 newest spans, time / time today (busy machine) | 0.83 | 0.77 | 0.82 | 0.78 | 0.83 | 0.82 |
| phrase: three words from three texts (new in step 1c): the 50 newest spans, time / time today (busy machine) | 0.83 | 0.81 | 0.8 | 0.84 | 0.75 | 0.82 |
| 1e: eight words before a seam and one after: the count, time / time today (busy machine) | - | - | - | - | - | - |
| 1e: one word before a seam and eight after: the count, time / time today (busy machine) | - | - | - | - | - | - |
| 1e: over a seam of two pieces whose numbers follow each other: the count, time / time today (busy machine) | - | - | - | - | - | - |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words: the count, time / time today (busy machine) | - | - | - | - | - | - |
| 1f: 5 positions over a seam: the count, time / time today (busy machine) | 0.93 | 0.7 | 0.68 | 0.71 | 0.69 | 0.71 |
| 1f: 6 positions over a seam: the count, time / time today (busy machine) | 1.2 | 1.01 | 0.67 | 0.64 | 0.68 | 1.42 |
| 1f: 7 positions over a seam: the count, time / time today (busy machine) | 1.29 | 1.32 | 1.12 | 0.73 | 0.76 | 1.44 |
| 1f: 8 positions over a seam: the count, time / time today (busy machine) | 1.29 | 1.5 | 1.29 | 1.07 | 0.77 | 1.57 |
| 1f: 9 positions over a seam: the count, time / time today (busy machine) | 1.27 | 1.5 | 1.53 | 1.29 | 0.73 | 1.28 |
| 1f: 9 positions over a seam, the first or the last word changed: the count, time / time today (busy machine) | 1.26 | 1.25 | 1.27 | 1.21 | 0.68 | 1.38 |
| 1f: over a seam that an earlier span of the trace has: the count, time / time today (busy machine) | 0.66 | 0.7 | 0.71 | 0.65 | 0.78 | 0.62 |
| phrase: every match inside a piece or inline: the count, time / time today (busy machine) | 0.76 | 0.76 | 0.68 | 0.71 | 0.72 | 0.82 |
| phrase: found only over a border in some span: the count, time / time today (busy machine) | 1.49 | 1.29 | 1.3 | 1.24 | 1.25 | 1.4 |
| phrase: not in the data: the count, time / time today (busy machine) | 0.78 | 0.7 | 0.77 | 0.68 | 0.72 | 0.62 |
| phrase: over a cut, one word changed (new in step 1b): the count, time / time today (busy machine) | 0.67 | 0.74 | 0.82 | 0.72 | 0.68 | 0.76 |
| phrase: three words from three texts (new in step 1c): the count, time / time today (busy machine) | 0.64 | 0.68 | 0.7 | 0.63 | 0.65 | 0.69 |

## 5. The size of a stitch on `real-lmcache-new` (bench/magpie/pieces1f-stitch.sh)

Each column is an index of its own, with the rule of section 1 but for the size of a stitch. The last column is the index of step 1e with a stitch of 4 positions for every seam and the search of step 1e (F57 named this case with no file). **The clocks are of a busy machine: NOT timed results.**

| | 3 positions | 4 positions | 5 positions | 6 positions | 8 positions | 4 positions, EVERY seam, search of step 1e |
|---|---|---|---|---|---|---|
| store bytes / raw bytes (zstd 9, 1 MB) | 0.3411 | 0.3416 | 0.3421 | 0.3425 | 0.3433 | 0.3429 |
| stitches, % of raw | 0.19 | 0.23 | 0.28 | 0.32 | 0.40 | 0.30 |
| wrong answers + wrong counts | 0 | 0 | 0 | 0 | 0 | 0 |
| 1e: eight words before a seam and one after: steps / steps of today | 0.441 | 0.453 | 0.456 | 0.459 | 0.353 | 1.757 |
| 1e: one word before a seam and eight after: steps / steps of today | 0.479 | 0.481 | 0.484 | 0.485 | 0.272 | 1.761 |
| 1e: over a seam of two pieces whose numbers follow each other: steps / steps of today | 0.262 | 0.262 | 0.263 | 0.263 | 0.263 | 0.329 |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words: steps / steps of today | 0.482 | 0.482 | 0.482 | 0.483 | 0.483 | 0.48 |
| 1f: 5 positions over a seam: steps / steps of today | 0.618 | 0.538 | 0.538 | 0.539 | 0.54 | 0.348 |
| 1f: 6 positions over a seam: steps / steps of today | 0.55 | 0.363 | 0.318 | 0.318 | 0.32 | 1.225 |
| 1f: 7 positions over a seam: steps / steps of today | 0.57 | 0.389 | 0.379 | 0.281 | 0.282 | 1.575 |
| 1f: 8 positions over a seam: steps / steps of today | 0.729 | 0.601 | 0.596 | 0.45 | 0.269 | 2.068 |
| 1f: 9 positions over a seam: steps / steps of today | 0.553 | 0.476 | 0.486 | 0.454 | 0.411 | 1.775 |
| 1f: 9 positions over a seam, the first or the last word changed: steps / steps of today | 0.289 | 0.295 | 0.324 | 0.318 | 0.193 | 1.577 |
| 1f: over a seam that an earlier span of the trace has: steps / steps of today | 0.352 | 0.352 | 0.353 | 0.354 | 0.355 | 0.402 |
| phrase: every match inside a piece or inline: steps / steps of today | 0.714 | 0.714 | 0.714 | 0.716 | 0.716 | 1.004 |
| phrase: found only over a border in some span: steps / steps of today | 0.817 | 0.815 | 0.815 | 0.814 | 0.815 | 1.127 |
| phrase: not in the data: steps / steps of today | 0.153 | 0.153 | 0.153 | 0.153 | 0.155 | 0.153 |
| phrase: over a cut, one word changed (new in step 1b): steps / steps of today | 0.404 | 0.404 | 0.404 | 0.405 | 0.405 | 0.403 |
| phrase: some matches over a border: steps / steps of today | 0.423 | 0.421 | 0.422 | 0.422 | 0.422 | 0.427 |
| phrase: three words from three texts (new in step 1c): steps / steps of today | 0.528 | 0.529 | 0.529 | 0.53 | 0.53 | 0.52 |
| 1f: 5 positions over a seam: tests of the words that a stitch does not hold | 719 | 0 | 0 | 0 | 0 | 0 |
| 1f: 6 positions over a seam: tests of the words that a stitch does not hold | 1,289 | 692 | 0 | 0 | 0 | 3,542 |
| 1f: 7 positions over a seam: tests of the words that a stitch does not hold | 2,229 | 1,603 | 1,160 | 0 | 0 | 3,509 |
| 1f: 8 positions over a seam: tests of the words that a stitch does not hold | 2,942 | 1,748 | 1,733 | 1,020 | 0 | 1,985 |
| 1f: 9 positions over a seam: tests of the words that a stitch does not hold | 2,465 | 1,886 | 1,306 | 147 | 0 | 2,379 |
| 1f: 9 positions over a seam, the first or the last word changed: tests of the words that a stitch does not hold | 1,196 | 1,190 | 1,189 | 1,137 | 0 | 1,777 |
| 1f: over a seam that an earlier span of the trace has: tests of the words that a stitch does not hold | 0 | 0 | 0 | 0 | 0 | 0 |
| 1e: eight words before a seam and one after: the 50 newest spans, time / time today (busy machine) | - | - | - | - | - | - |
| 1e: one word before a seam and eight after: the 50 newest spans, time / time today (busy machine) | - | - | - | - | - | - |
| 1e: over a seam of two pieces whose numbers follow each other: the 50 newest spans, time / time today (busy machine) | - | - | - | - | - | - |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words: the 50 newest spans, time / time today (busy machine) | - | - | - | - | - | - |
| 1f: 5 positions over a seam: the 50 newest spans, time / time today (busy machine) | 1.21 | 1.16 | 1.04 | 1.19 | 1.05 | 0.95 |
| 1f: 6 positions over a seam: the 50 newest spans, time / time today (busy machine) | 1.38 | 1.1 | 0.92 | 0.91 | 1.01 | 2.06 |
| 1f: 7 positions over a seam: the 50 newest spans, time / time today (busy machine) | 1.48 | 1.32 | 1.28 | 1.05 | 0.86 | 2.02 |
| 1f: 8 positions over a seam: the 50 newest spans, time / time today (busy machine) | 1.59 | 1.58 | 1.42 | 1.19 | 0.97 | 1.91 |
| 1f: 9 positions over a seam: the 50 newest spans, time / time today (busy machine) | 1.37 | 1.34 | 1.38 | 0.95 | 1 | 1.75 |
| 1f: 9 positions over a seam, the first or the last word changed: the 50 newest spans, time / time today (busy machine) | 2.26 | 2.67 | 2.53 | 2.39 | 0.88 | 4.34 |
| 1f: over a seam that an earlier span of the trace has: the 50 newest spans, time / time today (busy machine) | 1.05 | 1.08 | 1 | 1.34 | 1.01 | 0.99 |
| phrase: every match inside a piece or inline: the 50 newest spans, time / time today (busy machine) | 1.18 | 1.1 | 1.17 | 1.29 | 1.2 | 1.83 |
| phrase: found only over a border in some span: the 50 newest spans, time / time today (busy machine) | 1.14 | 1.17 | 1.06 | 1.07 | 1.07 | 1.59 |
| phrase: not in the data: the 50 newest spans, time / time today (busy machine) | 0.76 | 1.16 | 1.03 | 1.01 | 0.99 | 0.98 |
| phrase: over a cut, one word changed (new in step 1b): the 50 newest spans, time / time today (busy machine) | 1.04 | 1.1 | 0.96 | 1.01 | 1.15 | 1.18 |
| phrase: some matches over a border: the 50 newest spans, time / time today (busy machine) | 1.07 | 0.95 | 1.01 | 1.17 | 0.99 | 1.21 |
| phrase: three words from three texts (new in step 1c): the 50 newest spans, time / time today (busy machine) | 0.99 | 0.96 | 1 | 0.98 | 1 | 0.92 |
| 1e: eight words before a seam and one after: the count, time / time today (busy machine) | - | - | - | - | - | - |
| 1e: one word before a seam and eight after: the count, time / time today (busy machine) | - | - | - | - | - | - |
| 1e: over a seam of two pieces whose numbers follow each other: the count, time / time today (busy machine) | - | - | - | - | - | - |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words: the count, time / time today (busy machine) | - | - | - | - | - | - |
| 1f: 5 positions over a seam: the count, time / time today (busy machine) | 1.85 | 1.31 | 1.1 | 1.4 | 1.13 | 1.04 |
| 1f: 6 positions over a seam: the count, time / time today (busy machine) | 1.94 | 1.6 | 0.94 | 1.03 | 0.89 | 5.01 |
| 1f: 7 positions over a seam: the count, time / time today (busy machine) | 2.71 | 2.25 | 1.9 | 0.92 | 1.17 | 6 |
| 1f: 8 positions over a seam: the count, time / time today (busy machine) | 2.93 | 2.11 | 2.31 | 1.94 | 0.95 | 4.58 |
| 1f: 9 positions over a seam: the count, time / time today (busy machine) | 1.7 | 1.47 | 1.55 | 1.52 | 1.05 | 3.63 |
| 1f: 9 positions over a seam, the first or the last word changed: the count, time / time today (busy machine) | 2.32 | 2.84 | 3.04 | 2.98 | 0.79 | 5.9 |
| 1f: over a seam that an earlier span of the trace has: the count, time / time today (busy machine) | 1.03 | 1.36 | 1.01 | 1.11 | 1.04 | 1.21 |
| phrase: every match inside a piece or inline: the count, time / time today (busy machine) | 1.39 | 1.31 | 1.29 | 1.53 | 1.31 | 2.26 |
| phrase: found only over a border in some span: the count, time / time today (busy machine) | 1.16 | 1.28 | 1.12 | 1.2 | 1.19 | 1.92 |
| phrase: not in the data: the count, time / time today (busy machine) | 1.04 | 0.85 | 0.92 | 0.83 | 0.97 | 0.91 |
| phrase: over a cut, one word changed (new in step 1b): the count, time / time today (busy machine) | 0.96 | 0.96 | 1.08 | 1.18 | 1.2 | 0.97 |
| phrase: some matches over a border: the count, time / time today (busy machine) | 1.18 | 1.09 | 1 | 0.89 | 1.17 | 1.35 |
| phrase: three words from three texts (new in step 1c): the count, time / time today (busy machine) | 0.97 | 1.01 | 1.09 | 0.86 | 1.01 | 1 |

## 6. What the gap of 4,096 positions costs

Between two runs of own pieces of one text the index has a gap of 4,096 positions (`stay::GAP`; the schema of the store has the same number), so that no phrase matches across text that is not there. Every word after a gap has a position that is 4,096 larger, and Tantivy packs the positions of a word in blocks of 128 with the bits of the largest. Measured: the same index (a stitch of 8 positions for the first seam) with another gap (`PIECES_GAP=<positions>`), bytes only, every text read back. **A smaller gap is not a result of the design**: a phrase of that many positions or more would then not be exact (the store refuses a phrase of 4,096 positions or more for this reason). The numbers say what the limit of 4,096 costs.

| Data set | Gap, positions | A run under these bytes stays own text | Gaps | Store bytes / raw bytes (zstd 9, 1 MB) | Own text positions, % of raw | Texts that read back wrong + checks that stopped | From |
|---|---|---|---|---|---|---|---|
| heavy | 4,096 | 512 | 49,208 | 0.2462 | 4.25 | 0 | the run of section 1 |
| heavy | 64 | 512 | 49,208 | 0.2458 | 4.21 | 0 | `PIECES_GAP`: a measurement only |
| small | 4,096 | none | 13,683 | 0.4298 | 5.34 | 0 | a run of section 2 |
| small | 64 | none | 13,683 | 0.4197 | 4.34 | 0 | `PIECES_GAP`: a measurement only |
| real-swe-smith | 4,096 | 512 | 4,870 | 0.2921 | 10.48 | 0 | the run of section 1 |
| real-swe-smith | 1,024 | 512 | 4,870 | 0.2882 | 10.10 | 0 | `PIECES_GAP`: a measurement only |
| real-swe-smith | 512 | 512 | 4,870 | 0.2873 | 10.00 | 0 | `PIECES_GAP`: a measurement only |
| real-swe-smith | 64 | 512 | 4,870 | 0.2865 | 9.93 | 0 | `PIECES_GAP`: a measurement only |

## 7. Planted bugs (bench/magpie/pieces-planted1f.sh, on `dev`)

Each bug on five indexes: a (`dev`, a stitch of 4, runs under 512 bytes own), b (the first 120 spans, one segment for each span), g (`dev` with forks), k (a stitch of 8, every repeat a pointer), m (a stitch of 3). Needles with a wrong answer + with a wrong count, search of step 1f.

| Bug | Caught | a | b | g | k | m |
|---|---|---|---|---|---|---|
| none | must pass: passes | 0 + 0 | 0 + 0 | 0 + 0 | 0 + 0 | 0 + 0 |
| 1f-a-stitch-for-every-seam | must pass: passes | 0 + 0 | 0 + 0 | 0 + 0 | 0 + 0 | 0 + 0 |
| 1f-candidates-for-every-phrase | must pass: passes | 0 + 0 | 0 + 0 | 0 + 0 | 0 + 0 | 0 + 0 |
| 1f-word-always-the-union | must pass: passes | 0 + 0 | 0 + 0 | 0 + 0 | 0 + 0 | 0 + 0 |
| 1f-stitch-of-one-less | yes | 195 + 195 | 200 + 200 | 196 + 196 | 64 + 64 | 231 + 231 |
| 1f-no-stitch-after-a-pointer | yes | 287 + 287 | 218 + 218 | 327 + 327 | 235 + 235 | 287 + 287 |
| 1f-seam-places-up-to-the-stitch | yes | 83 + 83 | 72 + 72 | 72 + 72 | 0 + 0 | 103 + 103 |
| 1f-stitches-of-the-input-only | yes | 0 + 0 | 0 + 0 | 28 + 28 | 5 + 5 | 0 + 0 |
| 1f-no-test-outside-the-stitch | yes | 18 + 18 | 17 + 17 | 15 + 15 | 0 + 0 | 25 + 25 |
| 1f-no-test-after-the-stitch | yes | 6 + 6 | 12 + 12 | 4 + 4 | 0 + 0 | 11 + 11 |
| 1f-slots-from-the-start | yes | 194 + 194 | 182 + 182 | 179 + 179 | 103 + 103 | 218 + 218 |
| 1f-the-span-with-the-stitch-is-no-answer | yes | 225 + 225 | 207 + 207 | 243 + 243 | 264 + 264 | 225 + 225 |
| 1f-no-spans-of-a-seam | yes | 271 + 271 | 193 + 193 | 236 + 236 | 286 + 286 | 271 + 271 |
| 1f-a-seam-by-the-list-of-its-second-piece | yes | 0 + 0 | 0 + 0 | 10 + 10 | 0 + 0 | 0 + 0 |
| 1f-seams-of-the-span-s-segment | yes | 9 + 9 | 193 + 193 | 6 + 6 | 6 + 6 | 9 + 9 |
| 1f-word-length-of-the-own-list | yes | 0 + 7 | 0 + 20 | 0 + 8 | 0 + 11 | 0 + 7 |
| 1f-word-count-is-the-sum-of-its-lists | yes | 0 + 19 | 0 + 0 | 0 + 16 | 0 + 19 | 0 + 19 |
| 1f-inside-no-words-field | yes | 7 + 7 | 0 + 0 | 6 + 6 | 7 + 7 | 7 + 7 |
| 1f-inside-words-of-the-text-field-only | yes | 4 + 4 | 6 + 6 | 3 + 3 | 6 + 6 | 4 + 4 |

