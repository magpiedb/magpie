# Comparison tables: the fair race on one AWS machine (2026-12-05)

Magpie against 13 other engines on the same data, one engine at a time, every answer checked against a known count. Source: `docs/FINDINGS.md` F105 (ANU-70). How the race works: `bench/FAIR-RUN.md`. Older laptop tables (not a comparison): [`TABLES-old-laptop.md`](TABLES-old-laptop.md).

**Machine.** AWS us-east-1, one on-demand m7gd.4xlarge: 16 vCPU (Graviton3), 64 GiB, local NVMe, XFS, Amazon Linux 2023. Nothing else ran on it. Each step started only under a 1-minute load of 2 (the reading is in each step record; the manifests check it). One session: the first part from 11:41 to 13:51 UTC, the pieces-on runs and `heavy` from 14:50 to 18:35 UTC. No number here may be put in one table with a laptop number.

**Lanes.** Server engines (ClickHouse, Quickwit, GreptimeDB, Postgres, ParadeDB, Elasticsearch, Doris, OpenObserve) ran in a container each with 6 GiB of memory and 8 CPUs (`SERVER_MEM=6g SERVER_CPUS=8`, swap off). Engines that run inside the test process (Magpie, SQLite, DuckDB, Tantivy, LanceDB, chDB) had no cap and could use all 16 vCPU. The server times include their network protocol; the in-process times do not.

**Settings.** Each engine runs its fair default variant: the best settings its own docs give for the version it pins (`bench/FAIR-RUN.md`, "The variants", a doc link for each setting). Result caches off and read back. Magpie: the default store (zstd 9, 1 MB blocks, store format 14), pieces OFF. The latest lane (Postgres 19.0, GreptimeDB 1.3.2, LanceDB 0.42.1) ran too; its rows say `latest`.

**Data.**

| data set | spans | raw bytes | text |
|---|---:|---:|---|
| `dev` | 1,331 | 3,147,583 | made up (`bench/gen.mjs`, macOS word list); a check run, too small to time |
| `small` | 809,982 | 1,132,541,551 | made up |
| `real-wildchat` | 454,445 | 899,301,207 | real chats (public WildChat data, `bench/real/`) |
| `heavy` | 126,502 | 4,757,883,053 | made up, large spans whose text repeats inside a trace |

**The 8 queries** (`bench/SPEC.md`): Q1 count the spans with a rare word; Q2 the 50 newest spans with a common word; Q3 count the spans with an exact phrase; Q4 read one whole trace with its full text; Q5 the 50 newest traces of one user; Q6 token sums per model since a date; Q7 the traces where a tool failed and a given model ran; Q8 count the spans of one type with a common word since a date.

**How to read.**

- load s: the bulk load of the whole file, open to close (`ingest_seconds`). Lower is better.
- Disk at rest (load process ended, server stopped cleanly), MB = 10^6 bytes, three sizes (`bench/fair-disk.mjs`): **W** every file of the store folder, **A** the bytes the disk allocated, **L** the live files the store names in its own metadata. `~` = an API figure, not exact file lengths (LanceDB, ParadeDB, Elasticsearch, Doris, OpenObserve). `-` = not known (GreptimeDB L). A win at L counts only against an exact L.
- Queries: ms, p50 and p99 of 7 warm runs after one cold run (p99 of 7 runs = the slowest), one query at a time.
- A rival counts only when its step passed every check of the manifest. Doris did not (`UNCLEAN_SHUTDOWN`): its rows are shown, it is never "the best rival".
- WIN = Magpie's value is at most the best rival's; LOSE = above it, also by 0.001 ms.

**Command.** Every row of the full tables, and every WIN or LOSE line under them, is the output of:

```sh
node bench/fair-summary.mjs results m7gd.4xlarge-2026-12-05   # also in results/fair/m7gd.4xlarge-2026-12-05/SUMMARY.md
```

## Magpie against the best rival, per column

