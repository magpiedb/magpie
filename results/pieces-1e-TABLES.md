# Pieces, step 1e: stitches at the seams, and the phrase search in one pass (ANU-72)

Made by `node bench/magpie/pieces-table1e.mjs` from `results/pieces-1e-*.json` (runs of `bench/magpie/pieces1e.sh`), `results/pieces-1d-*.json` (step 1d, F54) and `results/pieces-1e-split-*.json`.
Throw-away indexes built by `magpie-bench pieces ... stay stitch=8`, not a store. Bytes, counts and checked answers. The only times here are in section 5, and they are NOT timed results (a busy machine, clocks inside the search): the timed run is `bench/magpie/pieces1e-time.sh`.

The index of step 1e is the index of step 1d with one more part: for each SEAM of a text of a span (two pieces that follow each other in the recipe and are not next to each other in the own text of one span), a STITCH: the words of the 8 positions before the seam and of the 8 after it, with positions, in the fields `x_in` / `x_out`, not stored.

## 1. Bytes: store bytes / raw bytes, zstd 9 and 1 MB blocks

`today`, `step 1d` and `step 1e` are from the control index and the pieces index of each run (the stored documents written again with zstd 9, as in F54). The control of the two runs is the same index. The stitches do not depend on the doc store settings.

| Data set | Today | Step 1d (F54) | Step 1e | 1e minus today, points | Stitches, % of raw | of which span lists / positions / word lists, % of raw | Seams | Stitches | Bytes of index for one stitch |
|---|---|---|---|---|---|---|---|---|---|
| heavy | 0.423 | 0.242 | **0.253** | -17.1 | 1.02 | 0.47 / 0.44 / 0.11 | 738,069 | 738,069 | 65.6 |
| small | 0.440 | 0.413 | **0.445** | 0.5 | 3.24 | 1.94 / 1.14 / 0.17 | 649,117 | 649,117 | 56.6 |
| real-swe-smith | 0.330 | 0.289 | **0.295** | -3.5 | 0.59 | 0.31 / 0.21 / 0.06 | 154,173 | 154,172 | 45.8 |
| real-wildchat | 0.591 | 0.577 | **0.581** | -1.0 | 0.44 | 0.20 / 0.09 / 0.15 | 45,426 | 45,422 | 87.5 |
| real-lmcache-new | 0.371 | 0.340 | **0.345** | -2.6 | 0.52 | 0.25 / 0.16 / 0.11 | 16,335 | 16,335 | 56.8 |
| real-lmcache | 0.268 | 0.041 | **0.051** | -21.7 | 1.03 | 0.26 / 0.75 / 0.02 | 888,028 | 888,028 | 29.3 |
| real-swe-smith-full-history | 0.247 | 0.050 | **0.066** | -18.1 | 1.61 | 0.43 / 1.16 / 0.02 | 6,326,101 | 6,326,100 | 30.6 |

## 2. Checks

| Data set | Spans | Texts read back that differ | Stitches whose words alone are not the words of the text | Needles | Wrong answers: today | step 1d search | step 1e search | Segments | STOP |
|---|---|---|---|---|---|---|---|---|---|
| heavy | 126,502 | 0 | 0 | 627 | 0 | 0 | 0 | 8 | none |
| small | 809,982 | 0 | 0 | 683 | 0 | 0 | 0 | 2 | none |
| real-swe-smith | 341,370 | 0 | 0 | 690 | 0 | 0 | 0 | 2 | none |
| real-wildchat | 454,445 | 0 | 0 | 684 | 0 | 0 | 0 | 2 | none |
| real-lmcache-new | 48,034 | 0 | 0 | 659 | 0 | 0 | 0 | 1 | none |
| real-lmcache | 48,034 | 0 | 0 | 651 | 0 | 0 | 0 | 4 | none |
| real-swe-smith-full-history | 341,370 | 0 | 0 | 685 | 0 | 0 | 0 | 19 | none |

Every answer is compared with a scan of the raw texts (the set of spans). Both searches run on the index with stitches; the search of step 1d does not read the stitches.

## 3. Counted work of a phrase: steps / steps of today, `step 1d search` / `step 1e search`

