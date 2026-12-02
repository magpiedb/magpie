## Baselines (fresh loads, code 4171022's parent b22bf10 + disk tools; zstd9-b1048576)

| set | pieces | store bytes | /raw | span doc store | traces index | segments (spans, traces) | scratch build, no switch |
|---|---|---:|---:|---:|---:|---|---:|
| small | on | 532,060,654 | 0.4698 | 166,012,986 | 36,868,322 | [3, 3] | 532,063,592 |
| small | off | 535,530,656 | 0.4729 | 166,057,563 | 36,867,288 | [3, 3] | 535,533,618 |
| real-wildchat | on | 589,250,831 | 0.6552 | 196,214,200 | 55,465,875 | [7, 6] | 589,230,656 |
| real-wildchat | off | 598,508,569 | 0.6655 | 195,245,246 | 55,448,393 | [7, 6] | 598,513,175 |

## Experiment A: the doc store sweep (disk::recompress; the traces index stays zstd 3 / 16 KiB)

Whole store = the store now + (the try's span doc store - the control try 9:1048576's). Saved: against the store now.

| set | pieces | zstd | block | span doc store | whole store | saved | % of store |
|---|---|---:|---:|---:|---:|---:|---:|
| small | on | 3 | 16,384 | 245,538,315 | 611,626,083 | -79,565,429 | -14.95% |
| small | on | 9 | 16,384 | 240,647,694 | 606,735,462 | -74,674,808 | -14.04% |
| small | on | 19 | 16,384 | 235,843,561 | 601,931,329 | -69,870,675 | -13.13% |
| small | on | 8 | 1,000,000 | 166,526,292 | 532,614,060 | -553,406 | -0.10% |
| small | on | 9 | 1,048,576 | 165,972,886 | 532,060,654 | 0 | 0.00% |
| small | on | 12 | 1,048,576 | 164,499,386 | 530,587,154 | 1,473,500 | 0.28% |
| small | on | 15 | 1,048,576 | 163,547,521 | 529,635,289 | 2,425,365 | 0.46% |
| small | on | 19 | 1,048,576 | 157,010,546 | 523,098,314 | 8,962,340 | 1.68% |
| small | on | 22 | 1,048,576 | 156,931,584 | 523,019,352 | 9,041,302 | 1.70% |
| small | on | 9 | 2,097,152 | 160,500,271 | 526,588,039 | 5,472,615 | 1.03% |
| small | on | 12 | 2,097,152 | 158,346,015 | 524,433,783 | 7,626,871 | 1.43% |
| small | on | 15 | 2,097,152 | 157,071,006 | 523,158,774 | 8,901,880 | 1.67% |
| small | on | 19 | 2,097,152 | 149,549,438 | 515,637,206 | 16,423,448 | 3.09% |
| small | on | 22 | 2,097,152 | 149,471,980 | 515,559,748 | 16,500,906 | 3.10% |
| small | on | 9 | 4,194,304 | 156,065,404 | 522,153,172 | 9,907,482 | 1.86% |
| small | on | 12 | 4,194,304 | 153,047,284 | 519,135,052 | 12,925,602 | 2.43% |
| small | on | 15 | 4,194,304 | 151,399,000 | 517,486,768 | 14,573,886 | 2.74% |
| small | on | 19 | 4,194,304 | 142,835,778 | 508,923,546 | 23,137,108 | 4.35% |
| small | on | 22 | 4,194,304 | 142,761,721 | 508,849,489 | 23,211,165 | 4.36% |

## Experiment A: zstd with a trained dictionary (offline, disjoint trace-hours; python-zstandard)

Net = plain - with the dictionary - the dictionary, on the TEST blocks. Store saving = (1 - with/plain) x the doc store of the store - the dictionary.