Magpie default (pieces off). The rival is the best value of that column among all the other engines (each engine's fair default; both lanes). p50 values under 0.1 ms are given with 3 decimals, read from the same files (the full tables below round them to 2).

| column | `small` | `real-wildchat` | `heavy` |
|---|---|---|---|
| load s | **LOSE** 46.3 vs DuckDB 12.9 (3.58x) | **LOSE** 40.1 vs DuckDB 11.5 (3.48x) | **LOSE** 158.7 vs Tantivy 34.3 (4.63x) |
| W MB | WIN 451.8 vs chDB 491.5 (0.92x) | WIN 523.5 vs chDB 575.0 (0.91x) | WIN 1,623.8 vs DuckDB 1,968.5 (0.82x) |
| A MB | WIN 451.9 vs Quickwit 472.6 (0.96x) | **LOSE** 523.8 vs OpenObserve 470.3 (1.11x) | WIN 1,623.9 vs OpenObserve 1,666.7 (0.97x) |
| L MB, exact only | WIN 451.7 vs Quickwit 472.5 (0.96x) | **LOSE** 523.5 vs Quickwit 491.5 (1.07x) | WIN 1,623.7 vs Quickwit 1,958.2 (0.83x) |
| Q1 p50 ms | **LOSE** 0.012 vs Tantivy 0.009 (1.26x) | **LOSE** 0.011 vs Tantivy 0.007 (1.54x) | **LOSE** 0.016 vs Tantivy 0.011 (1.48x) |
| Q2 p50 ms | WIN 1.3 vs Tantivy 1.7 (0.76x) | WIN 0.83 vs Tantivy 2.8 (0.29x) | WIN 0.88 vs Postgres 19.0 (latest) 2.9 (0.30x) |
| Q3 p50 ms | **LOSE** 0.10 vs Tantivy 0.092 (1.11x) | **LOSE** 0.049 vs SQLite 0.033 (1.50x) | **LOSE** 0.068 vs SQLite 0.045 (1.51x) |
| Q4 p50 ms | **LOSE** 0.64 vs Tantivy 0.023 (28x) | **LOSE** 0.98 vs Tantivy 0.013 (77x) | **LOSE** 0.71 vs Tantivy 0.13 (5.4x) |
| Q5 p50 ms | **LOSE** 1.1 vs SQLite 0.23 (4.8x) | **LOSE** 1.3 vs SQLite 0.13 (9.7x) | **LOSE** 0.42 vs SQLite 0.10 (4.1x) |
| Q6 p50 ms | WIN 0.30 vs DuckDB 4.0 (0.08x) | WIN 0.47 vs Tantivy 2.4 (0.20x) | WIN 0.35 vs Tantivy 1.2 (0.30x) |
| Q7 p50 ms | WIN 1.2 vs chDB 23.4 (0.05x) | **LOSE** 0.10 vs SQLite 0.017 (5.9x) | WIN 0.90 vs Tantivy 7.8 (0.11x) |
| Q8 p50 ms | WIN 0.97 vs Tantivy 1.1 (0.87x) | WIN 0.008 vs Tantivy 0.011 (0.70x) | WIN 0.28 vs Tantivy 0.28 (0.98x) |

The p99 lines of the summary give the same WIN or LOSE in every cell but one: Q8 on `heavy`, where Magpie's p99 is 0.30 ms and Tantivy's 0.30 ms (1.00x, counted as LOSE). On `real-wildchat` no span has an error, so Q7 matches no trace there.

Not in this table, and each one changes a claim (section "Other variants" below): stores with NO text index are smaller at L on `small` and `heavy` (DuckDB, 450.1 and 885.8 MB) and on `real-wildchat` (ClickHouse with Mastra's schema, 460.6 MB), and load faster, but take 0.57 to 89 seconds for a word; Tantivy merged to one segment after its load is faster than Magpie on Q2 (all three data sets) and Q8 (`real-wildchat`, `heavy`).

## Magpie with pieces on (an option, OFF by default)

Pieces store a repeated piece of text once (`crates/core/docs/agent-pieces.md`). They are off by default; the default is decided by a separate timed run. Main `4ac8f75` code (gate 6 adds memory limits, not a format change), `FAIR_PIECES=1`, Magpie alone, the same machine and session, every answer checked, each step passed (`results/fair/m7gd.4xlarge-2026-12-05/pieces-on/`, its `README.txt`).

| data set | load s | W MB | A MB | L MB | Q1 p50/p99 ms | Q2 p50/p99 ms | Q3 p50/p99 ms | Q4 p50/p99 ms | Q5 p50/p99 ms | Q6 p50/p99 ms | Q7 p50/p99 ms | Q8 p50/p99 ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `small` | 58.3 | 463.8 | 463.9 | 463.7 | 0.03 / 0.05 | 1.7 / 1.7 | 0.29 / 0.51 | 0.78 / 0.79 | 1.1 / 1.2 | 0.30 / 0.33 | 1.2 / 1.3 | 1.3 / 1.5 |
| `real-wildchat` | 41.4 | 525.3 | 525.6 | 525.2 | 0.03 / 0.07 | 0.87 / 0.92 | 0.12 / 0.22 | 1.1 / 1.1 | 1.2 / 1.3 | 0.44 / 0.47 | 0.10 / 0.11 | 0.01 / 0.01 |
| `heavy` | 166.8 | 1012.3 | 1012.5 | 1012.3 | 0.03 / 0.07 | 0.88 / 0.93 | 0.17 / 0.30 | 1.4 / 1.4 | 0.42 / 0.44 | 0.36 / 0.37 | 0.90 / 0.92 | 0.29 / 0.32 |

Against the same best rivals as the table above, pieces on changes these cells (p50; p99 the same):

- L: `small` 463.7 against Quickwit 472.5 (0.98x, still WIN); `real-wildchat` 525.2 against 491.5 (1.07x, still LOSE); `heavy` 1,012.3 against 1,958.2 (0.52x, WIN; 38% smaller than Magpie's default). On `heavy` it is also under OpenObserve's API figure (1,589.4~).
- load: 4.50x (`small`), 3.59x (`real-wildchat`), 4.87x (`heavy`) slower than the fastest; 26%, 3% and 5% slower than Magpie's default.
- Q8 becomes a LOSE on `small` (1.3 against Tantivy's 1.1, 1.20x) and on `heavy` (0.29 against 0.28, 1.03x). Q4 on `heavy`: 1.4 ms (default 0.71).
- Every other WIN and LOSE stays as in the table above.

The same four loads ran a second time in the latest lane's folder (`results/fair-latest/m7gd.4xlarge-2026-12-05/pieces-on/`, the same Magpie code): load 56.9, 40.5 and 171.0 s; L the same to 0.1 MB.

The rows of the table above come from this command (it uses the median and p99 of `bench/fair-summary.mjs`):

```sh
node --input-type=module -e '
import fs from "node:fs"; import { median, p99 } from "./bench/fair-summary.mjs";
const ms = x => x < 1 ? x.toFixed(2) : x < 100 ? x.toFixed(1) : Math.round(x).toLocaleString("en-US");
const mb = x => x == null ? "-" : (x / 1e6).toFixed(1);
for (const f of process.argv.slice(1)) { const r = JSON.parse(fs.readFileSync(f, "utf8")), h = r.disk_inventory.snapshots[0];
  console.log(`| ${r.engine}/${r.variant} ${r.profile} | ${r.ingest_seconds.toFixed(1)} | ${mb(h.folder_file_bytes.bytes)} | ${mb(h.folder_allocated_bytes.bytes)} | ${mb(h.published_file_bytes.bytes)}${h.published_file_bytes.exact === false ? "~" : ""} | ` + ["Q1","Q2","Q3","Q4","Q5","Q6","Q7","Q8"].map(q => { const x = r.queries[q]; return x.status === "ok" && x.ok === true ? `${ms(median(x.warm_ms))} / ${ms(p99(x.warm_ms))}` : x.status.toUpperCase(); }).join(" | ") + " |"); }' results/fair/m7gd.4xlarge-2026-12-05/pieces-on/magpie-*.json
```

The same command with other result files of the race gives the rows of the section "Other variants".

## The full tables

From `node bench/fair-summary.mjs results m7gd.4xlarge-2026-12-05`, unchanged. A row named `latest` is the latest lane. `manifest` OK = the step passed every check.

### small

| engine | manifest | load s | W MB | A MB | L MB | Q1 p50/p99 ms | Q2 p50/p99 ms | Q3 p50/p99 ms | Q4 p50/p99 ms | Q5 p50/p99 ms | Q6 p50/p99 ms | Q7 p50/p99 ms | Q8 p50/p99 ms |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| magpie/zstd9-b1048576 | OK | 46.3 | 451.8 | 451.9 | 451.7 | 0.01 / 0.02 | 1.3 / 1.5 | 0.10 / 0.12 | 0.64 / 0.65 | 1.1 / 1.1 | 0.30 / 0.32 | 1.2 / 1.3 | 0.97 / 1.1 |
| sqlite/fts5-disk | OK | 55.0 | 1677.0 | 1677.0 | 1677.0 | 0.02 / 0.04 | 15.6 / 16.3 | 0.13 / 0.14 | 0.04 / 0.05 | 0.23 / 0.30 | 263 / 276 | 2,747 / 2,862 | 18.5 / 18.5 |
| duckdb/fts-art-full | OK | 12.9 | 691.5 | 691.5 | 691.5 | 69.4 / 70.9 | 79.9 / 83.1 | 220 / 224 | 2.4 / 2.5 | 3.4 / 4.1 | 4.0 / 4.1 | 31.3 / 32.7 | 80.1 / 83.1 |
| tantivy/fair-lz4 | OK | 17.4 | 1036.8 | 1036.9 | 1036.8 | 0.01 / 0.01 | 1.7 / 1.8 | 0.09 / 0.11 | 0.02 / 0.03 | 0.90 / 0.93 | 6.3 / 6.4 | 49.1 / 50.0 | 1.1 / 1.2 |
| lancedb/default | OK | 43.0 | 802.9 | 803.0 | 802.9~ | 1.6 / 1.9 | 35.6 / 40.4 | 1.6 / 1.9 | 1.8 / 1.9 | 4.1 / 4.3 | UNSUPPORTED | 145 / 150 | 7.8 / 8.6 |
| chdb/textindex-fsync | OK | 20.6 | 491.5 | 492.4 | 491.5 | 5.3 / 5.5 | 9.1 / 16.5 | 6.8 / 7.0 | 13.1 / 13.2 | 10.4 / 10.9 | 9.8 / 35.0 | 23.4 / 56.7 | 9.2 / 9.3 |
| clickhouse/textindex-pos | OK | 40.6 | 1872.0 | 1960.7 | 867.7 | 9.3 / 9.5 | 13.4 / 13.6 | 17.8 / 18.1 | 13.7 / 14.0 | 8.8 / 9.6 | 10.5 / 34.6 | 35.6 / 65.8 | 10.3 / 10.4 |
| quickwit/default | OK | 33.9 | 741.0 | 472.6 | 472.5 | 3.4 / 3.6 | 19.9 / 20.7 | 2.9 / 3.0 | 5.3 / 5.6 | 19.1 / 19.2 | 9.0 / 9.1 | 196 / 200 | 3.7 / 4.0 |
| greptimedb/fulltext-sync | OK | 36.0 | 1517.1 | 1522.7 | - | 44.5 / 49.0 | 136 / 142 | 72.3 / 78.4 | 15.9 / 16.4 | 12.0 / 12.1 | 11.3 / 11.5 | 139 / 148 | 37.9 / 39.6 |
| postgres/gin | OK | 80.4 | 2868.1 | 2874.5 | 1501.5 | 5.7 / 5.8 | 17.6 / 18.2 | 420 / 420 | 0.34 / 0.36 | 0.46 / 0.57 | 80.0 / 81.3 | 276 / 279 | 10.9 / 11.0 |
| paradedb/bm25 | OK | 36.5 | 3016.6 | 3053.5 | 1503.6~ | 2.0 / 2.2 | 7.6 / 7.7 | 2.8 / 3.0 | 0.51 / 0.54 | 6.1 / 6.2 | 19.7 / 20.0 | 308 / 311 | 4.7 / 4.8 |
| elasticsearch/default | OK | 141.7 | 898.2 | 898.7 | 898.0~ | 9.1 / 12.3 | 15.5 / 25.1 | 7.0 / 8.3 | 5.7 / 6.6 | 8.8 / 9.8 | 14.3 / 21.6 | 238 / 282 | 5.8 / 6.6 |
| openobserve/fts | OK | 72.6 | 1770.6 | 570.0 | 495.6~ | 129 / 131 | 562 / 566 | 240 / 244 | 173 / 174 | 185 / 191 | 136 / 141 | 1,784 / 1,791 | 244 / 249 |
| latest lancedb/default | OK | 36.3 | 802.7 | 802.7 | 802.7~ | 1.9 / 2.2 | 33.7 / 38.3 | 1.8 / 2.1 | 2.4 / 2.5 | 4.4 / 4.5 | UNSUPPORTED | 172 / 175 | 8.0 / 8.6 |
| latest greptimedb/fulltext-sync | OK | 36.5 | 1517.2 | 1522.8 | - | 47.0 / 48.9 | 140 / 150 | 68.0 / 76.6 | 16.2 / 16.7 | 11.5 / 12.0 | 11.8 / 11.9 | 133 / 141 | 37.4 / 39.2 |
| latest postgres/gin | OK | 81.4 | 2763.9 | 2770.9 | 1447.7 | 5.5 / 6.0 | 17.8 / 18.8 | 437 / 438 | 0.34 / 0.34 | 0.42 / 0.49 | 75.6 / 76.5 | 298 / 309 | 10.4 / 10.4 |
| doris/inverted | UNCLEAN_SHUTDOWN | 28.7 | 1793.7 | 1875.0 | 472.9~ | 34.8 / 46.2 | 22.9 / 26.4 | 23.0 / 24.6 | 11.3 / 12.7 | 16.1 / 16.5 | 28.1 / 28.4 | 91.3 / 95.7 | 19.4 / 20.5 |

Magpie against the best rival per column (small):
- load: LOSE (Magpie 46.3, best rival duckdb/fts-art-full 12.9, 3.58x)
- W: WIN (Magpie 451.8 MB, best rival chdb/textindex-fsync 491.5 MB, 0.92x)
- A: WIN (Magpie 451.9 MB, best rival quickwit/default 472.6 MB, 0.96x)
- L (exact only): WIN (Magpie 451.7 MB, best rival quickwit/default 472.5 MB, 0.96x)
- Q1 p50: LOSE (Magpie 0.01, best rival tantivy/fair-lz4 0.01, 1.26x); Q1 p99: LOSE (Magpie 0.02, best rival tantivy/fair-lz4 0.01, 1.67x)
- Q2 p50: WIN (Magpie 1.3, best rival tantivy/fair-lz4 1.7, 0.76x); Q2 p99: WIN (Magpie 1.5, best rival tantivy/fair-lz4 1.8, 0.79x)
- Q3 p50: LOSE (Magpie 0.10, best rival tantivy/fair-lz4 0.09, 1.11x); Q3 p99: LOSE (Magpie 0.12, best rival tantivy/fair-lz4 0.11, 1.14x)
- Q4 p50: LOSE (Magpie 0.64, best rival tantivy/fair-lz4 0.02, 28.05x); Q4 p99: LOSE (Magpie 0.65, best rival tantivy/fair-lz4 0.03, 25.09x)
- Q5 p50: LOSE (Magpie 1.1, best rival sqlite/fts5-disk 0.23, 4.77x); Q5 p99: LOSE (Magpie 1.1, best rival sqlite/fts5-disk 0.30, 3.75x)
- Q6 p50: WIN (Magpie 0.30, best rival duckdb/fts-art-full 4.0, 0.08x); Q6 p99: WIN (Magpie 0.32, best rival duckdb/fts-art-full 4.1, 0.08x)
- Q7 p50: WIN (Magpie 1.2, best rival chdb/textindex-fsync 23.4, 0.05x); Q7 p99: WIN (Magpie 1.3, best rival duckdb/fts-art-full 32.7, 0.04x)
- Q8 p50: WIN (Magpie 0.97, best rival tantivy/fair-lz4 1.1, 0.87x); Q8 p99: WIN (Magpie 1.1, best rival tantivy/fair-lz4 1.2, 0.90x)


### real-wildchat

| engine | manifest | load s | W MB | A MB | L MB | Q1 p50/p99 ms | Q2 p50/p99 ms | Q3 p50/p99 ms | Q4 p50/p99 ms | Q5 p50/p99 ms | Q6 p50/p99 ms | Q7 p50/p99 ms | Q8 p50/p99 ms |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| magpie/zstd9-b1048576 | OK | 40.1 | 523.5 | 523.8 | 523.5 | 0.01 / 0.04 | 0.83 / 0.88 | 0.05 / 0.06 | 0.98 / 1.0 | 1.3 / 1.3 | 0.47 / 0.51 | 0.10 / 0.11 | 0.01 / 0.01 |
| sqlite/fts5-disk | OK | 47.6 | 1389.3 | 1389.3 | 1389.3 | 0.01 / 0.03 | 3.8 / 3.9 | 0.03 / 0.05 | 0.03 / 0.04 | 0.13 / 0.21 | 104 / 112 | 0.02 / 0.04 | 3.3 / 3.4 |
| duckdb/fts-art-full | OK | 11.5 | 1535.4 | 1535.4 | 1535.4 | 71.4 / 74.6 | 77.9 / 81.3 | 265 / 267 | 2.1 / 2.1 | 4.0 / 5.2 | 3.7 / 3.9 | 8.6 / 8.9 | 74.4 / 76.0 |
| tantivy/fair-lz4 | OK | 25.0 | 895.6 | 895.7 | 895.6 | 0.01 / 0.01 | 2.8 / 2.9 | 0.04 / 0.05 | 0.01 / 0.02 | 1.2 / 1.2 | 2.4 / 2.4 | 38.9 / 39.9 | 0.01 / 0.01 |
| lancedb/default | OK | 51.9 | 933.8 | 933.8 | 933.8~ | 1.3 / 1.7 | 11.2 / 12.7 | 1.0 / 1.1 | 1.5 / 1.7 | 3.8 / 4.0 | UNSUPPORTED | 0.78 / 0.80 | 3.2 / 3.3 |
| chdb/textindex-fsync | OK | 22.4 | 575.0 | 575.8 | 575.0 | 5.1 / 5.3 | 8.4 / 16.2 | 6.7 / 7.1 | 13.1 / 13.3 | 10.0 / 10.5 | 8.8 / 35.8 | 17.3 / 50.1 | 7.9 / 8.0 |
| clickhouse/textindex-pos | OK | 29.4 | 1671.6 | 1753.6 | 831.7 | 10.1 / 10.7 | 13.9 / 14.5 | 20.3 / 21.2 | 15.7 / 16.1 | 9.2 / 9.4 | 9.5 / 32.5 | 26.6 / 56.5 | 9.4 / 9.6 |
| quickwit/default | OK | 33.9 | 760.0 | 491.6 | 491.5 | 2.7 / 3.1 | 25.5 / 26.4 | 2.2 / 2.4 | 3.4 / 3.4 | 27.0 / 27.6 | 4.7 / 5.0 | 1.9 / 2.1 | 1.8 / 1.9 |
| greptimedb/fulltext-sync | OK | 48.1 | 1634.1 | 1637.2 | - | 26.0 / 30.1 | 116 / 117 | 38.7 / 48.3 | 16.8 / 17.0 | 9.7 / 10.4 | 15.4 / 15.6 | 59.6 / 62.2 | 5.4 / 5.6 |
| elasticsearch/default | OK | 110.0 | 798.6 | 799.1 | 798.4~ | 7.0 / 9.5 | 14.1 / 23.2 | 5.3 / 6.5 | 4.6 / 5.6 | 9.3 / 10.2 | 14.2 / 18.1 | 720 / 742 | 4.4 / 4.7 |
| openobserve/fts | OK | 73.2 | 1673.6 | 470.3 | 398.8~ | 100 / 102 | 222 / 229 | 167 / 169 | 112 / 114 | 131 / 135 | 87.3 / 90.9 | UNSUPPORTED | 118 / 124 |
| latest lancedb/default | OK | 45.1 | 980.7 | 980.7 | 980.7~ | 1.8 / 2.2 | 11.5 / 12.8 | 1.2 / 1.5 | 2.3 / 2.5 | 4.5 / 4.6 | UNSUPPORTED | 0.94 / 1.1 | 3.5 / 3.6 |
| latest greptimedb/fulltext-sync | OK | 46.5 | 1636.1 | 1639.2 | - | 26.2 / 27.5 | 107 / 109 | 43.6 / 45.0 | 17.3 / 17.6 | 9.9 / 10.0 | 14.2 / 14.7 | 69.1 / 70.2 | 6.6 / 7.2 |
| doris/inverted | UNCLEAN_SHUTDOWN | 19.8 | 1245.8 | 1327.5 | 452.2~ | 30.3 / 34.1 | 19.1 / 20.5 | 21.2 / 21.5 | 9.9 / 11.7 | 13.9 / 14.7 | 24.9 / 25.9 | 80.2 / 85.3 | 15.4 / 15.9 |

Magpie against the best rival per column (real-wildchat):
- load: LOSE (Magpie 40.1, best rival duckdb/fts-art-full 11.5, 3.48x)
- W: WIN (Magpie 523.5 MB, best rival chdb/textindex-fsync 575.0 MB, 0.91x)
- A: LOSE (Magpie 523.8 MB, best rival openobserve/fts 470.3 MB, 1.11x)
- L (exact only): LOSE (Magpie 523.5 MB, best rival quickwit/default 491.5 MB, 1.07x)
- Q1 p50: LOSE (Magpie 0.01, best rival tantivy/fair-lz4 0.01, 1.54x); Q1 p99: LOSE (Magpie 0.04, best rival tantivy/fair-lz4 0.01, 3.16x)
- Q2 p50: WIN (Magpie 0.83, best rival tantivy/fair-lz4 2.8, 0.29x); Q2 p99: WIN (Magpie 0.88, best rival tantivy/fair-lz4 2.9, 0.30x)
- Q3 p50: LOSE (Magpie 0.05, best rival sqlite/fts5-disk 0.03, 1.50x); Q3 p99: LOSE (Magpie 0.06, best rival tantivy/fair-lz4 0.05, 1.35x)
- Q4 p50: LOSE (Magpie 0.98, best rival tantivy/fair-lz4 0.01, 76.75x); Q4 p99: LOSE (Magpie 1.0, best rival tantivy/fair-lz4 0.02, 61.18x)
- Q5 p50: LOSE (Magpie 1.3, best rival sqlite/fts5-disk 0.13, 9.69x); Q5 p99: LOSE (Magpie 1.3, best rival sqlite/fts5-disk 0.21, 6.28x)
- Q6 p50: WIN (Magpie 0.47, best rival tantivy/fair-lz4 2.4, 0.20x); Q6 p99: WIN (Magpie 0.51, best rival tantivy/fair-lz4 2.4, 0.21x)
- Q7 p50: LOSE (Magpie 0.10, best rival sqlite/fts5-disk 0.02, 5.88x); Q7 p99: LOSE (Magpie 0.11, best rival sqlite/fts5-disk 0.04, 2.66x)
- Q8 p50: WIN (Magpie 0.01, best rival tantivy/fair-lz4 0.01, 0.70x); Q8 p99: WIN (Magpie 0.01, best rival tantivy/fair-lz4 0.01, 0.77x)


### heavy

| engine | manifest | load s | W MB | A MB | L MB | Q1 p50/p99 ms | Q2 p50/p99 ms | Q3 p50/p99 ms | Q4 p50/p99 ms | Q5 p50/p99 ms | Q6 p50/p99 ms | Q7 p50/p99 ms | Q8 p50/p99 ms |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| magpie/zstd9-b1048576 | OK | 158.7 | 1623.8 | 1623.9 | 1623.7 | 0.02 / 0.04 | 0.88 / 0.94 | 0.07 / 0.08 | 0.71 / 0.82 | 0.42 / 0.44 | 0.35 / 0.36 | 0.90 / 0.93 | 0.28 / 0.30 |
| sqlite/fts5-disk | OK | 277.4 | 6848.8 | 6848.8 | 6848.8 | 0.02 / 0.04 | 3.4 / 3.5 | 0.04 / 0.06 | 0.32 / 0.38 | 0.10 / 0.16 | 17.0 / 18.2 | 419 / 428 | 4.5 / 4.5 |
| duckdb/fts-art-full | OK | 175.5 | 1968.5 | 1968.5 | 1968.5 | 46.5 / 47.8 | 88.7 / 89.2 | 2,981 / 3,077 | 126 / 128 | 2.8 / 3.1 | 3.7 / 4.4 | 19.9 / 24.7 | 89.7 / 90.7 |
| tantivy/fair-lz4 | OK | 34.3 | 4827.7 | 4827.8 | 4827.7 | 0.01 / 0.01 | 3.0 / 3.0 | 0.05 / 0.06 | 0.13 / 0.14 | 0.19 / 0.21 | 1.2 / 1.2 | 7.8 / 8.0 | 0.28 / 0.30 |
| lancedb/default | OK | 192.2 | 3531.0 | 3531.1 | 3531.0~ | 1.7 / 2.0 | 10.2 / 11.6 | 1.3 / 1.5 | 3.2 / 3.5 | 2.2 / 2.2 | UNSUPPORTED | 30.2 / 30.4 | 2.7 / 2.9 |
| chdb/textindex-fsync | OK | 145.9 | 4517.9 | 4523.1 | 2232.8 | 5.3 / 5.4 | 8.3 / 15.8 | 7.3 / 7.7 | 12.2 / 12.5 | 9.0 / 9.2 | 8.6 / 34.4 | 16.4 / 49.9 | 9.1 / 9.2 |
| quickwit/default | OK | 130.1 | 2226.7 | 1958.3 | 1958.2 | 3.2 / 3.5 | 18.1 / 18.8 | 3.0 / 3.2 | 7.7 / 8.3 | 9.0 / 9.2 | 3.0 / 3.1 | 44.9 / 45.5 | 2.7 / 2.8 |
| greptimedb/fulltext-sync | OK | 148.6 | 6517.5 | 6520.2 | - | 23.1 / 24.0 | 384 / 395 | 30.3 / 32.0 | 11.7 / 11.9 | 7.4 / 7.6 | 6.9 / 7.1 | 54.5 / 56.2 | 56.5 / 57.8 |
| postgres/gin | OK | 543.1 | 8462.4 | 8492.8 | 4394.5 | 0.53 / 0.78 | 3.2 / 3.4 | 4,821 / 4,866 | 1.7 / 1.8 | 0.98 / 1.1 | 6.7 / 6.9 | 27.8 / 28.6 | 1.7 / 1.8 |
| paradedb/bm25 | OK | 218.1 | 12614.7 | 13189.0 | 4843.6~ | 2.0 / 2.3 | 4.4 / 4.5 | 2.9 / 3.1 | 1.8 / 2.0 | 2.1 / 2.3 | 6.0 / 6.4 | 59.4 / 59.7 | 3.0 / 3.1 |
| elasticsearch/default | OK | 427.5 | 4882.6 | 4883.2 | 4882.4~ | 7.1 / 10.1 | 37.8 / 54.1 | 6.5 / 6.6 | 19.9 / 21.3 | 8.8 / 9.1 | 8.5 / 14.3 | 55.6 / 74.4 | 5.6 / 5.8 |
| openobserve/fts | OK | 122.1 | 2864.7 | 1666.7 | 1589.4~ | 169 / 170 | 663 / 675 | 247 / 254 | 251 / 253 | 241 / 243 | 189 / 193 | 2,694 / 2,710 | 299 / 307 |
| latest lancedb/default | OK | 108.6 | 3529.5 | 3529.6 | 3529.5~ | 1.9 / 2.2 | 9.7 / 11.7 | 1.3 / 1.6 | 3.3 / 3.7 | 2.4 / 2.4 | UNSUPPORTED | 34.2 / 34.4 | 2.8 / 3.0 |
| latest greptimedb/fulltext-sync | OK | 147.6 | 6718.0 | 6721.0 | - | 23.0 / 27.6 | 363 / 378 | 39.0 / 40.1 | 11.1 / 11.4 | 8.2 / 9.1 | 7.7 / 7.8 | 64.5 / 65.7 | 41.9 / 42.9 |
| latest postgres/gin | OK | 440.6 | 9297.4 | 9297.7 | 4810.1 | 0.50 / 0.70 | 2.9 / 3.1 | 4,930 / 4,935 | 0.94 / 1.1 | 0.86 / 0.97 | 6.5 / 6.6 | 25.8 / 26.6 | 1.4 / 1.6 |

Magpie against the best rival per column (heavy):
- load: LOSE (Magpie 159, best rival tantivy/fair-lz4 34.3, 4.63x)
- W: WIN (Magpie 1623.8 MB, best rival duckdb/fts-art-full 1968.5 MB, 0.82x)
- A: WIN (Magpie 1623.9 MB, best rival openobserve/fts 1666.7 MB, 0.97x)
- L (exact only): WIN (Magpie 1623.7 MB, best rival quickwit/default 1958.2 MB, 0.83x)
- Q1 p50: LOSE (Magpie 0.02, best rival tantivy/fair-lz4 0.01, 1.48x); Q1 p99: LOSE (Magpie 0.04, best rival tantivy/fair-lz4 0.01, 2.61x)
- Q2 p50: WIN (Magpie 0.88, best rival latest postgres/gin 2.9, 0.30x); Q2 p99: WIN (Magpie 0.94, best rival tantivy/fair-lz4 3.0, 0.31x)
- Q3 p50: LOSE (Magpie 0.07, best rival sqlite/fts5-disk 0.04, 1.51x); Q3 p99: LOSE (Magpie 0.08, best rival sqlite/fts5-disk 0.06, 1.41x)
- Q4 p50: LOSE (Magpie 0.71, best rival tantivy/fair-lz4 0.13, 5.42x); Q4 p99: LOSE (Magpie 0.82, best rival tantivy/fair-lz4 0.14, 5.91x)
- Q5 p50: LOSE (Magpie 0.42, best rival sqlite/fts5-disk 0.10, 4.08x); Q5 p99: LOSE (Magpie 0.44, best rival sqlite/fts5-disk 0.16, 2.76x)
- Q6 p50: WIN (Magpie 0.35, best rival tantivy/fair-lz4 1.2, 0.30x); Q6 p99: WIN (Magpie 0.36, best rival tantivy/fair-lz4 1.2, 0.29x)
- Q7 p50: WIN (Magpie 0.90, best rival tantivy/fair-lz4 7.8, 0.11x); Q7 p99: WIN (Magpie 0.93, best rival tantivy/fair-lz4 8.0, 0.12x)
- Q8 p50: WIN (Magpie 0.28, best rival tantivy/fair-lz4 0.28, 0.98x); Q8 p99: LOSE (Magpie 0.30, best rival tantivy/fair-lz4 0.30, 1.00x)

`dev` is a check run of 1,331 spans: its times are too small to compare and it is not used in any claim.

### dev

| engine | manifest | load s | W MB | A MB | L MB | Q1 p50/p99 ms | Q2 p50/p99 ms | Q3 p50/p99 ms | Q4 p50/p99 ms | Q5 p50/p99 ms | Q6 p50/p99 ms | Q7 p50/p99 ms | Q8 p50/p99 ms |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| magpie/zstd9-b1048576 | OK | 0.2 | 2.0 | 2.0 | 1.9 | 0.01 / 0.01 | 0.58 / 0.59 | 0.02 / 0.02 | 0.04 / 0.04 | 0.07 / 0.07 | 0.07 / 0.14 | 0.07 / 0.07 | 0.03 / 0.03 |
| sqlite/fts5-disk | OK | 0.1 | 6.6 | 6.6 | 6.6 | 0.01 / 0.03 | 0.39 / 0.53 | 0.02 / 0.03 | 0.05 / 0.06 | 0.01 / 0.03 | 0.09 / 0.13 | 0.85 / 0.93 | 0.11 / 0.13 |
| duckdb/fts-art-full | OK | 0.3 | 4.2 | 4.2 | 4.2 | 32.9 / 34.0 | 34.8 / 35.3 | 90.2 / 91.8 | 2.2 / 2.3 | 2.1 / 2.1 | 2.5 / 2.8 | 9.0 / 11.7 | 34.3 / 35.5 |
| tantivy/fair-lz4 | OK | 0.3 | 4.0 | 4.0 | 4.0 | 0.00 / 0.00 | 0.35 / 0.36 | 0.01 / 0.02 | 0.02 / 0.03 | 0.01 / 0.02 | 0.04 / 0.04 | 0.23 / 0.42 | 0.02 / 0.02 |
| lancedb/default | OK | 0.4 | 5.2 | 5.2 | 5.2~ | 1.5 / 1.9 | 3.3 / 3.9 | 1.1 / 1.3 | 1.7 / 1.8 | 1.5 / 1.6 | UNSUPPORTED | 4.2 / 4.3 | 1.6 / 1.8 |
| chdb/textindex-fsync | OK | 0.2 | 2.7 | 2.8 | 2.7 | 3.7 / 3.8 | 4.5 / 11.4 | 4.8 / 5.0 | 7.1 / 7.1 | 4.6 / 4.7 | 4.8 / 29.7 | 8.5 / 41.5 | 5.3 / 5.4 |
| clickhouse/textindex-pos | OK | 0.5 | 12.3 | 21.9 | 5.0 | 8.7 / 9.1 | 11.0 / 11.1 | 15.2 / 15.4 | 8.0 / 8.2 | 7.9 / 8.0 | 8.4 / 32.2 | 12.4 / 42.9 | 9.4 / 9.5 |
| quickwit/default | OK | 3.0 | 270.4 | 2.0 | 1.9 | 3.2 / 3.6 | 18.1 / 18.3 | 2.8 / 2.9 | 5.4 / 5.6 | 3.4 / 3.5 | 2.5 / 2.7 | 9.1 / 9.4 | 2.6 / 2.7 |
| greptimedb/fulltext-sync | OK | 1.0 | 10.3 | 12.4 | - | 11.3 / 11.5 | 14.4 / 14.7 | 10.5 / 10.7 | 5.2 / 5.2 | 5.9 / 6.0 | 5.9 / 6.1 | 97.7 / 103 | 8.7 / 9.0 |
| postgres/gin | OK | 0.9 | 66.9 | 71.0 | 8.9 | 0.55 / 0.80 | 0.86 / 1.1 | 53.1 / 53.3 | 0.37 / 0.42 | 0.23 / 0.31 | 0.38 / 0.48 | 2.1 / 2.3 | 0.44 / 0.53 |
| paradedb/bm25 | OK | 0.3 | 77.9 | 86.6 | 7.8~ | 1.7 / 1.8 | 2.2 / 2.2 | 1.8 / 1.9 | 0.55 / 0.60 | 1.3 / 1.4 | 3.5 / 3.6 | 14.8 / 15.0 | 2.0 / 2.1 |
| elasticsearch/default | OK | 2.0 | 3.5 | 3.7 | 3.4~ | 6.3 / 8.9 | 12.5 / 18.8 | 5.3 / 5.8 | 4.0 / 4.7 | 3.4 / 3.7 | 5.3 / 6.3 | 19.0 / 21.0 | 4.7 / 6.1 |
| openobserve/fts | OK | 61.0 | 875.4 | 70.8 | 3.6~ | 19.7 / 20.6 | 50.5 / 54.2 | 28.8 / 29.5 | 21.1 / 21.1 | 21.1 / 21.6 | 21.9 / 23.7 | 132 / 135 | 35.6 / 36.1 |
| latest lancedb/default | OK | 0.7 | 5.2 | 5.2 | 5.2~ | 1.7 / 2.1 | 3.1 / 3.8 | 1.4 / 3.3 | 2.3 / 2.5 | 2.1 / 2.3 | UNSUPPORTED | 5.9 / 6.0 | 2.0 / 2.1 |
| latest greptimedb/fulltext-sync | OK | 1.0 | 10.3 | 12.4 | - | 11.0 / 11.4 | 13.7 / 14.0 | 10.4 / 10.9 | 4.9 / 5.2 | 4.7 / 5.1 | 5.0 / 5.2 | 100 / 104 | 8.8 / 9.1 |
| latest postgres/gin | OK | 0.8 | 66.8 | 70.4 | 8.9 | 0.44 / 0.57 | 0.75 / 0.91 | 54.6 / 54.9 | 0.37 / 0.42 | 0.24 / 0.29 | 0.36 / 0.46 | 1.8 / 2.0 | 0.40 / 0.48 |
| doris/inverted | UNCLEAN_SHUTDOWN | 1.4 | 3.9 | 86.2 | 3.1~ | 33.7 / 35.8 | 21.3 / 21.3 | 22.8 / 23.6 | 11.3 / 12.9 | 15.5 / 16.3 | 21.0 / 22.6 | 66.9 / 73.5 | 18.1 / 19.5 |

Magpie against the best rival per column (dev):
- load: LOSE (Magpie 0.21, best rival sqlite/fts5-disk 0.12, 1.70x)
- W: WIN (Magpie 2.0 MB, best rival chdb/textindex-fsync 2.7 MB, 0.75x)
- A: LOSE (Magpie 2.0 MB, best rival quickwit/default 2.0 MB, 1.03x)
- L (exact only): WIN (Magpie 1.9 MB, best rival quickwit/default 1.9 MB, 1.00x)
- Q1 p50: LOSE (Magpie 0.01, best rival tantivy/fair-lz4 0.00, 1.95x); Q1 p99: LOSE (Magpie 0.01, best rival tantivy/fair-lz4 0.00, 2.27x)
- Q2 p50: LOSE (Magpie 0.58, best rival tantivy/fair-lz4 0.35, 1.66x); Q2 p99: LOSE (Magpie 0.59, best rival tantivy/fair-lz4 0.36, 1.64x)
- Q3 p50: LOSE (Magpie 0.02, best rival tantivy/fair-lz4 0.01, 1.43x); Q3 p99: LOSE (Magpie 0.02, best rival tantivy/fair-lz4 0.02, 1.35x)
- Q4 p50: LOSE (Magpie 0.04, best rival tantivy/fair-lz4 0.02, 1.52x); Q4 p99: LOSE (Magpie 0.04, best rival tantivy/fair-lz4 0.03, 1.43x)
- Q5 p50: LOSE (Magpie 0.07, best rival sqlite/fts5-disk 0.01, 5.76x); Q5 p99: LOSE (Magpie 0.07, best rival tantivy/fair-lz4 0.02, 4.45x)
- Q6 p50: LOSE (Magpie 0.07, best rival tantivy/fair-lz4 0.04, 2.02x); Q6 p99: LOSE (Magpie 0.14, best rival tantivy/fair-lz4 0.04, 3.37x)
- Q7 p50: WIN (Magpie 0.07, best rival tantivy/fair-lz4 0.23, 0.30x); Q7 p99: WIN (Magpie 0.07, best rival tantivy/fair-lz4 0.42, 0.17x)
- Q8 p50: LOSE (Magpie 0.03, best rival tantivy/fair-lz4 0.02, 1.34x); Q8 p99: LOSE (Magpie 0.03, best rival tantivy/fair-lz4 0.02, 1.32x)


## Other variants that change a claim

The fair default of each engine is the variant the tables above compare. The same engines ran other variants in the same session; each step below passed every check, every answer right. They are not the fair default because they do another thing (no text index) or a step that a store does not do as it loads (a merge to one segment). Rows from the command of the pieces-on section, with these files of `results/fair/m7gd.4xlarge-2026-12-05/` (ClickHouse `mastra` on `heavy`: `heavy-docker-other-variants/`).

| variant, data set | load s | W MB | A MB | L MB | Q1 p50/p99 ms | Q2 p50/p99 ms | Q3 p50/p99 ms | Q4 p50/p99 ms | Q5 p50/p99 ms | Q6 p50/p99 ms | Q7 p50/p99 ms | Q8 p50/p99 ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| duckdb/scan small | 6.4 | 450.4 | 450.4 | 450.4 | 570 / 572 | 569 / 571 | 588 / 591 | 8.8 / 9.0 | 3.1 / 3.5 | 3.6 / 3.7 | 29.0 / 30.1 | 101 / 103 |
| duckdb/mastratext small | 6.1 | 450.1 | 450.1 | 450.1 | 3,104 / 3,110 | 3,091 / 3,099 | 3,100 / 3,132 | 9.0 / 9.0 | 3.3 / 4.6 | 4.0 / 5.2 | 30.6 / 31.3 | 208 / 210 |
| clickhouse/mastra small | 9.1 | 957.9 | 1037.9 | 474.8 | 4,484 / 4,494 | 815 / 876 | 4,486 / 4,497 | 13.0 / 13.6 | 8.3 / 8.8 | 20.3 / 37.4 | 56.6 / 87.8 | 252 / 258 |
| duckdb/fts small | 12.7 | 680.8 | 680.8 | 680.8 | 67.8 / 69.6 | 78.7 / 80.4 | 220 / 222 | 9.1 / 9.3 | 3.3 / 3.5 | 4.2 / 5.4 | 31.6 / 32.1 | 74.1 / 79.3 |
| tantivy/merged1 small | 35.1 | 1021.5 | 1021.5 | 1021.5 | 0.01 / 0.01 | 1.0 / 1.1 | 0.08 / 0.09 | 0.06 / 0.07 | 0.46 / 0.49 | 6.3 / 6.5 | 46.9 / 47.0 | 1.1 / 1.2 |
| tantivy/ordered small | 38.0 | 717.4 | 717.5 | 717.4 | 0.01 / 0.01 | 1.7 / 1.8 | 0.09 / 0.11 | 0.02 / 0.02 | 0.85 / 0.90 | 5.5 / 5.6 | 43.8 / 46.6 | 0.92 / 1.00 |
| duckdb/scan real-wildchat | 1.9 | 1189.9 | 1189.9 | 1189.9 | 747 / 753 | 759 / 761 | 772 / 773 | 8.2 / 8.3 | 4.1 / 5.0 | 3.9 / 4.0 | 8.5 / 8.8 | 16.4 / 16.7 |
| clickhouse/mastra real-wildchat | 8.8 | 926.3 | 1002.2 | 460.6 | 4,853 / 4,887 | 1,624 / 1,638 | 4,851 / 4,883 | 14.9 / 15.2 | 9.4 / 9.5 | 18.4 / 35.3 | 45.6 / 75.7 | 11.5 / 11.7 |
| duckdb/fts real-wildchat | 11.2 | 1522.5 | 1522.5 | 1522.5 | 70.9 / 73.1 | 79.0 / 82.2 | 273 / 277 | 8.2 / 8.3 | 4.3 / 4.5 | 3.9 / 4.0 | 8.5 / 9.0 | 74.3 / 77.1 |
| tantivy/merged1 real-wildchat | 40.1 | 807.7 | 807.7 | 807.6 | 0.00 / 0.00 | 0.54 / 0.63 | 0.02 / 0.02 | 0.01 / 0.01 | 0.47 / 0.50 | 3.7 / 3.7 | 38.1 / 40.3 | 0.00 / 0.00 |
| duckdb/scan heavy | 38.3 | 885.8 | 885.8 | 885.8 | 16,420 / 16,533 | 15,897 / 15,927 | 16,403 / 16,459 | 30.5 / 31.1 | 2.8 / 6.1 | 7.1 / 10.3 | 23.6 / 26.5 | 1,883 / 1,924 |
| duckdb/mastratext heavy | 38.4 | 885.8 | 885.8 | 885.8 | 89,224 / 89,551 | 88,550 / 88,590 | 89,250 / 89,693 | 30.6 / 31.1 | 2.9 / 6.3 | 7.0 / 28.7 | 19.2 / 47.2 | 3,764 / 3,785 |
| clickhouse/mastra heavy | 26.5 | 7874.3 | 8098.6 | 2775.8 | 23,143 / 23,210 | 9,100 / 14,630 | 23,281 / 23,442 | 14.5 / 16.2 | 8.9 / 9.1 | 10.3 / 27.4 | 21.4 / 52.2 | 830 / 1,202 |
| tantivy/fair-zstd heavy | 33.8 | 2816.3 | 2816.5 | 2816.3 | 0.01 / 0.02 | 3.0 / 3.1 | 0.05 / 0.06 | 0.13 / 0.13 | 0.19 / 0.23 | 1.1 / 1.2 | 7.9 / 7.9 | 0.28 / 0.30 |
| tantivy/merged1 heavy | 59.8 | 4770.2 | 4770.2 | 4770.2 | 0.00 / 0.00 | 0.46 / 0.50 | 0.02 / 0.03 | 0.32 / 0.34 | 0.16 / 0.17 | 1.0 / 1.1 | 6.0 / 6.1 | 0.19 / 0.21 |
| tantivy/shuffled heavy | 36.5 | 4922.0 | 4922.1 | 4922.0 | 0.01 / 0.02 | 3.1 / 3.1 | 0.07 / 0.11 | 0.14 / 0.14 | 0.21 / 0.22 | 1.2 / 1.2 | 17.1 / 17.1 | 0.24 / 0.28 |
| tantivy/ordered heavy | 130.3 | 4837.0 | 4837.2 | 4837.0 | 0.01 / 0.02 | 3.0 / 3.1 | 0.05 / 0.06 | 0.13 / 0.13 | 0.19 / 0.20 | 0.99 / 1.0 | 8.0 / 8.1 | 0.26 / 0.29 |

What they change:

- **Disk.** With no text index, a store can be smaller than Magpie's: DuckDB `scan` and `mastratext` (a plain table; a word is found by a scan) at L 450.4 and 450.1 MB on `small` (Magpie 451.7) and 885.8 MB on `heavy` (Magpie 1,623.7); ClickHouse `mastra` (Mastra's table, no text index) at L 460.6 MB on `real-wildchat` (Magpie 523.5, Quickwit 491.5). Their Q1 takes 570 ms to 89 s. So "Magpie is the smallest" holds only among stores with a text index.
- **Load.** The same stores load in 1.9 to 38.4 s. With a text index, two non-default variants load a little faster than the fair defaults: DuckDB `fts` (12.7 s on `small`, 11.2 s on `real-wildchat`) and Tantivy `fair-zstd` (33.8 s on `heavy`). Against them Magpie's load is 3.66x, 3.59x and 4.69x slower.
- **Queries.** Tantivy `merged1` (the old Tantivy schema, merged to one segment inside its load timer) is faster than Magpie on Q2 everywhere (1.0, 0.54, 0.46 ms against 1.3, 0.83, 0.88) and on Q8 on `real-wildchat` and `heavy`; Tantivy `ordered` (one indexing thread, file order) on Q8 on `small` (0.92 against 0.97); Tantivy `shuffled` and `ordered` on Q8 on `heavy`. Magpie's wins on Q6 (all three data sets) and Q7 (`small`, `heavy`) hold against every variant of every engine in the race.

## What failed or was left out

- ClickHouse ran out of memory during its load (MEMORY_LIMIT_EXCEEDED, "would use 5.40 GiB, maximum: 5.40 GiB", inside the 6 GiB lane): on `small` once for `textindex` and once for `textindex-pos` (each passed in its other run; `textindex` on `small` is in `rerun-clickhouse-textindex/`), on `heavy` for `textindex-pos`, its fair default. So ClickHouse has no row on `heavy` in the full table. Its `textindex` and `mastra` passed on `heavy` (`heavy-docker-other-variants/`): `textindex` L 1,841.1 MB, larger than Magpie's 1,623.7.
- Doris: 8 of 8 answers right on `dev`, `small` and `real-wildchat`, but refused for its stop (`UNCLEAN_SHUTDOWN`: its image kills its two processes); on `heavy` its load failed on its own memory limit. Its rows are shown and never counted.
- Postgres and ParadeDB cannot load `real-wildchat`: 4 of its spans hold U+0000 (error 22021). Left out of that data set by plan.
- OpenObserve Q7 on `real-wildchat` and LanceDB Q6 are `unsupported`, declared by the harness rule (`bench/AGENTS.md`), not timed.
- The first `heavy` attempt was stopped by the operator before its end (a change of plan); every `heavy` file is from the second.

## Limits

- One machine type, one session, Linux on Graviton3 with local NVMe. Not the laptop, and not a server with other work on it.
- The in-process engines (Magpie among them) could use 16 vCPU, the servers 8 each and 6 GiB. The servers' query times include their protocol.
- Magpie's load ran with 1 indexing thread and no write log (the bench default, `durability_note` in the file: data is on disk at each commit, one commit per 64 MiB). Tantivy loaded with 8 indexing threads, DuckDB with one thread per core. The write path of `magpie-server` (with its write log) is not this number. Whether more indexing threads close the load gap is not measured.
- Durability differs: some rivals acknowledge a load from the OS buffers (LanceDB, ClickHouse; `bench/FAIR-RUN.md`, "The variants"). Read the `durability` field of each file.
- One query at a time. 7 warm runs; p99 of 7 runs is the slowest run, not a tail of many. No file cache was emptied.
- Q1 and Q3 take about 0.1 ms or less in Magpie and in the best rival on every data set, and Q8 on `real-wildchat` too: Magpie's losses on Q1 and Q3 are 0.0025 to 0.023 ms (medians), its Q8 win on `real-wildchat` 0.003 ms. Other engines take far longer there (DuckDB 69 ms for Q1 on `small`).
- `small` and `heavy` are made-up text; `real-wildchat` is real chats. Agent traces where each model call repeats the whole history (`real-lmcache`) and coding-agent traces (`real-swe-smith`) were not in the race.
- L is an API figure for LanceDB, ParadeDB, Elasticsearch, Doris and OpenObserve, and not known for GreptimeDB.
- Every store was on the local disk. No query ran against S3.
- `git.dirty` is true in most manifests only because the run's own result files were not committed yet; the hash of the harness and its configs did not change (F105).

## Not run (asked by ANU-70, still open)

- The new stores made for agent traces: NightsWatchDB, IMBH, Zenith, WispTraceDB, Farfield, Pitot.
- Several queries at once.
- A kill during writes for the other engines (Magpie's own crash tests: F26, F29).
- The real coding-agent and agent-trace data sets for the other engines.

## Old tables

Until 2026-12-06 this file held the laptop tables of 2026-11-15 to 2026-11-30 (`results/*.json`). They are kept, labelled old, in [`TABLES-old-laptop.md`](TABLES-old-laptop.md). They are not a comparison: several rivals had settings their docs do not recommend, the disk number meant different things for different engines, and Magpie ran older code. What changed: `docs/FINDINGS.md` F105, "What changed against the old runs".
