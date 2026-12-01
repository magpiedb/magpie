# A new piece stays in the span that brings it (ANU-72, step 1d)

Made by `node bench/magpie/pieces-table1d.mjs` from `results/pieces-1d-*.json` (runs of `bench/magpie/pieces1d.sh`) and, for step 1b and W, from `results/pieces-1c-*-all.json`. One machine. Bytes and counts; **no time was measured**.
The index of step 1d is a throw-away Tantivy index (the store was not changed). "Today" is the control: the same program with every text on its span.

- **Step 1b**: every text of 256 bytes or more is kept as pieces, and a piece is a document of its own; every search goes from pieces to spans.
- **W** (step 1c): step 1b, and a span also has the words of its pieced texts in a list with span ids only; a word search reads span lists only.
- **Step 1d**: the cut is the same. A piece that is new in its trace and hour stays in the span that brings it: it is one value of `input` / `output`, stored and indexed with positions as today. A piece that an earlier span of the trace and hour holds is a pointer: the span has its number as a term (`r_piece`), and its words that are not in the span's own text of that field in the words list (`w_in`, `w_out`). There are no piece documents. A word search is `input:w OR output:w OR w_in:w OR w_out:w`. A phrase is the plain phrase query on the span's own text and, next to it, the search of the pointers (`bench/magpie/src/pieces/stay.rs`): it runs only in a segment where a span has a pointer.

## 1. Store bytes / raw bytes

A total is the span index plus the traces index of today's store of the same data (`disk-parts-*.json`, as the tables of steps 1 to 1c). The zstd 9 rows are not a second index: the stored documents of the index were written again with zstd 9 and 1 MB blocks through Tantivy's `StoreWriter`, and replace its `.store` files (checked against built indexes in `results/pieces-1c-TABLES.md`, section 7). "Today" is the control of the run of step 1d; step 1b and W are from the files of step 1c (their control has the same bytes or the cell says so). The last two columns are in points of raw (1 point = 0.01).

| Data set | Settings | Today | Step 1b | W | Step 1d | 1d - today, points | 1d - W, points |
|---|---|---|---|---|---|---|---|
| heavy | zstd 3, 16 KB blocks | 0.728 | 0.217 | 0.343 | **0.279** | -44.9 | -6.4 |
| heavy | zstd 9, 1 MB blocks | 0.424 | 0.177 | 0.304 | **0.243** | -18.1 | -6.1 |
| small | zstd 3, 16 KB blocks | 0.542 | 0.452 | 0.576 | **0.483** | -6.0 | -9.3 |
| small | zstd 9, 1 MB blocks | 0.457 | 0.397 | 0.521 | **0.430** | -2.7 | -9.1 |
| real-swe-smith | zstd 3, 16 KB blocks | 0.437 | 0.350 | 0.406 | **0.356** | -8.0 | -5.0 |
| real-swe-smith | zstd 9, 1 MB blocks | 0.332 | 0.279 | 0.335 | **0.291** | -4.1 | -4.5 |
| real-wildchat | zstd 3, 16 KB blocks | 0.719 | 0.697 | 0.810 | **0.688** | -3.1 | -12.2 |
| real-wildchat | zstd 9, 1 MB blocks | 0.618 | 0.608 | 0.721 | **0.604** | -1.4 | -11.8 |
| real-lmcache-new | zstd 3, 16 KB blocks | 0.501 | 0.443 | 0.509 | **0.441** | -6.0 | -6.7 |
| real-lmcache-new | zstd 9, 1 MB blocks | 0.373 | 0.332 | 0.397 | **0.342** | -3.2 | -5.5 |
| real-lmcache | zstd 3, 16 KB blocks | 0.494 | 0.037 | 0.059 | **0.049** | -44.5 | -1.1 |
| real-lmcache | zstd 9, 1 MB blocks | 0.268 | 0.028 | 0.051 | **0.041** | -22.8 | -1.0 |
| real-swe-smith-full-history | zstd 3, 16 KB blocks | 0.430 | 0.041 | 0.065 | **0.057** | -37.3 | -0.8 |
| real-swe-smith-full-history | zstd 9, 1 MB blocks | 0.247 | 0.033 | 0.057 | **0.050** | -19.8 | -0.7 |

The aim of step 1d: within 1 point of today on the four data sets with few repeats (`small`, `real-swe-smith`, `real-wildchat`, `real-lmcache-new`), and close to W on the three others.

## 2. The span index by part, % of the raw bytes

Zstd 3 and 16 KB blocks, as built; "stored, zstd 9" is the stored documents written again with zstd 9 and 1 MB blocks. "Text index": the lists, positions and word lists of `input` and `output` (today: all text; W: only the texts that are not cut; step 1d: the new pieces and the texts that are not cut). "Pieces" (W only): the index of the piece documents (`p_text`). "Words fields": `w_in`, `w_out`. "Recipes": `r_in`, `r_out`. "Search fields": W: `p_num`, `p_len`, `p_trace`, `r_piece`; step 1d: the piece tables (`o_in`, `o_out`, `p_first`) and `r_piece`. "Rest": the other fields of a span, file ends.

### heavy

| Index | Stored | Stored, zstd 9 | Text index: lists | Text index: positions | Text index: word lists | Pieces | Words fields | Recipes | Search fields | Rest | Sum |
|---|---|---|---|---|---|---|---|---|---|---|---|
| today | 42.05 | 11.61 | 12.12 | 18.14 | 0.24 | - | - | - | - | 0.21 | 72.77 |
| W (step 1c) | 12.51 | 8.53 | 0.03 | 0.01 | 0.05 | 8.14 | 12.62 | 0.05 | 0.25 | 0.62 | 34.29 |
| **step 1d** | 12.02 | 8.41 | 4.29 | 4.25 | 0.22 | - | 6.59 | 0.05 | 0.23 | 0.21 | 27.86 |

