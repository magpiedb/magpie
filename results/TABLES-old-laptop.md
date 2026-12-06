# Old tables (laptop, 2026-11-15 to 2026-11-30): NOT a comparison

**Old.** These are the tables of the 70 engine result files directly in `results/*.json`, run on one Apple laptop from 2026-11-15 to 2026-11-30 (dates: when the files were committed). Until 2026-12-06 they were `results/TABLES.md`. They stay as a record of those runs. Do not use them to compare engines:

- Several rivals ran with settings that their own docs do not recommend (`bench/FAIR-RUN.md`, first paragraph), ClickHouse with no word positions for phrases, Quickwit with no memory limit, and the DuckDB files say 1.5.2 (`bench/FAIR-RUN.md` "The variants").
- "legacy disk / raw" counts different things for different engines (allocated blocks, relation sizes, parts of folders): never compare it between engines (`bench/report.mjs`, `bench/fair-disk.mjs`).
- Magpie ran older code and older store formats. `magpie/zstd` is zstd 3 with 16 KB blocks, not today's default.
- One laptop; the rows come from several runs (rounds 1 to 3: F2, F3, F14; later Magpie runs), not from one session.

The comparison that replaces them: [`results/TABLES.md`](TABLES.md) (one AWS machine, 2026-12-05, `docs/FINDINGS.md` F105). What changed between the two: F105, "What changed against the old runs".

Made with `node bench/report.mjs` (it reads `results/*.json` and prints these tables; paste its output below this header).

### dev (warm median ms; FAIL = wrong answer; n/a = cannot answer)

| engine | ingest s | spans/s | legacy disk / raw | ack | Q1 | Q2 | Q3 | Q4 | Q5 | Q6 | Q7 | Q8 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| clickhouse/mastra | 1.06 | 1,256 | 0.63 | - | 29.6 | 55.7 | 34.6 | 10.1 | 6.29 | 16.0 | 58.5 | 41.0 |
| clickhouse/textindex | 2.33 | 571 | 1.04 | - | 7.38 | 18.6 | 17.6 | 7.49 | 6.26 | 11.7 | 20.6 | 11.0 |
| doris/inverted | 0.31 | 4,352 | 27.16 | - | 16.4 | 9.70 | 9.79 | 5.05 | 6.92 | 8.85 | 28.9 | 7.33 |
| duckdb/fts | 6.71 | 198 | 1.59 | - | 4.02 | 4.28 | 4.21 | 0.42 | 0.32 | 0.32 | 0.82 | 4.17 |
| duckdb/mastratext | 0.01 | 94,181 | 1.00 | - | 28.8 | 26.2 | 29.0 | 0.42 | 0.36 | 0.35 | 0.92 | 3.10 |
| duckdb/scan | 0.02 | 60,764 | 1.00 | - | 5.58 | 3.71 | 5.49 | 0.42 | 0.32 | 0.36 | 0.91 | 0.61 |
| elasticsearch/default | 0.86 | 1,547 | 1.07 | - | 3.27 | 6.30 | 2.77 | 1.93 | 1.65 | 2.38 | 7.22 | 1.67 |
| greptimedb/fulltext | 1.40 | 954 | 3.48 | - | 2.84 | 2.49 | 2.48 | 1.37 | 1.52 | 1.37 | 61.1 | 1.73 |
| lancedb/default | 0.81 | 1,648 | 1.66 | - | 1.28 | 2.85 | 1.16 | 0.92 | 0.81 | 0.84 | 2.19 | 0.93 |
| magpie/live-zstd | 0.37 | 3,573 | 1.40 | - | 0.00 | 0.41 | 0.01 | 0.01 | 0.02 | 0.05 | 0.03 | 0.01 |
| magpie/live-zstd-cluster | 0.71 | 1,869 | 0.76 | - | 0.02 | 0.44 | 0.04 | 0.02 | 0.02 | 0.02 | 0.02 | 0.02 |
| magpie/lz4 | 0.19 | 7,154 | 1.04 | - | 0.00 | 0.41 | 0.01 | 0.01 | 0.02 | 0.02 | 0.02 | 0.01 |
| magpie/zstd | 0.15 | 8,775 | 0.90 | - | 0.00 | 0.40 | 0.01 | 0.01 | 0.02 | 0.02 | 0.02 | 0.01 |
| magpie/zstd-cluster | 0.18 | 7,205 | 0.75 | - | 0.02 | 0.43 | 0.04 | 0.02 | 0.02 | 0.02 | 0.02 | 0.02 |
| magpie/zstd-t4 | 0.27 | 4,933 | 1.00 | - | 0.11 | 1.65 | 0.22 | 0.05 | 0.03 | 0.04 | 0.03 | 0.08 |
| mastra-duckdb/api | 1.18 | 1,128 | 2.25 | - | n/a | n/a | n/a | 16.1 | 9.05 | 2.60 | 51.1 | n/a |
| openobserve/fts | 32.3 | 41 | 3.96 | - | 21.3 | 105 | 55.6 | 34.0 | 46.0 | 22.4 | 204 | 73.9 |
| paradedb/bm25 | 0.22 | 6,186 | 2.48 | - | 0.54 | 0.81 | 0.55 | 0.23 | 0.21 | 0.29 | 1.22 | 0.51 |
| postgres/gin | 0.72 | 1,844 | 2.16 | - | 0.40 | 0.56 | 14.0 | 0.31 | 0.22 | 0.30 | 1.43 | 0.33 |
| quickwit/default | 5.25 | 254 | 0.62 | - | 9.33 | 24.0 | 7.99 | 9.53 | 6.52 | 3.33 | 15.7 | 4.25 |
| sqlite/fts5 | 0.19 | 6,933 | 2.11 | - | 0.02 | 0.39 | 0.02 | 0.04 | 0.07 | 0.10 | 2.25 | 0.09 |
| tantivy/default | 0.69 | 1,937 | 1.18 | - | 0.00 | 0.48 | 0.02 | 0.02 | 0.02 | 0.04 | 0.21 | 0.02 |
| tantivy/merged1 | 0.62 | 2,145 | 1.19 | - | 0.00 | 0.30 | 0.01 | 0.01 | 0.01 | 0.02 | 0.14 | 0.01 |
| tantivy/ordered | 0.17 | 7,968 | 1.00 | - | 0.00 | 0.33 | 0.01 | 0.01 | 0.01 | 0.03 | 0.14 | 0.01 |
| tantivy/shuffled | 0.71 | 1,867 | 1.33 | - | 0.00 | 0.37 | 0.01 | 0.04 | 0.01 | 0.03 | 0.16 | 0.01 |

