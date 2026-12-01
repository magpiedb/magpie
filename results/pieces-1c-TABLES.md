# Words on the span (W), and pieces only for text that repeats (R) (ANU-72, step 1c)

Made by `node bench/magpie/pieces-table1c.mjs` from `results/pieces-1c-*.json` (runs of `bench/magpie/pieces1c.sh`). One machine. Bytes and counts; **no time was measured**.
The pieces index is a throw-away Tantivy index (the store was not changed). "Today" is the control: the same program with every text on its span.

- **Step 1b**: every text of 256 bytes or more is kept as pieces; every search goes from pieces to spans (`PieceJoin`).
- **W**: a span whose text is kept as pieces also has the words of that text, in a field for each text field (`w_in`, `w_out`) with span ids only (no positions, no counts). A search for one word (a word, each word of "two words", letters inside a word) reads span lists only.
- **R 0.25 / 0.5 / 0.75**: a text of 256 bytes or more is kept as pieces only when that share of its bytes or more is in pieces that its trace has seen before in the same hour (in a piece, in an inline text, or earlier in the same text). Else it stays on the span, as today. The writer remembers the hash of each piece of an inline text; a piece first seen inline is stored a second time when a later text is kept as pieces.
- **W+R**: both.

Each data set has four indexes (every long text as pieces; R with each share), each with the words fields. Three configs are counted on each index:

| Config | What |
|---|---|
| `new` | step 1b as it is (its config `new`): every text condition goes through PieceJoin; the words fields are not read |
| `w` | W: a part of one word (a word, each word of `two words`, letters inside a word) asks the span lists of the inline texts and of the words fields; no step 1, no step 2. A phrase as in `new` |
| `w+filter` | W, and a phrase first asks the words fields for the spans that have all its words in one text: a segment with no such span runs no step, and a few such spans are tested one by one |

"Step 1b" in the tables is config `new` on the index with every long text as pieces, and its bytes are that index without the words fields. "R" alone is config `new` on an R index, and its bytes are that index without the words fields.

## 1. Store bytes / raw bytes

A total is the span index (without `s_trace`, as the proposal of step 1b) plus the traces index of today's store of the same data (`disk-parts-*.json`, as the tables of steps 1 and 1b). The zstd 9 rows are not a second index: the stored documents of the index were written again with zstd 9 and 1 MB blocks through Tantivy's `StoreWriter`, and replace its `.store` files (section 7 has the check of this against the built indexes of step 1b). **Bold**: the smallest of a row. Under 1.00 in the last column: smaller than today.

| Data set | Settings | Today | Step 1b | W | R 0.25 | R 0.5 | R 0.75 | W+R 0.25 | W+R 0.5 | W+R 0.75 | Best with pieces / today |
|---|---|---|---|---|---|---|---|---|---|---|---|
| heavy | zstd 3, 16 KB blocks | 0.728 | **0.217** | 0.343 | 0.357 | 0.357 | 0.359 | 0.446 | 0.446 | 0.447 | 0.30 |
| heavy | zstd 9, 1 MB blocks | 0.424 | **0.177** | 0.304 | 0.251 | 0.251 | 0.251 | 0.339 | 0.339 | 0.340 | 0.42 |
| small | zstd 3, 16 KB blocks | 0.542 | **0.452** | 0.576 | 0.465 | 0.490 | 0.546 | 0.545 | 0.559 | 0.584 | 0.83 |
| small | zstd 9, 1 MB blocks | 0.457 | **0.397** | 0.521 | 0.405 | 0.424 | 0.464 | 0.484 | 0.492 | 0.503 | 0.87 |
| real-swe-smith | zstd 3, 16 KB blocks | 0.437 | **0.350** | 0.406 | 0.453 | 0.454 | 0.452 | 0.476 | 0.473 | 0.467 | 0.80 |
| real-swe-smith | zstd 9, 1 MB blocks | 0.332 | **0.279** | 0.335 | 0.344 | 0.344 | 0.343 | 0.367 | 0.364 | 0.358 | 0.84 |
| real-wildchat | zstd 3, 16 KB blocks | 0.719 | **0.697** | 0.810 | 0.756 | 0.752 | 0.750 | 0.782 | 0.774 | 0.770 | 0.97 |
| real-wildchat | zstd 9, 1 MB blocks | 0.618 | **0.608** | 0.721 | 0.649 | 0.645 | 0.643 | 0.675 | 0.667 | 0.663 | 0.98 |
| real-lmcache-new | zstd 3, 16 KB blocks | 0.501 | **0.443** | 0.509 | 0.519 | 0.517 | 0.516 | 0.541 | 0.535 | 0.530 | 0.88 |
| real-lmcache-new | zstd 9, 1 MB blocks | 0.373 | **0.332** | 0.397 | 0.388 | 0.387 | 0.386 | 0.410 | 0.405 | 0.400 | 0.89 |
| real-lmcache | zstd 3, 16 KB blocks | 0.494 | **0.037** | 0.059 | 0.052 | 0.053 | 0.053 | 0.072 | 0.073 | 0.073 | 0.07 |
| real-lmcache | zstd 9, 1 MB blocks | 0.268 | **0.028** | 0.051 | 0.037 | 0.038 | 0.038 | 0.057 | 0.057 | 0.058 | 0.10 |
| real-swe-smith-full-history | zstd 3, 16 KB blocks | 0.430 | **0.041** | 0.065 | 0.053 | 0.055 | 0.056 | 0.074 | 0.075 | 0.076 | 0.10 |
| real-swe-smith-full-history | zstd 9, 1 MB blocks | 0.247 | **0.033** | 0.057 | 0.041 | 0.041 | 0.042 | 0.061 | 0.062 | 0.062 | 0.13 |

## 2. The span index by part, % of the raw bytes

Zstd 3 and 16 KB blocks, as built; "stored, zstd 9" is the stored documents written again with zstd 9 and 1 MB blocks. "Pieces: lists / positions / word lists": the index of the text of the pieces (`p_text`). "Inline": the index of the texts that stay on the span (`input`, `output`). "Search fields": `p_num`, `p_len`, `p_trace`, `r_piece` (the fields of step 1b without `s_trace`). "Words fields": `w_in` and `w_out`, lists and word lists; they are in the W columns of section 1 only. "Rest": the other fields of a span, fieldnorms, file ends. The row "today" is the control.

### heavy

| Index | Stored | Stored, zstd 9 | Pieces: lists | Pieces: positions | Pieces: word lists | Inline: lists | Inline: positions | Inline: word lists | Recipes | Search fields | Words fields | Rest | Sum (with the words fields) |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| today | 42.05 | 11.61 | - | - | - | 12.12 | 18.14 | 0.24 | - | - | - | 0.21 | 72.77 |
| every long text as pieces | 12.51 | 8.53 | 4.75 | 3.27 | 0.12 | 0.03 | 0.01 | 0.05 | 0.05 | 0.25 | 12.62 | 0.62 | 34.29 |
| R 0.25 | 19.85 | 9.17 | 3.90 | 2.52 | 0.11 | 4.60 | 3.76 | 0.22 | 0.01 | 0.18 | 8.87 | 0.53 | 44.56 |
| R 0.5 | 19.86 | 9.17 | 3.90 | 2.52 | 0.11 | 4.60 | 3.76 | 0.22 | 0.01 | 0.18 | 8.87 | 0.53 | 44.56 |
| R 0.75 | 19.91 | 9.18 | 3.90 | 2.52 | 0.11 | 4.63 | 3.78 | 0.22 | 0.01 | 0.18 | 8.85 | 0.53 | 44.66 |

### small

| Index | Stored | Stored, zstd 9 | Pieces: lists | Pieces: positions | Pieces: word lists | Inline: lists | Inline: positions | Inline: word lists | Recipes | Search fields | Words fields | Rest | Sum (with the words fields) |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| today | 23.17 | 14.66 | - | - | - | 14.41 | 8.79 | 0.25 | - | - | - | 5.89 | 52.51 |
| every long text as pieces | 19.95 | 14.47 | 7.47 | 3.79 | 0.13 | 2.32 | 0.73 | 0.22 | 0.41 | 0.75 | 12.38 | 7.76 | 55.90 |
| R 0.25 | 20.44 | 14.43 | 4.45 | 2.10 | 0.12 | 7.06 | 2.89 | 0.24 | 0.12 | 0.45 | 7.93 | 6.97 | 52.77 |
| R 0.5 | 21.22 | 14.62 | 4.25 | 1.98 | 0.12 | 8.38 | 3.71 | 0.25 | 0.10 | 0.42 | 6.81 | 6.93 | 54.16 |
| R 0.75 | 23.00 | 14.88 | 3.33 | 1.46 | 0.12 | 11.44 | 6.17 | 0.25 | 0.06 | 0.32 | 3.84 | 6.75 | 56.73 |

### real-swe-smith

| Index | Stored | Stored, zstd 9 | Pieces: lists | Pieces: positions | Pieces: word lists | Inline: lists | Inline: positions | Inline: word lists | Recipes | Search fields | Words fields | Rest | Sum (with the words fields) |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| today | 18.72 | 8.21 | - | - | - | 7.10 | 14.88 | 0.60 | - | - | - | 2.24 | 43.53 |
| every long text as pieces | 15.45 | 8.32 | 6.17 | 8.03 | 0.31 | 0.54 | 0.28 | 0.05 | 0.17 | 0.49 | 5.59 | 3.42 | 40.50 |
| R 0.25 | 19.46 | 8.57 | 3.57 | 4.47 | 0.27 | 5.00 | 8.67 | 0.41 | 0.05 | 0.26 | 2.30 | 2.98 | 47.44 |
| R 0.5 | 19.46 | 8.54 | 3.11 | 3.87 | 0.26 | 5.40 | 9.54 | 0.43 | 0.04 | 0.22 | 1.96 | 2.89 | 47.16 |
| R 0.75 | 19.33 | 8.46 | 2.41 | 2.98 | 0.23 | 5.92 | 10.73 | 0.46 | 0.03 | 0.16 | 1.50 | 2.77 | 46.53 |