### small

| Index | Stored | Stored, zstd 9 | Text index: lists | Text index: positions | Text index: word lists | Pieces | Words fields | Recipes | Search fields | Rest | Sum |
|---|---|---|---|---|---|---|---|---|---|---|---|
| today | 23.17 | 14.66 | 14.41 | 8.79 | 0.25 | - | - | - | - | 5.89 | 52.51 |
| W (step 1c) | 19.95 | 14.47 | 2.32 | 0.73 | 0.22 | 11.38 | 12.38 | 0.41 | 0.75 | 7.76 | 55.90 |
| **step 1d** | 19.27 | 14.00 | 9.23 | 5.34 | 0.25 | - | 5.52 | 0.38 | 0.67 | 5.89 | 46.56 |

### real-swe-smith

| Index | Stored | Stored, zstd 9 | Text index: lists | Text index: positions | Text index: word lists | Pieces | Words fields | Recipes | Search fields | Rest | Sum |
|---|---|---|---|---|---|---|---|---|---|---|---|
| today | 18.72 | 8.21 | 7.10 | 14.88 | 0.60 | - | - | - | - | 2.24 | 43.53 |
| W (step 1c) | 15.45 | 8.32 | 0.54 | 0.28 | 0.05 | 14.51 | 5.59 | 0.17 | 0.49 | 3.42 | 40.50 |
| **step 1d** | 14.67 | 8.08 | 5.37 | 10.62 | 0.45 | - | 1.55 | 0.15 | 0.45 | 2.24 | 35.50 |

### real-wildchat

| Index | Stored | Stored, zstd 9 | Text index: lists | Text index: positions | Text index: word lists | Pieces | Words fields | Recipes | Search fields | Rest | Sum |
|---|---|---|---|---|---|---|---|---|---|---|---|
| today | 31.77 | 21.72 | 13.52 | 17.14 | 2.11 | - | - | - | - | 4.59 | 69.14 |
| W (step 1c) | 30.87 | 22.04 | 1.40 | 0.61 | 0.37 | 26.39 | 11.34 | 0.23 | 0.79 | 6.30 | 78.29 |
| **step 1d** | 30.05 | 21.65 | 11.79 | 14.56 | 2.10 | - | 2.27 | 0.20 | 0.51 | 4.59 | 66.08 |

### real-lmcache-new

| Index | Stored | Stored, zstd 9 | Text index: lists | Text index: positions | Text index: word lists | Pieces | Words fields | Recipes | Search fields | Rest | Sum |
|---|---|---|---|---|---|---|---|---|---|---|---|
| today | 21.73 | 8.92 | 7.28 | 17.35 | 1.52 | - | - | - | - | 2.08 | 49.95 |
| W (step 1c) | 20.15 | 8.99 | 0.48 | 0.27 | 0.14 | 18.86 | 6.53 | 0.17 | 0.58 | 3.49 | 50.66 |
| **step 1d** | 18.58 | 8.65 | 5.93 | 13.97 | 1.23 | - | 1.55 | 0.15 | 0.44 | 2.08 | 43.92 |

### real-lmcache

| Index | Stored | Stored, zstd 9 | Text index: lists | Text index: positions | Text index: word lists | Pieces | Words fields | Recipes | Search fields | Rest | Sum |
|---|---|---|---|---|---|---|---|---|---|---|---|
| today | 25.49 | 2.98 | 2.20 | 21.35 | 0.16 | - | - | - | - | 0.15 | 49.34 |
| W (step 1c) | 1.55 | 0.67 | 0.03 | 0.02 | 0.01 | 1.58 | 2.27 | 0.08 | 0.13 | 0.26 | 5.92 |
| **step 1d** | 1.43 | 0.64 | 0.48 | 1.18 | 0.12 | - | 1.27 | 0.08 | 0.13 | 0.15 | 4.84 |

### real-swe-smith-full-history

| Index | Stored | Stored, zstd 9 | Text index: lists | Text index: positions | Text index: word lists | Pieces | Words fields | Recipes | Search fields | Rest | Sum |
|---|---|---|---|---|---|---|---|---|---|---|---|
| today | 20.67 | 2.38 | 2.87 | 19.11 | 0.14 | - | - | - | - | 0.22 | 43.00 |
| W (step 1c) | 1.67 | 0.85 | 0.05 | 0.03 | 0.01 | 1.74 | 2.38 | 0.12 | 0.14 | 0.35 | 6.49 |
| **step 1d** | 1.58 | 0.83 | 0.62 | 1.32 | 0.10 | - | 1.61 | 0.12 | 0.15 | 0.22 | 5.71 |

The new fields of step 1d alone, in bytes and in % of raw:

| Data set | Piece tables (`o_in`, `o_out`, `p_first`) | Pointer terms (`r_piece`) | Recipes | Words fields | End marks and gap marks (inside the text index) | All, % of raw |
|---|---|---|---|---|---|---|
| heavy | 2,063,158 (0.04) | 8,909,728 (0.19) | 2,288,989 (0.05) | 313,345,582 (6.59) | 105,328 (0.00) | 6.87 |
| small | 3,254,940 (0.29) | 4,379,419 (0.39) | 4,346,765 (0.38) | 62,513,045 (5.52) | 39,310 (0.00) | 6.58 |
| real-swe-smith | 2,260,828 (0.19) | 3,086,236 (0.26) | 1,820,297 (0.15) | 18,494,416 (1.55) | 27,024 (0.00) | 2.15 |
| real-wildchat | 2,536,215 (0.28) | 2,092,341 (0.23) | 1,839,066 (0.20) | 20,456,229 (2.27) | 6,202 (0.00) | 2.99 |
| real-lmcache-new | 397,999 (0.22) | 379,160 (0.21) | 268,263 (0.15) | 2,762,251 (1.55) | 4,387 (0.00) | 2.14 |
| real-lmcache | 519,617 (0.02) | 2,884,865 (0.11) | 2,074,367 (0.08) | 32,011,472 (1.27) | 17,117 (0.00) | 1.49 |
| real-swe-smith-full-history | 2,889,240 (0.02) | 15,011,446 (0.12) | 14,261,367 (0.12) | 193,498,793 (1.61) | 110,891 (0.00) | 1.88 |