Steps = list entries + positions + column values + recipe values + piece list entries, as F54 counted them. A look-up of a word in a word list is not a step (next table). Step 1e counts every step inside its query; for step 1d the plain query was counted by a second walk of its lists with the rule of join.rs. So the two are not counted in the same way to the last step: read the size of the difference, not the last digit. A count is not a time.

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 0.607 / **0.012** | 2.05 / **0.646** | 1.784 / **0.358** | 1.126 / **0.317** | 3.188 / **0.483** | 0.228 / **0.108** | 0.216 / **0.069** |
| 1d: from an own piece into a pointer piece | 1.053 / **0.143** | 1.934 / **0.681** | 1.65 / **0.393** | 1.617 / **0.484** | 1.548 / **0.346** | 0.117 / **0.059** | 0.071 / **0.026** |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 1.813 / **1.558** | 2.098 / **2.222** | 1.15 / **0.537** | 2.289 / **1.87** | 1.749 / **0.656** | 0.008 / **0.026** | 0.013 / **0.034** |
| 1d: over the border of two pointer pieces | 0.168 / **0.022** | 2.044 / **0.665** | 1.961 / **0.382** | 1.457 / **0.452** | 2.058 / **0.324** | 0.236 / **0.043** | 0.234 / **0.066** |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 0.973 / **0.017** | 1.907 / **0.317** | 1.836 / **0.379** | 1.693 / **0.456** | 3.563 / **0.338** | 0.109 / **0.021** | 0.061 / **0.027** |
| 1d: three words from inside a pointer piece | 0.24 / **0.036** | 1.899 / **0.68** | 1.972 / **0.576** | 1.271 / **0.418** | 2.116 / **0.684** | 0.113 / **0.083** | 0.081 / **0.057** |
| 1e: eight words before a seam and one after | 1.772 / **0.235** | 1.92 / **0.688** | 1.126 / **0.187** | 1.764 / **0.472** | 2.456 / **0.267** | 0.107 / **0.073** | 0.111 / **0.084** |
| 1e: one word before a seam and eight after | 1.225 / **0.123** | 1.932 / **0.686** | 1.386 / **0.601** | 2.114 / **0.591** | 1.253 / **0.459** | 0.042 / **0.021** | 0.082 / **0.043** |
| 1e: over a seam of two pieces whose numbers follow each other | - | 1.967 / **0.655** | 1.688 / **0.273** | 1.932 / **0.531** | 3.389 / **0.332** | 0.184 / **0.065** | 0.157 / **0.055** |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words | 1.479 / **0.185** | 3.197 / **0.878** | 1.446 / **0.337** | 1.36 / **0.377** | 2.007 / **0.482** | 0.04 / **0.01** | 0.068 / **0.013** |
| phrase: every match inside a piece or inline | 0.288 / **0.055** | 1.78 / **0.633** | 1.704 / **0.742** | 1.411 / **0.463** | 1.519 / **0.708** | 0.053 / **0.033** | 0.049 / **0.021** |
| phrase: found only over a border in some span | 0.276 / **0.095** | 1.851 / **0.931** | 1.494 / **0.586** | 1.173 / **0.558** | 1.92 / **0.812** | 0.099 / **0.047** | 0.099 / **0.06** |
| phrase: not in the data | 1.029 / **0.139** | 1.881 / **0.661** | 1.453 / **0.368** | 1.209 / **0.441** | 1.178 / **0.155** | 0.118 / **0.017** | 0.074 / **0.026** |
| phrase: over a cut, one word changed (new in step 1b) | 0.588 / **0.079** | 1.955 / **0.651** | 1.806 / **0.364** | 1.177 / **0.406** | 1.923 / **0.404** | 0.111 / **0.015** | 0.049 / **0.019** |
| phrase: some matches over a border | - | - | 1.812 / **0.574** | 1.258 / **0.847** | 1.292 / **0.421** | 0.182 / **0.19** | 0.105 / **0.051** |
| phrase: three words from three texts (new in step 1c) | 0.16 / **0.022** | 1.96 / **0.669** | 2.033 / **0.578** | 1.186 / **0.444** | 1.729 / **0.522** | 0.046 / **0.021** | 0.094 / **0.035** |