### real-wildchat

| Index | Stored | Stored, zstd 9 | Pieces: lists | Pieces: positions | Pieces: word lists | Inline: lists | Inline: positions | Inline: word lists | Recipes | Search fields | Words fields | Rest | Sum (with the words fields) |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| today | 31.77 | 21.72 | - | - | - | 13.52 | 17.14 | 2.11 | - | - | - | 4.59 | 69.14 |
| every long text as pieces | 30.87 | 22.04 | 12.68 | 12.15 | 1.56 | 1.40 | 0.61 | 0.37 | 0.23 | 0.79 | 11.34 | 6.30 | 78.29 |
| R 0.25 | 32.62 | 21.97 | 3.25 | 2.97 | 0.64 | 11.88 | 13.90 | 2.07 | 0.05 | 0.24 | 2.67 | 5.20 | 75.50 |
| R 0.5 | 32.55 | 21.93 | 2.75 | 2.52 | 0.55 | 12.17 | 14.41 | 2.09 | 0.04 | 0.21 | 2.21 | 5.12 | 74.62 |
| R 0.75 | 32.53 | 21.91 | 2.48 | 2.27 | 0.52 | 12.31 | 14.70 | 2.10 | 0.04 | 0.19 | 1.99 | 5.09 | 74.21 |

### real-lmcache-new

| Index | Stored | Stored, zstd 9 | Pieces: lists | Pieces: positions | Pieces: word lists | Inline: lists | Inline: positions | Inline: word lists | Recipes | Search fields | Words fields | Rest | Sum (with the words fields) |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| today | 21.73 | 8.92 | - | - | - | 7.28 | 17.35 | 1.52 | - | - | - | 2.08 | 49.95 |
| every long text as pieces | 20.15 | 8.99 | 7.74 | 10.34 | 0.78 | 0.48 | 0.27 | 0.14 | 0.17 | 0.58 | 6.53 | 3.49 | 50.66 |
| R 0.25 | 22.28 | 9.17 | 2.88 | 3.41 | 0.62 | 5.93 | 12.60 | 1.11 | 0.04 | 0.19 | 2.15 | 2.69 | 53.90 |
| R 0.5 | 22.16 | 9.15 | 2.31 | 2.71 | 0.56 | 6.19 | 13.60 | 1.16 | 0.03 | 0.15 | 1.78 | 2.61 | 53.28 |
| R 0.75 | 22.09 | 9.10 | 1.78 | 2.05 | 0.48 | 6.59 | 14.55 | 1.24 | 0.02 | 0.11 | 1.37 | 2.49 | 52.76 |

### real-lmcache

| Index | Stored | Stored, zstd 9 | Pieces: lists | Pieces: positions | Pieces: word lists | Inline: lists | Inline: positions | Inline: word lists | Recipes | Search fields | Words fields | Rest | Sum (with the words fields) |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| today | 25.49 | 2.98 | - | - | - | 2.20 | 21.35 | 0.16 | - | - | - | 0.15 | 49.34 |
| every long text as pieces | 1.55 | 0.67 | 0.64 | 0.86 | 0.08 | 0.03 | 0.02 | 0.01 | 0.08 | 0.13 | 2.27 | 0.26 | 5.92 |
| R 0.25 | 2.24 | 0.74 | 0.50 | 0.68 | 0.08 | 0.40 | 0.85 | 0.10 | 0.02 | 0.12 | 1.98 | 0.24 | 7.20 |
| R 0.5 | 2.29 | 0.74 | 0.50 | 0.68 | 0.08 | 0.41 | 0.89 | 0.10 | 0.02 | 0.12 | 1.97 | 0.24 | 7.28 |
| R 0.75 | 2.30 | 0.75 | 0.49 | 0.67 | 0.08 | 0.42 | 0.90 | 0.10 | 0.02 | 0.11 | 1.97 | 0.24 | 7.30 |

### real-swe-smith-full-history

| Index | Stored | Stored, zstd 9 | Pieces: lists | Pieces: positions | Pieces: word lists | Inline: lists | Inline: positions | Inline: word lists | Recipes | Search fields | Words fields | Rest | Sum (with the words fields) |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| today | 20.67 | 2.38 | - | - | - | 2.87 | 19.11 | 0.14 | - | - | - | 0.22 | 43.00 |
| every long text as pieces | 1.67 | 0.85 | 0.72 | 0.96 | 0.07 | 0.05 | 0.03 | 0.01 | 0.12 | 0.14 | 2.38 | 0.35 | 6.49 |
| R 0.25 | 2.16 | 0.89 | 0.54 | 0.71 | 0.07 | 0.46 | 0.81 | 0.08 | 0.05 | 0.13 | 2.04 | 0.32 | 7.37 |
| R 0.5 | 2.21 | 0.89 | 0.53 | 0.70 | 0.07 | 0.48 | 0.88 | 0.09 | 0.04 | 0.13 | 2.03 | 0.32 | 7.47 |
| R 0.75 | 2.27 | 0.90 | 0.52 | 0.69 | 0.07 | 0.51 | 0.95 | 0.09 | 0.03 | 0.12 | 2.01 | 0.32 | 7.59 |

## 3. The words fields alone

Bytes of `w_in` + `w_out`: the span lists (one entry for each different word of a text kept as pieces, on its span) and the word lists. "Today's lists": the span lists of `input` + `output` of the control, which also hold a count for each entry. "Entries / today": list entries of the words fields against the list entries of today's two text fields.

| Data set | Index | Span lists, bytes | Word lists, bytes | Sum, % of raw | List entries | Bytes per entry | Today's lists, % of raw | Entries / today |
|---|---|---|---|---|---|---|---|---|
| heavy | every long text as pieces | 591,396,385 | 9,188,954 | 12.62 | 398,598,773 | 1.48 | 12.12 | 0.999 |
| heavy | R 0.25 | 417,416,098 | 4,683,249 | 8.87 | 293,692,535 | 1.42 | 12.12 | 0.736 |
| heavy | R 0.5 | 417,390,987 | 4,683,217 | 8.87 | 293,672,738 | 1.42 | 12.12 | 0.736 |
| heavy | R 0.75 | 416,519,047 | 4,682,801 | 8.85 | 293,027,298 | 1.42 | 12.12 | 0.734 |
| small | every long text as pieces | 137,861,811 | 2,338,931 | 12.38 | 80,742,963 | 1.71 | 14.41 | 0.895 |
| small | R 0.25 | 87,665,464 | 2,151,841 | 7.93 | 53,371,376 | 1.64 | 14.41 | 0.592 |
| small | R 0.5 | 74,961,577 | 2,144,294 | 6.81 | 45,308,631 | 1.65 | 14.41 | 0.502 |
| small | R 0.75 | 41,367,314 | 2,104,769 | 3.84 | 24,061,166 | 1.72 | 14.41 | 0.267 |
| real-swe-smith | every long text as pieces | 60,846,966 | 6,028,502 | 5.59 | 46,217,461 | 1.32 | 7.10 | 0.916 |
| real-swe-smith | R 0.25 | 24,188,566 | 3,291,738 | 2.30 | 17,800,499 | 1.36 | 7.10 | 0.353 |
| real-swe-smith | R 0.5 | 20,328,963 | 3,046,715 | 1.96 | 14,788,983 | 1.37 | 7.10 | 0.293 |
| real-swe-smith | R 0.75 | 15,310,237 | 2,653,825 | 1.50 | 10,857,681 | 1.41 | 7.10 | 0.215 |
| real-wildchat | every long text as pieces | 86,652,890 | 15,302,067 | 11.34 | 55,968,558 | 1.55 | 13.52 | 0.905 |
| real-wildchat | R 0.25 | 17,741,016 | 6,291,588 | 2.67 | 10,273,575 | 1.73 | 13.52 | 0.166 |
| real-wildchat | R 0.5 | 14,764,977 | 5,142,574 | 2.21 | 8,621,106 | 1.71 | 13.52 | 0.139 |
| real-wildchat | R 0.75 | 13,223,631 | 4,686,269 | 1.99 | 7,693,794 | 1.72 | 13.52 | 0.124 |
| real-lmcache-new | every long text as pieces | 9,417,549 | 2,224,538 | 6.53 | 7,190,559 | 1.31 | 7.28 | 0.928 |
| real-lmcache-new | R 0.25 | 2,775,177 | 1,066,203 | 2.15 | 1,938,293 | 1.43 | 7.28 | 0.250 |
| real-lmcache-new | R 0.5 | 2,236,988 | 946,221 | 1.78 | 1,541,867 | 1.45 | 7.28 | 0.199 |
| real-lmcache-new | R 0.75 | 1,648,197 | 787,493 | 1.37 | 1,098,399 | 1.50 | 7.28 | 0.142 |
| real-lmcache | every long text as pieces | 53,981,433 | 3,259,966 | 2.27 | 52,223,453 | 1.03 | 2.20 | 0.991 |
| real-lmcache | R 0.25 | 48,099,194 | 2,005,674 | 1.98 | 47,637,369 | 1.01 | 2.20 | 0.904 |
| real-lmcache | R 0.5 | 47,913,803 | 1,953,834 | 1.97 | 47,465,952 | 1.01 | 2.20 | 0.901 |
| real-lmcache | R 0.75 | 47,772,347 | 1,906,335 | 1.97 | 47,361,143 | 1.01 | 2.20 | 0.899 |
| real-swe-smith-full-history | every long text as pieces | 273,210,048 | 13,747,166 | 2.38 | 236,461,146 | 1.16 | 2.87 | 0.985 |
| real-swe-smith-full-history | R 0.25 | 237,458,242 | 8,564,552 | 2.04 | 211,618,236 | 1.12 | 2.87 | 0.882 |
| real-swe-smith-full-history | R 0.5 | 235,545,917 | 8,297,714 | 2.03 | 209,984,240 | 1.12 | 2.87 | 0.875 |
| real-swe-smith-full-history | R 0.75 | 233,661,668 | 8,076,060 | 2.01 | 208,228,309 | 1.12 | 2.87 | 0.868 |