## 3. New pieces and pointers

"Pointer share": the share of the bytes of the texts that are cut that a pointer stands for (the repeat share of steps 1 to 1c). "Pieces pointed to": the new pieces that some span names as a pointer. "Spans that step 1 reads": the spans with a pointer or with a piece that is pointed to; the search of the pointers reads the rarest word of a phrase only in these. "Gaps": places where pointer pieces are between two runs of new pieces of one text.

| Data set | Spans | Texts cut | New pieces | Pointers named | Pointer share | Pieces pointed to | Texts with a pointer | Spans that step 1 reads | Gaps | Words in the words fields | Segments / with a pointer |
|---|---|---|---|---|---|---|---|---|---|---|---|
| heavy | 126,502 | 194,181 | 1,050,937 | 3,066,767 | 74.4% | 789,116 (75.09%) | 61,356 | 118,968 (94.04%) | 49,412 | 280,797,111 | 8 / 8 |
| small | 809,982 | 914,622 | 974,502 | 828,731 | 47.4% | 370,064 (37.97%) | 339,030 | 440,642 (54.40%) | 13,683 | 37,374,518 | 2 / 2 |
| real-swe-smith | 341,370 | 382,268 | 674,847 | 372,753 | 34.0% | 300,935 (44.59%) | 131,229 | 194,780 (57.06%) | 8,883 | 11,708,262 | 2 / 2 |
| real-wildchat | 454,445 | 501,323 | 800,002 | 177,992 | 18.3% | 173,353 (21.67%) | 99,405 | 165,221 (36.36%) | 1,728 | 8,752,300 | 2 / 2 |
| real-lmcache-new | 48,034 | 62,725 | 121,737 | 39,697 | 24.4% | 34,271 (28.15%) | 14,271 | 22,773 (47.41%) | 1,464 | 1,334,671 | 1 / 1 |
| real-lmcache | 48,034 | 67,274 | 136,787 | 2,186,696 | 94.5% | 94,915 (69.39%) | 29,166 | 36,271 (75.51%) | 6,075 | 45,353,980 | 4 / 4 |
| real-swe-smith-full-history | 341,370 | 427,551 | 788,471 | 11,294,910 | 93.6% | 546,029 (69.25%) | 221,798 | 269,139 (78.84%) | 40,318 | 196,233,119 | 19 / 19 |

## 4. Reading one span's text back

Every text of every span was built again from the index and compared with the file. "Other span documents": the documents of other spans that hold a piece of the span (its own document is not counted). No times. With step 1b a span reads one document for each piece it names; here a span reads one document for each OWNER.

| Data set | Spans read | Texts that differ | Pieces not found | Owner not of the same trace and hour | Pieces named | Pointer pieces read | Other span documents: median | p90 | p99 | max | mean | Spans that need none |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| heavy | 126,502 | 0 | 0 | 0 | 4,117,704 | 3,066,767 | 0 | 11 | 19 | 27 | 3.39 | 66,049 (52.21%) |
| small | 809,982 | 0 | 0 | 0 | 1,803,233 | 828,731 | 0 | 3 | 5 | 10 | 0.83 | 482,423 (59.56%) |
| real-swe-smith | 341,370 | 0 | 0 | 0 | 1,047,600 | 370,331 | 0 | 1 | 3 | 12 | 0.45 | 218,367 (63.97%) |
| real-wildchat | 454,445 | 0 | 0 | 0 | 977,994 | 177,497 | 0 | 1 | 1 | 4 | 0.19 | 368,275 (81.04%) |
| real-lmcache-new | 48,034 | 0 | 0 | 0 | 161,434 | 39,374 | 0 | 1 | 2 | 21 | 0.33 | 34,437 (71.69%) |
| real-lmcache | 48,034 | 0 | 0 | 0 | 2,323,483 | 2,186,294 | 2 | 44 | 65 | 82 | 13.75 | 19,884 (41.40%) |
| real-swe-smith-full-history | 341,370 | 0 | 0 | 0 | 12,083,381 | 11,291,096 | 2 | 42 | 90 | 148 | 13.76 | 131,751 (38.59%) |

## 5. Counted steps of a search, and look-ups of a word in a word list

Steps = list entries + positions + words of word lists walked + column values of pieces + trace list entries + piece list entries + scan list entries + recipe values, summed over the needles of a kind (the rule is at the top of `bench/magpie/src/pieces/join.rs`). A look-up of a word in a word list is not a step: it is a column of its own (F51: a count without it misled us). "1b" and "W": the configs `new` and `w` of `results/pieces-1c-*-all.json`, on the same needles (the cell says when the kind has another number of needles there). The kinds that start with `1d:` are new. Two bit sets that a reader of step 1d makes once (the pieces pointed to, the spans that step 1 reads) are not counted. **A step is not a time.**

### heavy

561 needles. Segments: 8, with a pointer: 8.