### Look-ups of a word in a word list: today / step 1d search / step 1e search (sum over the needles of a kind)

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 1,760 / 112,490 / **3,021** | 478 / 1,894 / **883** | 480 / 4,694 / **1,187** | 453 / 1,683 / **817** | 240 / 5,196 / **1,655** | 814 / 126,428 / **22,108** | 4,233 / 866,689 / **42,066** |
| 1d: from an own piece into a pointer piece | 1,920 / 6,724 / **3,137** | 480 / 1,612 / **887** | 480 / 7,753 / **2,529** | 454 / 2,668 / **1,035** | 237 / 2,707 / **1,712** | 909 / 35,184 / **24,812** | 4,322 / 79,249 / **26,315** |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 16,192 / 38,102 / **37,414** | 4,848 / 13,162 / **13,406** | 6,108 / 15,860 / **11,100** | 4,253 / 12,098 / **9,100** | 2,477 / 7,112 / **5,006** | 7,192 / 23,982 / **20,044** | 44,744 / 106,902 / **84,670** |
| 1d: over the border of two pointer pieces | 1,912 / 6,620 / **3,156** | 478 / 1,902 / **889** | 476 / 10,189 / **1,609** | 464 / 4,466 / **2,061** | 240 / 3,258 / **1,417** | 928 / 83,282 / **12,456** | 4,294 / 481,928 / **11,838** |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 1,680 / 59,492 / **2,934** | 420 / 9,922 / **801** | 480 / 15,672 / **1,452** | 450 / 2,735 / **950** | 240 / 3,814 / **466** | 916 / 15,890 / **1,614** | 4,412 / 133,372 / **8,038** |
| 1d: three words from inside a pointer piece | 1,440 / 5,821 / **2,523** | 360 / 1,178 / **700** | 356 / 33,876 / **22,792** | 357 / 2,613 / **1,250** | 180 / 9,767 / **6,646** | 714 / 121,516 / **104,084** | 3,284 / 116,358 / **54,316** |
| 1e: eight words before a seam and one after | 4,320 / 10,869 / **6,507** | 1,080 / 2,977 / **1,828** | 1,054 / 7,824 / **2,189** | 1,000 / 2,882 / **1,557** | 537 / 5,948 / **1,175** | 1,948 / 87,869 / **9,052** | 9,364 / 384,110 / **15,430** |
| 1e: one word before a seam and eight after | 3,816 / 11,149 / **6,101** | 1,066 / 3,039 / **1,880** | 1,044 / 23,988 / **19,732** | 988 / 2,764 / **1,527** | 540 / 7,364 / **5,805** | 1,752 / 27,702 / **3,095** | 9,570 / 244,318 / **15,970** |
| 1e: over a seam of two pieces whose numbers follow each other | - | 480 / 1,860 / **885** | 476 / 5,710 / **1,144** | 445 / 2,632 / **810** | 56 / 392 / **218** | 570 / 45,991 / **1,568** | 4,452 / 623,090 / **8,768** |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words | 384 / 1,017 / **636** | 480 / 1,184 / **913** | 480 / 3,535 / **1,183** | 460 / 1,465 / **791** | 176 / 3,497 / **1,812** | 96 / 501 / **214** | 3,270 / 36,568 / **6,499** |
| phrase: every match inside a piece or inline | 5,752 / 24,891 / **9,673** | 1,658 / 5,306 / **3,082** | 1,224 / 66,077 / **52,279** | 1,333 / 5,315 / **2,381** | 632 / 46,821 / **43,732** | 2,348 / 60,772 / **53,386** | 10,614 / 235,406 / **105,907** |
| phrase: found only over a border in some span | 22,880 / 55,261 / **46,003** | 4,404 / 13,051 / **11,357** | 5,864 / 68,778 / **46,946** | 4,453 / 20,599 / **11,168** | 3,018 / 27,615 / **18,338** | 9,414 / 235,791 / **71,884** | 39,010 / 801,997 / **362,721** |
| phrase: not in the data | 2,784 / 9,933 / **4,645** | 642 / 1,967 / **1,183** | 680 / 10,410 / **1,239** | 627 / 2,737 / **1,080** | 348 / 1,168 / **660** | 1,378 / 27,092 / **2,405** | 6,114 / 45,372 / **10,396** |
| phrase: over a cut, one word changed (new in step 1b) | 2,560 / 8,975 / **4,198** | 632 / 1,964 / **1,166** | 636 / 4,054 / **1,208** | 579 / 2,265 / **975** | 320 / 2,959 / **582** | 1,219 / 32,058 / **2,113** | 5,457 / 91,992 / **9,729** |
| phrase: some matches over a border | - | - | 200 / 5,361 / **3,721** | 52 / 468 / **237** | 80 / 1,592 / **1,261** | 398 / 105,024 / **97,575** | 2,766 / 133,507 / **55,808** |
| phrase: three words from three texts (new in step 1c) | 1,904 / 9,093 / **3,230** | 480 / 1,720 / **894** | 480 / 13,243 / **901** | 457 / 2,940 / **811** | 240 / 1,679 / **464** | 938 / 4,344 / **1,743** | 4,498 / 152,001 / **8,508** |