## 4. Where the text is: inline or pieces

Shares of the text bytes (input + output of every span). "Short": texts under 256 bytes. "Long, inline": texts of 256 bytes or more that stay on the span because too little of them is a repeat (R). "Their bytes seen before": the bytes of those inline texts that were in pieces the trace had seen: pieces would have kept them once. "Stored twice": bytes of pieces whose text was first stored in an inline text. "New in pieces": the bytes of the pieces made, of the text kept as pieces (the rest of that text is a repeat and costs a recipe value).

| Data set | Index | Short, inline | Long, inline | As pieces | Long texts inline / as pieces | Their bytes seen before, % of text | Stored twice, % of text | Pieces | Piece bytes, % of text | New in pieces |
|---|---|---|---|---|---|---|---|---|---|---|
| heavy | every long text as pieces | 0.10% | 0.00% | 99.90% | 0 / 194,181 | 0.00 | 0.00 | 1,050,937 | 25.55 | 25.6% |
| heavy | R 0.25 | 0.10% | 22.85% | 77.05% | 135,585 / 58,596 | 0.03 | 16.80 | 804,662 | 19.52 | 25.3% |
| heavy | R 0.5 | 0.10% | 22.85% | 77.05% | 135,591 / 58,590 | 0.03 | 16.80 | 804,661 | 19.52 | 25.3% |
| heavy | R 0.75 | 0.10% | 23.00% | 76.90% | 135,937 / 58,244 | 0.13 | 16.84 | 804,623 | 19.52 | 25.4% |
| small | every long text as pieces | 10.17% | 0.00% | 89.83% | 0 / 914,622 | 0.00 | 0.00 | 974,502 | 47.22 | 52.6% |
| small | R 0.25 | 10.17% | 29.81% | 60.02% | 584,831 / 329,791 | 0.26 | 7.76 | 485,103 | 25.44 | 42.4% |
| small | R 0.5 | 10.17% | 38.72% | 51.11% | 641,240 / 273,382 | 3.72 | 11.72 | 459,784 | 23.95 | 46.9% |
| small | R 0.75 | 10.17% | 62.67% | 27.16% | 745,548 / 169,074 | 19.21 | 13.81 | 347,925 | 17.58 | 64.7% |
| real-swe-smith | every long text as pieces | 3.43% | 0.00% | 96.57% | 0 / 382,268 | 0.00 | 0.00 | 674,847 | 63.68 | 66.0% |
| real-swe-smith | R 0.25 | 3.43% | 55.33% | 41.24% | 272,471 / 109,797 | 0.69 | 26.65 | 372,444 | 35.74 | 86.7% |
| real-swe-smith | R 0.5 | 3.43% | 61.32% | 35.24% | 298,641 / 83,627 | 2.92 | 25.88 | 315,081 | 31.21 | 88.6% |
| real-swe-smith | R 0.75 | 3.43% | 69.53% | 27.04% | 329,100 / 53,168 | 8.15 | 21.73 | 231,591 | 24.09 | 89.1% |
| real-wildchat | every long text as pieces | 4.55% | 0.00% | 95.45% | 0 / 501,323 | 0.00 | 0.00 | 800,002 | 77.88 | 81.7% |
| real-wildchat | R 0.25 | 4.55% | 76.46% | 18.99% | 418,680 / 82,643 | 0.95 | 16.11 | 190,875 | 18.56 | 97.9% |
| real-wildchat | R 0.5 | 4.55% | 79.30% | 16.15% | 431,454 / 69,869 | 1.95 | 15.20 | 155,414 | 15.82 | 98.1% |
| real-wildchat | R 0.75 | 4.55% | 80.60% | 14.85% | 438,771 / 62,552 | 2.75 | 14.49 | 137,162 | 14.61 | 98.5% |
| real-lmcache-new | every long text as pieces | 3.31% | 0.00% | 96.69% | 0 / 62,725 | 0.00 | 0.00 | 121,737 | 73.00 | 75.6% |
| real-lmcache-new | R 0.25 | 3.31% | 69.10% | 27.59% | 51,125 / 11,600 | 3.19 | 17.95 | 40,528 | 25.08 | 90.9% |
| real-lmcache-new | R 0.5 | 3.31% | 74.75% | 21.94% | 54,092 / 8,633 | 5.20 | 16.65 | 32,135 | 20.15 | 91.8% |
| real-lmcache-new | R 0.75 | 3.31% | 80.29% | 16.40% | 57,494 / 5,231 | 8.72 | 13.72 | 23,094 | 15.20 | 92.7% |
| real-lmcache | every long text as pieces | 0.19% | 0.00% | 99.81% | 0 / 67,274 | 0.00 | 0.00 | 136,787 | 5.49 | 5.5% |
| real-lmcache | R 0.25 | 0.19% | 4.21% | 95.61% | 39,814 / 27,460 | 0.20 | 2.78 | 97,968 | 4.26 | 4.5% |
| real-lmcache | R 0.5 | 0.19% | 4.41% | 95.41% | 40,723 / 26,551 | 0.27 | 2.89 | 97,220 | 4.23 | 4.4% |
| real-lmcache | R 0.75 | 0.19% | 4.49% | 95.32% | 41,569 / 25,705 | 0.32 | 2.90 | 96,473 | 4.21 | 4.4% |
| real-swe-smith-full-history | every long text as pieces | 0.25% | 0.00% | 99.75% | 0 / 427,551 | 0.00 | 0.00 | 788,471 | 6.41 | 6.4% |
| real-swe-smith-full-history | R 0.25 | 0.25% | 4.40% | 95.35% | 217,397 / 210,154 | 0.05 | 2.68 | 576,964 | 4.74 | 5.0% |
| real-swe-smith-full-history | R 0.5 | 0.25% | 4.76% | 94.99% | 230,282 / 197,269 | 0.18 | 2.83 | 566,140 | 4.67 | 4.9% |
| real-swe-smith-full-history | R 0.75 | 0.25% | 5.17% | 94.58% | 243,871 / 183,680 | 0.44 | 2.91 | 555,153 | 4.60 | 4.9% |

## 5. Counted steps of a search: with pieces / today

Steps = list entries + positions + words of word lists walked + piece column values + piece list entries + scan list entries + recipe values, summed over the needles of a kind (the rule is at the top of `bench/magpie/src/pieces/join.rs`). A look-up of a word in a word list is not a step. Under each index: config `new` (the search of step 1b), `w`, `w+filter`. "1b, its file": config `new` in `results/pieces-1b-*.json`; the first `new` column must give the same number (same needles, same rule, same pieces). **A step is not a time**: the timed runs of step 1b gave 2 to 9 times for phrases whose counted steps were 1.0 to 1.4 times.

The needles of step 1b are the same here; the last kind is new (40 phrases of three words, each from another sample text).

### heavy

381 needles. Segments of the index with every long text as pieces: 8.

| Kind of needle | Needles | Steps today | 1b, its file | All: `new` | All: `w` | All: `w+filter` | R 0.25: `new` | R 0.25: `w` | R 0.25: `w+filter` | R 0.5: `new` | R 0.5: `w` | R 0.5: `w+filter` | R 0.75: `new` | R 0.75: `w` | R 0.75: `w+filter` |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 21 | 92 | x2.37 | x2.37 | x1.00 | x1.00 | x1.13 | x1.00 | x1.00 | x1.13 | x1.00 | x1.00 | x1.13 | x1.00 | x1.00 |
| word: common (0.1% to 50%) | 24 | 393,215 | x2.10 | x2.10 | x1.00 | x1.00 | x1.92 | x1.00 | x1.00 | x1.92 | x1.00 | x1.00 | x1.92 | x1.00 | x1.00 |
| word: in most spans (50% or more) | 7 | 1,069,282 | x6.19 | x6.19 | x1.00 | x1.00 | x5.65 | x1.00 | x1.00 | x5.65 | x1.00 | x1.00 | x5.64 | x1.00 | x1.00 |
| two words | 15 | 906,827 | x3.47 | x3.47 | x1.00 | x1.00 | x2.99 | x1.00 | x1.00 | x2.99 | x1.00 | x1.00 | x2.99 | x1.00 | x1.00 |
| letters inside a word | 7 | 12,761,429 | x0.75 | x0.75 | x1.12 | x1.12 | x1.18 | x1.26 | x1.26 | x1.18 | x1.26 | x1.26 | x1.18 | x1.26 | x1.26 |
| phrase: every match inside a piece or inline | 88 | 20,731,816 | x0.11 | x0.11 | x0.11 | x0.18 | x0.19 | x0.19 | x0.24 | x0.19 | x0.19 | x0.24 | x0.20 | x0.20 | x0.24 |
| phrase: found only over a border in some span | 89 | 8,475,110 | x0.10 | x0.10 | x0.10 | x0.20 | x0.13 | x0.13 | x0.20 | x0.13 | x0.13 | x0.20 | x0.13 | x0.13 | x0.20 |
| phrase: not in the data | 45 | 971,061 | x0.42 | x0.42 | x0.42 | x0.95 | x0.42 | x0.42 | x0.84 | x0.42 | x0.42 | x0.84 | x0.42 | x0.42 | x0.84 |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 1,542,453 | x0.24 | x0.24 | x0.24 | x0.54 | x0.24 | x0.24 | x0.48 | x0.24 | x0.24 | x0.48 | x0.24 | x0.24 | x0.48 |
| phrase: three words from three texts (new in step 1c) | 40 | 10,135,231 | none | x0.06 | x0.06 | x0.11 | x0.08 | x0.08 | x0.13 | x0.08 | x0.08 | x0.13 | x0.08 | x0.08 | x0.13 |