| Kind of needle | Needles | Steps today | Steps: 1b | Steps: W | Steps: 1d | 1d: needles where the pointer search ran no step | Look-ups today | Look-ups: 1b | Look-ups: W | Look-ups: 1d |
|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 21 | 92 | x2.37 | x1.00 | **x1.00** | 21 | 336 | 567 | 672 | **672** |
| word: common (0.1% to 50%) | 24 | 393,215 | x2.10 | x1.00 | **x1.00** | 24 | 384 | 140,240 | 768 | **768** |
| word: in most spans (50% or more) | 7 | 1,069,282 | x6.19 | x1.00 | **x1.00** | 7 | 112 | 224 | 224 | **224** |
| two words | 15 | 906,827 | x3.47 | x1.00 | **x1.00** | 15 | 480 | 334,227 | 960 | **960** |
| letters inside a word | 7 | 12,761,429 | x0.75 | x1.12 | **x1.31** | 7 | 0 | 217,745 | 0 | **0** |
| phrase: every match inside a piece or inline | 88 | 20,731,816 | x0.11 | x0.11 | **x0.29** | 0 | 5,752 | 27,436 | 27,436 | **24,891** |
| phrase: found only over a border in some span | 89 | 8,475,110 | x0.10 | x0.10 | **x0.28** | 0 | 22,880 | 44,107 | 44,107 | **55,261** |
| phrase: not in the data | 45 | 971,061 | x0.42 | x0.42 | **x1.03** | 0 | 2,784 | 12,399 | 12,399 | **9,933** |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 1,542,453 | x0.24 | x0.24 | **x0.59** | 0 | 2,560 | 10,346 | 10,346 | **8,975** |
| phrase: three words from three texts (new in step 1c) | 40 | 10,135,231 | x0.06 | x0.06 | **x0.16** | 0 | 1,904 | 11,539 | 11,539 | **9,093** |
| 1d: from a pointer piece into an own piece | 30 | 1,624,467 | - | - | **x0.42** | 0 | 1,816 | - | - | **6,809** |
| 1d: from an own piece into a pointer piece | 30 | 2,530,048 | - | - | **x0.27** | 0 | 1,920 | - | - | **6,909** |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 30 | 176,962 | - | - | **x1.89** | 0 | 14,216 | - | - | **35,140** |
| 1d: over the border of two pointer pieces | 30 | 1,383,536 | - | - | **x0.52** | 0 | 1,904 | - | - | **6,556** |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 30 | 1,986,211 | - | - | **x3.31** | 0 | 1,680 | - | - | **164,136** |
| 1d: three words from inside a pointer piece | 30 | 1,922,982 | - | - | **x0.52** | 0 | 1,440 | - | - | **5,155** |

### small

563 needles. Segments: 2, with a pointer: 2.

| Kind of needle | Needles | Steps today | Steps: 1b | Steps: W | Steps: 1d | 1d: needles where the pointer search ran no step | Look-ups today | Look-ups: 1b | Look-ups: W | Look-ups: 1d |
|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 19 | 11,106 | x1.97 | x1.00 | **x1.00** | 19 | 76 | 5,518 | 152 | **152** |
| word: common (0.1% to 50%) | 38 | 2,632,691 | x2.28 | x1.00 | **x1.00** | 38 | 152 | 1,351,478 | 304 | **304** |
| word: in most spans (50% or more) | 2 | 1,329,116 | x2.40 | x1.00 | **x1.00** | 2 | 8 | 704,122 | 16 | **16** |
| two words | 15 | 1,121,582 | x2.73 | x1.00 | **x1.00** | 15 | 120 | 734,929 | 240 | **240** |
| letters inside a word | 7 | 2,906,995 | x1.58 | x1.58 | **x1.57** | 7 | 0 | 464,755 | 0 | **0** |
| phrase: every match inside a piece or inline | 103 | 260,285 | x1.28 | x1.28 | **x1.78** | 0 | 1,658 | 6,133 | 6,133 | **5,306** |
| phrase: found only over a border in some span | 72 | 132,072 | x1.36 | x1.36 | **x1.85** | 0 | 4,404 | 15,129 | 15,129 | **13,051** |
| phrase: not in the data | 42 | 109,383 | x1.34 | x1.34 | **x1.88** | 0 | 642 | 2,160 | 2,160 | **1,967** |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 77,594 | x1.40 | x1.40 | **x1.95** | 0 | 632 | 2,156 | 2,156 | **1,964** |
| phrase: three words from three texts (new in step 1c) | 40 | 71,117 | x1.37 | x1.37 | **x1.96** | 0 | 480 | 2,008 | 2,008 | **1,720** |
| 1d: from a pointer piece into an own piece | 30 | 168,592 | - | - | **x1.46** | 0 | 476 | - | - | **2,179** |
| 1d: from an own piece into a pointer piece | 30 | 58,108 | - | - | **x1.95** | 0 | 480 | - | - | **1,621** |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 30 | 31,272 | - | - | **x1.96** | 0 | 4,784 | - | - | **13,034** |
| 1d: over the border of two pointer pieces | 30 | 64,524 | - | - | **x1.93** | 0 | 478 | - | - | **1,817** |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 30 | 77,753 | - | - | **x2.17** | 0 | 420 | - | - | **1,748** |
| 1d: three words from inside a pointer piece | 30 | 94,227 | - | - | **x1.99** | 0 | 348 | - | - | **1,386** |

### real-swe-smith

570 needles. Segments: 2, with a pointer: 2.