### Step 1e: where the phrases went

A cell: needles of the kind / of them by `Short` (9 positions or fewer) / by `Phrase` (more positions) / needles for which nothing but the plain matches was read (no piece list, no candidate) / candidates of `Phrase` tested / piece lists read.

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 30 / 30 / 0 / 28 / 0 / 2 | 30 / 30 / 0 / 30 / 0 / 0 | 30 / 30 / 0 / 7 / 0 / 260 | 30 / 30 / 0 / 27 / 0 / 13 | 30 / 30 / 0 / 5 / 0 / 1,201 | 28 / 28 / 0 / 9 / 0 / 20,629 | 30 / 30 / 0 / 20 / 0 / 34,298 |
| 1d: from an own piece into a pointer piece | 30 / 30 / 0 / 30 / 0 / 0 | 30 / 30 / 0 / 30 / 0 / 0 | 30 / 30 / 0 / 11 / 0 / 1,628 | 30 / 30 / 0 / 7 / 0 / 228 | 30 / 30 / 0 / 15 / 0 / 1,268 | 30 / 30 / 0 / 6 / 0 / 23,181 | 30 / 30 / 0 / 3 / 0 / 18,714 |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 30 / 0 / 30 / 0 / 91 / 0 | 30 / 0 / 30 / 0 / 72 / 0 | 30 / 0 / 30 / 0 / 228 / 5 | 30 / 0 / 30 / 0 / 30 / 0 | 30 / 0 / 30 / 0 / 123 / 3 | 30 / 0 / 30 / 0 / 32,343 / 8 | 30 / 0 / 30 / 0 / 11,480 / 1 |
| 1d: over the border of two pointer pieces | 30 / 30 / 0 / 10 / 0 / 20 | 30 / 30 / 0 / 21 / 0 / 9 | 30 / 30 / 0 / 0 / 0 / 740 | 30 / 30 / 0 / 0 / 0 / 1,232 | 30 / 30 / 0 / 0 / 0 / 999 | 30 / 30 / 0 / 1 / 0 / 10,892 | 30 / 30 / 0 / 6 / 0 / 4,101 |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 30 / 30 / 0 / 30 / 0 / 0 | 30 / 30 / 0 / 28 / 0 / 2 | 30 / 30 / 0 / 25 / 0 / 531 | 30 / 30 / 0 / 28 / 0 / 165 | 30 / 30 / 0 / 29 / 0 / 6 | 30 / 30 / 0 / 29 / 0 / 4 | 30 / 30 / 0 / 27 / 0 / 85 |
| 1d: three words from inside a pointer piece | 30 / 30 / 0 / 0 / 0 / 31 | 30 / 30 / 0 / 0 / 0 / 30 | 30 / 30 / 0 / 0 / 0 / 22,117 | 30 / 30 / 0 / 0 / 0 / 619 | 30 / 30 / 0 / 0 / 0 / 6,297 | 30 / 30 / 0 / 0 / 0 / 102,761 | 30 / 30 / 0 / 0 / 0 / 48,092 |
| 1e: eight words before a seam and one after | 30 / 30 / 0 / 29 / 0 / 1 | 30 / 30 / 0 / 30 / 0 / 0 | 30 / 30 / 0 / 12 / 0 / 413 | 30 / 30 / 0 / 26 / 0 / 22 | 30 / 30 / 0 / 12 / 0 / 198 | 30 / 30 / 0 / 8 / 0 / 5,865 | 30 / 30 / 0 / 22 / 0 / 733 |
| 1e: one word before a seam and eight after | 30 / 30 / 0 / 30 / 0 / 0 | 30 / 30 / 0 / 30 / 0 / 0 | 30 / 30 / 0 / 12 / 0 / 18,043 | 30 / 30 / 0 / 27 / 0 / 9 | 30 / 30 / 0 / 19 / 0 / 4,902 | 30 / 30 / 0 / 8 / 0 / 214 | 30 / 30 / 0 / 14 / 0 / 580 |
| 1e: over a seam of two pieces whose numbers follow each other | - | 30 / 30 / 0 / 30 / 0 / 0 | 30 / 30 / 0 / 11 / 0 / 225 | 30 / 30 / 0 / 24 / 0 / 29 | 7 / 7 / 0 / 3 / 0 / 111 | 19 / 19 / 0 / 4 / 0 / 553 | 30 / 30 / 0 / 7 / 0 / 394 |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words | 6 / 6 / 0 / 6 / 0 / 0 | 30 / 30 / 0 / 30 / 0 / 0 | 30 / 30 / 0 / 1 / 0 / 252 | 30 / 30 / 0 / 28 / 0 / 5 | 22 / 22 / 0 / 2 / 0 / 1,472 | 3 / 3 / 0 / 0 / 0 / 25 | 22 / 22 / 0 / 0 / 0 / 328 |
| phrase: every match inside a piece or inline | 88 / 88 / 0 / 14 / 0 / 213 | 103 / 103 / 0 / 37 / 0 / 73 | 76 / 76 / 0 / 23 / 0 / 49,936 | 81 / 81 / 0 / 51 / 0 / 147 | 74 / 74 / 0 / 30 / 0 / 42,633 | 75 / 75 / 0 / 0 / 0 / 49,393 | 70 / 70 / 0 / 0 / 0 / 86,948 |
| phrase: found only over a border in some span | 89 / 64 / 25 / 12 / 31 / 302 | 72 / 49 / 23 / 22 / 48 / 201 | 87 / 62 / 25 / 11 / 297 / 36,657 | 92 / 67 / 25 / 39 / 143 / 2,450 | 91 / 67 / 24 / 30 / 38 / 13,103 | 85 / 60 / 25 / 4 / 1,189 / 51,812 | 88 / 63 / 25 / 6 / 3,281 / 290,829 |
| phrase: not in the data | 45 / 45 / 0 / 45 / 0 / 0 | 42 / 42 / 0 / 42 / 0 / 0 | 43 / 43 / 0 / 43 / 0 / 0 | 42 / 42 / 0 / 42 / 0 / 0 | 44 / 44 / 0 / 44 / 0 / 0 | 46 / 46 / 0 / 46 / 0 / 0 | 44 / 44 / 0 / 44 / 0 / 0 |
| phrase: over a cut, one word changed (new in step 1b) | 40 / 40 / 0 / 40 / 0 / 0 | 40 / 40 / 0 / 40 / 0 / 0 | 40 / 40 / 0 / 40 / 0 / 0 | 38 / 38 / 0 / 38 / 0 / 0 | 40 / 40 / 0 / 40 / 0 / 0 | 40 / 40 / 0 / 40 / 0 / 0 | 40 / 40 / 0 / 40 / 0 / 0 |
| phrase: some matches over a border | - | - | 15 / 15 / 0 / 0 / 0 / 3,353 | 4 / 4 / 0 / 1 / 0 / 149 | 11 / 11 / 0 / 2 / 0 / 1,128 | 15 / 15 / 0 / 0 / 0 / 96,836 | 21 / 21 / 0 / 0 / 0 / 50,941 |
| phrase: three words from three texts (new in step 1c) | 40 / 40 / 0 / 39 / 0 / 1 | 40 / 40 / 0 / 40 / 0 / 0 | 40 / 40 / 0 / 40 / 0 / 0 | 40 / 40 / 0 / 39 / 0 / 2 | 40 / 40 / 0 / 40 / 0 / 0 | 40 / 40 / 0 / 40 / 0 / 0 | 40 / 40 / 0 / 39 / 0 / 1 |