### small

383 needles. Segments of the index with every long text as pieces: 2.

| Kind of needle | Needles | Steps today | 1b, its file | All: `new` | All: `w` | All: `w+filter` | R 0.25: `new` | R 0.25: `w` | R 0.25: `w+filter` | R 0.5: `new` | R 0.5: `w` | R 0.5: `w+filter` | R 0.75: `new` | R 0.75: `w` | R 0.75: `w+filter` |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 19 | 11,106 | x1.97 | x1.97 | x1.00 | x1.00 | x1.51 | x1.00 | x1.00 | x1.48 | x1.00 | x1.00 | x1.35 | x1.00 | x1.00 |
| word: common (0.1% to 50%) | 38 | 2,632,691 | x2.28 | x2.28 | x1.00 | x1.00 | x1.91 | x1.00 | x1.00 | x1.86 | x1.00 | x1.00 | x1.58 | x1.00 | x1.00 |
| word: in most spans (50% or more) | 2 | 1,329,116 | x2.40 | x2.40 | x1.00 | x1.00 | x1.91 | x1.00 | x1.00 | x1.85 | x1.00 | x1.00 | x1.59 | x1.00 | x1.00 |
| two words | 15 | 1,121,582 | x2.73 | x2.73 | x1.00 | x1.00 | x2.06 | x1.00 | x1.00 | x1.98 | x1.00 | x1.00 | x1.65 | x1.00 | x1.00 |
| letters inside a word | 7 | 2,906,995 | x1.58 | x1.58 | x1.58 | x1.58 | x1.43 | x1.57 | x1.57 | x1.43 | x1.57 | x1.57 | x1.40 | x1.57 | x1.57 |
| phrase: every match inside a piece or inline | 103 | 260,285 | x1.28 | x1.28 | x1.28 | x2.06 | x0.99 | x0.99 | x1.47 | x1.04 | x1.04 | x1.44 | x1.14 | x1.14 | x1.29 |
| phrase: found only over a border in some span | 72 | 132,072 | x1.36 | x1.36 | x1.36 | x2.14 | x1.03 | x1.03 | x1.58 | x1.07 | x1.07 | x1.56 | x1.16 | x1.16 | x1.41 |
| phrase: not in the data | 42 | 109,383 | x1.34 | x1.34 | x1.34 | x2.21 | x1.04 | x1.04 | x1.61 | x1.09 | x1.09 | x1.57 | x1.17 | x1.17 | x1.38 |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 77,594 | x1.40 | x1.40 | x1.40 | x2.29 | x1.05 | x1.05 | x1.65 | x1.10 | x1.10 | x1.60 | x1.19 | x1.19 | x1.36 |
| phrase: three words from three texts (new in step 1c) | 40 | 71,117 | none | x1.37 | x1.37 | x1.33 | x1.04 | x1.04 | x1.16 | x1.10 | x1.10 | x1.15 | x1.17 | x1.17 | x1.08 |

### real-swe-smith

390 needles. Segments of the index with every long text as pieces: 2.

| Kind of needle | Needles | Steps today | 1b, its file | All: `new` | All: `w` | All: `w+filter` | R 0.25: `new` | R 0.25: `w` | R 0.25: `w+filter` | R 0.5: `new` | R 0.5: `w` | R 0.5: `w+filter` | R 0.75: `new` | R 0.75: `w` | R 0.75: `w+filter` |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 27 | 3,368 | x2.95 | x2.95 | x1.00 | x1.00 | x2.15 | x1.00 | x1.00 | x2.04 | x1.00 | x1.00 | x1.81 | x1.00 | x1.00 |
| word: common (0.1% to 50%) | 30 | 1,059,862 | x3.42 | x3.42 | x1.00 | x1.00 | x2.28 | x1.00 | x1.00 | x2.09 | x1.00 | x1.00 | x1.81 | x1.00 | x1.00 |
| word: in most spans (50% or more) | 6 | 2,463,768 | x2.61 | x2.61 | x1.00 | x1.00 | x1.60 | x1.00 | x1.00 | x1.47 | x1.00 | x1.00 | x1.32 | x1.00 | x1.00 |
| two words | 15 | 3,818,104 | x2.66 | x2.66 | x1.00 | x1.00 | x1.73 | x1.00 | x1.00 | x1.58 | x1.00 | x1.00 | x1.41 | x1.00 | x1.00 |
| letters inside a word | 6 | 3,412,419 | x0.79 | x0.79 | x1.08 | x1.08 | x1.22 | x1.25 | x1.25 | x1.22 | x1.24 | x1.24 | x1.21 | x1.23 | x1.23 |
| phrase: every match inside a piece or inline | 76 | 18,797,278 | x1.39 | x1.39 | x1.39 | x1.68 | x1.11 | x1.11 | x1.19 | x1.09 | x1.09 | x1.15 | x1.05 | x1.05 | x1.08 |
| phrase: some matches over a border | 15 | 1,567,260 | x1.20 | x1.20 | x1.20 | x1.41 | x1.24 | x1.24 | x1.34 | x1.13 | x1.13 | x1.18 | x1.08 | x1.08 | x1.10 |
| phrase: found only over a border in some span | 87 | 19,769,562 | x1.16 | x1.16 | x1.16 | x1.31 | x1.08 | x1.08 | x1.13 | x1.06 | x1.06 | x1.09 | x1.00 | x1.00 | x1.02 |
| phrase: not in the data | 43 | 9,673,163 | x1.15 | x1.15 | x1.15 | x1.29 | x1.16 | x1.16 | x1.21 | x1.13 | x1.13 | x1.16 | x1.10 | x1.10 | x1.12 |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 2,453,313 | x1.08 | x1.08 | x1.08 | x1.41 | x1.13 | x1.13 | x1.25 | x1.10 | x1.10 | x1.21 | x1.03 | x1.03 | x1.11 |
| phrase: three words from three texts (new in step 1c) | 40 | 8,313,363 | none | x1.27 | x1.27 | x1.56 | x1.11 | x1.11 | x1.20 | x1.07 | x1.07 | x1.14 | x1.03 | x1.03 | x1.07 |

### real-wildchat

384 needles. Segments of the index with every long text as pieces: 2.

| Kind of needle | Needles | Steps today | 1b, its file | All: `new` | All: `w` | All: `w+filter` | R 0.25: `new` | R 0.25: `w` | R 0.25: `w+filter` | R 0.5: `new` | R 0.5: `w` | R 0.5: `w+filter` | R 0.75: `new` | R 0.75: `w` | R 0.75: `w+filter` |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 25 | 2,766 | x2.89 | x2.89 | x1.00 | x1.00 | x1.64 | x1.00 | x1.00 | x1.59 | x1.00 | x1.00 | x1.58 | x1.00 | x1.00 |
| word: common (0.1% to 50%) | 35 | 2,269,435 | x3.52 | x3.52 | x1.00 | x1.00 | x1.59 | x1.00 | x1.00 | x1.48 | x1.00 | x1.00 | x1.43 | x1.00 | x1.00 |
| word: in most spans (50% or more) | 1 | 464,219 | x1.38 | x1.38 | x1.00 | x1.00 | x1.20 | x1.00 | x1.00 | x1.19 | x1.00 | x1.00 | x1.19 | x1.00 | x1.00 |
| two words | 15 | 2,033,548 | x3.59 | x3.59 | x1.00 | x1.00 | x1.59 | x1.00 | x1.00 | x1.49 | x1.00 | x1.00 | x1.44 | x1.00 | x1.00 |
| letters inside a word | 6 | 9,799,806 | x1.01 | x1.01 | x1.11 | x1.11 | x1.29 | x1.35 | x1.35 | x1.26 | x1.30 | x1.30 | x1.25 | x1.27 | x1.27 |
| phrase: every match inside a piece or inline | 81 | 1,811,490 | x1.21 | x1.21 | x1.21 | x1.57 | x0.96 | x0.96 | x1.00 | x0.94 | x0.94 | x0.98 | x0.94 | x0.94 | x0.98 |
| phrase: some matches over a border | 4 | 260,107 | x1.22 | x1.22 | x1.22 | x1.40 | x0.95 | x0.95 | x0.97 | x0.98 | x0.98 | x1.00 | x0.93 | x0.93 | x0.97 |
| phrase: found only over a border in some span | 92 | 4,323,748 | x0.98 | x0.98 | x0.98 | x1.18 | x1.02 | x1.02 | x1.06 | x1.02 | x1.02 | x1.06 | x1.02 | x1.02 | x1.05 |
| phrase: not in the data | 42 | 1,180,371 | x1.01 | x1.01 | x1.01 | x1.28 | x0.99 | x0.99 | x1.03 | x0.98 | x0.98 | x1.02 | x0.97 | x0.97 | x1.00 |
| phrase: over a cut, one word changed (new in step 1b) | 38 | 1,018,081 | x0.99 | x0.99 | x0.99 | x1.23 | x0.98 | x0.98 | x1.03 | x1.00 | x1.00 | x1.04 | x1.00 | x1.00 | x1.03 |
| phrase: three words from three texts (new in step 1c) | 40 | 2,700,315 | none | x0.93 | x0.93 | x1.05 | x1.00 | x1.00 | x1.01 | x0.99 | x0.99 | x0.99 | x0.98 | x0.98 | x0.98 |

