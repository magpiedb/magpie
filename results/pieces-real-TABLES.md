# `magpie-bench pieces`: real bytes and counted work (ANU-72, step 1)

Made by `node bench/magpie/pieces-table.mjs` from `results/pieces-real-*.json`. One machine. Bytes and counts; no time was measured.
The pieces index is a throw-away Tantivy index with the documents of `docs/DESIGN-PIECES.md` (the store was not changed). "Control" is the same program with every text on its span, as today.
A total is the span index plus the traces index of today's store of the same data (`disk-parts-*.json`): the traces index holds no text and does not change with pieces.

## 1. Store bytes / raw bytes

| Data set | Settings | Today, real store | Control (this program) | Estimate of the design | **With pieces, real** | Real minus estimate | Pieces / today |
|---|---|---|---|---|---|---|---|
| heavy | zstd 3, 16 KB blocks | 0.722 | 0.728 | 0.220 | **0.215** | -0.5 points | 0.30 |
| heavy | zstd 9, 1 MB blocks | 0.418 | 0.424 | 0.178 | **0.176** | -0.2 points | 0.42 |
| small | zstd 3, 16 KB blocks | 0.542 | 0.542 | 0.435 | **0.448** | 1.3 points | 0.83 |
| small | zstd 9, 1 MB blocks | 0.457 | 0.457 | 0.373 | **0.394** | 2.0 points | 0.86 |
| real-swe-smith | zstd 3, 16 KB blocks | 0.437 | 0.437 | 0.359 | **0.348** | -1.2 points | 0.80 |
| real-swe-smith | zstd 9, 1 MB blocks | 0.332 | 0.332 | 0.287 | **0.277** | -1.0 points | 0.83 |
| real-wildchat | zstd 3, 16 KB blocks | 0.732 | 0.719 | 0.705 | **0.693** | -1.2 points | 0.95 |
| real-wildchat | zstd 9, 1 MB blocks | 0.631 | 0.618 | 0.617 | **0.605** | -1.3 points | 0.96 |
| real-swe-smith-full-history | zstd 3, 16 KB blocks | n/a | 0.430 | 0.042 | **0.041** | -0.1 points | 0.09 |
| real-swe-smith-full-history | zstd 9, 1 MB blocks | n/a | 0.247 | 0.034 | **0.033** | -0.1 points | 0.13 |
| real-lmcache | zstd 3, 16 KB blocks | 0.495 | 0.494 | none | **0.036** | n/a | 0.07 |
| real-lmcache | zstd 9, 1 MB blocks | 0.270 | 0.269 | none | **0.027** | n/a | 0.10 |
| real-lmcache-new | zstd 3, 16 KB blocks | 0.506 | 0.501 | none | **0.440** | n/a | 0.87 |
| real-lmcache-new | zstd 9, 1 MB blocks | 0.378 | 0.373 | none | **0.329** | n/a | 0.87 |

Raw of `real-swe-smith-full-history`: the file with each model input replaced by its whole context (the rule of the estimate). Its "today" has no real store: the control is the measurement.

## 2. The parts, in percent of raw

"Pieces stored" and "spans stored" are each kind written alone through Tantivy's doc store writer with the same settings; the real `.store` files hold both in one stream ("stored, file"). The lists and positions of the pieces are without the two marks; the marks are in "piece documents". "Piece documents" is what the index grew by, against the control, outside text: columns, the lists of the fields that are not text, fieldnorms, the marks. "Rest": everything else of the span index.

### heavy, zstd 3, 16 KB blocks