| Kind of needle | Needles | Steps today | Steps: 1b | Steps: W | Steps: 1d | 1d: needles where the pointer search ran no step | Look-ups today | Look-ups: 1b | Look-ups: W | Look-ups: 1d |
|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 27 | 3,368 | x2.95 | x1.00 | **x1.00** | 27 | 108 | 2,952 | 216 | **216** |
| word: common (0.1% to 50%) | 30 | 1,059,862 | x3.42 | x1.00 | **x1.00** | 30 | 120 | 1,025,977 | 240 | **240** |
| word: in most spans (50% or more) | 6 | 2,463,768 | x2.61 | x1.00 | **x1.00** | 6 | 24 | 1,717,416 | 48 | **48** |
| two words | 15 | 3,818,104 | x2.66 | x1.00 | **x1.00** | 15 | 120 | 2,618,621 | 240 | **240** |
| letters inside a word | 6 | 3,412,419 | x0.79 | x1.08 | **x1.25** | 6 | 0 | 216,714 | 0 | **0** |
| phrase: every match inside a piece or inline | 76 | 18,797,278 | x1.39 | x1.39 | **x1.70** | 0 | 1,224 | 503,392 | 503,392 | **66,077** |
| phrase: some matches over a border | 15 | 1,567,260 | x1.20 | x1.20 | **x1.81** | 0 | 200 | 15,063 | 15,063 | **5,361** |
| phrase: found only over a border in some span | 87 | 19,769,562 | x1.16 | x1.16 | **x1.49** | 0 | 5,864 | 421,481 | 421,481 | **68,778** |
| phrase: not in the data | 43 | 9,673,163 | x1.15 | x1.15 | **x1.45** | 0 | 680 | 18,307 | 18,307 | **10,410** |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 2,453,313 | x1.08 | x1.08 | **x1.81** | 0 | 636 | 3,619 | 3,619 | **4,054** |
| phrase: three words from three texts (new in step 1c) | 40 | 8,313,363 | x1.27 | x1.27 | **x2.03** | 0 | 480 | 6,373 | 6,373 | **13,243** |
| 1d: from a pointer piece into an own piece | 30 | 2,080,605 | - | - | **x1.86** | 0 | 476 | - | - | **6,800** |
| 1d: from an own piece into a pointer piece | 30 | 2,042,948 | - | - | **x1.86** | 0 | 466 | - | - | **6,830** |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 30 | 1,109,605 | - | - | **x1.35** | 0 | 5,454 | - | - | **15,668** |
| 1d: over the border of two pointer pieces | 30 | 1,829,905 | - | - | **x1.85** | 0 | 468 | - | - | **14,930** |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 30 | 1,883,590 | - | - | **x1.80** | 0 | 480 | - | - | **5,997** |
| 1d: three words from inside a pointer piece | 30 | 6,424,826 | - | - | **x1.57** | 0 | 358 | - | - | **12,999** |

### real-wildchat

564 needles. Segments: 2, with a pointer: 2.

| Kind of needle | Needles | Steps today | Steps: 1b | Steps: W | Steps: 1d | 1d: needles where the pointer search ran no step | Look-ups today | Look-ups: 1b | Look-ups: W | Look-ups: 1d |
|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 25 | 2,766 | x2.89 | x1.00 | **x1.00** | 25 | 100 | 2,484 | 200 | **200** |
| word: common (0.1% to 50%) | 35 | 2,269,435 | x3.52 | x1.00 | **x1.00** | 35 | 140 | 2,366,433 | 280 | **280** |
| word: in most spans (50% or more) | 1 | 464,219 | x1.38 | x1.00 | **x1.00** | 1 | 4 | 85,387 | 8 | **8** |
| two words | 15 | 2,033,548 | x3.59 | x1.00 | **x1.00** | 15 | 120 | 2,176,468 | 240 | **240** |
| letters inside a word | 6 | 9,799,806 | x1.01 | x1.11 | **x1.33** | 6 | 0 | 385,481 | 0 | **0** |
| phrase: every match inside a piece or inline | 81 | 1,811,490 | x1.21 | x1.21 | **x1.41** | 0 | 1,333 | 9,651 | 9,651 | **5,315** |
| phrase: some matches over a border | 4 | 260,107 | x1.22 | x1.22 | **x1.26** | 0 | 52 | 1,814 | 1,814 | **468** |
| phrase: found only over a border in some span | 92 | 4,323,748 | x0.98 | x0.98 | **x1.17** | 0 | 4,453 | 35,157 | 35,157 | **20,599** |
| phrase: not in the data | 42 | 1,180,371 | x1.01 | x1.01 | **x1.21** | 0 | 627 | 3,936 | 3,936 | **2,737** |
| phrase: over a cut, one word changed (new in step 1b) | 38 | 1,018,081 | x0.99 | x0.99 | **x1.18** | 0 | 579 | 2,783 | 2,783 | **2,265** |
| phrase: three words from three texts (new in step 1c) | 40 | 2,700,315 | x0.93 | x0.93 | **x1.19** | 0 | 457 | 6,508 | 6,508 | **2,940** |
| 1d: from a pointer piece into an own piece | 30 | 480,460 | - | - | **x1.28** | 0 | 457 | - | - | **1,976** |
| 1d: from an own piece into a pointer piece | 30 | 206,702 | - | - | **x1.66** | 0 | 451 | - | - | **2,261** |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 30 | 21,440 | - | - | **x1.72** | 0 | 4,696 | - | - | **12,808** |
| 1d: over the border of two pointer pieces | 30 | 1,058,069 | - | - | **x1.09** | 0 | 464 | - | - | **3,599** |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 30 | 695,165 | - | - | **x1.24** | 0 | 447 | - | - | **1,912** |
| 1d: three words from inside a pointer piece | 30 | 1,929,847 | - | - | **x1.10** | 0 | 356 | - | - | **2,297** |

### real-lmcache-new

570 needles. Segments: 1, with a pointer: 1.