| set | pieces | index | zstd | block | dict asked | dict bytes | plain (test) | with dict | net of plain | store saving | % of store |
|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| small | on | spans | 9 | 1,048,576 | 16,384 | 16,384 | 148,909,035 | 158,722,956 | -6.60% | -10,957,549 | -2.06% |
| small | on | spans | 9 | 1,048,576 | 65,536 | 65,536 | 148,909,035 | 153,261,175 | -2.97% | -4,917,570 | -0.92% |
| small | on | spans | 9 | 1,048,576 | 112,640 | 112,640 | 148,909,035 | 152,527,908 | -2.51% | -4,147,183 | -0.78% |
| small | on | spans | 9 | 1,048,576 | 262,144 | 262,144 | 148,909,035 | 137,357,534 | 7.58% | 12,616,183 | 2.37% |
| small | on | spans | 9 | 1,048,576 | 1,048,576 | 1,048,576 | 148,909,035 | 131,026,226 | 11.31% | 18,888,284 | 3.55% |
| small | on | spans | 9 | 65,536 | 112,640 | 112,640 | 179,051,781 | 151,106,355 | 15.54% |  |  |
| small | on | spans | 9 | 16,384 | 112,640 | 112,640 | 215,617,319 | 167,068,612 | 22.46% |  |  |
| small | on | traces | 3 | 16,384 | 16,384 | 16,384 | 17,861,245 | 16,591,636 | 7.02% | 1,415,183 | 0.27% |
| small | on | traces | 3 | 16,384 | 65,536 | 65,536 | 17,861,245 | 15,829,452 | 11.01% | 2,225,444 | 0.42% |
| small | on | traces | 3 | 16,384 | 112,640 | 112,640 | 17,861,245 | 15,547,083 | 12.33% | 2,496,729 | 0.47% |
| small | on | traces | 3 | 16,384 | 262,144 | 262,144 | 17,861,245 | 14,872,834 | 15.26% | 3,107,485 | 0.58% |
| small | off | spans | 9 | 1,048,576 | 16,384 | 16,384 | 148,904,518 | 157,659,310 | -5.89% | -9,779,684 | -1.83% |
| small | off | spans | 9 | 1,048,576 | 65,536 | 65,536 | 148,904,518 | 151,691,019 | -1.92% | -3,173,028 | -0.59% |
| small | off | spans | 9 | 1,048,576 | 112,640 | 112,640 | 148,904,518 | 150,758,453 | -1.32% | -2,180,139 | -0.41% |
| small | off | spans | 9 | 1,048,576 | 262,144 | 262,144 | 148,904,518 | 135,731,806 | 8.67% | 14,427,998 | 2.69% |
| small | off | spans | 9 | 1,048,576 | 1,048,576 | 1,048,576 | 148,904,518 | 128,685,897 | 12.87% | 21,499,128 | 4.01% |
| small | off | spans | 9 | 65,536 | 112,640 | 112,640 | 183,258,871 | 153,067,493 | 16.41% |  |  |
| small | off | spans | 9 | 16,384 | 112,640 | 112,640 | 231,584,161 | 177,822,615 | 23.17% |  |  |
| small | off | traces | 3 | 16,384 | 16,384 | 16,384 | 17,859,482 | 16,621,329 | 6.84% | 1,379,647 | 0.26% |
| small | off | traces | 3 | 16,384 | 65,536 | 65,536 | 17,859,482 | 15,822,443 | 11.04% | 2,231,247 | 0.42% |
| small | off | traces | 3 | 16,384 | 112,640 | 112,640 | 17,859,482 | 15,546,222 | 12.32% | 2,495,585 | 0.47% |
| small | off | traces | 3 | 16,384 | 262,144 | 262,144 | 17,859,482 | 14,871,142 | 15.26% | 3,107,241 | 0.58% |
| real-wildchat | on | spans | 9 | 1,048,576 | 16,384 | 16,384 | 177,700,076 | 187,132,881 | -5.32% | -10,431,969 | -1.77% |
| real-wildchat | on | spans | 9 | 1,048,576 | 65,536 | 65,536 | 177,700,076 | 179,074,400 | -0.81% | -1,583,047 | -0.27% |
| real-wildchat | on | spans | 9 | 1,048,576 | 112,640 | 112,640 | 177,700,076 | 178,562,684 | -0.55% | -1,065,121 | -0.18% |
| real-wildchat | on | spans | 9 | 1,048,576 | 262,144 | 262,144 | 177,700,076 | 169,034,695 | 4.73% | 9,306,061 | 1.58% |
| real-wildchat | on | spans | 9 | 1,048,576 | 1,048,576 | 1,048,576 | 177,700,076 | 163,165,949 | 7.59% | 14,999,825 | 2.55% |
| real-wildchat | on | spans | 9 | 65,536 | 112,640 | 112,640 | 210,458,139 | 187,641,260 | 10.79% |  |  |
| real-wildchat | on | spans | 9 | 16,384 | 112,640 | 112,640 | 233,416,149 | 197,536,479 | 15.32% |  |  |
| real-wildchat | on | traces | 3 | 16,384 | 16,384 | 16,384 | 30,170,576 | 27,442,739 | 8.99% | 3,070,656 | 0.52% |
| real-wildchat | on | traces | 3 | 16,384 | 65,536 | 65,536 | 30,170,576 | 25,511,402 | 15.23% | 5,207,161 | 0.88% |
| real-wildchat | on | traces | 3 | 16,384 | 112,640 | 112,640 | 30,170,576 | 24,918,560 | 17.03% | 5,830,965 | 0.99% |
| real-wildchat | on | traces | 3 | 16,384 | 262,144 | 262,144 | 30,170,576 | 23,797,608 | 20.25% | 6,950,020 | 1.18% |