| Part | Real, % of raw | Bytes |
|---|---|---|
| Pieces stored (alone) | 12.04 | 572,944,645 |
| Spans stored (alone): span fields, inline text, end bytes | 0.16 | 7,675,296 |
| Stored, file (both in one stream) | 12.51 | 595,373,407 |
| Pieces: span lists | 4.74 | 225,750,739 |
| Pieces: positions | 3.24 | 154,323,899 |
| Pieces: word lists | 0.12 | 5,557,108 |
| Recipe columns | 0.08 | 3,825,635 |
| Inline text: lists, positions, word lists | 0.09 | 4,482,314 |
| Piece documents | 0.48 | 23,049,661 |
| Rest of the span index | 0.21 | 10,176,843 |
| **Span index with pieces** | **21.49** | 1,022,539,606 |
| Traces index (today's store) | 0.05 | 2,295,940 |
| Control: span index as today | 72.78 | 3,462,617,590 |

Counts: 126,502 spans, 1,050,937 pieces (1,204,946,223 bytes; biggest 8,202), 4,117,704 named by 194,181 recipes in 932,250 runs, 408,562 pieces found by their start, 74.4% of the text in pieces is a repeat, 58,823 inline texts (4,794,221 bytes). Segments: 8.

### heavy, zstd 9, 1 MB blocks

| Part | Real, % of raw | Bytes |
|---|---|---|
| Pieces stored (alone) | 8.35 | 397,173,673 |
| Spans stored (alone): span fields, inline text, end bytes | 0.13 | 6,319,314 |
| Stored, file (both in one stream) | 8.55 | 406,952,609 |
| Pieces: span lists | 4.74 | 225,750,739 |
| Pieces: positions | 3.24 | 154,323,899 |
| Pieces: word lists | 0.12 | 5,557,108 |
| Recipe columns | 0.08 | 3,825,635 |
| Inline text: lists, positions, word lists | 0.09 | 4,482,314 |
| Piece documents | 0.48 | 23,049,661 |
| Rest of the span index | 0.21 | 10,176,845 |
| **Span index with pieces** | **17.53** | 834,118,810 |
| Traces index (today's store) | 0.05 | 2,269,734 |
| Control: span index as today | 42.36 | 2,015,595,355 |

Counts: 126,502 spans, 1,050,937 pieces (1,204,946,223 bytes; biggest 8,202), 4,117,704 named by 194,181 recipes in 932,250 runs, 408,562 pieces found by their start, 74.4% of the text in pieces is a repeat, 58,823 inline texts (4,794,221 bytes). Segments: 8.

### small, zstd 3, 16 KB blocks

| Part | Real, % of raw | Bytes |
|---|---|---|
| Pieces stored (alone) | 13.23 | 149,817,552 |
| Spans stored (alone): span fields, inline text, end bytes | 7.11 | 80,490,542 |
| Stored, file (both in one stream) | 20.01 | 226,672,551 |
| Pieces: span lists | 7.40 | 83,816,671 |
| Pieces: positions | 3.70 | 41,906,697 |
| Pieces: word lists | 0.13 | 1,482,234 |
| Recipe columns | 0.59 | 6,704,675 |
| Inline text: lists, positions, word lists | 3.28 | 37,095,183 |
| Piece documents | 2.13 | 24,072,024 |
| Rest of the span index | 5.89 | 66,756,167 |
| **Span index with pieces** | **43.13** | 488,506,202 |
| Traces index (today's store) | 1.69 | 19,187,779 |
| Control: span index as today | 52.52 | 594,761,657 |

Counts: 809,982 spans, 974,502 pieces (412,415,409 bytes; biggest 3,527), 1,803,233 named by 914,622 recipes in 1,495,566 runs, 655,535 pieces found by their start, 47.4% of the text in pieces is a repeat, 705,342 inline texts (88,828,970 bytes). Segments: 2.

### small, zstd 9, 1 MB blocks

| Part | Real, % of raw | Bytes |
|---|---|---|
| Pieces stored (alone) | 9.79 | 110,840,281 |
| Spans stored (alone): span fields, inline text, end bytes | 5.58 | 63,190,902 |
| Stored, file (both in one stream) | 14.60 | 165,316,344 |
| Pieces: span lists | 7.40 | 83,816,671 |
| Pieces: positions | 3.70 | 41,906,697 |
| Pieces: word lists | 0.13 | 1,482,234 |
| Recipe columns | 0.59 | 6,704,675 |
| Inline text: lists, positions, word lists | 3.28 | 37,095,183 |
| Piece documents | 2.13 | 24,072,024 |
| Rest of the span index | 5.89 | 66,756,169 |
| **Span index with pieces** | **37.72** | 427,149,997 |
| Traces index (today's store) | 1.67 | 18,935,963 |
| Control: span index as today | 44.00 | 498,347,374 |

Counts: 809,982 spans, 974,502 pieces (412,415,409 bytes; biggest 3,527), 1,803,233 named by 914,622 recipes in 1,495,566 runs, 655,535 pieces found by their start, 47.4% of the text in pieces is a repeat, 705,342 inline texts (88,828,970 bytes). Segments: 2.

### real-swe-smith, zstd 3, 16 KB blocks

| Part | Real, % of raw | Bytes |
|---|---|---|
| Pieces stored (alone) | 12.86 | 153,729,876 |
| Spans stored (alone): span fields, inline text, end bytes | 1.69 | 20,156,102 |
| Stored, file (both in one stream) | 15.49 | 185,182,506 |
| Pieces: span lists | 6.13 | 73,219,251 |
| Pieces: positions | 7.96 | 95,131,889 |
| Pieces: word lists | 0.31 | 3,740,425 |
| Recipe columns | 0.24 | 2,856,315 |
| Inline text: lists, positions, word lists | 0.87 | 10,341,095 |
| Piece documents | 1.40 | 16,707,985 |
| Rest of the span index | 2.24 | 26,801,030 |
| **Span index with pieces** | **34.63** | 413,980,496 |
| Traces index (today's store) | 0.15 | 1,752,611 |
| Control: span index as today | 43.53 | 520,375,754 |

Counts: 341,370 spans, 674,847 pieces (650,386,573 bytes; biggest 98,979), 1,047,600 named by 382,268 recipes in 535,774 runs, 128,187 pieces found by their start, 34.0% of the text in pieces is a repeat, 300,472 inline texts (35,064,209 bytes). Segments: 2.

### real-swe-smith, zstd 9, 1 MB blocks

| Part | Real, % of raw | Bytes |
|---|---|---|
| Pieces stored (alone) | 7.07 | 84,529,136 |
| Spans stored (alone): span fields, inline text, end bytes | 1.16 | 13,889,280 |
| Stored, file (both in one stream) | 8.41 | 100,538,812 |
| Pieces: span lists | 6.13 | 73,219,251 |
| Pieces: positions | 7.96 | 95,131,889 |
| Pieces: word lists | 0.31 | 3,740,425 |
| Recipe columns | 0.24 | 2,856,315 |
| Inline text: lists, positions, word lists | 0.87 | 10,341,095 |
| Piece documents | 1.40 | 16,707,985 |
| Rest of the span index | 2.24 | 26,801,032 |
| **Span index with pieces** | **27.55** | 329,336,804 |
| Traces index (today's store) | 0.14 | 1,729,135 |
| Control: span index as today | 33.02 | 394,671,114 |

Counts: 341,370 spans, 674,847 pieces (650,386,573 bytes; biggest 98,979), 1,047,600 named by 382,268 recipes in 535,774 runs, 128,187 pieces found by their start, 34.0% of the text in pieces is a repeat, 300,472 inline texts (35,064,209 bytes). Segments: 2.

### real-wildchat, zstd 3, 16 KB blocks

| Part | Real, % of raw | Bytes |
|---|---|---|
| Pieces stored (alone) | 26.02 | 234,035,680 |
| Spans stored (alone): span fields, inline text, end bytes | 4.07 | 36,597,428 |
| Stored, file (both in one stream) | 30.94 | 278,224,833 |
| Pieces: span lists | 12.60 | 113,348,673 |
| Pieces: positions | 12.05 | 108,338,343 |
| Pieces: word lists | 1.56 | 14,013,123 |
| Recipe columns | 0.31 | 2,791,363 |
| Inline text: lists, positions, word lists | 2.37 | 21,341,946 |
| Piece documents | 2.15 | 19,302,765 |
| Rest of the span index | 4.59 | 41,303,969 |
| **Span index with pieces** | **66.57** | 598,665,015 |
| Traces index (today's store) | 2.75 | 24,728,736 |
| Control: span index as today | 69.14 | 621,769,387 |

Counts: 454,445 spans, 800,002 pieces (575,667,830 bytes; biggest 41,206), 977,994 named by 501,323 recipes in 527,910 runs, 89,782 pieces found by their start, 18.3% of the text in pieces is a repeat, 407,567 inline texts (33,638,283 bytes). Segments: 2.

### real-wildchat, zstd 9, 1 MB blocks

| Part | Real, % of raw | Bytes |
|---|---|---|
| Pieces stored (alone) | 18.61 | 167,343,735 |
| Spans stored (alone): span fields, inline text, end bytes | 3.29 | 29,610,172 |
| Stored, file (both in one stream) | 22.15 | 199,178,111 |
| Pieces: span lists | 12.60 | 113,348,673 |
| Pieces: positions | 12.05 | 108,338,343 |
| Pieces: word lists | 1.56 | 14,013,123 |
| Recipe columns | 0.31 | 2,791,363 |
| Inline text: lists, positions, word lists | 2.37 | 21,341,946 |
| Piece documents | 2.15 | 19,302,765 |
| Rest of the span index | 4.59 | 41,303,971 |
| **Span index with pieces** | **57.78** | 519,618,295 |
| Traces index (today's store) | 2.68 | 24,143,723 |
| Control: span index as today | 59.10 | 531,493,560 |

Counts: 454,445 spans, 800,002 pieces (575,667,830 bytes; biggest 41,206), 977,994 named by 501,323 recipes in 527,910 runs, 89,782 pieces found by their start, 18.3% of the text in pieces is a repeat, 407,567 inline texts (33,638,283 bytes). Segments: 2.

### real-swe-smith-full-history, zstd 3, 16 KB blocks

| Part | Real, % of raw | Bytes |
|---|---|---|
| Pieces stored (alone) | 1.44 | 173,392,054 |
| Spans stored (alone): span fields, inline text, end bytes | 0.16 | 19,477,963 |
| Stored, file (both in one stream) | 1.68 | 201,890,611 |
| Pieces: span lists | 0.71 | 85,609,029 |
| Pieces: positions | 0.95 | 114,124,482 |
| Pieces: word lists | 0.07 | 8,402,588 |
| Recipe columns | 0.20 | 23,998,970 |
| Inline text: lists, positions, word lists | 0.08 | 10,028,370 |
| Piece documents | 0.16 | 19,286,811 |
| Rest of the span index | 0.22 | 25,948,456 |
| **Span index with pieces** | **4.07** | 489,289,317 |
| Traces index (today's store) | 0.01 | 1,752,611 |
| Control: span index as today | 43.00 | 5,175,556,377 |

Counts: 341,370 spans, 788,471 pieces (760,329,833 bytes; biggest 98,979), 12,083,381 named by 427,551 recipes in 6,462,061 runs, 3,879,481 pieces found by their start, 93.6% of the text in pieces is a repeat, 255,189 inline texts (30,010,818 bytes). Segments: 19.

### real-swe-smith-full-history, zstd 9, 1 MB blocks

| Part | Real, % of raw | Bytes |
|---|---|---|
| Pieces stored (alone) | 0.74 | 89,593,774 |
| Spans stored (alone): span fields, inline text, end bytes | 0.11 | 13,624,314 |
| Stored, file (both in one stream) | 0.87 | 104,289,157 |
| Pieces: span lists | 0.71 | 85,609,029 |
| Pieces: positions | 0.95 | 114,124,482 |
| Pieces: word lists | 0.07 | 8,402,588 |
| Recipe columns | 0.20 | 23,998,970 |
| Inline text: lists, positions, word lists | 0.08 | 10,028,370 |
| Piece documents | 0.16 | 19,286,811 |
| Rest of the span index | 0.22 | 25,948,458 |
| **Span index with pieces** | **3.25** | 391,687,865 |
| Traces index (today's store) | 0.01 | 1,729,135 |
| Control: span index as today | 24.71 | 2,974,231,132 |

Counts: 341,370 spans, 788,471 pieces (760,329,833 bytes; biggest 98,979), 12,083,381 named by 427,551 recipes in 6,462,061 runs, 3,879,481 pieces found by their start, 93.6% of the text in pieces is a repeat, 255,189 inline texts (30,010,818 bytes). Segments: 19.

### real-lmcache, zstd 3, 16 KB blocks

| Part | Real, % of raw | Bytes |
|---|---|---|
| Pieces stored (alone) | 1.40 | 35,349,031 |
| Spans stored (alone): span fields, inline text, end bytes | 0.10 | 2,622,063 |
| Stored, file (both in one stream) | 1.55 | 39,177,237 |
| Pieces: span lists | 0.63 | 16,000,111 |
| Pieces: positions | 0.86 | 21,639,930 |
| Pieces: word lists | 0.08 | 2,039,940 |
| Recipe columns | 0.14 | 3,461,343 |
| Inline text: lists, positions, word lists | 0.06 | 1,464,424 |
| Piece documents | 0.13 | 3,380,878 |
| Rest of the span index | 0.14 | 3,654,960 |
| **Span index with pieces** | **3.60** | 90,818,823 |
| Traces index (today's store) | 0.01 | 331,101 |
| Control: span index as today | 49.35 | 1,246,239,300 |

Counts: 48,034 spans, 136,787 pieces (133,824,362 bytes; biggest 21,676), 2,323,483 named by 67,274 recipes in 921,185 runs, 579,387 pieces found by their start, 94.5% of the text in pieces is a repeat, 25,432 inline texts (4,534,945 bytes). Segments: 4.

### real-lmcache, zstd 9, 1 MB blocks

| Part | Real, % of raw | Bytes |
|---|---|---|
| Pieces stored (alone) | 0.59 | 14,918,782 |
| Spans stored (alone): span fields, inline text, end bytes | 0.07 | 1,809,590 |
| Stored, file (both in one stream) | 0.68 | 17,073,336 |
| Pieces: span lists | 0.63 | 16,000,111 |
| Pieces: positions | 0.86 | 21,639,930 |
| Pieces: word lists | 0.08 | 2,039,940 |
| Recipe columns | 0.14 | 3,461,343 |
| Inline text: lists, positions, word lists | 0.06 | 1,464,424 |
| Piece documents | 0.13 | 3,380,878 |
| Rest of the span index | 0.14 | 3,654,962 |
| **Span index with pieces** | **2.72** | 68,714,924 |
| Traces index (today's store) | 0.01 | 329,976 |
| Control: span index as today | 26.84 | 677,805,905 |

Counts: 48,034 spans, 136,787 pieces (133,824,362 bytes; biggest 21,676), 2,323,483 named by 67,274 recipes in 921,185 runs, 579,387 pieces found by their start, 94.5% of the text in pieces is a repeat, 25,432 inline texts (4,534,945 bytes). Segments: 4.

### real-lmcache-new, zstd 3, 16 KB blocks

| Part | Real, % of raw | Bytes |
|---|---|---|
| Pieces stored (alone) | 17.92 | 31,971,421 |
| Spans stored (alone): span fields, inline text, end bytes | 1.54 | 2,756,219 |
| Stored, file (both in one stream) | 20.20 | 36,041,836 |
| Pieces: span lists | 7.69 | 13,725,375 |
| Pieces: positions | 10.26 | 18,300,422 |
| Pieces: word lists | 0.78 | 1,389,826 |
| Recipe columns | 0.24 | 431,351 |
| Inline text: lists, positions, word lists | 0.89 | 1,579,979 |
| Piece documents | 1.67 | 2,981,300 |
| Rest of the span index | 2.07 | 3,700,701 |
| **Span index with pieces** | **43.80** | 78,150,790 |
| Traces index (today's store) | 0.19 | 339,969 |
| Control: span index as today | 49.95 | 89,118,924 |

Counts: 48,034 spans, 121,737 pieces (115,326,939 bytes; biggest 21,149), 161,434 named by 62,725 recipes in 79,027 runs, 13,064 pieces found by their start, 24.4% of the text in pieces is a repeat, 29,981 inline texts (5,228,052 bytes). Segments: 1.

### real-lmcache-new, zstd 9, 1 MB blocks

| Part | Real, % of raw | Bytes |
|---|---|---|
| Pieces stored (alone) | 7.81 | 13,933,329 |
| Spans stored (alone): span fields, inline text, end bytes | 1.04 | 1,854,786 |
| Stored, file (both in one stream) | 9.09 | 16,216,807 |
| Pieces: span lists | 7.69 | 13,725,375 |
| Pieces: positions | 10.26 | 18,300,422 |
| Pieces: word lists | 0.78 | 1,389,826 |
| Recipe columns | 0.24 | 431,351 |
| Inline text: lists, positions, word lists | 0.89 | 1,579,979 |
| Piece documents | 1.67 | 2,981,300 |
| Rest of the span index | 2.07 | 3,700,703 |
| **Span index with pieces** | **32.69** | 58,325,763 |
| Traces index (today's store) | 0.18 | 328,322 |
| Control: span index as today | 37.14 | 66,265,696 |

Counts: 48,034 spans, 121,737 pieces (115,326,939 bytes; biggest 21,149), 161,434 named by 62,725 recipes in 79,027 runs, 13,064 pieces found by their start, 24.4% of the text in pieces is a repeat, 29,981 inline texts (5,228,052 bytes). Segments: 1.

## 3. The estimates of the design against the real bytes, in percent of raw

Estimate: `results/pieces-estimate/estimates.json` (rule `1k`). "Stored" = pieces stored + span documents + inline text with its index (the estimate's `pieces_stored` + `inline_and_span_docs`). "Rest" has the word lists and the traces index, as in the estimate.

| Data set | Settings | Stored: est. / real | Lists: est. / real | Positions: est. / real | Recipes: est. / real | Piece documents: est. / real | Rest: est. / real | Total: est. / real |
|---|---|---|---|---|---|---|---|---|
| heavy | zstd 3, 16 KB blocks | 12.77 / 12.61 | 3.63 / 4.74 | 4.59 / 3.24 | 0.11 / 0.08 | 0.44 / 0.48 | 0.49 / 0.38 | 22.0 / 21.5 |
| heavy | zstd 9, 1 MB blocks | 8.52 / 8.65 | 3.63 / 4.74 | 4.59 / 3.24 | 0.11 / 0.08 | 0.44 / 0.48 | 0.49 / 0.38 | 17.8 / 17.6 |
| small | zstd 3, 16 KB blocks | 21.95 / 23.29 | 6.89 / 7.40 | 4.13 / 3.70 | 0.82 / 0.59 | 1.72 / 2.13 | 8.01 / 7.72 | 43.5 / 44.8 |
| small | zstd 9, 1 MB blocks | 15.80 / 17.87 | 6.89 / 7.40 | 4.13 / 3.70 | 0.82 / 0.59 | 1.72 / 2.13 | 7.99 / 7.70 | 37.4 / 39.4 |
| real-swe-smith | zstd 3, 16 KB blocks | 15.88 / 16.36 | 6.01 / 6.13 | 9.58 / 7.96 | 0.32 / 0.24 | 1.13 / 1.40 | 3.03 / 2.70 | 35.9 / 34.8 |
| real-swe-smith | zstd 9, 1 MB blocks | 8.64 / 9.28 | 6.01 / 6.13 | 9.58 / 7.96 | 0.32 / 0.24 | 1.13 / 1.40 | 3.03 / 2.70 | 28.7 / 27.7 |
| real-wildchat | zstd 3, 16 KB blocks | 31.43 / 33.31 | 12.61 / 12.60 | 13.73 / 12.05 | 0.43 / 0.31 | 1.78 / 2.15 | 10.52 / 8.90 | 70.5 / 69.3 |
| real-wildchat | zstd 9, 1 MB blocks | 22.73 / 24.52 | 12.61 / 12.60 | 13.73 / 12.05 | 0.43 / 0.31 | 1.78 / 2.15 | 10.46 / 8.84 | 61.7 / 60.5 |
| real-swe-smith-full-history | zstd 3, 16 KB blocks | 1.70 / 1.76 | 0.70 / 0.71 | 1.12 / 0.95 | 0.28 / 0.20 | 0.13 / 0.16 | 0.30 / 0.30 | 4.2 / 4.1 |
| real-swe-smith-full-history | zstd 9, 1 MB blocks | 0.85 / 0.95 | 0.70 / 0.71 | 1.12 / 0.95 | 0.28 / 0.20 | 0.13 / 0.16 | 0.30 / 0.30 | 3.4 / 3.3 |

## 4. A piece document and a recipe run, in real bytes

The design assumed 20 bytes per piece document and 5 bytes per run.

| Data set | Pieces | Bytes per piece document | of it: columns / lists / fieldnorms / marks | Without fieldnorms | Stored bytes per piece that are not text (before compression) | Runs | Recipe column bytes per run |
|---|---|---|---|---|---|---|---|
| heavy | 1,050,937 | 21.93 | 7.73 / 3.56 / 9 / 1.64 | 12.93 | 20.99 | 932,250 | 4.1 |
| small | 974,502 | 24.7 | 9.08 / 4.84 / 9 / 1.78 | 15.7 | 20.93 | 1,495,566 | 4.48 |
| real-swe-smith | 674,847 | 24.76 | 8.5 / 5.22 / 9 / 2.04 | 15.76 | 20.98 | 535,774 | 5.33 |
| real-wildchat | 800,002 | 24.13 | 7.49 / 5.57 / 9 / 2.07 | 15.13 | 20.94 | 527,910 | 5.29 |
| real-swe-smith-full-history | 788,471 | 24.46 | 8.43 / 5.11 / 9 / 1.93 | 15.46 | 20.97 | 6,462,061 | 3.71 |
| real-lmcache | 136,787 | 24.72 | 9.06 / 4.76 / 9 / 1.9 | 15.72 | 20.98 | 921,185 | 3.76 |
| real-lmcache-new | 121,737 | 24.49 | 8.61 / 4.92 / 9 / 1.96 | 15.49 | 20.99 | 79,027 | 5.46 |

## 5. The checks

| Data set | Settings | Texts cut | Texts whose words or positions differ (C1) | Middle pieces under 8 positions (C2) | Recipes that differ after the merges | Segments merged | Texts read back / differ | Needles | Wrong answers with pieces | Wrong answers of the control | Benchmark checks |
|---|---|---|---|---|---|---|---|---|---|---|---|
| heavy | zstd 3, 16 KB blocks | 194,181 | 0 | 0 | 0 | 75 to 8 | 400 / 0 | 301 | 0 | 0 | Q1 ok, Q12 ok, Q2 ok, Q3 ok |
| heavy | zstd 9, 1 MB blocks | 194,181 | 0 | 0 | 0 | 75 to 8 | 400 / 0 | 301 | 0 | 0 | Q1 ok, Q12 ok, Q2 ok, Q3 ok |
| small | zstd 3, 16 KB blocks | 914,622 | 0 | 0 | 0 | 14 to 2 | 400 / 0 | 303 | 0 | 0 | Q1 ok, Q12 ok, Q2 ok, Q3 ok |
| small | zstd 9, 1 MB blocks | 914,622 | 0 | 0 | 0 | 14 to 2 | 400 / 0 | 303 | 0 | 0 | Q1 ok, Q12 ok, Q2 ok, Q3 ok |
| real-swe-smith | zstd 3, 16 KB blocks | 382,268 | 0 | 0 | 0 | 16 to 2 | 400 / 0 | 310 | 0 | 0 | Q1 ok, Q2 ok, Q3 ok |
| real-swe-smith | zstd 9, 1 MB blocks | 382,268 | 0 | 0 | 0 | 16 to 2 | 400 / 0 | 310 | 0 | 0 | Q1 ok, Q2 ok, Q3 ok |
| real-wildchat | zstd 3, 16 KB blocks | 501,323 | 0 | 0 | 0 | 12 to 2 | 400 / 0 | 306 | 0 | 0 | Q1 ok, Q2 ok, Q3 ok |
| real-wildchat | zstd 9, 1 MB blocks | 501,323 | 0 | 0 | 0 | 12 to 2 | 400 / 0 | 306 | 0 | 0 | Q1 ok, Q2 ok, Q3 ok |
| real-swe-smith-full-history | zstd 3, 16 KB blocks | 427,551 | 0 | 0 | 0 | 181 to 19 | 400 / 0 | 313 | 0 | 0 | none |
| real-swe-smith-full-history | zstd 9, 1 MB blocks | 427,551 | 0 | 0 | 0 | 181 to 19 | 400 / 0 | 313 | 0 | 0 | none |
| real-lmcache | zstd 3, 16 KB blocks | 67,274 | 0 | 0 | 0 | 38 to 4 | 400 / 0 | 311 | 0 | 0 | Q1 ok, Q2 ok, Q3 ok |
| real-lmcache | zstd 9, 1 MB blocks | 67,274 | 0 | 0 | 0 | 38 to 4 | 400 / 0 | 311 | 0 | 0 | Q1 ok, Q2 ok, Q3 ok |
| real-lmcache-new | zstd 3, 16 KB blocks | 62,725 | 0 | 0 | 0 | 3 to 1 | 400 / 0 | 310 | 0 | 0 | Q1 ok, Q2 ok, Q3 ok |
| real-lmcache-new | zstd 9, 1 MB blocks | 62,725 | 0 | 0 | 0 | 3 to 1 | 400 / 0 | 310 | 0 | 0 | Q1 ok, Q2 ok, Q3 ok |

How hard the phrase needles test the borders (from the scan of the raw texts):

| Data set | Phrase needles | with a match over a border | with a match over two borders or more | Spans found only over one border | Spans found only over two borders or more | Spans in all answers |
|---|---|---|---|---|---|---|
| heavy | 222 | 89 | 23 | 389 | 143 | 1,825,233 |
| small | 217 | 72 | 15 | 209 | 55 | 4,347,572 |
| real-swe-smith | 221 | 102 | 25 | 9,182 | 421 | 4,825,600 |
| real-wildchat | 219 | 96 | 25 | 1,109 | 562 | 2,876,824 |
| real-swe-smith-full-history | 223 | 109 | 25 | 206,322 | 91,007 | 7,561,539 |
| real-lmcache | 221 | 100 | 25 | 700,748 | 254,993 | 2,435,697 |
| real-lmcache-new | 220 | 102 | 24 | 8,120 | 2,504 | 999,590 |

## 6. Counted work of a query: with pieces / today

Steps = list entries + positions + words of word lists walked + piece column values + `p_trace` list entries + recipe values, summed over the needles of a kind. The rule of the count is at the top of `bench/magpie/src/pieces/query.rs`. Not a time.

### heavy

| Kind of needle | Needles | Steps: pieces / today | Median of a needle | List entries | Positions | Steps today | Steps with pieces | of them: lists and positions / piece columns / p_trace entries / recipe values | Steps if the trace term were on spans only |
|---|---|---|---|---|---|---|---|---|---|
| letters inside a word | 7 | 1.753 | 2.135 | 0.291 | n/a | 12,761,429 | 22,371,764 | 6,654,778 / 2,342,938 / 7,450,301 / 5,923,747 | x1.23 |
| phrase: every match inside a piece or inline | 88 | 0.171 | 1.156 | 1.38 | 0.067 | 20,731,816 | 3,535,946 | 3,131,656 / 3,450 / 305,013 / 95,827 | x0.16 |
| phrase: found only over a border in some span | 89 | 0.897 | 1.696 | 6.876 | 0.216 | 8,475,110 | 7,604,069 | 7,248,164 / 12,818 / 213,750 / 129,337 | x0.87 |
| phrase: not in the data | 45 | 0.736 | 0.957 | 1.053 | 0.208 | 971,061 | 714,802 | 639,314 / 670 / 62,785 / 12,033 | x0.67 |
| two words | 15 | 31.8 | 50.235 | 0.672 | n/a | 906,827 | 28,814,557 | 609,472 / 1,214,400 / 14,872,212 / 12,118,473 | x17.1 |
| word: common (0.1% to 50%) | 24 | 45.7 | 59.105 | 0.356 | n/a | 393,215 | 17,981,953 | 140,143 / 279,328 / 9,627,363 / 7,935,119 | x23.9 |
| word: in most spans (50% or more) | 7 | 20.1 | 19.511 | 2.12 | n/a | 1,069,282 | 21,531,902 | 2,266,610 / 4,499,826 / 8,240,474 / 6,524,992 | x13.3 |
| word: not in the data | 5 | n/a | n/a | n/a | n/a | 0 | 0 | 0 / 0 / 0 / 0 | n/a |
| word: rare (under 0.1% of spans) | 21 | 163.4 | 224.5 | 0.685 | n/a | 92 | 15,037 | 63 / 126 / 8,287 / 6,561 | x83.1 |

### small

| Kind of needle | Needles | Steps: pieces / today | Median of a needle | List entries | Positions | Steps today | Steps with pieces | of them: lists and positions / piece columns / p_trace entries / recipe values | Steps if the trace term were on spans only |
|---|---|---|---|---|---|---|---|---|---|
| letters inside a word | 7 | 3.594 | 3.357 | 0.578 | n/a | 2,906,995 | 10,448,399 | 3,261,270 / 929,510 / 3,239,469 / 3,018,150 | x2.93 |
| phrase: every match inside a piece or inline | 103 | 2.186 | 2.462 | 1.917 | 3.595 | 260,285 | 569,061 | 537,820 / 1,578 / 20,739 / 8,924 | x2.12 |
| phrase: found only over a border in some span | 72 | 19 | 3.302 | 16 | 38 | 132,072 | 2,508,453 | 2,476,125 / 2,090 / 18,535 / 11,703 | x18.9 |
| phrase: not in the data | 42 | 2.23 | 2.476 | 2.045 | 13.9 | 109,383 | 243,882 | 238,449 / 272 / 3,955 / 1,206 | x2.20 |
| two words | 15 | 7.349 | 13.649 | 0.852 | n/a | 1,121,582 | 8,242,068 | 955,900 / 1,469,498 / 3,017,877 / 2,798,793 | x5.74 |
| word: common (0.1% to 50%) | 38 | 10.5 | 13.513 | 0.735 | n/a | 2,632,691 | 27,690,877 | 1,935,344 / 2,702,500 / 11,925,160 / 11,127,873 | x7.81 |
| word: in most spans (50% or more) | 2 | 6.487 | 7.695 | 0.723 | n/a | 1,329,116 | 8,621,696 | 960,683 / 1,408,220 / 3,266,463 / 2,986,330 | x5.02 |
| word: not in the data | 5 | n/a | n/a | n/a | n/a | 0 | 0 | 0 / 0 / 0 / 0 | n/a |
| word: rare (under 0.1% of spans) | 19 | 14.1 | 14.204 | 0.582 | n/a | 11,106 | 156,492 | 6,468 / 10,808 / 71,500 / 67,716 | x10.2 |

### real-swe-smith

| Kind of needle | Needles | Steps: pieces / today | Median of a needle | List entries | Positions | Steps today | Steps with pieces | of them: lists and positions / piece columns / p_trace entries / recipe values | Steps if the trace term were on spans only |
|---|---|---|---|---|---|---|---|---|---|
| letters inside a word | 6 | 2.686 | 3.267 | 0.9 | n/a | 3,412,419 | 9,164,213 | 2,158,510 / 433,428 / 4,220,609 / 2,351,666 | x1.81 |
| phrase: every match inside a piece or inline | 76 | 3.306 | 3.507 | 3.06 | 2.16 | 18,797,278 | 62,150,259 | 46,969,133 / 1,022,620 / 9,727,983 / 4,430,523 | x2.91 |
| phrase: found only over a border in some span | 87 | 3.868 | 4.892 | 6.286 | 2.267 | 19,769,562 | 76,464,798 | 61,099,815 / 834,252 / 10,093,990 / 4,436,741 | x3.48 |
| phrase: not in the data | 43 | 2.081 | 3.104 | 3.179 | 1.492 | 9,673,163 | 20,132,021 | 18,467,754 / 18,620 / 1,413,407 / 232,240 | x1.95 |
| phrase: some matches over a border | 15 | 1.854 | 1.841 | 3.182 | 1.086 | 1,567,260 | 2,905,365 | 2,455,592 / 29,570 / 313,978 / 106,225 | x1.69 |
| two words | 15 | 10.7 | 14.684 | 1.083 | n/a | 3,818,104 | 40,851,623 | 4,133,355 / 5,236,882 / 20,211,626 / 11,269,760 | x6.97 |
| word: common (0.1% to 50%) | 30 | 24.6 | 48.212 | 1.067 | n/a | 1,059,862 | 26,116,491 | 1,131,273 / 2,051,594 / 14,726,147 / 8,207,477 | x14.9 |
| word: in most spans (50% or more) | 6 | 6.095 | 6.979 | 1.062 | n/a | 2,463,768 | 15,016,833 | 2,615,538 / 3,434,760 / 5,753,059 / 3,213,476 | x4.45 |
| word: not in the data | 5 | n/a | n/a | n/a | n/a | 0 | 0 | 0 / 0 / 0 / 0 | n/a |
| word: rare (under 0.1% of spans) | 27 | 81.6 | 94.637 | 0.845 | n/a | 3,368 | 274,766 | 2,846 / 5,580 / 172,705 / 93,635 | x45.3 |

### real-wildchat

| Kind of needle | Needles | Steps: pieces / today | Median of a needle | List entries | Positions | Steps today | Steps with pieces | of them: lists and positions / piece columns / p_trace entries / recipe values | Steps if the trace term were on spans only |
|---|---|---|---|---|---|---|---|---|---|
| letters inside a word | 6 | 1.258 | 1.323 | 0.981 | n/a | 9,799,806 | 12,330,369 | 8,999,331 / 770,962 / 1,817,475 / 742,601 | x1.13 |
| phrase: every match inside a piece or inline | 81 | 2.895 | 3.71 | 3.952 | 2.097 | 1,811,490 | 5,245,150 | 5,165,158 / 5,954 / 61,392 / 12,646 | x2.87 |
| phrase: found only over a border in some span | 92 | 3.307 | 4.242 | 6.275 | 2.289 | 4,323,748 | 14,298,661 | 13,907,817 / 59,046 / 263,779 / 68,019 | x3.26 |
| phrase: not in the data | 42 | 2.095 | 3.755 | 3.352 | 1.502 | 1,180,371 | 2,472,455 | 2,440,567 / 1,808 / 25,569 / 4,511 | x2.08 |
| phrase: some matches over a border | 4 | 1.423 | 2.602 | 2.332 | 1.06 | 260,107 | 370,062 | 342,876 / 2,442 / 18,618 / 6,126 | x1.37 |
| two words | 15 | 8.194 | 8.951 | 1.217 | n/a | 2,033,548 | 16,662,565 | 2,475,762 / 4,352,576 / 6,882,214 / 2,952,013 | x5.90 |
| word: common (0.1% to 50%) | 35 | 8.114 | 11.846 | 1.208 | n/a | 2,269,435 | 18,414,939 | 2,741,009 / 4,732,446 / 7,666,157 / 3,275,327 | x5.84 |
| word: in most spans (50% or more) | 1 | 3.324 | 3.324 | 0.922 | n/a | 464,219 | 1,542,920 | 427,826 / 170,762 / 645,438 / 298,894 | x2.33 |
| word: not in the data | 5 | n/a | n/a | n/a | n/a | 0 | 0 | 0 / 0 / 0 / 0 | n/a |
| word: rare (under 0.1% of spans) | 25 | 15.2 | 15.907 | 0.922 | n/a | 2,766 | 42,017 | 2,550 / 4,668 / 25,395 / 9,404 | x8.39 |

### real-swe-smith-full-history

| Kind of needle | Needles | Steps: pieces / today | Median of a needle | List entries | Positions | Steps today | Steps with pieces | of them: lists and positions / piece columns / p_trace entries / recipe values | Steps if the trace term were on spans only |
|---|---|---|---|---|---|---|---|---|---|
| letters inside a word | 6 | 3.238 | 4.232 | 0.252 | n/a | 8,892,072 | 28,794,210 | 4,983,904 / 456,678 / 3,369,388 / 19,984,240 | x2.97 |
| phrase: every match inside a piece or inline | 70 | 0.112 | 0.112 | 0.872 | 0.024 | 572,829,992 | 64,067,583 | 25,435,119 / 276,066 / 6,611,952 / 31,744,446 | x0.10 |
| phrase: found only over a border in some span | 88 | 0.207 | 0.303 | 2.052 | 0.061 | 839,425,564 | 173,848,018 | 89,974,355 / 1,171,080 / 15,605,748 / 67,096,835 | x0.19 |
| phrase: not in the data | 44 | 0.079 | 0.073 | 0.877 | 0.041 | 151,105,833 | 11,927,638 | 10,647,569 / 3,812 / 379,297 / 896,960 | x0.08 |
| phrase: some matches over a border | 21 | 0.211 | 0.238 | 1.46 | 0.071 | 217,284,068 | 45,808,634 | 21,138,551 / 160,948 / 4,174,154 / 20,334,981 | x0.20 |
| two words | 15 | 29.5 | 35.27 | 0.801 | n/a | 6,031,134 | 177,717,702 | 4,832,360 / 8,066,810 / 23,909,154 / 140,909,378 | x26.6 |
| word: common (0.1% to 50%) | 35 | 51.1 | 58.184 | 0.183 | n/a | 1,083,973 | 55,430,787 | 198,664 / 377,460 / 7,543,681 / 47,310,982 | x46.2 |
| word: in most spans (50% or more) | 7 | 19.6 | 22.612 | 1.049 | n/a | 3,089,780 | 60,566,932 | 3,240,574 / 4,825,500 / 7,650,949 / 44,849,909 | x17.8 |
| word: not in the data | 5 | n/a | n/a | n/a | n/a | 0 | 0 | 0 / 0 / 0 / 0 | n/a |
| word: rare (under 0.1% of spans) | 22 | 72.9 | 80.797 | 0.1 | n/a | 3,842 | 280,252 | 383 / 752 / 30,812 / 248,305 | x67.2 |

### real-lmcache

| Kind of needle | Needles | Steps: pieces / today | Median of a needle | List entries | Positions | Steps today | Steps with pieces | of them: lists and positions / piece columns / p_trace entries / recipe values | Steps if the trace term were on spans only |
|---|---|---|---|---|---|---|---|---|---|
| letters inside a word | 6 | 2.634 | 2.801 | 0.184 | n/a | 2,793,694 | 7,357,812 | 1,251,408 / 269,966 / 971,311 / 4,865,127 | x2.37 |
| phrase: every match inside a piece or inline | 75 | 0.127 | 0.122 | 0.999 | 0.024 | 209,053,611 | 26,475,769 | 8,346,056 / 188,332 / 3,089,850 / 14,851,531 | x0.12 |
| phrase: found only over a border in some span | 85 | 0.1 | 0.192 | 1.529 | 0.026 | 1,151,656,672 | 115,592,019 | 60,042,044 / 247,460 / 13,454,270 / 41,848,245 | x0.09 |
| phrase: not in the data | 46 | 0.114 | 0.043 | 1.159 | 0.022 | 115,681,251 | 13,167,698 | 5,317,148 / 11,378 / 2,287,525 / 5,551,647 | x0.10 |
| phrase: some matches over a border | 15 | 0.365 | 0.338 | 2.742 | 0.12 | 53,926,562 | 19,699,149 | 10,158,006 / 323,082 / 1,763,747 / 7,454,314 | x0.34 |
| two words | 15 | 28.8 | 34.849 | 0.817 | n/a | 877,203 | 25,275,140 | 716,708 / 1,150,652 / 3,808,472 / 19,599,308 | x25.6 |
| word: common (0.1% to 50%) | 31 | 55.5 | 56.918 | 0.185 | n/a | 143,175 | 7,951,604 | 26,451 / 52,158 / 1,269,564 / 6,603,431 | x48.9 |
| word: in most spans (50% or more) | 7 | 21.1 | 23.689 | 1.05 | n/a | 409,852 | 8,633,651 | 430,173 / 707,198 / 1,222,582 / 6,273,698 | x18.8 |
| word: not in the data | 5 | n/a | n/a | n/a | n/a | 0 | 0 | 0 / 0 / 0 / 0 | n/a |
| word: rare (under 0.1% of spans) | 26 | 66.4 | 57.571 | 0.264 | n/a | 579 | 38,462 | 153 / 288 / 7,951 / 30,070 | x55.8 |

### real-lmcache-new

| Kind of needle | Needles | Steps: pieces / today | Median of a needle | List entries | Positions | Steps today | Steps with pieces | of them: lists and positions / piece columns / p_trace entries / recipe values | Steps if the trace term were on spans only |
|---|---|---|---|---|---|---|---|---|---|
| letters inside a word | 6 | 1.691 | 1.874 | 1.193 | n/a | 1,351,155 | 2,284,535 | 876,145 / 213,508 / 809,322 / 385,560 | x1.25 |
| phrase: every match inside a piece or inline | 74 | 2.712 | 2.843 | 3.522 | 1.643 | 6,378,773 | 17,299,642 | 13,509,453 / 406,200 / 2,383,039 / 1,000,950 | x2.43 |
| phrase: found only over a border in some span | 91 | 2.293 | 3.019 | 10.5 | 1.005 | 12,595,477 | 28,887,625 | 21,986,033 / 229,926 / 5,071,097 / 1,600,569 | x1.96 |
| phrase: not in the data | 44 | 0.906 | 1.763 | 7.564 | 0.339 | 2,051,401 | 1,858,570 | 1,513,207 / 2,678 / 332,838 / 9,847 | x0.75 |
| phrase: some matches over a border | 11 | 2.529 | 2.446 | 5.78 | 1.083 | 821,203 | 2,076,727 | 1,295,345 / 17,382 / 576,120 / 187,880 | x1.95 |
| two words | 15 | 14.5 | 19.43 | 1.239 | n/a | 537,329 | 7,797,815 | 665,643 / 1,010,708 / 4,144,997 / 1,976,467 | x8.87 |
| word: common (0.1% to 50%) | 29 | 32.8 | 59.979 | 1.221 | n/a | 144,917 | 4,752,939 | 176,881 / 309,798 / 2,889,510 / 1,376,750 | x18.2 |
| word: in most spans (50% or more) | 7 | 7.312 | 8.211 | 1.232 | n/a | 415,613 | 3,038,868 | 512,172 / 846,698 / 1,137,890 / 542,108 | x5.31 |
| word: not in the data | 5 | n/a | n/a | n/a | n/a | 0 | 0 | 0 / 0 / 0 / 0 | n/a |
| word: rare (under 0.1% of spans) | 28 | 81.9 | 84.5 | 0.823 | n/a | 401 | 32,840 | 330 / 630 / 21,795 / 10,085 | x41.9 |

## 7. Other shapes, measured (the pieces index only; no queries)

Each row is a run with `sizes-only`. The first row of a data set is the design (from the full run with the same settings).

| Data set | Settings | Run | Piece target | Known end piece | Recipe value | Piece time | Pieces | Runs | Repeat share | Recipe column bytes | per run | Span index bytes | % of raw | Points of raw against the design |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| heavy | zstd 9, 1048576 B | the design | 1024 | yes | first * 2^20 + count - 1 | the start of the span that made it | 1,050,937 | 932,250 | 74.4% | 3,825,635 | 4.10 | 834,118,810 | 17.53 | 0 |
| heavy | zstd 9, 1048576 B | heavy-no-known-end | 1024 | no | first * 2^20 + count - 1 | the start of the span that made it | 1,070,829 | 911,982 | 72.2% | 3,749,717 | 4.11 | 868,833,381 | 18.26 | 0.73 |
| heavy | zstd 9, 1048576 B | heavy-runbits0 | 1024 | yes | first * 2^0 + count - 1 | the start of the span that made it | 1,050,937 | 4,117,704 | 74.4% | 4,730,033 | 1.15 | 835,023,208 | 17.55 | 0.02 |
| heavy | zstd 9, 1048576 B | heavy-runbits8-hourtime | 1024 | yes | first * 2^8 + count - 1 | the start of the hour | 1,050,937 | 932,250 | 74.4% | 2,425,771 | 2.60 | 832,720,556 | 17.50 | -0.03 |
| heavy | zstd 9, 1048576 B | heavy-target2048 | 2048 | yes | first * 2^20 + count - 1 | the start of the span that made it | 629,429 | 901,518 | 72.0% | 3,572,307 | 3.96 | 861,399,688 | 18.10 | 0.57 |
| heavy | zstd 9, 1048576 B | heavy-target4096 | 4096 | yes | first * 2^20 + count - 1 | the start of the span that made it | 413,159 | 810,133 | 68.2% | 3,126,367 | 3.86 | 913,018,677 | 19.19 | 1.66 |
| heavy | zstd 9, 1048576 B | heavy-target512 | 512 | yes | first * 2^20 + count - 1 | the start of the span that made it | 1,887,823 | 938,380 | 75.8% | 4,012,085 | 4.28 | 834,951,209 | 17.55 | 0.02 |
| real-lmcache | zstd 9, 1048576 B | the design | 1024 | yes | first * 2^20 + count - 1 | the start of the span that made it | 136,787 | 921,185 | 94.5% | 3,461,343 | 3.76 | 68,714,924 | 2.72 | 0 |
| real-lmcache | zstd 9, 1048576 B | real-lmcache-no-known-end | 1024 | no | first * 2^20 + count - 1 | the start of the span that made it | 141,495 | 569,264 | 92.9% | 2,214,326 | 3.89 | 78,902,046 | 3.12 | 0.40 |
| real-lmcache | zstd 9, 1048576 B | real-lmcache-runbits0 | 1024 | yes | first * 2^0 + count - 1 | the start of the span that made it | 136,787 | 2,323,483 | 94.5% | 2,587,732 | 1.11 | 67,841,311 | 2.69 | -0.03 |
| real-lmcache | zstd 9, 1048576 B | real-lmcache-runbits8-hourtime | 1024 | yes | first * 2^8 + count - 1 | the start of the hour | 136,787 | 921,185 | 94.5% | 2,076,696 | 2.25 | 67,207,473 | 2.66 | -0.06 |
| real-lmcache | zstd 9, 1048576 B | real-lmcache-target2048 | 2048 | yes | first * 2^20 + count - 1 | the start of the span that made it | 97,825 | 733,610 | 93.9% | 2,748,820 | 3.75 | 71,070,439 | 2.81 | 0.09 |
| real-lmcache | zstd 9, 1048576 B | real-lmcache-target4096 | 4096 | yes | first * 2^20 + count - 1 | the start of the span that made it | 80,261 | 578,973 | 92.8% | 2,174,640 | 3.76 | 76,844,937 | 3.04 | 0.32 |
| real-lmcache | zstd 9, 1048576 B | real-lmcache-target512 | 512 | yes | first * 2^20 + count - 1 | the start of the span that made it | 205,041 | 1,303,504 | 95.0% | 4,919,736 | 3.77 | 69,189,207 | 2.74 | 0.02 |
| real-swe-smith-full-history | zstd 9, 1048576 B | the design | 1024 | yes | first * 2^20 + count - 1 | the start of the span that made it | 788,471 | 6,462,061 | 93.6% | 23,998,970 | 3.71 | 391,687,865 | 3.25 | 0 |
| real-swe-smith-full-history | zstd 9, 1048576 B | real-swe-smith-full-history-no-known-end | 1024 | no | first * 2^20 + count - 1 | the start of the span that made it | 816,022 | 4,225,036 | 91.6% | 16,143,005 | 3.82 | 448,288,978 | 3.72 | 0.47 |
| real-swe-smith-full-history | zstd 9, 1048576 B | real-swe-smith-full-history-runbits0 | 1024 | yes | first * 2^0 + count - 1 | the start of the span that made it | 788,471 | 12,083,381 | 93.6% | 13,428,428 | 1.11 | 381,117,313 | 3.17 | -0.09 |
| real-swe-smith-full-history | zstd 9, 1048576 B | real-swe-smith-full-history-runbits8-hourtime | 1024 | yes | first * 2^8 + count - 1 | the start of the hour | 788,471 | 6,462,066 | 93.6% | 14,286,545 | 2.21 | 381,118,499 | 3.17 | -0.09 |
| real-swe-smith-full-history | zstd 9, 1048576 B | real-swe-smith-full-history-target512 | 512 | yes | first * 2^20 + count - 1 | the start of the span that made it | 1,195,008 | 8,674,870 | 94.5% | 32,588,933 | 3.76 | 388,371,683 | 3.23 | -0.03 |
| real-swe-smith | zstd 9, 1048576 B | the design | 1024 | yes | first * 2^20 + count - 1 | the start of the span that made it | 674,847 | 535,774 | 34.0% | 2,856,315 | 5.33 | 329,336,804 | 27.55 | 0 |
| real-swe-smith | zstd 9, 1048576 B | real-swe-smith-no-known-end | 1024 | no | first * 2^20 + count - 1 | the start of the span that made it | 675,414 | 522,841 | 33.7% | 2,815,096 | 5.38 | 329,931,890 | 27.60 | 0.05 |
| real-swe-smith | zstd 9, 1048576 B | real-swe-smith-runbits0 | 1024 | yes | first * 2^0 + count - 1 | the start of the span that made it | 674,847 | 1,047,600 | 34.0% | 2,127,809 | 2.03 | 328,608,298 | 27.49 | -0.06 |
| real-swe-smith | zstd 9, 1048576 B | real-swe-smith-runbits8-hourtime | 1024 | yes | first * 2^8 + count - 1 | the start of the hour | 674,847 | 535,778 | 34.0% | 2,050,516 | 3.83 | 328,076,707 | 27.45 | -0.11 |
| real-swe-smith | zstd 9, 1048576 B | real-swe-smith-target2048 | 2048 | yes | first * 2^20 + count - 1 | the start of the span that made it | 504,638 | 464,775 | 25.5% | 2,481,147 | 5.34 | 342,533,280 | 28.66 | 1.10 |
| real-swe-smith | zstd 9, 1048576 B | real-swe-smith-target4096 | 4096 | yes | first * 2^20 + count - 1 | the start of the span that made it | 426,885 | 422,258 | 17.7% | 2,253,244 | 5.34 | 357,817,574 | 29.93 | 2.38 |
| real-swe-smith | zstd 9, 1048576 B | real-swe-smith-target512 | 512 | yes | first * 2^20 + count - 1 | the start of the span that made it | 1,028,963 | 664,538 | 42.6% | 3,497,828 | 5.26 | 322,849,950 | 27.01 | -0.54 |

## 8. The stop rules of the design

| Rule | Measured | Result |
|---|---|---|
| `heavy` at most 0.26 of raw, with today's blocks | 0.215 | holds |
| `heavy` at most 0.26, with zstd 9 and 1 MB blocks | 0.176 | holds |
| swe-smith with the full history at most 0.06, with today's blocks | 0.041 | holds |
| swe-smith with the full history at most 0.06, with zstd 9 and 1 MB blocks | 0.033 | holds |
| `real-swe-smith` with zstd 9 and 1 MB blocks smaller than "settings only" (0.332) | 0.277 | holds |
| No text whose words or positions change with the cut | 0 of 5,099,888 texts (all runs) | holds |
| No wrong answer | 0 of 4,308 needle runs | holds |

Sources of "today": `results/disk-parts-heavy.json`, `results/disk-parts-heavy-zstd9-b1048576.json`, `results/disk-parts-small.json`, `results/disk-parts-small-zstd9-b1048576.json`, `results/disk-parts-real-swe-smith.json`, `results/disk-parts-real-swe-smith-zstd9-b1048576.json`, `results/disk-parts-real-wildchat.json`, `results/disk-parts-real-wildchat-zstd9-b1048576.json`, `../t3-b4a2b3d5/results/disk-parts-real-lmcache.json`, `../t3-b4a2b3d5/results/disk-parts-real-lmcache-zstd9-b1048576.json`, `../t3-b4a2b3d5/results/disk-parts-real-lmcache-new.json`, `../t3-b4a2b3d5/results/disk-parts-real-lmcache-new-zstd9-b1048576.json`.