| Kind of needle | Needles | Steps today | Steps: 1b | Steps: W | Steps: 1d | 1d: needles where the pointer search ran no step | Look-ups today | Look-ups: 1b | Look-ups: W | Look-ups: 1d |
|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 28 | 401 | x2.71 | x1.00 | **x1.00** | 28 | 56 | 399 | 112 | **112** |
| word: common (0.1% to 50%) | 29 | 144,917 | x3.61 | x1.00 | **x1.00** | 29 | 58 | 154,986 | 116 | **116** |
| word: in most spans (50% or more) | 7 | 415,613 | x3.47 | x1.00 | **x1.00** | 7 | 14 | 423,370 | 28 | **28** |
| two words | 15 | 537,329 | x3.33 | x1.00 | **x1.00** | 15 | 60 | 505,444 | 120 | **120** |
| letters inside a word | 6 | 1,351,155 | x0.83 | x1.05 | **x1.21** | 6 | 0 | 106,754 | 0 | **0** |
| phrase: every match inside a piece or inline | 74 | 6,378,773 | x1.03 | x1.03 | **x1.52** | 0 | 632 | 204,318 | 204,318 | **46,821** |
| phrase: some matches over a border | 11 | 821,203 | x1.05 | x1.05 | **x1.29** | 0 | 80 | 8,811 | 8,811 | **1,592** |
| phrase: found only over a border in some span | 91 | 12,595,477 | x0.85 | x0.85 | **x1.92** | 0 | 3,018 | 114,547 | 114,547 | **27,615** |
| phrase: not in the data | 44 | 2,051,401 | x0.49 | x0.49 | **x1.18** | 0 | 348 | 2,233 | 2,233 | **1,168** |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 1,945,353 | x1.86 | x1.86 | **x1.92** | 0 | 320 | 23,841 | 23,841 | **2,959** |
| phrase: three words from three texts (new in step 1c) | 40 | 2,269,845 | x1.25 | x1.25 | **x1.73** | 0 | 240 | 19,299 | 19,299 | **1,679** |
| 1d: from a pointer piece into an own piece | 30 | 516,382 | - | - | **x3.44** | 0 | 240 | - | - | **4,707** |
| 1d: from an own piece into a pointer piece | 30 | 731,988 | - | - | **x2.24** | 0 | 238 | - | - | **2,356** |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 30 | 170,633 | - | - | **x1.88** | 0 | 2,630 | - | - | **7,369** |
| 1d: over the border of two pointer pieces | 30 | 830,436 | - | - | **x1.96** | 0 | 240 | - | - | **2,942** |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 30 | 1,569,690 | - | - | **x2.06** | 0 | 238 | - | - | **3,401** |
| 1d: three words from inside a pointer piece | 30 | 1,415,290 | - | - | **x1.69** | 0 | 180 | - | - | **9,406** |

### real-lmcache

569 needles. Segments: 4, with a pointer: 4.

| Kind of needle | Needles | Steps today | Steps: 1b | Steps: W | Steps: 1d | 1d: needles where the pointer search ran no step | Look-ups today | Look-ups: 1b | Look-ups: W | Look-ups: 1d |
|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 26 | 579 | x2.53 | x1.00 | **x1.00** | 26 | 208 | 456 | 416 | **416** |
| word: common (0.1% to 50%) | 31 | 143,175 | x3.00 | x1.00 | **x1.00** | 31 | 248 | 26,451 | 496 | **496** |
| word: in most spans (50% or more) | 7 | 409,852 | x4.11 | x1.00 | **x1.00** | 7 | 56 | 112 | 112 | **112** |
| two words | 15 | 877,203 | x4.07 | x1.00 | **x1.00** | 15 | 240 | 19,992 | 480 | **480** |
| letters inside a word | 6 | 2,793,694 | x0.71 | x1.04 | **x1.26** | 6 | 0 | 8,022 | 0 | **0** |
| phrase: every match inside a piece or inline | 75 | 209,053,611 | x0.03 | x0.03 | **x0.05** | 0 | 2,348 | 28,941 | 28,941 | **60,772** |
| phrase: some matches over a border | 15 | 53,926,562 | x0.20 | x0.20 | **x0.18** | 0 | 398 | 14,810 | 14,810 | **105,024** |
| phrase: found only over a border in some span | 85 | 1,151,656,672 | x0.05 | x0.05 | **x0.10** | 0 | 9,414 | 208,810 | 208,810 | **235,791** |
| phrase: not in the data | 46 | 115,681,251 | x0.08 | x0.08 | **x0.12** | 0 | 1,378 | 27,367 | 27,367 | **27,092** |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 120,409,486 | x0.06 | x0.06 | **x0.11** | 0 | 1,219 | 28,838 | 28,838 | **32,058** |
| phrase: three words from three texts (new in step 1c) | 40 | 99,499,249 | x0.02 | x0.02 | **x0.05** | 0 | 938 | 4,291 | 4,291 | **4,344** |
| 1d: from a pointer piece into an own piece | 28 | 134,078,831 | - | - | **x0.19** | 0 | 795 | - | - | **129,185** |
| 1d: from an own piece into a pointer piece | 30 | 56,830,320 | - | - | **x0.05** | 0 | 924 | - | - | **8,362** |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 30 | 99,528,599 | - | - | **x0.02** | 0 | 5,970 | - | - | **21,809** |
| 1d: over the border of two pointer pieces | 30 | 126,567,449 | - | - | **x0.23** | 0 | 911 | - | - | **117,834** |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 30 | 104,307,913 | - | - | **x0.08** | 0 | 908 | - | - | **14,498** |
| 1d: three words from inside a pointer piece | 30 | 87,904,750 | - | - | **x0.06** | 0 | 715 | - | - | **20,040** |

### real-swe-smith-full-history

573 needles. Segments: 19, with a pointer: 19.