### Words: steps / steps of today with the step 1e index (a word search is the search of step 1d)

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| letters inside a word | 1.305 | 1.571 | 1.246 | 1.331 | 1.208 | 1.259 | 1.352 |
| two words | 1 | 1 | 1 | 1 | 1 | 1 | 1 |
| word: common (0.1% to 50%) | 1 | 1 | 1 | 1 | 1 | 1 | 1 |
| word: in most spans (50% or more) | 1 | 1 | 1 | 1 | 1 | 1 | 1 |
| word: not in the data | - | - | - | - | - | - | - |
| word: rare (under 0.1% of spans) | 1 | 1 | 1 | 1 | 1 | 1 | 1 |

## 4. What a reader keeps in memory for the phrase search (bytes)

Made once when the reader opens; not counted in the work of a query. `results/pieces-1e-*.json`, `queries.reader_state` says what each is and what a commit must do to keep it right.

| Data set | Step 1d: pieces that a span points to | Step 1d: spans that step 1 reads | Step 1e: pieces that the spans of a segment point to | Step 1e: spans that bring a pointed piece | Step 1e: numbers for each segment | Segments | of them with piece numbers in the order of the documents | Step 1e: sorted owner lists |
|---|---|---|---|---|---|---|---|---|
| heavy | 131,368 | 15,848 | 131,376 | 15,848 | 232 | 8 | 8 | 0 |
| small | 121,816 | 101,256 | 121,816 | 101,248 | 58 | 2 | 2 | 0 |
| real-swe-smith | 84,360 | 42,680 | 84,360 | 42,680 | 58 | 2 | 2 | 0 |
| real-wildchat | 100,000 | 56,808 | 100,000 | 56,808 | 58 | 2 | 2 | 0 |
| real-lmcache-new | 15,224 | 6,008 | 15,224 | 6,008 | 29 | 1 | 1 | 0 |
| real-lmcache | 17,104 | 6,016 | 17,112 | 6,016 | 116 | 4 | 4 | 0 |
| real-swe-smith-full-history | 98,560 | 42,752 | 98,632 | 42,752 | 551 | 19 | 19 | 0 |