## Part 3: marginal cost loads (scratch build of experiment.patch)

| set | pieces | switch | store bytes | saved against the scratch control | % of store | parts that moved (bytes) |
|---|---|---|---:|---:|---:|---|
| small | on | MAGPIE_EXP_NO_NORMS=1 | 523,852,295 | 8,211,297 | 1.54% | spans.fieldnorms 7,289,838, traces.doc_store -1,005, traces.span_lists 2,702, traces.fieldnorms 919,881 |
| small | on | MAGPIE_EXP_NO_PREVIEWS=1 | 512,681,943 | 19,381,649 | 3.64% | spans.doc_store 1,665,444, traces.doc_store 17,716,024 |
| small | off | MAGPIE_EXP_NO_NORMS=1 | 527,317,644 | 8,215,974 | 1.53% | spans.fieldnorms 7,289,838, traces.doc_store 8,062, traces.span_lists -1,679, traces.fieldnorms 919,881 |
| small | off | MAGPIE_EXP_NO_PREVIEWS=1 | 517,818,594 | 17,715,024 | 3.31% | traces.doc_store 17,717,420, traces.span_lists -1,144, traces.columns -1,251 |
| real-wildchat | on | MAGPIE_EXP_NO_NORMS=1 | 584,032,410 | 5,198,246 | 0.88% | spans.fieldnorms 4,090,005, traces.doc_store 2,150, traces.span_lists -1,602, traces.columns -1,104, traces.fieldnorms 1,107,918 |
| real-wildchat | on | MAGPIE_EXP_NO_PREVIEWS=1 | 557,510,492 | 31,720,164 | 5.38% | spans.doc_store 961,559, traces.doc_store 30,759,402 |
| real-wildchat | off | MAGPIE_EXP_NO_NORMS=1 | 593,322,011 | 5,191,164 | 0.87% | spans.fieldnorms 4,090,005, traces.doc_store -9,321, traces.columns 1,647, traces.fieldnorms 1,107,918 |
| real-wildchat | off | MAGPIE_EXP_NO_PREVIEWS=1 | 567,747,243 | 30,765,932 | 5.14% | traces.doc_store 30,764,745 |

## One segment per index (disk::merge_one on a copy; Quickwit's run on small had one split)

| set | pieces | segments before | store bytes after | saved | % of store | parts that moved (bytes) |
|---|---|---|---:|---:|---:|---|
| small | on | [3, 3] | 522,236,477 | 9,824,177 | 1.85% | spans.span_lists 3,526,217, spans.positions 1,061,704, spans.word_lists 4,510,508, traces.doc_store 235,921, traces.word_lists 157,783, traces.columns 289,208 |
| small | off | [3, 3] | 526,500,753 | 9,029,903 | 1.69% | spans.span_lists 4,149,139, spans.positions 1,648,919, spans.word_lists 2,469,138, traces.doc_store 235,474, traces.word_lists 157,783, traces.columns 289,657 |
| real-wildchat | on | [7, 6] | 569,996,993 | 19,253,838 | 3.27% | spans.span_lists 1,214,499, spans.positions 1,087,946, spans.word_lists 15,854,707, spans.columns 122,282, traces.doc_store 520,217, traces.span_lists -177,488, traces.columns 528,292 |
| real-wildchat | off | [7, 6] | 581,903,979 | 16,604,590 | 2.77% | spans.span_lists 1,377,414, spans.positions 1,246,596, spans.word_lists 12,932,429, traces.doc_store 521,235, traces.span_lists -177,736, traces.columns 531,071 |

## Part 2: Quickwit's mapping built in Tantivy 0.27 (disk::rival) against Magpie, by part (MB)


small: Quickwit mapping in Tantivy 0.27, one segment: 492,442,655 bytes (0.4348 of raw); Quickwit 0.9.3 measured (old run): 477,106,176