| Kind of needle | Needles | Steps today | Steps: 1b | Steps: W | Steps: 1d | 1d: needles where the pointer search ran no step | Look-ups today | Look-ups: 1b | Look-ups: W | Look-ups: 1d |
|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 22 | 3,842 | x2.04 | x1.00 | **x1.00** | 22 | 836 | 1,630 | 1,672 | **1,672** |
| word: common (0.1% to 50%) | 35 | 1,083,973 | x3.25 | x1.00 | **x1.00** | 35 | 1,330 | 190,725 | 2,660 | **2,660** |
| word: in most spans (50% or more) | 7 | 3,089,780 | x3.80 | x1.00 | **x1.00** | 7 | 266 | 532 | 532 | **532** |
| two words | 15 | 6,031,134 | x4.05 | x1.00 | **x1.00** | 15 | 1,140 | 408,642 | 2,280 | **2,280** |
| letters inside a word | 6 | 8,892,072 | x1.18 | x1.08 | **x1.35** | 6 | 0 | 75,049 | 0 | **0** |
| phrase: every match inside a piece or inline | 70 | 572,829,992 | x0.03 | x0.03 | **x0.05** | 0 | 10,614 | 297,186 | 297,186 | **235,406** |
| phrase: some matches over a border | 21 | 217,284,068 | x0.08 | x0.08 | **x0.11** | 0 | 2,766 | 178,791 | 178,791 | **133,507** |
| phrase: found only over a border in some span | 88 | 839,425,564 | x0.08 | x0.08 | **x0.10** | 0 | 39,010 | 805,073 | 805,073 | **801,997** |
| phrase: not in the data | 44 | 151,105,833 | x0.04 | x0.04 | **x0.07** | 0 | 6,114 | 52,648 | 52,648 | **45,372** |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 183,658,896 | x0.03 | x0.03 | **x0.05** | 0 | 5,457 | 101,760 | 101,760 | **91,992** |
| phrase: three words from three texts (new in step 1c) | 40 | 337,640,454 | x0.06 | x0.06 | **x0.09** | 0 | 4,498 | 162,485 | 162,485 | **152,001** |
| 1d: from a pointer piece into an own piece | 30 | 344,482,610 | - | - | **x0.29** | 0 | 4,398 | - | - | **1,289,207** |
| 1d: from an own piece into a pointer piece | 30 | 144,164,038 | - | - | **x0.08** | 0 | 4,368 | - | - | **83,453** |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 30 | 54,200,947 | - | - | **x0.01** | 0 | 44,877 | - | - | **107,808** |
| 1d: over the border of two pointer pieces | 30 | 260,376,693 | - | - | **x0.24** | 0 | 4,459 | - | - | **778,857** |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 30 | 243,723,730 | - | - | **x0.08** | 0 | 4,388 | - | - | **105,617** |
| 1d: three words from inside a pointer piece | 30 | 155,804,212 | - | - | **x0.14** | 0 | 3,346 | - | - | **200,978** |

## 6. The needles of the new search rules

New needles, taken from the real cut of a share of the traces of each file (`stay_needles` in `bench/magpie/src/pieces.rs`), after all the needles of steps 1 to 1c. "Matches by where they are": every match of every phrase needle of the run, from the scan of the raw texts: in the span's own text (the plain query finds it) / inside one pointer piece / across two pointer pieces / from an own piece into a pointer piece / from a pointer piece into an own piece / across three pieces or more with a pointer. "Spans found only through pointers": the spans in the answers of the phrase needles that have no match in their own text.

| Data set | Needles: three words from inside a pointer piece | Needles: over the border of two pointer pieces | Needles: from an own piece into a pointer piece | Needles: from a pointer piece into an own piece | Needles: the end of one own run and the start of the next (pointer pieces are between them) | Needles: over a whole own piece, with an own piece on one side and a pointer piece on the other | Matches by where they are | Spans found only through pointers | Spans in the answers of the needles "the end of one own run and the start of the next" (the phrase is not in the text it was taken from; other texts can have it) |
|---|---|---|---|---|---|---|---|---|---|
| heavy | 30 | 30 | 30 | 30 | 30 | 30 | 790 / 1,950 / 621 / 41 / 36 / 226 | 2,873 | 0 |
| small | 30 | 30 | 30 | 30 | 30 | 30 | 872 / 623 / 293 / 50 / 64 / 127 | 1,154 | 0 |
| real-swe-smith | 30 | 30 | 30 | 30 | 30 | 30 | 1,462,239 / 189,320 / 4,107 / 3,018 / 422 / 435 | 102,159 | 895 |
| real-wildchat | 30 | 30 | 30 | 30 | 30 | 30 | 23,144 / 3,777 / 1,041 / 142 / 126 / 491 | 3,990 | 0 |
| real-lmcache-new | 30 | 30 | 30 | 30 | 30 | 30 | 523,003 / 100,325 / 3,245 / 1,234 / 906 / 92 | 63,522 | 15 |
| real-lmcache | 30 | 30 | 30 | 28 | 30 | 30 | 493,236 / 6,050,070 / 1,385,487 / 3,388 / 19,439 / 248,375 | 2,061,073 | 0 |
| real-swe-smith-full-history | 30 | 30 | 30 | 30 | 30 | 30 | 1,807,363 / 27,097,767 / 1,676,558 / 5,045 / 66,220 / 89,470 | 2,773,466 | 1,095 |

## 7. The checks

Every answer was compared with a scan of the raw texts. "One word: list entries": the needles of one plain word, and how many of them read another number of list entries than today (each span of today's list must be once in the list of the span's own text or once in the list of the words field: then a count with no deletes is a sum of list lengths). "Gaps": the positions of the gap marks in the index against the piece tables.