### real-lmcache-new

390 needles. Segments of the index with every long text as pieces: 1.

| Kind of needle | Needles | Steps today | 1b, its file | All: `new` | All: `w` | All: `w+filter` | R 0.25: `new` | R 0.25: `w` | R 0.25: `w+filter` | R 0.5: `new` | R 0.5: `w` | R 0.5: `w+filter` | R 0.75: `new` | R 0.75: `w` | R 0.75: `w+filter` |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 28 | 401 | x2.71 | x2.71 | x1.00 | x1.00 | x1.80 | x1.00 | x1.00 | x1.67 | x1.00 | x1.00 | x1.47 | x1.00 | x1.00 |
| word: common (0.1% to 50%) | 29 | 144,917 | x3.61 | x3.61 | x1.00 | x1.00 | x1.69 | x1.00 | x1.00 | x1.53 | x1.00 | x1.00 | x1.39 | x1.00 | x1.00 |
| word: in most spans (50% or more) | 7 | 415,613 | x3.47 | x3.47 | x1.00 | x1.00 | x1.55 | x1.00 | x1.00 | x1.40 | x1.00 | x1.00 | x1.27 | x1.00 | x1.00 |
| two words | 15 | 537,329 | x3.33 | x3.33 | x1.00 | x1.00 | x1.53 | x1.00 | x1.00 | x1.39 | x1.00 | x1.00 | x1.28 | x1.00 | x1.00 |
| letters inside a word | 6 | 1,351,155 | x0.83 | x0.83 | x1.05 | x1.05 | x1.19 | x1.20 | x1.20 | x1.19 | x1.19 | x1.19 | x1.18 | x1.18 | x1.18 |
| phrase: every match inside a piece or inline | 74 | 6,378,773 | x1.03 | x1.03 | x1.03 | x1.26 | x1.01 | x1.01 | x1.05 | x1.01 | x1.01 | x1.02 | x1.00 | x1.00 | x1.01 |
| phrase: some matches over a border | 11 | 821,203 | x1.05 | x1.05 | x1.05 | x1.13 | x1.11 | x1.11 | x1.14 | x1.08 | x1.08 | x1.09 | x1.05 | x1.05 | x1.06 |
| phrase: found only over a border in some span | 91 | 12,595,477 | x0.85 | x0.85 | x0.85 | x0.91 | x0.96 | x0.96 | x0.97 | x1.03 | x1.03 | x1.06 | x1.01 | x1.01 | x1.03 |
| phrase: not in the data | 44 | 2,051,401 | x0.49 | x0.49 | x0.49 | x0.54 | x0.96 | x0.96 | x0.97 | x1.01 | x1.01 | x1.02 | x1.00 | x1.00 | x1.01 |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 1,945,353 | x1.86 | x1.86 | x1.86 | x1.93 | x1.09 | x1.09 | x1.11 | x1.04 | x1.04 | x1.05 | x1.00 | x1.00 | x1.01 |
| phrase: three words from three texts (new in step 1c) | 40 | 2,269,845 | none | x1.25 | x1.25 | x1.44 | x1.08 | x1.08 | x1.12 | x1.08 | x1.08 | x1.10 | x1.05 | x1.05 | x1.07 |

### real-lmcache

391 needles. Segments of the index with every long text as pieces: 4.

| Kind of needle | Needles | Steps today | 1b, its file | All: `new` | All: `w` | All: `w+filter` | R 0.25: `new` | R 0.25: `w` | R 0.25: `w+filter` | R 0.5: `new` | R 0.5: `w` | R 0.5: `w+filter` | R 0.75: `new` | R 0.75: `w` | R 0.75: `w+filter` |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 26 | 579 | x2.53 | x2.53 | x1.00 | x1.00 | x2.36 | x1.00 | x1.00 | x2.36 | x1.00 | x1.00 | x2.35 | x1.00 | x1.00 |
| word: common (0.1% to 50%) | 31 | 143,175 | x3.00 | x3.00 | x1.00 | x1.00 | x2.86 | x1.00 | x1.00 | x2.86 | x1.00 | x1.00 | x2.86 | x1.00 | x1.00 |
| word: in most spans (50% or more) | 7 | 409,852 | x4.11 | x4.11 | x1.00 | x1.00 | x3.05 | x1.00 | x1.00 | x3.02 | x1.00 | x1.00 | x2.98 | x1.00 | x1.00 |
| two words | 15 | 877,203 | x4.07 | x4.07 | x1.00 | x1.00 | x3.14 | x1.00 | x1.00 | x3.10 | x1.00 | x1.00 | x3.07 | x1.00 | x1.00 |
| letters inside a word | 6 | 2,793,694 | x0.71 | x0.71 | x1.04 | x1.04 | x1.06 | x1.18 | x1.18 | x1.06 | x1.17 | x1.17 | x1.07 | x1.16 | x1.16 |
| phrase: every match inside a piece or inline | 75 | 209,053,611 | x0.03 | x0.03 | x0.03 | x0.05 | x0.04 | x0.04 | x0.05 | x0.04 | x0.04 | x0.05 | x0.04 | x0.04 | x0.05 |
| phrase: some matches over a border | 15 | 53,926,562 | x0.20 | x0.20 | x0.20 | x0.26 | x0.13 | x0.13 | x0.15 | x0.13 | x0.13 | x0.15 | x0.13 | x0.13 | x0.14 |
| phrase: found only over a border in some span | 85 | 1,151,656,672 | x0.05 | x0.05 | x0.05 | x0.07 | x0.04 | x0.04 | x0.06 | x0.05 | x0.05 | x0.06 | x0.04 | x0.04 | x0.06 |
| phrase: not in the data | 46 | 115,681,251 | x0.08 | x0.08 | x0.08 | x0.10 | x0.06 | x0.06 | x0.08 | x0.06 | x0.06 | x0.08 | x0.06 | x0.06 | x0.08 |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 120,409,486 | x0.06 | x0.06 | x0.06 | x0.08 | x0.05 | x0.05 | x0.07 | x0.05 | x0.05 | x0.07 | x0.05 | x0.05 | x0.07 |
| phrase: three words from three texts (new in step 1c) | 40 | 99,499,249 | none | x0.02 | x0.02 | x0.04 | x0.03 | x0.03 | x0.05 | x0.03 | x0.03 | x0.05 | x0.03 | x0.03 | x0.05 |

### real-swe-smith-full-history

393 needles. Segments of the index with every long text as pieces: 19.

| Kind of needle | Needles | Steps today | 1b, its file | All: `new` | All: `w` | All: `w+filter` | R 0.25: `new` | R 0.25: `w` | R 0.25: `w+filter` | R 0.5: `new` | R 0.5: `w` | R 0.5: `w+filter` | R 0.75: `new` | R 0.75: `w` | R 0.75: `w+filter` |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| word: rare (under 0.1% of spans) | 22 | 3,842 | x2.04 | x2.04 | x1.00 | x1.00 | x1.98 | x1.00 | x1.00 | x1.98 | x1.00 | x1.00 | x1.98 | x1.00 | x1.00 |
| word: common (0.1% to 50%) | 35 | 1,083,973 | x3.25 | x3.25 | x1.00 | x1.00 | x3.13 | x1.00 | x1.00 | x3.12 | x1.00 | x1.00 | x3.11 | x1.00 | x1.00 |
| word: in most spans (50% or more) | 7 | 3,089,780 | x3.80 | x3.80 | x1.00 | x1.00 | x2.92 | x1.00 | x1.00 | x2.87 | x1.00 | x1.00 | x2.82 | x1.00 | x1.00 |
| two words | 15 | 6,031,134 | x4.05 | x4.05 | x1.00 | x1.00 | x3.47 | x1.00 | x1.00 | x3.44 | x1.00 | x1.00 | x3.30 | x1.00 | x1.00 |
| letters inside a word | 6 | 8,892,072 | x1.18 | x1.18 | x1.08 | x1.08 | x1.39 | x1.24 | x1.24 | x1.39 | x1.24 | x1.24 | x1.40 | x1.25 | x1.25 |
| phrase: every match inside a piece or inline | 70 | 572,829,992 | x0.03 | x0.03 | x0.03 | x0.06 | x0.03 | x0.03 | x0.05 | x0.03 | x0.03 | x0.05 | x0.03 | x0.03 | x0.05 |
| phrase: some matches over a border | 21 | 217,284,068 | x0.08 | x0.08 | x0.08 | x0.16 | x0.10 | x0.10 | x0.14 | x0.10 | x0.10 | x0.14 | x0.10 | x0.10 | x0.13 |
| phrase: found only over a border in some span | 88 | 839,425,564 | x0.08 | x0.08 | x0.08 | x0.12 | x0.05 | x0.05 | x0.07 | x0.05 | x0.05 | x0.07 | x0.05 | x0.05 | x0.07 |
| phrase: not in the data | 44 | 151,105,833 | x0.04 | x0.04 | x0.04 | x0.07 | x0.04 | x0.04 | x0.07 | x0.04 | x0.04 | x0.07 | x0.04 | x0.04 | x0.07 |
| phrase: over a cut, one word changed (new in step 1b) | 40 | 183,658,896 | x0.03 | x0.03 | x0.03 | x0.05 | x0.03 | x0.03 | x0.05 | x0.03 | x0.03 | x0.05 | x0.03 | x0.03 | x0.05 |
| phrase: three words from three texts (new in step 1c) | 40 | 337,640,454 | none | x0.06 | x0.06 | x0.09 | x0.05 | x0.05 | x0.07 | x0.05 | x0.05 | x0.07 | x0.05 | x0.05 | x0.07 |