| part | Quickwit mapping | Magpie off: spans | Magpie off: traces | Magpie on: spans | Magpie on: traces |
|---|---:|---:|---:|---:|---:|
| doc_store | 168.659 | 166.058 | 20.137 | 166.013 | 20.140 |
| span_lists | 170.701 | 171.446 | 1.701 | 179.637 | 1.699 |
| positions | 97.598 | 99.252 | 0.000 | 76.404 | 0.000 |
| word_lists | 37.117 | 29.578 | 9.170 | 35.330 | 9.170 |
| columns | 17.553 | 24.966 | 4.928 | 30.445 | 4.927 |
| fieldnorms | 0.810 | 7.290 | 0.920 | 7.290 | 0.920 |
| other | 0.005 | 0.074 | 0.012 | 0.074 | 0.012 |

real-wildchat: Quickwit mapping in Tantivy 0.27, one segment: 579,735,117 bytes (0.6447 of raw)

| part | Quickwit mapping | Magpie off: spans | Magpie off: traces | Magpie on: spans | Magpie on: traces |
|---|---:|---:|---:|---:|---:|
| doc_store | 197.678 | 195.245 | 34.127 | 196.214 | 34.143 |
| span_lists | 110.275 | 127.712 | 1.670 | 127.597 | 1.670 |
| positions | 114.117 | 155.101 | 0.000 | 133.156 | 0.000 |
| word_lists | 146.071 | 46.122 | 11.990 | 54.385 | 11.990 |
| columns | 11.135 | 14.697 | 6.539 | 18.250 | 6.539 |
| fieldnorms | 0.454 | 4.090 | 1.108 | 4.090 | 1.108 |
| other | 0.005 | 0.093 | 0.015 | 0.094 | 0.015 |

## F71: each idea alone, against the store with pieces on

Store with pieces on: small 532,060,654, real-wildchat 589,250,831. Rivals on small (old runs): Quickwit 477,106,176, OpenObserve 504,635,392. On real-wildchat no rival was run: the Quickwit mapping in Tantivy 0.27 with sstable word lists (disk::rival, sstable-rival) is 490,762,969 (EMULATED, not Quickwit; on small the same emulation gives 470,745,646 against Quickwit's measured 477,106,176).

| idea | small saved | % | real-wildchat saved | % | small: gap to Quickwit after | small: gap to OpenObserve after | wildchat: gap to the emulated Quickwit after | source |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| zstd 19, span blocks 1 MiB (as today) | 8,962,340 | 1.68% | n/a |  | 45,992,138 | 18,462,922 | n/a | sweep |
| zstd 22, span blocks 1 MiB | 9,041,302 | 1.70% | n/a |  | 45,913,176 | 18,383,960 | n/a | sweep |
| zstd 19, span blocks 4 MiB | 23,137,108 | 4.35% | n/a |  | 31,817,370 | 4,288,154 | n/a | sweep |
| zstd dictionary on span blocks (level 9, 1 MiB; best size; net of the dictionary) | 18,888,284 | 3.55% | 14,999,825 | 2.55% | 36,066,194 | 8,536,978 | 83,488,037 | dict |
| summary blocks zstd 19 (16 KiB as today) | 815,354 | 0.15% | n/a |  | 54,139,124 | 26,609,908 | n/a | sweep |
| zstd dictionary on summary blocks (level 3, 16 KiB; best size; net) | 3,107,485 | 0.58% | 6,950,020 | 1.18% | 51,846,993 | 24,317,777 | 91,537,842 | dict |
| no fieldnorms on the 9 number fields | 8,211,297 | 1.54% | 5,198,246 | 0.88% | 46,743,181 | 19,213,965 | 93,289,616 | load |
| range-only fields as columns, not indexed (5 fields) | n/a |  | n/a |  | n/a | n/a | n/a | load |
| the two above together | n/a |  | n/a |  | n/a | n/a | n/a | load |
| one segment per index | 9,824,177 | 1.85% | 19,253,838 | 3.27% | 45,130,301 | 17,601,085 | 79,234,024 | merge |
| word lists as sstable (Tantivy feature `quickwit`) | n/a |  | n/a |  | n/a | n/a | n/a | load |
| COMBINED, one real run: no norms + range columns + zstd 19 / 1 MiB + one segment | n/a |  | n/a |  | n/a | n/a | n/a | load+merge |
| (a cost, not an option) no previews: tr_input/tr_output + pv_in/pv_out | 19,381,649 | 3.64% | 31,720,164 | 5.38% | 35,572,829 | 8,043,613 | 66,767,698 | load |
| (a ceiling, not an option) W: all its bytes (F68) | 35,104,850 | 6.60% | 18,933,750 | 3.21% | 19,849,628 | -7,679,588 | 79,554,112 | parts |
