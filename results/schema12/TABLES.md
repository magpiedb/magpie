# F72 tables (results/schema12/table.py)

Bytes of the store after a fresh load (`disk::parts`), doc store zstd 9 in 1 MiB blocks. Main: F71's `parts-base-*` (schema 11). F71 same trims: `parts-lossless-*`.

| set | pieces | main | schema 12 | saved | % | F71 same trims | schema 12 minus F71 | % | fieldnorms left | segments (spans, traces) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| small | off | 535,530,656 | 517,876,697 | 17,653,959 | 3.297% | 517,889,396 | -12,699 | -0.002% | 0 | 3, 3 |
| small | on | 532,060,654 | 514,406,550 | 17,654,104 | 3.318% | 514,418,786 | -12,236 | -0.002% | 0 | 3, 3 |
| real-wildchat | off | 598,508,569 | 588,207,703 | 10,300,866 | 1.721% | 588,208,841 | -1,138 | -0.0% | 0 | 7, 6 |
| real-wildchat | on | 589,250,831 | 578,940,988 | 10,309,843 | 1.75% | 578,934,216 | 6,772 | 0.001% | 0 | 7, 6 |

Parts that moved against main (more than 0.1% of the store), bytes:

- small pieces off: spans.fieldnorms -7,289,838, spans.span_lists -2,205,949, spans.word_lists -5,947,801, traces.fieldnorms -919,881, traces.word_lists -1,034,219
- small pieces on: spans.fieldnorms -7,289,838, spans.span_lists -2,205,949, spans.word_lists -5,947,801, traces.fieldnorms -919,881, traces.word_lists -1,034,219
- real-wildchat pieces off: spans.fieldnorms -4,090,005, spans.span_lists -1,045,578, spans.word_lists -2,620,181, traces.fieldnorms -1,107,918, traces.word_lists -1,141,821
- real-wildchat pieces on: spans.fieldnorms -4,090,005, spans.span_lists -1,045,578, spans.word_lists -2,620,181, traces.fieldnorms -1,107,918, traces.word_lists -1,141,659

Schema 12 + zstd 19 in 1 MiB blocks + one segment per index (bench variant `zstd19-b1048576-one`), against F71's combined store (`parts-combo-one-segment-*`):

| set | pieces | main | schema 12 + zstd 19 + one segment | saved | % | F71 combined | minus F71 | % | segments |
|---|---|---:|---:|---:|---:|---:|---:|---:|---|
| small | off | 535,530,656 | 500,825,226 | 34,705,430 | 6.481% | 500,830,134 | -4,908 | -0.001% | 1, 1 |
| small | on | 532,060,654 | 495,651,264 | 36,409,390 | 6.843% | 495,651,192 | 72 | 0.0% | 1, 1 |
| real-wildchat | off | 598,508,569 | 556,289,238 | 42,219,331 | 7.054% | 556,293,956 | -4,718 | -0.001% | 1, 1 |
| real-wildchat | on | 589,250,831 | 544,168,557 | 45,082,274 | 7.651% | 544,138,216 | 30,341 | 0.006% | 1, 1 |