## 5. Where the time of a phrase goes (NOT timed results)

From `magpie-bench pieces-time <work dir> <out> split search=1d|1e`: the COUNT of the spans of each phrase needle, median of 5 warm runs, ms summed over all phrase needles of the data set. **The machine was not quiet (other programs were building) and the clocks are inside the search.** Use these for the split and the direction, not as times: the ratios move by tens of percent from run to run.

### Before the change: the search of step 1d on the index of step 1d

`plain`: Tantivy's plain phrase query on the index of step 1d alone. `pointer search`: `PieceJoin` alone, and its parts by its own clocks: `step 1` (the list of the rarest word with positions, in every span that has a pointer or is pointed to), `borders` (the pieces before and after a piece at a border, in the spans of its trace), `step 2` (the lists "piece -> spans" and the recipe tests), `rest` (the order of the words, the sets).

| Data set | Phrase needles | Today, ms | Plain on the 1d index, ms | Plain / today | Pointer search, ms | of it: step 1 / borders / step 2 / rest, % | Whole query / today |
|---|---|---|---|---|---|---|---|
| heavy | 482 | 102.1 | 53.8 | 0.53 | 348.8 | 56 / 26 / 15 / 3 | 3.91 |
| small | 477 | 16.6 | 14.7 | 0.88 | 70.1 | 75 / 12 / 10 / 3 | 5.00 |
| real-swe-smith | 481 | 312.9 | 256.3 | 0.82 | 930.1 | 60 / 26 / 12 / 3 | 3.77 |
| real-wildchat | 477 | 61.5 | 53.6 | 0.87 | 129.8 | 78 / 10 / 8 / 4 | 2.93 |
| real-lmcache-new | 480 | 80.9 | 67.6 | 0.84 | 373.1 | 39 / 51 / 7 / 3 | 5.43 |
| real-lmcache | 479 | 2076.7 | 119.4 | 0.06 | 2200.2 | 21 / 47 / 29 / 3 | 1.12 |
| real-swe-smith-full-history | 483 | 3211.3 | 386.9 | 0.12 | 5421.8 | 28 / 34 / 36 / 3 | 1.81 |