## 6. The first filter of a phrase

Config `w+filter` against `w`, for the phrase kinds, on two indexes. "No step": the needles for which the filter left no span in any segment, so the pieces search ran no step 1 and no step 2 (it opened no piece list and no column); the query then is the inline phrase query and the filter. "Tested one by one": needles where step 2 tested the spans of the filter and read no list "piece -> spans". Steps as in section 5; look-ups are look-ups of a word in a word list.

| Data set | Index | Kind | Needles | No step | Tested one by one | Steps `w` / today | Steps `w+filter` / today | Look-ups: today / `w` / `w+filter` |
|---|---|---|---|---|---|---|---|---|
| heavy | every long text as pieces | phrase: every match inside a piece or inline | 88 | 2 | 20 | x0.11 | x0.18 | 5,752 / 27,436 / 33,051 |
| heavy | every long text as pieces | phrase: found only over a border in some span | 89 | 0 | 22 | x0.10 | x0.20 | 22,880 / 44,107 / 66,581 |
| heavy | every long text as pieces | phrase: not in the data | 45 | 1 | 4 | x0.42 | x0.95 | 2,784 / 12,399 / 15,124 |
| heavy | every long text as pieces | phrase: over a cut, one word changed (new in step 1b) | 40 | 0 | 3 | x0.24 | x0.54 | 2,560 / 10,346 / 12,885 |
| heavy | every long text as pieces | phrase: three words from three texts (new in step 1c) | 40 | 1 | 5 | x0.06 | x0.11 | 1,904 / 11,539 / 13,388 |
| heavy | R 0.25 | phrase: every match inside a piece or inline | 92 | 4 | 18 | x0.19 | x0.24 | 6,808 / 29,716 / 32,483 |
| heavy | R 0.25 | phrase: found only over a border in some span | 85 | 0 | 20 | x0.13 | x0.20 | 21,824 / 60,292 / 71,665 |
| heavy | R 0.25 | phrase: not in the data | 45 | 1 | 2 | x0.42 | x0.84 | 2,784 / 12,680 / 14,383 |
| heavy | R 0.25 | phrase: over a cut, one word changed (new in step 1b) | 40 | 0 | 3 | x0.24 | x0.48 | 2,560 / 11,307 / 12,893 |
| heavy | R 0.25 | phrase: three words from three texts (new in step 1c) | 40 | 1 | 4 | x0.08 | x0.13 | 1,904 / 11,212 / 12,427 |
| small | every long text as pieces | phrase: every match inside a piece or inline | 103 | 6 | 43 | x1.28 | x2.06 | 1,658 / 6,133 / 7,236 |
| small | every long text as pieces | phrase: found only over a border in some span | 72 | 0 | 26 | x1.36 | x2.14 | 4,404 / 15,129 / 19,773 |
| small | every long text as pieces | phrase: not in the data | 42 | 2 | 7 | x1.34 | x2.21 | 642 / 2,160 / 2,700 |
| small | every long text as pieces | phrase: over a cut, one word changed (new in step 1b) | 40 | 0 | 5 | x1.40 | x2.29 | 632 / 2,156 / 2,733 |
| small | every long text as pieces | phrase: three words from three texts (new in step 1c) | 40 | 33 | 4 | x1.37 | x1.33 | 480 / 2,008 / 1,277 |
| small | R 0.25 | phrase: every match inside a piece or inline | 106 | 18 | 37 | x0.99 | x1.47 | 1,698 / 5,156 / 6,169 |
| small | R 0.25 | phrase: found only over a border in some span | 69 | 0 | 33 | x1.03 | x1.58 | 4,364 / 14,771 / 19,406 |
| small | R 0.25 | phrase: not in the data | 42 | 4 | 7 | x1.04 | x1.61 | 642 / 1,889 / 2,394 |
| small | R 0.25 | phrase: over a cut, one word changed (new in step 1b) | 40 | 1 | 4 | x1.05 | x1.65 | 632 / 1,891 / 2,472 |
| small | R 0.25 | phrase: three words from three texts (new in step 1c) | 40 | 33 | 4 | x1.04 | x1.16 | 480 / 1,599 / 1,197 |
| real-swe-smith | every long text as pieces | phrase: every match inside a piece or inline | 76 | 1 | 22 | x1.39 | x1.68 | 1,224 / 503,392 / 140,429 |
| real-swe-smith | every long text as pieces | phrase: some matches over a border | 15 | 0 | 6 | x1.20 | x1.41 | 200 / 15,063 / 3,542 |
| real-swe-smith | every long text as pieces | phrase: found only over a border in some span | 87 | 0 | 33 | x1.16 | x1.31 | 5,864 / 421,481 / 115,078 |
| real-swe-smith | every long text as pieces | phrase: not in the data | 43 | 2 | 3 | x1.15 | x1.29 | 680 / 18,307 / 18,650 |
| real-swe-smith | every long text as pieces | phrase: over a cut, one word changed (new in step 1b) | 40 | 0 | 3 | x1.08 | x1.41 | 636 / 3,619 / 4,210 |
| real-swe-smith | every long text as pieces | phrase: three words from three texts (new in step 1c) | 40 | 5 | 3 | x1.27 | x1.56 | 480 / 6,373 / 6,526 |
| real-swe-smith | R 0.25 | phrase: every match inside a piece or inline | 82 | 2 | 10 | x1.11 | x1.19 | 1,340 / 158,505 / 118,681 |
| real-swe-smith | R 0.25 | phrase: some matches over a border | 15 | 0 | 7 | x1.24 | x1.34 | 192 / 69,211 / 2,908 |
| real-swe-smith | R 0.25 | phrase: found only over a border in some span | 81 | 0 | 37 | x1.08 | x1.13 | 5,756 / 89,120 / 81,403 |
| real-swe-smith | R 0.25 | phrase: not in the data | 43 | 2 | 4 | x1.16 | x1.21 | 680 / 12,992 / 13,247 |
| real-swe-smith | R 0.25 | phrase: over a cut, one word changed (new in step 1b) | 40 | 0 | 3 | x1.13 | x1.25 | 636 / 3,736 / 4,337 |
| real-swe-smith | R 0.25 | phrase: three words from three texts (new in step 1c) | 40 | 6 | 1 | x1.11 | x1.20 | 480 / 5,138 / 5,474 |
| real-wildchat | every long text as pieces | phrase: every match inside a piece or inline | 81 | 6 | 20 | x1.21 | x1.57 | 1,333 / 9,651 / 10,421 |
| real-wildchat | every long text as pieces | phrase: some matches over a border | 4 | 0 | 2 | x1.22 | x1.40 | 52 / 1,814 / 1,851 |
| real-wildchat | every long text as pieces | phrase: found only over a border in some span | 92 | 0 | 32 | x0.98 | x1.18 | 4,453 / 35,157 / 37,971 |
| real-wildchat | every long text as pieces | phrase: not in the data | 42 | 2 | 7 | x1.01 | x1.28 | 627 / 3,936 / 4,515 |
| real-wildchat | every long text as pieces | phrase: over a cut, one word changed (new in step 1b) | 38 | 0 | 4 | x0.99 | x1.23 | 579 / 2,783 / 3,306 |
| real-wildchat | every long text as pieces | phrase: three words from three texts (new in step 1c) | 40 | 27 | 4 | x0.93 | x1.05 | 457 / 6,508 / 5,449 |
| real-wildchat | R 0.25 | phrase: every match inside a piece or inline | 123 | 46 | 11 | x0.96 | x1.00 | 3,414 / 10,432 / 10,257 |
| real-wildchat | R 0.25 | phrase: some matches over a border | 4 | 0 | 1 | x0.95 | x0.97 | 122 / 648 / 709 |
| real-wildchat | R 0.25 | phrase: found only over a border in some span | 50 | 0 | 24 | x1.02 | x1.06 | 2,302 / 12,592 / 13,437 |
| real-wildchat | R 0.25 | phrase: not in the data | 42 | 10 | 1 | x0.99 | x1.03 | 627 / 2,140 / 2,567 |
| real-wildchat | R 0.25 | phrase: over a cut, one word changed (new in step 1b) | 38 | 8 | 1 | x0.98 | x1.03 | 579 / 2,033 / 2,387 |
| real-wildchat | R 0.25 | phrase: three words from three texts (new in step 1c) | 40 | 29 | 4 | x1.00 | x1.01 | 457 / 2,849 / 2,518 |
| real-lmcache-new | every long text as pieces | phrase: every match inside a piece or inline | 74 | 1 | 15 | x1.03 | x1.26 | 632 / 204,318 / 18,073 |
| real-lmcache-new | every long text as pieces | phrase: some matches over a border | 11 | 0 | 2 | x1.05 | x1.13 | 80 / 8,811 / 6,797 |
| real-lmcache-new | every long text as pieces | phrase: found only over a border in some span | 91 | 0 | 34 | x0.85 | x0.91 | 3,018 / 114,547 / 35,598 |
| real-lmcache-new | every long text as pieces | phrase: not in the data | 44 | 1 | 1 | x0.49 | x0.54 | 348 / 2,233 / 2,569 |
| real-lmcache-new | every long text as pieces | phrase: over a cut, one word changed (new in step 1b) | 40 | 0 | 6 | x1.86 | x1.93 | 320 / 23,841 / 5,506 |
| real-lmcache-new | every long text as pieces | phrase: three words from three texts (new in step 1c) | 40 | 3 | 2 | x1.25 | x1.44 | 240 / 19,299 / 2,224 |
| real-lmcache-new | R 0.25 | phrase: every match inside a piece or inline | 90 | 9 | 14 | x1.01 | x1.05 | 838 / 45,701 / 15,180 |
| real-lmcache-new | R 0.25 | phrase: some matches over a border | 13 | 0 | 5 | x1.11 | x1.14 | 92 / 6,700 / 4,688 |
| real-lmcache-new | R 0.25 | phrase: found only over a border in some span | 73 | 0 | 41 | x0.96 | x0.97 | 2,800 / 15,761 / 11,285 |
| real-lmcache-new | R 0.25 | phrase: not in the data | 44 | 8 | 1 | x0.96 | x0.97 | 348 / 1,217 / 1,483 |
| real-lmcache-new | R 0.25 | phrase: over a cut, one word changed (new in step 1b) | 40 | 1 | 6 | x1.09 | x1.11 | 320 / 3,349 / 2,123 |
| real-lmcache-new | R 0.25 | phrase: three words from three texts (new in step 1c) | 40 | 4 | 2 | x1.08 | x1.12 | 240 / 2,734 / 1,532 |
| real-lmcache | every long text as pieces | phrase: every match inside a piece or inline | 75 | 0 | 26 | x0.03 | x0.05 | 2,348 / 28,941 / 23,498 |
| real-lmcache | every long text as pieces | phrase: some matches over a border | 15 | 0 | 14 | x0.20 | x0.26 | 398 / 14,810 / 7,942 |
| real-lmcache | every long text as pieces | phrase: found only over a border in some span | 85 | 0 | 29 | x0.05 | x0.07 | 9,414 / 208,810 / 201,909 |
| real-lmcache | every long text as pieces | phrase: not in the data | 46 | 1 | 1 | x0.08 | x0.10 | 1,378 / 27,367 / 28,717 |
| real-lmcache | every long text as pieces | phrase: over a cut, one word changed (new in step 1b) | 40 | 0 | 1 | x0.06 | x0.08 | 1,219 / 28,838 / 30,013 |
| real-lmcache | every long text as pieces | phrase: three words from three texts (new in step 1c) | 40 | 0 | 0 | x0.02 | x0.04 | 938 / 4,291 / 5,229 |
| real-lmcache | R 0.25 | phrase: every match inside a piece or inline | 75 | 0 | 26 | x0.04 | x0.05 | 2,348 / 27,580 / 20,052 |
| real-lmcache | R 0.25 | phrase: some matches over a border | 15 | 0 | 14 | x0.13 | x0.15 | 398 / 12,429 / 7,901 |
| real-lmcache | R 0.25 | phrase: found only over a border in some span | 85 | 0 | 28 | x0.04 | x0.06 | 9,414 / 209,641 / 203,232 |
| real-lmcache | R 0.25 | phrase: not in the data | 46 | 1 | 1 | x0.06 | x0.08 | 1,378 / 26,906 / 28,145 |
| real-lmcache | R 0.25 | phrase: over a cut, one word changed (new in step 1b) | 40 | 0 | 3 | x0.05 | x0.07 | 1,219 / 29,245 / 30,141 |
| real-lmcache | R 0.25 | phrase: three words from three texts (new in step 1c) | 40 | 0 | 0 | x0.03 | x0.05 | 938 / 4,321 / 5,243 |
| real-swe-smith-full-history | every long text as pieces | phrase: every match inside a piece or inline | 70 | 0 | 26 | x0.03 | x0.06 | 10,614 / 297,186 / 196,877 |
| real-swe-smith-full-history | every long text as pieces | phrase: some matches over a border | 21 | 0 | 17 | x0.08 | x0.16 | 2,766 / 178,791 / 128,083 |
| real-swe-smith-full-history | every long text as pieces | phrase: found only over a border in some span | 88 | 0 | 37 | x0.08 | x0.12 | 39,010 / 805,073 / 722,326 |
| real-swe-smith-full-history | every long text as pieces | phrase: not in the data | 44 | 1 | 8 | x0.04 | x0.07 | 6,114 / 52,648 / 58,437 |
| real-swe-smith-full-history | every long text as pieces | phrase: over a cut, one word changed (new in step 1b) | 40 | 0 | 6 | x0.03 | x0.05 | 5,457 / 101,760 / 107,075 |
| real-swe-smith-full-history | every long text as pieces | phrase: three words from three texts (new in step 1c) | 40 | 1 | 1 | x0.06 | x0.09 | 4,498 / 162,485 / 166,779 |
| real-swe-smith-full-history | R 0.25 | phrase: every match inside a piece or inline | 70 | 0 | 26 | x0.03 | x0.05 | 10,614 / 256,021 / 192,696 |
| real-swe-smith-full-history | R 0.25 | phrase: some matches over a border | 24 | 0 | 20 | x0.10 | x0.14 | 3,032 / 269,400 / 198,648 |
| real-swe-smith-full-history | R 0.25 | phrase: found only over a border in some span | 85 | 0 | 37 | x0.05 | x0.07 | 38,744 / 608,145 / 574,275 |
| real-swe-smith-full-history | R 0.25 | phrase: not in the data | 44 | 1 | 8 | x0.04 | x0.07 | 6,114 / 48,727 / 54,120 |
| real-swe-smith-full-history | R 0.25 | phrase: over a cut, one word changed (new in step 1b) | 40 | 0 | 9 | x0.03 | x0.05 | 5,457 / 102,441 / 107,407 |
| real-swe-smith-full-history | R 0.25 | phrase: three words from three texts (new in step 1c) | 40 | 1 | 1 | x0.05 | x0.07 | 4,498 / 154,608 / 158,790 |