| Data set | Texts cut | Words or positions differ (C1) | Middle pieces under 8 positions (C2) | Recipes that differ after the merges | Texts with a gap / gap places that differ | Spans read back / texts that differ | Needles | Wrong answers, 1d | Wrong answers, today | One word: needles / list entries not today's | Benchmark checks | Stop |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| heavy | 194,181 | 0 | 0 | 0 | 33,147 / 0 | 126,502 / 0 | 561 | 0 | 0 | 57 / 0 | Q1 ok, Q12 ok, Q2 ok, Q3 ok | none |
| small | 914,622 | 0 | 0 | 0 | 13,421 / 0 | 809,982 / 0 | 563 | 0 | 0 | 64 / 0 | Q1 ok, Q12 ok, Q2 ok, Q3 ok | none |
| real-swe-smith | 382,268 | 0 | 0 | 0 | 7,536 / 0 | 341,370 / 0 | 570 | 0 | 0 | 68 / 0 | Q1 ok, Q2 ok, Q3 ok | none |
| real-wildchat | 501,323 | 0 | 0 | 0 | 1,586 / 0 | 454,445 / 0 | 564 | 0 | 0 | 66 / 0 | Q1 ok, Q2 ok, Q3 ok | none |
| real-lmcache-new | 62,725 | 0 | 0 | 0 | 1,257 / 0 | 48,034 / 0 | 570 | 0 | 0 | 69 / 0 | Q1 ok, Q2 ok, Q3 ok | none |
| real-lmcache | 67,274 | 0 | 0 | 0 | 5,734 / 0 | 48,034 / 0 | 569 | 0 | 0 | 69 / 0 | Q1 ok, Q2 ok, Q3 ok | none |
| real-swe-smith-full-history | 427,551 | 0 | 0 | 0 | 38,221 / 0 | 341,370 / 0 | 573 | 0 | 0 | 69 / 0 | none | none |

Planted bugs (`bench/magpie/pieces-planted1d.sh`; `results/pieces-planted-bugs-step1d.jsonl`). Each bug ran on two indexes: **a**: `dev` with its segments in time order and commits inside traces; **b**: the first 120 spans of `dev` with one segment for each span (the owner of a piece is in another segment than the spans that point to it). The bugs of steps 1 to 1c whose rule is still in the path of step 1d were planted again.

| Bug | Rule | Caught | By | a: needles with a wrong answer | b: needles with a wrong answer | Other checks that failed |
|---|---|---|---|---|---|---|
| `none` | - | no bug: exit 0 and 0 | - | 0 | 0 | - |
| `cut-inside-word` | steps 1 to 1c | yes | run a, run b, the test `cut_rules` | 128 | 86 | texts whose words or positions change with the cut (C1); pieces that are not the last of their text and have under 8 positions (C2); needles of one word read an |
| `cut-after-backslash` | steps 1 to 1c | yes | the test `cut_rules` | 0 | 0 | - |
| `seven-words` | steps 1 to 1c | yes | the test `cut_rules` | 0 | 0 | - |
| `recipe-order` | steps 1 to 1c | yes | run a, run b | 161 | 118 | spans_whose_recipe_differs; texts_that_differ |
| `no-run-border` | steps 1 to 1c | yes | run a, run b | 162 | 117 | - |
| `no-middle` | steps 1 to 1c | yes | run a, run b | 27 | 13 | - |
| `anchor-border-early` | steps 1 to 1c | yes | run a, run b | 128 | 122 | - |
| `anchor-no-own-words` | steps 1 to 1c | yes | run a, run b | 216 | 73 | - |
| `piece-join-no-test` | steps 1 to 1c | yes | run a, run b | 93 | 62 | - |
| `window-without-the-hour` | steps 1 to 1c | yes | run a, run b | 6 | 192 | - |
| `words-input-only` | steps 1 to 1c | yes | run a, run b | 21 | 14 | needles of one word read another number of list entries than today (a span is in the list of its own text and in the list of the words field, or in none) |
| `words-not-inline` | steps 1 to 1c | yes | run a, run b | 82 | 80 | - |
| `stay-no-gap` | step 1d | yes | run a, run b, the test `the_positions_of_pieces` | 38 | 23 | - |
| `stay-plen-one` | step 1d | yes | run a, run b, the test `the_positions_of_pieces` | 178 | 113 | texts_whose_gap_places_differ |
| `stay-no-end-mark` | step 1d | yes | the test `the_positions_of_pieces` | 0 | 0 | - |
| `stay-w-all-words` | step 1d | yes | run a, run b | 0 | 0 | needles of one word read another number of list entries than today (a span is in the list of its own text and in the list of the words field, or in none) |
| `stay-w-first-pointer-only` | step 1d | yes | run a, run b | 58 | 28 | needles of one word read another number of list entries than today (a span is in the list of its own text and in the list of the words field, or in none) |
| `stay-no-part-2` | step 1d | yes | run a, run b | 298 | 223 | - |
| `stay-maybe-left-only` | step 1d | yes | run a, run b | 78 | 52 | - |
| `stay-border-of-pointed-only` | step 1d | yes | run a, run b | 28 | 23 | - |
| `stay-table-without-gaps` | step 1d | yes | run a, run b | 19 | 14 | - |
| `stay-output-numbers-from-first` | step 1d | yes | run a, run b | 45 | 33 | - |
| `stay-owner-segment-without-pointers` | step 1d | yes | run b | 0 | 93 | - |
| `stay-no-pointer-at-the-ends` | step 1d | yes | run a, run b | 9 | 9 | - |
| `stay-own-run-rule-for-long-parts` | step 1d | yes | run a | 8 | 0 | - |
| `stay-read-owners-of-pointed-pieces-only` | step 1d | yes | run a, run b | 28 | 31 | - |
| `stay-drop-second-run` | step 1d | yes | run a, run b | 83 | 54 | texts_that_differ; pieces_not_found; texts_whose_gap_places_differ; needles of one word read another number of list entries than today (a span is in the list of |

The run with no bug on `dev` (a): 563 needles, 5 segments; (b): 492 needles, 120 segments, 54 of them with a pointer. Needles of the new kinds in (a): 30, 30, 30, 30, 30, 30. Matches of all phrases in (a) by where they are (in the span's own text / inside one pointer piece / across two pointer pieces / from an own piece into a pointer piece / from a pointer piece into an own piece / across three pieces or more, with a pointer piece): 366 / 328 / 234 / 62 / 52 / 120. The script fails when one of these is under 12.