### heavy (warm median ms; FAIL = wrong answer; n/a = cannot answer)

| engine | ingest s | spans/s | legacy disk / raw | ack | Q1 | Q2 | Q3 | Q4 | Q5 | Q6 | Q7 | Q8 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| clickhouse/mastra | 57.4 | 2,202 | 0.58 | - | 725 | 3,540 | 1,248 | 12.4 | 5.62 | 7.57 | 29.9 | 842 |
| clickhouse/textindex | 140 | 902 | 0.39 | - | 5.13 | 31.9 | 85.9 | 11.9 | 5.62 | 8.74 | 31.1 | 5.47 |
| doris/inverted | 685 | 185 | 1.56 | - | 18.5 | 13.2 | 12.9 | 6.94 | 8.63 | 11.0 | 57.1 | 10.2 |
| duckdb/fts | 232 | 546 | 1.51 | - | 18.0 | 122 | 323 | 5.01 | 1.32 | 2.51 | 9.19 | 134 |
| duckdb/scan | 2.59 | 48,806 | 1.00 | - | 8,917 | 8,010 | 10,291 | 3.98 | 0.82 | 1.70 | 6.14 | 434 |
| elasticsearch/default | 337 | 376 | 1.03 | - | 3.66 | 17.6 | 2.07 | 10.8 | 2.91 | 3.93 | 19.1 | 1.90 |
| greptimedb/fulltext | 106 | 1,195 | 1.50 | - | 919 | 837 | 930 | 4.68 | 2.16 | 2.46 | 18.4 | 228 |
| lancedb/default | 83.7 | 1,510 | 0.74 | - | 0.47 | 4.27 | 0.33 | 0.89 | 0.51 | 5.58 | 10.9 | 0.84 |
| magpie/live-zstd | 81.5 | 1,551 | 0.80 | - | 0.01 | 0.62 | 0.04 | 0.10 | 0.21 | 0.13 | 0.47 | 0.13 |
| magpie/lz4 | 42.7 | 2,963 | 1.02 | - | 0.01 | 0.56 | 0.03 | 0.07 | 0.22 | 0.14 | 0.49 | 0.10 |
| magpie/lz4fst | 46.9 | 2,697 | 1.02 | - | 0.00 | 1.73 | 0.03 | 0.06 | 0.19 | 0.63 | 3.44 | 0.10 |
| magpie/zstd | 43.4 | 2,914 | 0.72 | - | 0.01 | 0.58 | 0.03 | 0.06 | 0.21 | 0.11 | 0.47 | 0.13 |
| openobserve/fts | 153 | 827 | 0.33 | - | 68.8 | 1,190 | 284 | 359 | 467 | 204 | 4,548 | 503 |
| paradedb/bm25 | 194 | 652 | 1.02 | - | 0.78 | 13.6 | 1.18 | 0.94 | 0.50 | 2.07 | 11.3 | 0.98 |
| postgres/gin | 373 | 339 | 0.88 | - | 0.29 | 1.18 | FAIL | 1.28 | 0.54 | 2.73 | 16.5 | 0.92 |
| quickwit/default | 121 | 1,048 | 0.41 | - | 1.67 | 9.76 | 0.96 | 4.93 | 4.87 | 0.90 | 17.3 | 0.82 |
| sqlite/fts5 | 136 | 930 | 1.44 | - | 0.01 | 3.32 | 0.01 | 0.08 | 8.11 | 11.3 | 196 | 0.57 |
| tantivy/default | 81.9 | 1,544 | 1.01 | - | 0.01 | 1.77 | 0.03 | 0.05 | 0.09 | 0.51 | 3.53 | 0.13 |
| tantivy/ordered | 54.0 | 2,345 | 1.02 | - | 0.01 | 2.36 | 0.03 | 0.06 | 0.10 | 0.48 | 3.53 | 0.15 |
| tantivy/shuffled | 72.0 | 1,756 | 1.03 | - | 0.01 | 1.74 | 0.03 | 0.06 | 0.10 | 0.51 | 7.57 | 0.12 |