## 7. The checks

Every answer of every config was compared with a scan of the raw texts. "One word, steps = today": the needles of one plain word, and how many of them read another number of steps with the words fields than today (each span of today's list must be once in the inline list or once in the list of the words field). "Inline and pieces": needles with a span found in a long text that stays inline and a span found in a text kept as pieces (all needles / phrases).

| Data set | Index | Texts cut | Words or positions differ (C1) | Middle pieces under 8 positions (C2) | Recipes that differ after the merges | Piece lengths checked / differ | Texts read back / differ | Needles x configs | Wrong answers, pieces | Wrong answers, today | One word: needles / steps not today's | Inline and pieces: needles / phrases | Benchmark checks | Stop |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| heavy | every long text as pieces | 194,181 | 0 | 0 | 0 | 1,050,937 / 0 | 400 / 0 | 381 x 3 | 0 | 0 | 57 / 0 | 0 / 0 | Q1 ok, Q12 ok, Q2 ok, Q3 ok | none |
| heavy | R 0.25 | 58,596 | 0 | 0 | 0 | 804,662 / 0 | 400 / 0 | 381 x 3 | 0 | 0 | 57 / 0 | 214 / 160 | Q1 ok, Q12 ok, Q2 ok, Q3 ok | none |
| heavy | R 0.5 | 58,590 | 0 | 0 | 0 | 804,661 / 0 | 400 / 0 | 381 x 3 | 0 | 0 | 57 / 0 | 214 / 160 | Q1 ok, Q12 ok, Q2 ok, Q3 ok | none |
| heavy | R 0.75 | 58,244 | 0 | 0 | 0 | 804,623 / 0 | 400 / 0 | 381 x 3 | 0 | 0 | 57 / 0 | 214 / 160 | Q1 ok, Q12 ok, Q2 ok, Q3 ok | none |
| small | every long text as pieces | 914,622 | 0 | 0 | 0 | 974,502 / 0 | 400 / 0 | 383 x 3 | 0 | 0 | 64 / 0 | 0 / 0 | Q1 ok, Q12 ok, Q2 ok, Q3 ok | none |
| small | R 0.25 | 329,791 | 0 | 0 | 0 | 485,103 / 0 | 400 / 0 | 383 x 3 | 0 | 0 | 64 / 0 | 192 / 113 | Q1 ok, Q12 ok, Q2 ok, Q3 ok | none |
| small | R 0.5 | 273,382 | 0 | 0 | 0 | 459,784 / 0 | 400 / 0 | 383 x 3 | 0 | 0 | 64 / 0 | 199 / 119 | Q1 ok, Q12 ok, Q2 ok, Q3 ok | none |
| small | R 0.75 | 169,074 | 0 | 0 | 0 | 347,925 / 0 | 400 / 0 | 383 x 3 | 0 | 0 | 64 / 0 | 189 / 109 | Q1 ok, Q12 ok, Q2 ok, Q3 ok | none |
| real-swe-smith | every long text as pieces | 382,268 | 0 | 0 | 0 | 674,847 / 0 | 400 / 0 | 390 x 3 | 0 | 0 | 68 / 0 | 0 / 0 | Q1 ok, Q2 ok, Q3 ok | none |
| real-swe-smith | R 0.25 | 109,797 | 0 | 0 | 0 | 372,444 / 0 | 400 / 0 | 390 x 3 | 0 | 0 | 68 / 0 | 236 / 152 | Q1 ok, Q2 ok, Q3 ok | none |
| real-swe-smith | R 0.5 | 83,627 | 0 | 0 | 0 | 315,081 / 0 | 400 / 0 | 390 x 3 | 0 | 0 | 68 / 0 | 234 / 150 | Q1 ok, Q2 ok, Q3 ok | none |
| real-swe-smith | R 0.75 | 53,168 | 0 | 0 | 0 | 231,591 / 0 | 400 / 0 | 390 x 3 | 0 | 0 | 68 / 0 | 218 / 134 | Q1 ok, Q2 ok, Q3 ok | none |
| real-wildchat | every long text as pieces | 501,323 | 0 | 0 | 0 | 800,002 / 0 | 400 / 0 | 384 x 3 | 0 | 0 | 66 / 0 | 0 / 0 | Q1 ok, Q2 ok, Q3 ok | none |
| real-wildchat | R 0.25 | 82,643 | 0 | 0 | 0 | 190,875 / 0 | 400 / 0 | 384 x 3 | 0 | 0 | 66 / 0 | 165 / 87 | Q1 ok, Q2 ok, Q3 ok | none |
| real-wildchat | R 0.5 | 69,869 | 0 | 0 | 0 | 155,414 / 0 | 400 / 0 | 384 x 3 | 0 | 0 | 66 / 0 | 160 / 83 | Q1 ok, Q2 ok, Q3 ok | none |
| real-wildchat | R 0.75 | 62,552 | 0 | 0 | 0 | 137,162 / 0 | 400 / 0 | 384 x 3 | 0 | 0 | 66 / 0 | 153 / 77 | Q1 ok, Q2 ok, Q3 ok | none |
| real-lmcache-new | every long text as pieces | 62,725 | 0 | 0 | 0 | 121,737 / 0 | 400 / 0 | 390 x 3 | 0 | 0 | 69 / 0 | 0 / 0 | Q1 ok, Q2 ok, Q3 ok | none |
| real-lmcache-new | R 0.25 | 11,600 | 0 | 0 | 0 | 40,528 / 0 | 400 / 0 | 390 x 3 | 0 | 0 | 69 / 0 | 227 / 146 | Q1 ok, Q2 ok, Q3 ok | none |
| real-lmcache-new | R 0.5 | 8,633 | 0 | 0 | 0 | 32,135 / 0 | 400 / 0 | 390 x 3 | 0 | 0 | 69 / 0 | 200 / 118 | Q1 ok, Q2 ok, Q3 ok | none |
| real-lmcache-new | R 0.75 | 5,231 | 0 | 0 | 0 | 23,094 / 0 | 400 / 0 | 390 x 3 | 0 | 0 | 69 / 0 | 182 / 105 | Q1 ok, Q2 ok, Q3 ok | none |
| real-lmcache | every long text as pieces | 67,274 | 0 | 0 | 0 | 136,787 / 0 | 400 / 0 | 391 x 3 | 0 | 0 | 69 / 0 | 0 / 0 | Q1 ok, Q2 ok, Q3 ok | none |
| real-lmcache | R 0.25 | 27,460 | 0 | 0 | 0 | 97,968 / 0 | 400 / 0 | 391 x 3 | 0 | 0 | 69 / 0 | 257 / 172 | Q1 ok, Q2 ok, Q3 ok | none |
| real-lmcache | R 0.5 | 26,551 | 0 | 0 | 0 | 97,220 / 0 | 400 / 0 | 391 x 3 | 0 | 0 | 69 / 0 | 257 / 172 | Q1 ok, Q2 ok, Q3 ok | none |
| real-lmcache | R 0.75 | 25,705 | 0 | 0 | 0 | 96,473 / 0 | 400 / 0 | 391 x 3 | 0 | 0 | 69 / 0 | 257 / 172 | Q1 ok, Q2 ok, Q3 ok | none |
| real-swe-smith-full-history | every long text as pieces | 427,551 | 0 | 0 | 0 | 788,471 / 0 | 400 / 0 | 393 x 3 | 0 | 0 | 69 / 0 | 0 / 0 | none | none |
| real-swe-smith-full-history | R 0.25 | 210,154 | 0 | 0 | 0 | 576,964 / 0 | 400 / 0 | 393 x 3 | 0 | 0 | 69 / 0 | 257 / 172 | none | none |
| real-swe-smith-full-history | R 0.5 | 197,269 | 0 | 0 | 0 | 566,140 / 0 | 400 / 0 | 393 x 3 | 0 | 0 | 69 / 0 | 259 / 174 | none | none |
| real-swe-smith-full-history | R 0.75 | 183,680 | 0 | 0 | 0 | 555,153 / 0 | 400 / 0 | 393 x 3 | 0 | 0 | 69 / 0 | 260 / 175 | none | none |

The bytes with zstd 9 and 1 MB blocks are the stored documents written again, not a built index. The same sum on the files of step 1b against the indexes that step 1b built with zstd 9 and 1 MB blocks:

| Data set | Built with zstd 9 (step 1b) | From the zstd 3 index, written again | Difference | Difference, % of raw |
|---|---|---|---|---|
| heavy | 841,843,028 | 841,585,249 | -257,779 | -0.005 |
| small | 431,948,704 | 431,912,156 | -36,548 | -0.003 |
| real-swe-smith | 332,264,781 | 332,284,695 | 19,914 | 0.002 |
| real-wildchat | 523,980,624 | 524,049,909 | 69,285 | 0.008 |
| real-lmcache-new | 58,891,927 | 58,877,471 | -14,456 | -0.008 |
| real-lmcache | 70,238,862 | 70,227,796 | -11,066 | -0.000 |
| real-swe-smith-full-history | 396,704,766 | 396,538,188 | -166,578 | -0.001 |

The index without the words fields is the index minus the bytes that Tantivy reports for `w_in` and `w_out`; it was not built. On `real-lmcache-new`, that number for the index with every long text as pieces against the index that step 1b built with no words fields:

| Built without the words fields (step 1b) | Index minus the words fields | Difference |
|---|---|---|
| 78,742,266 | 78,742,830 | 564 |

Planted bugs (`bench/magpie/pieces-planted1c.sh`, on `dev` with its segments in time order and commits inside traces; `results/pieces-planted-bugs-step1c.jsonl`). Each bug ran on two indexes: every long text as pieces, and R 0.5. The bugs of steps 1 and 1b were planted again, because the cutter was changed for R.

| Bug | Rule | Caught | By | All as pieces: needles with a wrong answer, by config | R 0.5: needles with a wrong answer, by config |
|---|---|---|---|---|---|
| `none` | - | no bug: exit 0 and 0 | - | - | - |
| `end-mark-early` | steps 1 and 1b | yes | the run | new 50, w+filter 60, w 50 | new 33, w+filter 34, w 33 |
| `left-without-end-mark` | steps 1 and 1b | yes | the run | new 2, w+filter 4, w 2 | new 1, w+filter 3, w 1 |
| `right-without-start-mark` | steps 1 and 1b | yes | the run | new 5, w+filter 6, w 5 | new 6, w+filter 7, w 6 |
| `no-run-border` | steps 1 and 1b | yes | the run | new 56, w+filter 56, w 56 | new 8, w+filter 8, w 8 |
| `no-middle` | steps 1 and 1b | yes | the run | new 14, w+filter 11, w 14 | new 15, w+filter 18, w 15 |
| `recipe-order` | steps 1 and 1b | yes | the run | new 56, w+filter 56, w 56 | new 8, w+filter 8, w 8 |
| `cut-inside-word` | steps 1 and 1b | yes | the run, the test `cut_rules` | new 66, w+filter 59, w 59 | new 60, w+filter 55, w 55 |
| `cut-after-backslash` | steps 1 and 1b | yes | the test `cut_rules` | - | - |
| `seven-words` | steps 1 and 1b | yes | the test `cut_rules` | - | - |
| `anchor-border-early` | steps 1 and 1b | yes | the run | new 51, w+filter 38, w 51 | new 57, w+filter 56, w 57 |
| `anchor-no-own-words` | steps 1 and 1b | yes | the run | new 8, w+filter 11, w 8 | new 8, w+filter 9, w 8 |
| `piece-join-no-test` | steps 1 and 1b | yes | the run | new 34, w+filter 17, w 34 | new 28, w+filter 19, w 28 |
| `lazy-input-only` | steps 1 and 1b | yes | the run | w+filter 24 | w+filter 3 |
| `window-without-the-hour` | steps 1 and 1b | yes | the run | new 16, w+filter 2, w 2 | new 11, w+filter 1, w 1 |
| `words-input-only` | W | yes | the run | w+filter 75, w 75 | w+filter 22, w 22 |
| `words-not-inline` | W | yes | the run | w+filter 31, w 31 | w+filter 81, w 81 |
| `words-new-pieces-only` | W | yes | the run | w+filter 213, w 63 | w+filter 165, w 56 |
| `prefilter-input-only` | the first filter | yes | the run | w+filter 97 | w+filter 5 |
| `prefilter-both-fields` | the first filter | yes | the run | w+filter 170 | w+filter 146 |
| `prefilter-candidates-sure` | the first filter | yes | the run | w+filter 6 | w+filter 8 |
| `repeat-forget-inline` | R: inline or pieces | yes | the test `inline_or_pieces` | - | - |
| `repeat-ignore-known` | R: inline or pieces | yes | the test `inline_or_pieces` | - | - |
| `repeat-seen-not-made` | R: inline or pieces | yes | the run, the test `inline_or_pieces` | - | new 160, w+filter 110, w 110 |

The kinds of needle that the new rules need, as the run with no bug made them on `dev` (the script fails under 12; "letters inside a word" has 6 or 7 needles, as in steps 1 and 1b):

| Kind | All as pieces | R 0.5 |
|---|---|---|
| one word | 65 | 65 |
| one word whose steps are not the steps of today | 0 | 0 |
| two words | 15 | 15 |
| letters inside a word | 7 | 7 |
| phrases where the filter leaves no span in any segment | 49 | 82 |
| needles where step 2 tested the spans of the filter | 75 | 70 |
| needles with a span in a long inline text | 0 | 240 |
| needles with spans inline and in pieces | 0 | 209 |
| phrases with spans inline and in pieces | 0 | 136 |