### The two outliers of F54, before the change (the kind "the end of one own run and the start of the next")

| Data set | Needles | Today, ms | Pointer search, ms | step 1 / borders / step 2, ms | Pieces found | Trace list entries | Word list look-ups |
|---|---|---|---|---|---|---|---|
| heavy | 30 | 5.77 | 191.7 | 74.2 / 75.5 / 39.5 | 28,382 | 265,523 | 139,223 |
| real-lmcache-new | 30 | 1.70 | 31.7 | 10.4 / 20.1 / 1.0 | 4,160 | 109,322 | 2,145 |

### Tried and dropped: step 1e with no stitches (every phrase by `Phrase`, the candidates), on the index of step 1d

A candidate is a span with a pointer that has every word of the phrase (in its own text or in the words of its pointer pieces). Each candidate is tested against the pieces of its recipe.

| Data set | Today, ms | The pass alone, ms | Whole query, ms | Whole query / today | of it the tests of the candidates, ms | Candidates tested (one run of each needle) | Spans in all answers |
|---|---|---|---|---|---|---|---|
| heavy | 100.5 | 66.8 | 259.2 | 2.58 | 195.0 | 538,338 | 3,663 |
| small | 16.3 | 13.2 | 19.9 | 1.22 | 7.6 | 12,934 | 2,026 |
| real-swe-smith | 311.9 | 384.4 | 1067.2 | 3.42 | 691.1 | 863,210 | 1,354,813 |
| real-wildchat | 61.1 | 74.3 | 134.5 | 2.20 | 63.7 | 116,387 | 22,809 |
| real-lmcache-new | 82.3 | 89.8 | 297.2 | 3.61 | 209.7 | 189,557 | 413,952 |
| real-lmcache | 2078.9 | 247.0 | 2908.0 | 1.40 | 2647.9 | 5,377,299 | 2,405,080 |
| real-swe-smith-full-history | 3279.8 | 764.4 | 11652.9 | 3.55 | 10841.5 | 17,138,678 | 3,669,383 |

### After the change: the search of step 1e on the index with stitches

`own text`, `stitches`, `piece lists`: the clocks of `Short` (the plain match on `input` / `output` with the pieces of each match; the plain match on `x_in` / `x_out`; the lists "piece -> spans"). `long`: the clocks of `Phrase`, for the phrases of 10 positions or more (its pass, and the tests of its candidates).

| Data set | Phrase needles | Today, ms | Plain on the index, ms | Whole query, ms | Whole query / today | own text / stitches / piece lists, ms | long: pass / tests of candidates, ms | Piece lists read | Candidates tested |
|---|---|---|---|---|---|---|---|---|---|
| heavy | 548 | 112.5 | 60.9 | 64.4 | 0.57 | 40.6 / 7.5 / 4.3 | 14.8 / 1.8 | 570 | 122 |
| small | 597 | 21.3 | 18.2 | 20.1 | 0.94 | 9.9 / 3.1 / 0.1 | 4.5 / 2.2 | 315 | 120 |
| real-swe-smith | 601 | 360.0 | 290.6 | 365.2 | 1.01 | 313.2 / 7.0 / 23.4 | 5.3 / 3.2 | 134,160 | 525 |
| real-wildchat | 597 | 71.5 | 62.8 | 61.7 | 0.86 | 53.3 / 2.1 / 0.9 | 3.7 / 1.7 | 5,070 | 173 |
| real-lmcache-new | 569 | 99.6 | 82.8 | 109.1 | 1.10 | 85.4 / 2.5 / 9.5 | 6.6 / 1.2 | 73,321 | 161 |
| real-lmcache | 561 | 2394.4 | 145.4 | 555.7 | 0.23 | 160.0 / 198.1 / 108.9 | 66.9 / 14.0 | 362,173 | 33,532 |
| real-swe-smith-full-history | 595 | 4043.9 | 455.2 | 1300.2 | 0.32 | 475.8 / 590.1 / 167.7 | 50.3 / 9.4 | 536,045 | 14,761 |

### By kind: whole query / today, `step 1d search before` / `step 1e`