### heavy, Q12 to Q23 (warm median ms; * = the harness builds the answer from several engine calls, see the note; FAIL = wrong answer; n/a = cannot answer; - = not run)

| engine | extra load s | Q12 | Q13 | Q14 | Q15 | Q16a | Q16b | Q17 | Q18 | Q19 | Q20 | Q21a | Q21b | Q22 | Q23 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| magpie/zstd | 12.2 | n/a | 0.80 | 0.35 | 0.43 | 1.45 | n/a | 1.63 | 0.47 | 0.13 | - | - | - | - | - |

### real-swe-smith (warm median ms; FAIL = wrong answer; n/a = cannot answer)

| engine | ingest s | spans/s | legacy disk / raw | ack | Q1 | Q2 | Q3 | Q4 | Q5 | Q6 | Q7 | Q8 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| magpie/zstd | 10.0 | 33,970 | 0.44 | - | 0.00 | 0.74 | 0.02 | 0.06 | 0.17 | 0.09 | 0.49 | 0.13 |

### real-wildchat (warm median ms; FAIL = wrong answer; n/a = cannot answer)

| engine | ingest s | spans/s | legacy disk / raw | ack | Q1 | Q2 | Q3 | Q4 | Q5 | Q6 | Q7 | Q8 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| magpie/zstd | 13.3 | 34,083 | 0.73 | - | 0.01 | 0.55 | 0.02 | 0.01 | 0.63 | 0.27 | 0.04 | 0.01 |

### small (warm median ms; FAIL = wrong answer; n/a = cannot answer)

| engine | ingest s | spans/s | legacy disk / raw | ack | Q1 | Q2 | Q3 | Q4 | Q5 | Q6 | Q7 | Q8 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| clickhouse/mastra | 16.5 | 49,190 | 0.42 | - | 1,306 | 212 | 2,574 | 10.4 | 6.51 | 14.0 | 61.0 | 265 |
| clickhouse/textindex | 18.9 | 42,936 | 0.65 | - | 4.37 | 11.3 | 167 | 10.4 | 6.45 | 14.0 | 60.9 | 7.44 |
| doris/inverted | 67.1 | 12,063 | 1.07 | - | 15.3 | 10.1 | 9.73 | 4.43 | 5.99 | 11.3 | 40.0 | 7.12 |
| duckdb/fts | 27.1 | 29,923 | 1.57 | - | 30.5 | 60.5 | 91.9 | 1.87 | 2.48 | 4.55 | 22.3 | 56.5 |
| duckdb/mastratext | 2.15 | 377,265 | 1.14 | - | 3,221 | 3,128 | 3,180 | 1.44 | 2.37 | 4.08 | 19.7 | 182 |
| duckdb/scan | 1.62 | 501,296 | 1.14 | - | 510 | 480 | 460 | 1.25 | 1.89 | 3.33 | 16.4 | 42.2 |
| elasticsearch/default | 90.4 | 8,956 | 0.79 | - | 3.55 | 7.27 | 2.57 | 1.95 | 3.20 | 5.10 | 70.0 | 1.78 |
| greptimedb/fulltext | 24.6 | 32,969 | 1.35 | - | 100 | 81.4 | 99.9 | 5.91 | 3.49 | 4.49 | 47.5 | 43.4 |
| lancedb/default | 17.4 | 46,607 | 0.72 | - | 0.48 | 18.6 | 0.46 | 0.39 | 1.64 | 28.8 | 57.0 | 3.06 |
| magpie/live-zstd | 84.7 | 9,567 | 0.78 | - | 0.01 | 0.66 | 0.05 | 0.12 | 0.67 | 0.25 | 0.72 | 0.49 |
| magpie/live-zstd-cluster | 147 | 5,492 | 0.57 | - | 0.01 | 2.17 | 0.05 | 0.01 | 1.10 | 4.41 | 1.90 | 0.42 |
| magpie/lz4 | 14.1 | 57,430 | 0.66 | - | 0.01 | 0.61 | 0.04 | 0.01 | 0.56 | 0.28 | 0.63 | 0.40 |
| magpie/zstd | 14.8 | 54,656 | 0.54 | - | 0.01 | 0.64 | 0.04 | 0.01 | 0.59 | 0.14 | 0.65 | 0.40 |
| mastra-duckdb/api | 240 | 3,379 | 4.02 | - | n/a | n/a | n/a | 16.4 | 145 | 10.5 | 4,908 | n/a |
| openobserve/fts | 36.8 | 21,987 | 0.45 | - | 60.0 | 617 | 455 | 265 | 407 | 151 | 3,417 | 490 |
| paradedb/bm25 | 34.5 | 23,489 | 1.32 | - | 0.79 | 79.7 | 1.00 | 0.24 | 0.26 | 148 | 212 | 1.85 |
| postgres/gin | 59.2 | 13,671 | 1.27 | - | 0.36 | 8.36 | 61.6 | 0.23 | 0.23 | 294 | 374 | 6.39 |
| quickwit/default | 27.3 | 29,647 | 0.42 | - | 1.78 | 9.67 | 0.96 | 2.30 | 11.0 | 1.00 | 53.0 | 1.01 |
| sqlite/fts5 | 23.9 | 33,867 | 1.48 | - | 0.01 | 13.0 | 0.05 | 0.01 | 31.5 | 73.0 | 1,097 | 4.88 |
| tantivy/default | 24.3 | 33,307 | 0.87 | - | 0.02 | 2.12 | 0.09 | 0.02 | 1.04 | 6.81 | 42.9 | 0.90 |
| tantivy/merged1 | 38.0 | 21,330 | 0.85 | - | 0.01 | 1.07 | 0.10 | 0.02 | 0.66 | 8.09 | 55.7 | 1.40 |
| tantivy/ordered | 16.3 | 49,597 | 0.63 | - | 0.01 | 1.12 | 0.05 | 0.01 | 0.53 | 2.85 | 18.6 | 0.41 |
| tantivy/shuffled | 21.9 | 36,988 | 0.99 | - | 0.01 | 1.54 | 0.07 | 0.02 | 0.61 | 3.07 | 30.7 | 0.48 |

### small, Q12 to Q23 (warm median ms; * = the harness builds the answer from several engine calls, see the note; FAIL = wrong answer; n/a = cannot answer; - = not run)

| engine | extra load s | Q12 | Q13 | Q14 | Q15 | Q16a | Q16b | Q17 | Q18 | Q19 | Q20 | Q21a | Q21b | Q22 | Q23 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| magpie/zstd | 2.24 | n/a | 1.25 | 3.97 | 1.48 | 6.79 | n/a | 3.89 | 3.20 | 0.31 | - | - | - | - | - |