The first number is from the index of step 1d, the second from the index with stitches: two runs, each with its own "today", on a busy machine. The kinds `1e:` are only in the second.

| Kind of search | heavy | small | real-swe-smith | real-wildchat | real-lmcache-new | real-lmcache | real-swe-smith-full-history |
|---|---|---|---|---|---|---|---|
| 1d: from a pointer piece into an own piece | 2.93 / **0.19** | 6.58 / **0.66** | 6.33 / **0.71** | 4.73 / **0.85** | 21.30 / **0.94** | 2.49 / **0.42** | 5.10 / **0.43** |
| 1d: from an own piece into a pointer piece | 3.45 / **0.48** | 7.90 / **0.75** | 9.50 / **0.83** | 6.95 / **0.89** | 16.84 / **0.80** | 0.93 / **0.34** | 1.39 / **0.23** |
| 1d: over a whole own piece, with an own piece on one side and a pointer piece on the other | 1.70 / **1.28** | 2.27 / **1.59** | 2.70 / **1.07** | 1.95 / **1.13** | 2.81 / **1.39** | 1.28 / **1.41** | 1.32 / **1.00** |
| 1d: over the border of two pointer pieces | 2.83 / **0.42** | 7.54 / **0.69** | 7.31 / **0.68** | 4.58 / **0.81** | 17.98 / **0.75** | 2.69 / **0.19** | 5.81 / **0.41** |
| 1d: the end of one own run and the start of the next (pointer pieces are between them) | 33.37 / **0.22** | 8.15 / **0.44** | 6.34 / **0.72** | 3.96 / **0.75** | 19.41 / **0.81** | 1.24 / **0.19** | 1.47 / **0.26** |
| 1d: three words from inside a pointer piece | 1.87 / **0.33** | 8.15 / **0.75** | 4.48 / **1.09** | 2.69 / **0.89** | 4.90 / **1.22** | 0.60 / **0.51** | 1.49 / **0.30** |
| 1e: eight words before a seam and one after | - / **0.67** | - / **0.69** | - / **0.50** | - / **0.64** | - / **0.79** | - / **0.43** | - / **0.45** |
| 1e: one word before a seam and eight after | - / **0.64** | - / **0.72** | - / **0.95** | - / **0.69** | - / **1.01** | - / **0.25** | - / **0.45** |
| 1e: over a seam of two pieces whose numbers follow each other | - / **-** | - / **0.65** | - / **0.72** | - / **0.84** | - / **1.01** | - / **0.37** | - / **0.34** |
| 1e: over two pieces of an owner, where another span points to the first and goes on with other words | - / **0.79** | - / **0.98** | - / **0.71** | - / **0.80** | - / **1.08** | - / **0.08** | - / **0.10** |
| phrase: every match inside a piece or inline | 2.05 / **0.37** | 5.92 / **0.68** | 2.92 / **1.17** | 3.58 / **0.76** | 3.03 / **1.22** | 0.64 / **0.25** | 0.82 / **0.21** |
| phrase: found only over a border in some span | 1.64 / **0.74** | 3.66 / **1.27** | 3.31 / **1.14** | 2.65 / **0.94** | 5.74 / **1.10** | 0.79 / **0.12** | 1.10 / **0.37** |
| phrase: not in the data | 3.53 / **0.46** | 6.48 / **0.69** | 3.88 / **0.86** | 2.91 / **0.83** | 4.27 / **0.91** | 2.81 / **0.17** | 0.97 / **0.23** |
| phrase: over a cut, one word changed (new in step 1b) | 3.27 / **0.42** | 7.55 / **0.72** | 5.31 / **0.67** | 2.90 / **0.76** | 10.88 / **0.97** | 2.22 / **0.08** | 0.87 / **0.15** |
| phrase: some matches over a border | - / **-** | - / **-** | 5.01 / **1.04** | 2.04 / **0.76** | 3.84 / **0.98** | 1.38 / **0.83** | 1.12 / **0.30** |
| phrase: three words from three texts (new in step 1c) | 2.68 / **0.33** | 8.66 / **0.67** | 4.43 / **0.89** | 2.62 / **0.78** | 4.06 / **0.87** | 0.39 / **0.12** | 1.26 / **0.21** |

