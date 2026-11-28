# Findings

What we measured before we wrote one line of the product. Each finding has a status:

- **PROVEN**: checked by a run or by reading source. The command or file is given.
- **REFUTED**: we believed it, we checked it, it is false.
- **SECOND-HAND**: a vendor says it. We did not check it.
- **OPEN**: not checked. Do not build on it.

Date of runs: 2026-11-15 (10 engines). Round 3, 5 more engines (ParadeDB, Elasticsearch, Apache Doris, GreptimeDB, OpenObserve): 2026-11-28, same machine, same data, same checks (F14). Machine: Apple M5, 10 cores, 24 GB RAM (an earlier version of this file said 32), macOS. Docker Desktop VM: 8.3 GB RAM.

## The question

Braintrust published "The Trace Lake" (2026-11-03). It says agent traces need a new kind of store: fast full-text search over big prompts, cheap object storage, and analysis over whole traces. Their engine (Brainstore) is closed source.

We asked: **is there an open-source project worth building here, and on what foundation?**

## Short answer

1. The gap is real. Engines without a text index take 9 to 22 seconds to search 4.8 GB of prompts. Engines with one take under 5 ms.
2. **Tantivy (Rust search library) was the fastest engine on all 8 queries on big spans**, and equal or best on small spans. It needs no second database for sums.
3. The risky design assumptions hold: new data is searchable in about 150 ms, spans of 200 MB work, sums over 90,000 groups work.
4. Object storage works only with a local cache. One cold query needs 15 to 64 separate reads.
5. The honest competitor is not ClickHouse. It is **SQLite with FTS5**: equal on text search, already installed everywhere. It loses on sums and cross-span filters by 25x or more, and it cannot live on object storage as immutable files.
6. Round 3 (F14) added 5 engines we had missed. **None of them changes the plan.** ParadeDB (Postgres + a Tantivy index) is the strongest server: correct on all 8 queries, 0.5 to 14 ms on big spans. Elasticsearch and Doris are correct and fast enough, but they are servers that need gigabytes of memory. GreptimeDB and OpenObserve keep data on object storage, but their text search reads the text again after the index, so it is 60 ms to 1.2 s. No engine of the 15 is a library with immutable files on object storage.

---

## F1. How the test works

**Status: PROVEN** (`bench/SPEC.md`, `bench/gen.mjs`)

- A generator makes fake agent traces and computes the correct answer for each query at the same time (`truth.json`).
- Every engine gets the same file, the same 8 queries, the same checks. **A time is only reported if the answer is correct.**
- Each query runs 8 times in a new process. Run 1 is "cold". The median of runs 2 to 8 is "warm".
- Timed runs go one at a time. The first runs were made while other work was active and were wrong by 2x to 5x for the server engines. All tables below are from the quiet runs.

The 8 queries:

| id | question |
|---|---|
| Q1 | count spans that contain a rare word |
| Q2 | the 50 newest spans that contain a common word |
| Q3 | count spans that contain an exact 3-word phrase (same words in another order must not match) |
| Q4 | fetch all spans of one trace with full input and output |
| Q5 | the 50 newest traces of one user |
| Q6 | sum of tokens per model, last 7 days |
| Q7 | traces that have a tool error in one span AND a given model in a different span |
| Q8 | Q2's word AND a span type AND a time range (count) |

Data:

| profile | spans | traces | raw size | span size p50 / p90 / max |
|---|---|---|---|---|
| small | 809,982 | 90,000 | 1.13 GB | 0.9 KB / 3.0 KB / 7.6 KB |
| heavy | 126,502 | 9,000 | 4.76 GB | 13 KB / 107 KB / 257 KB (mean 38 KB) |

Proof that the checks are real:
- `grep -c` on the data file gives the same counts as `truth.json` for all three needle words.
- The checks caught two real bugs in our own code: a 13-digit timestamp bound as a parameter was compared wrong in DuckDB (fast, wrong answer), and the first generator counted needles where it planted them, but a planted reply is copied into later LLM inputs.
- Postgres failed Q3 on heavy data (see F6). The harness reports it as FAIL, not as a time.

**Limits of the data.** Text is random English dictionary words with a skewed frequency. Real prompts have JSON, code and repeated system prompts, and compress better. LLM inputs do repeat the conversation history, like real agents. All text is lowercase a-z, so tokenizer differences do not change answers. One machine, one writer, one query at a time: no concurrency test between engines.

## F2. Engine comparison, big spans

**Status: PROVEN** (`results/*-heavy.json`, rerun: `bench/run-all.sh heavy`, `bench/run-round2.sh`, `bench/run-round3.sh`)

Warm median, milliseconds. Lower is better.

| engine | write MB/s | disk / raw | Q1 word | Q2 newest 50 | Q3 phrase | Q4 trace | Q5 list | Q6 sum | Q7 cross-span | Q8 filter |
|---|---|---|---|---|---|---|---|---|---|---|
| **Tantivy** (1 write thread) | 88 | 1.02 | 0.01 | 2.4 | 0.03 | 0.06 | 0.10 | 0.48 | 3.5 | 0.15 |
| Tantivy (8 write threads) | 58 | 1.01 | 0.01 | 1.8 | 0.03 | 0.05 | 0.09 | 0.51 | 3.5 | 0.13 |
| SQLite FTS5 | 35 | 1.44 | 0.01 | 3.3 | 0.01 | 0.08 | 8.1 | 11 | 196 | 0.57 |
| ParadeDB (Postgres + pg_search) | 25 | 1.02 | 0.78 | 14 | 1.2 | 0.94 | 0.50 | 2.1 | 11 | 0.98 |
| LanceDB | 57 | 0.74 | 0.47 | 4.3 | 0.33 | 0.89 | 0.51 | 5.6 | 11 | 0.84 |
| Postgres + GIN | 13 | 0.88 | 0.29 | 1.2 | **FAIL** | 1.3 | 0.54 | 2.7 | 17 | 0.92 |
| Quickwit | 39 | 0.41 | 1.7 | 9.8 | 0.96 | 4.9 | 4.9 | 0.90 | 17 | 0.82 |
| Elasticsearch | 14 | 1.03 | 3.7 | 18 | 2.1 | 11 | 2.9 | 3.9 | 19 | 1.9 |
| Apache Doris + inverted index | 7 or more | 1.56 | 19 | 13 | 13 | 6.9 | 8.6 | 11 | 57 | 10 |
| ClickHouse + text index | 34 | 0.39 | 5.1 | 32 | 86 | 12 | 5.6 | 8.7 | 31 | 5.5 |
| DuckDB + FTS extension | 21 | 1.51 | 18 | 122 | 323 | 5.0 | 1.3 | 2.5 | 9.2 | 134 |
| GreptimeDB + full-text index | 45 | 1.50 | 919 | 837 | 930 | 4.7 | 2.2 | 2.5 | 18 | 228 |
| OpenObserve + full-text index | 31 | 0.33 | 69 | 1,190 | 284 | 359 | 467 | 204 | 4,548 | 503 |
| ClickHouse, no text index | 83 | 0.58 | 725 | 3,540 | 1,248 | 12 | 5.6 | 7.6 | 30 | 842 |
| DuckDB, scan | 1,800 | 1.00 | 8,917 | 8,010 | 10,291 | 4.0 | 0.82 | 1.7 | 6.1 | 434 |

Cold (first run in a new process, OS file cache warm): Tantivy 0.2 to 9.6 ms on every query. ClickHouse without index: 22,589 ms on Q1. DuckDB scan: 12,611 ms on Q1.

## F3. Engine comparison, small spans

**Status: PROVEN** (`results/*-small.json`)

| engine | write spans/s | disk / raw | Q1 | Q2 | Q3 | Q4 | Q5 | Q6 | Q7 | Q8 |
|---|---|---|---|---|---|---|---|---|---|---|
| **Tantivy** (1 write thread) | 49,600 | 0.63 | 0.01 | 1.1 | 0.05 | 0.01 | 0.53 | 2.9 | 19 | 0.41 |
| Tantivy (8 write threads) | 33,300 | 0.87 | 0.02 | 2.1 | 0.09 | 0.02 | 1.0 | 6.8 | 43 | 0.90 |
| SQLite FTS5 | 33,900 | 1.48 | 0.01 | 13 | 0.05 | 0.01 | 32 | 73 | 1,097 | 4.9 |
| ParadeDB (Postgres + pg_search) | 23,500 | 1.32 | 0.79 | 80 | 1.0 | 0.24 | 0.26 | 148 | 212 | 1.9 |
| LanceDB | 46,600 | 0.72 | 0.48 | 19 | 0.46 | 0.39 | 1.6 | 29 | 57 | 3.1 |
| Postgres + GIN | 13,700 | 1.27 | 0.36 | 8.4 | 62 | 0.23 | 0.23 | 294 | 374 | 6.4 |
| Quickwit | 29,600 | 0.42 | 1.8 | 9.7 | 0.96 | 2.3 | 11 | 1.0 | 53 | 1.0 |
| Elasticsearch | 9,000 | 0.79 | 3.6 | 7.3 | 2.6 | 2.0 | 3.2 | 5.1 | 70 | 1.8 |
| Apache Doris + inverted index | 12,100 | 1.07 | 15 | 10 | 9.7 | 4.4 | 6.0 | 11 | 40 | 7.1 |
| ClickHouse + text index | 42,900 | 0.65 | 4.4 | 11 | 167 | 10 | 6.5 | 14 | 61 | 7.4 |
| DuckDB + FTS extension | 29,900 | 1.57 | 31 | 61 | 92 | 1.9 | 2.5 | 4.6 | 22 | 57 |
| GreptimeDB + full-text index | 33,000 | 1.35 | 100 | 81 | 100 | 5.9 | 3.5 | 4.5 | 48 | 43 |
| OpenObserve + full-text index | 22,000 | 0.45 | 60 | 617 | 455 | 265 | 407 | 151 | 3,417 | 490 |
| ClickHouse, no text index | 49,200 | 0.42 | 1,306 | 212 | 2,574 | 10 | 6.5 | 14 | 61 | 265 |
| DuckDB, scan | 501,000 | 1.14 | 510 | 480 | 460 | 1.3 | 1.9 | 3.3 | 16 | 42 |

## F4. What the comparison proves

| Claim | Status | Evidence |
|---|---|---|
| Text search over prompts needs an inverted index | PROVEN | Scan engines: 0.5 s on 1 GB, 9 s on 4.8 GB. Cost grows with bytes. Index engines did not get slower from small to heavy. |
| One engine can do search, trace fetch and sums | PROVEN | Tantivy is first or level on all 8 queries on heavy data. On small data DuckDB is level on Q6 and Q7 (3.3 and 16 ms against 2.9 and 19 ms). |
| "You need a column database next to the search index" | REFUTED for these queries | Same evidence. See F8 for many-group sums. |
| A text index in ClickHouse fixes ClickHouse | PARTLY | Word search: 4 to 5 ms. Phrase search: 86 to 167 ms, because it checks the phrase on the full text of each candidate. Write speed drops from 83 to 34 MB/s. |
| Spans of one trace should be stored next to each other | PROVEN | Tantivy with 1 write thread keeps file order. Against 8 threads on small data: disk 0.63 against 0.87, Q7 19 ms against 43 ms, and uncached trace fetch 0.012 ms against 0.043 ms. On heavy data the gap is small. |
| Embedded engines beat servers on tiny queries | PROVEN, and it is partly unfair | Tantivy, SQLite, DuckDB and LanceDB run in the process. ClickHouse, Quickwit and Postgres pay a network round trip of 0.2 to 2 ms. A time of 0.01 ms against 1.7 ms is mostly that. |

**Explain the fast numbers.** Tantivy Q4 on heavy is 0.06 ms warm because of its block cache. With the cache at 1 block it is 0.18 ms per trace (about 460 KB of payload, so about 2.6 GB/s of LZ4 decode, which is a normal speed). The first fetch in a new process is 2.5 ms. Q1 at 0.01 ms is a union of two posting lists with about 100 entries.

**Tantivy's weak point: disk size.** It stores about 1.0x raw on heavy data. Quickwit and ClickHouse store 0.4x. Tantivy's default document store is LZ4 in 16 KB blocks. Zstd is a setting. **OPEN: not measured.**

## F5. The honest competitor is SQLite

**Status: PROVEN** (`results/sqlite-fts5-*.json`, `proofs/p8-sqlite-tuned.mjs`)

SQLite's FTS5 is in every Node 24 and Python install. On text search and trace fetch it equals Tantivy (0.01 ms).

It was slow on Q5, Q6 and Q7. We checked if that was our fault. We added query-specific covering indexes on small data and ran again:

| query | generic indexes | tuned indexes | Tantivy |
|---|---|---|---|
| Q5 list traces of a user | 32 ms | **0.02 ms** | 0.53 ms |
| Q6 sum per model | 73 ms | 263 ms (worse) | 2.9 ms |
| Q7 cross-span | 1,097 ms | 526 ms | 19 ms |

So Q5 was our harness, not SQLite. Q6 and Q7 are SQLite: it is a single-thread row store and must walk rows to sum them.

**What this means for the project.** "Fast local text search over traces" is not a reason to build anything. SQLite has it. The reasons that remain are:

1. Sums and cross-span filters, 25x to 90x faster.
2. Text filter plus sum in one query (F8, case d): 0.65 to 0.92 ms. A scan engine needs 0.5 to 9.9 s for the same.
3. Immutable segment files. They can be copied to object storage and read by many processes. A SQLite file changes in place.

## F6. What each alternative cannot do

**Status: PROVEN** (from the harness code and result notes)

| engine | limit found |
|---|---|
| Postgres `tsvector` | Word positions stop at 16,383. A phrase after that word in one span is not found. On heavy data Q3 returned 117, the truth is 119. Silent wrong answer. |
| LanceDB 0.41 | Full-text search returns the top k only and has no count; we had to set k to the row count. No group-by or sum in the engine. `limit` cuts by score before `orderBy`. The documented `contains_tokens()` did a full scan. |
| Quickwit 0.9.3 | A server, not a library. No joins: Q7 needs 3 round trips and a client-side merge. Cannot sort on a text field. Terms aggregation limit of 65,000 buckets. |
| DuckDB FTS extension | Bag-of-words only; phrase order must be re-checked on the text. Index build: 232 s for 4.8 GB. The index is not updated on insert. |
| ClickHouse text index | Phrase search re-reads full text of candidates. |
| ParadeDB 0.27.1 (pg_search) | A Postgres server, data in Postgres pages: no immutable files for object storage. "Newest 50 that contain a word" with a tie-break column (Q2) does not use the index's top-k path; it reads all matches and sorts them: 80 ms on small data, where the word is in 20,000 spans. |
| Elasticsearch 9.5.7 | A JVM server; 4 GB container, 2 GB heap. Slow writer on big spans (14 MB/s). No joins: Q7 is an aggregation on traceId plus a second fetch, 19 to 70 ms. The request cache is on by default for counts and sums; we turned it off (F14). |
| Apache Doris 4.1.5 | A server (frontend + backend). Needs more than 4 GB for big spans: with 128 MB load chunks every load failed, with 32 MB chunks 5 loads failed and passed on retry. The SQL result cache is on by default (F14). |
| GreptimeDB 1.3.1 | The full-text index only skips row groups (about 45,000 rows). The engine then reads and checks the text of every row group that is left. A word that is in many row groups reads nearly all text: 919 ms on big spans. Default scan memory limit (25 % of memory) made 5 of 8 queries fail on big spans until raised. |
| OpenObserve 1.2.0 | No phrase operator: Q3 is a word match plus an exact substring check. Data is cut into one file per hour (1,725 files on heavy): Q7 takes 3.4 to 4.5 s. Rejects spans older than 5 hours by default. A result cache is on by default (F14). |
| Mastra's own DuckDB store (through its public API, commit `3867c31d802`) | **No full-text search on span input or output at all.** The `matches` operator is allowed only on span `name` and feedback `comment` (`packages/core/src/storage/domains/observability/trace-query.ts`, lines 554 and 595). Writes 3,400 spans/s. Stores 3 rows per span, 4.0x raw on disk. Q7: 4,908 ms. |

## F7. Design test: freshness

**Status: PROVEN** (`results/deep-fresh-*.json`, rerun: `bench/tantivy-deep/run.sh fresh small`)

Question: if the store commits every T ms, how fast is new data searchable, and what does it do to queries?

One writer at a fixed rate, one reader that runs queries the whole time, 60 s per setting.

| data | rate | commit every | commit time p50 / p99 | write-to-searchable p50 / p99 | newest-50 query during writes p50 / p99 / max |
|---|---|---|---|---|---|
| small | 2,000 spans/s | 200 ms | 44 / 69 ms | **148 / 218 ms** | 1.1 / 2.5 / 4.6 ms |
| small | 2,000 spans/s | 1 s | 80 / 114 ms | 582 / 1,016 ms | 1.8 / 3.4 / 22 ms |
| heavy | 200 spans/s (7.6 MB/s) | 200 ms | 58 / 212 ms | **159 / 337 ms** | 0.31 / 0.57 / 8.1 ms |
| heavy | 200 spans/s (7.6 MB/s) | 1 s | 113 / 128 ms | 612 / 1,021 ms | 0.54 / 1.9 / 22 ms |

- The writer held the rate in every run.
- Live segments stayed between 1 and 9. Background merges kept up.
- Queries stayed fast during writes. The worst single query was 23 ms.

**What it changes.** Braintrust merges a write log into query results to get fresh reads. We do not need that for freshness. A commit every 200 ms to 1 s gives sub-second freshness. A write log is still needed for one thing: **durability between commits** (a crash must not lose the last second of spans).

**Limits.** 60 s per run, not hours. Rates of 2.8 and 7.6 MB/s, not the maximum. One reader.

## F8. Design test: sums with many groups

**Status: PROVEN** (`results/deep-groupby-*.json`). Tantivy and DuckDB answers are equal in every case.

Warm median ms. DuckDB is in memory with 10 threads, which is its best case.

| case | groups | Tantivy small | DuckDB small | Tantivy heavy | DuckDB heavy |
|---|---|---|---|---|---|
| a. tokens per user | 500 | 9.0 | 5.9 | 3.9 | 3.1 |
| b. tokens per trace, top 50 | 90,000 / 9,000 | 136 | 6.6 | 11 | 2.6 |
| b2. same, with a precomputed `tokens` column | same | 12 | | 3.0 | |
| c. spans per day | 30 | 1.4 | 3.7 | 0.26 | 1.6 |
| d. tokens per user, only spans with a word | 500 | **0.92** | 540 | **0.65** | 9,855 |

- Tantivy is level with DuckDB for few groups and loses for very many groups (case b: 136 ms against 6.6 ms).
- Two API limits found: no ordering by a sum of two fields (fix: store one `tokens` column, case b2), and a default limit of 65,000 buckets (case b fails on small data until the limit is raised).
- When a text filter is part of the query (case d), Tantivy wins by 600x to 15,000x.

**What it changes.** One engine is enough for version one. Store derived columns (total tokens) at write time. A column engine can be added later for heavy analytics, and it is not needed for the trace queries.

## F9. Design test: very big spans

**Status: PROVEN** (`results/deep-bigspan-dev.json`)

10 spans each of 1 MB, 10 MB, 50 MB, and one of 200 MB (past word position 2^24).

- All indexed. A word at the very end is found. A phrase at the very end is found. The reversed phrase gives 0 hits. The stored text comes back intact.
- 50 MB x 10: add and commit in 5.3 s. Fetch one: 22 to 27 ms.
- **Memory:** peak 1.05 to 1.23 GB for the 50 MB case, with a 50 MB writer budget and with a 1 GB budget. The writer budget is not a hard cap: the writer's queue is limited by document count, not by bytes.

**What it changes.** Big spans do not need a separate blob store for correctness. They need a memory guard at ingest (limit bytes in flight).

## F10. Design test: can the index live on object storage?

**Status: PROVEN for read counts. OPEN for real latency.** (`results/deep-io-*.json`)

We wrapped Tantivy's file layer and logged every read range. Counts are what an object-storage backend would have to fetch.

Heavy data, 8 segments, 4.8 GB index:

| step | reads | after merging nearby ranges | bytes |
|---|---|---|---|
| open the index | 2 | 2 | 6 KB |
| open a reader (all segments) | 201 | 49 | 395 KB |
| Q1 word, first run | 82 | 37 | 0.07 MB |
| Q3 phrase, first run | 160 | 47 | 0.22 MB |
| Q4 fetch trace, first run | 52 | 24 | 0.59 MB |
| Q2 newest 50, first run | 128 | 52 | 1.8 MB |
| Q3 phrase, second run, same reader | 96 | | 0.20 MB |

(Numbers are for the `sstable` term dictionary. See below.)

Three facts:

1. **Reads are small but many.** A cold query needs 24 to 64 separate ranges after merging, spread over 16 to 24 files. Bytes are tiny (under 2 MB).
2. **Tantivy does not cache what it read.** The second run of the same query asks for most ranges again. It relies on the OS file cache. On object storage each of those is a network request.
3. **The default term dictionary is wrong for remote storage.** With the default format (FST), the first word query asks for the whole term dictionary: 11 MB on heavy, 4.1 MB on small. With the `sstable` format (a Tantivy build option that Quickwit uses) the same query asks for 0.07 MB. Query answers are the same.

**What it changes.**
- Querying object storage directly, with no cache, means 24 to 64 network requests per query. At the 20 to 50 ms per request that object stores usually take, that is 0.5 to 3 s per cold query. **This latency is arithmetic, not a measurement. OPEN until tested on MinIO and on real S3.**
- So the design is: **object storage is the durable home, local disk is the cache that queries read.** Braintrust says the same about their nodes (local NVMe as cache). This is the part we now believe from our own numbers, not from their blog.
- Read count grows with segment count (25 reads to open each segment). Merging segments is not optional.
- Build with the `sstable` dictionary from day one. Changing it later means a re-index.

## F11. What Braintrust built

**Status: SECOND-HAND, two parts PROVEN from outside.**

| Claim | Source | Status |
|---|---|---|
| Rust engine, Tantivy index, object storage is the truth, nodes keep no state | Braintrust architecture docs and blog | SECOND-HAND |
| Write log on object storage, then segments with all spans of a trace together, then indexes | same | SECOND-HAND |
| Reads merge log + indexed data | same | SECOND-HAND |
| A log bucket exists, log format version 3 | their public `/version` endpoint returns `has_realtime_wal_bucket: true`, `brainstore_wal_footer_version: "v3"` | PROVEN |
| Query responses expose the fresh-read state | `/btql` responses carry `realtime_state` and `freshness_state` | PROVEN |
| 100k spans/s, 50 KB spans, tens-of-MB spans | their blog | SECOND-HAND, not reproduced |

Our numbers agree with the shape of their design (text index, traces together, local cache in front of object storage). We did not test anything at their scale.

## F12. Real span sizes

**Status: PROVEN for local test data. OPEN for production.** (`proofs/p1-real-span-sizes.mjs`)

Nine local Mastra trace databases: median span 0.4 to 1.3 KB, largest 8.1 KB, 7 to 26 spans per trace. These are bug-repro rigs with short prompts, not production. We have no production trace data.

This is why every test ran on two sizes. Tantivy won on both, so the verdict does not depend on which size is true.

## F13. Prior art

**Status: PROVEN that it exists** (GitHub API and web search, 2026-11-15, about 10 queries, not exhaustive)

| project | stars | what | why it is not this project |
|---|---|---|---|
| quickwit-oss/quickwit | 11.8k | Tantivy on object storage, server | Generic logs and traces. A cluster service. No trace-level queries. |
| grafana/tempo (TraceQL) | 5.6k | trace query language on Parquet | Own language, own backend, AGPL. |
| metrico/gigapipe | 1.7k | TraceQL on ClickHouse/DuckDB | Full backend, AGPL. |
| lancedb/lancedb | 11.9k | embedded, object storage, text index | Limits in F6. |
| swaingotnochill/tracelake | 0 | same pitch: Rust, Tantivy, object storage | One author, no users. Shows the idea is obvious, not that it is taken. |
| paradedb/paradedb | | Postgres + Tantivy (pg_search) | A Postgres extension. Measured in F14. |
| GreptimeTeam/greptimedb | | Rust, object storage, SQL, takes logs and traces | A server. Text search is a row-group filter (F14). |
| openobserve/openobserve | | Rust, Parquet on object storage, logs and traces | A server. Text search 60 ms to 1.2 s, Q7 3 to 5 s (F14). |
| elastic/elasticsearch, apache/doris | | Lucene server; analytics server with inverted index | Servers. Measured in F14. |

Every closed vendor built its own object-storage engine (Braintrust Brainstore, LangSmith SmithDB, Pydantic Logfire). Every open-source LLM observability tool we looked at stores traces in ClickHouse (Langfuse, Opik, Helicone, Laminar, W&B Weave). Laminar adds Quickwit for search.

A trace-level query layer (`ANY_SPAN` style) is not a gap. Mastra already has one (`queryTraces`, `aggregateTraces`), and TraceQL exists.

## F14. Round 3: the engines we missed

**Status: PROVEN** (`results/{paradedb,elasticsearch,doris,greptimedb,openobserve}-*.json`, rerun: `bench/run-round3.sh`)

Why: the first two rounds did not test GreptimeDB, OpenObserve, ParadeDB, Elasticsearch or Doris. It was not a decision. Nothing in the repo gave a reason. The prior-art search (F13) was about 10 queries.

Same data, same 8 checks, same rules (SPEC). Each server ran in Docker with a 4 GB limit, like Postgres. All 5 engines are correct on all 8 queries on both data sizes. Times are in F2 and F3.

| engine | what it is | verdict |
|---|---|---|
| ParadeDB | Postgres + a Tantivy index | **Best of the 5.** 0.5 to 14 ms on big spans, also Q7 at 11 ms. It fixed Postgres's phrase failure (F6). It is a Postgres server: no immutable files, no object storage. If a team already runs Postgres, this is the tool to point them to. |
| Elasticsearch | Lucene server | Correct and fast enough (1.9 to 19 ms on big spans). Heavy to run (JVM) and slow to write big spans. |
| Apache Doris | analytics server with inverted index | Correct, 4 to 57 ms. Needs more than 4 GB. Slow load on big spans (7 MB/s or more, see Limits). |
| GreptimeDB | Rust, object storage, SQL | Sums and trace fetch are fast (2 to 18 ms). Text search is slow and grows with data size (100 ms small, 919 ms heavy), because the index only skips row groups. |
| OpenObserve | Rust, Parquet on object storage | Smallest on disk (0.33x raw). Slowest on queries: 60 ms to 4.5 s. |

**What it changes.** Nothing in PLAN.md. GreptimeDB and OpenObserve are the two that keep data on object storage, the goal of D7. Both lose on text search by 100x or more against Tantivy, for the same reason: the text index narrows the files, then the engine scans the text. That is the gap Magpie is for. ParadeDB is a new honest competitor next to SQLite (F5), for teams with Postgres.

**Caches found.** Three engines save whole query results by default. A repeat of the same query then returns the saved answer and does no work:

| engine | setting | effect we saw |
|---|---|---|
| Doris 4.1.5 | `enable_sql_cache` (default true) | Q7 warm 2.0 ms with the cache, 38 ms without. |
| OpenObserve 1.2.0 | `ZO_RESULT_CACHE_ENABLED` (default true) | Q4 warm 2 ms with the cache, 34 ms without (dev data). |
| Elasticsearch 9.5.7 | `index.requests.cache.enable` (default true, counts and sums) | turned off before the timed runs |

All three are off in the timed runs. Lower-level caches stay on (page cache, index caches), like in the other engines.

**Settings we had to change to get correct answers.** Each is in the `settings` field of the result file.
- GreptimeDB: `scan_memory_limit` from 25 % to 75 %. With the default, 5 of 8 queries failed on big spans with "Exceeded memory limit".
- Doris: backend `mem_limit` from 40 % to 65 %, load chunks of 32 MB, and a retry after 5 s on `MEM_LIMIT_EXCEEDED`.
- OpenObserve: `ZO_INGEST_ALLOWED_UPTO` (default: reject spans older than 5 hours).

**Limits.**
- Doris heavy ingest time (685 s) includes a wait for compaction with a 600 s cap. We could not see if the wait ended early or hit the cap. So the real time is 685 s or less, and the write speed is 7 MB/s or more.
- One setup per engine. ParadeDB Q2 and GreptimeDB text search may get faster with tuning we did not try (a different sort, smaller row groups).
- GreptimeDB and OpenObserve ran on local disk, not on object storage.

## F15. M1: the first core, measured

**Status: PROVEN** (`crates/core`, `results/magpie-*.json`, `results/stress-*.json`, rerun: `bench/magpie/run.sh <profile> <lz4|zstd>`, `cargo test --release -p magpie-core`, `stress/`). Date: 2026-11-28.

What exists: `magpie-core`, about 1,000 lines of Rust on Tantivy 0.27. API: `open`, `write`, `commit`, `rollback`, `close`, `search`, `count`, `get_trace`, `find_traces`, `aggregate` (PRODUCT.md section 8). Each of Q1 to Q8 is one call.

**Correct.**
- A model test (`crates/core/tests/model.rs`) compares the store with a simple in-memory version on 204 random cases: ties, negative times, missing fields, long words, Unicode, many commits. It found 5 bugs. All 5 are fixed and the tests now run in the normal suite: a phrase with a word of 40+ bytes never matched its own text; sums could overflow 64 bits with no error; `limit = usize::MAX` crashed; a bad filter after an empty one gave an empty result, not an error; extreme times overflowed.
- The stress runs below used LZ4 (the default before this change) and the code before the 5 fixes; none of the fixes touch writes or commits.
- Crash: 30 random `kill -9` during writes and merges. The store always opened, with the lock released. The span count was always the last commit or the last commit + the batch in flight. Only uncommitted spans were lost (the write log, M2, closes that).
- 60 s with 1 writer (commit every 200 ms), 4 reader threads and 2 read-only processes: 0 errors, counts never went down, query p99 2.8 ms, write-to-searchable p99 0.5 s.
- Spans of 1, 10, 50 and 200 MB: indexed, found at the very end, text returned byte for byte. Peak memory 1.27 GB at 10 x 50 MB.
- 10 min soak at 810 spans/s, with a 10 MB span each minute: segments stayed between 2 and 17. Memory grew from 55 to 394 MB and was still growing at the end (OPEN: run 30 min).
- Maximum write rate: 90,500 small spans/s (86 MB/s); 4,200 spans of 50 KB per second (200 MB/s). At that rate a commit takes 2.4 s, so a 500 ms commit timer cannot hold under full load.

**Fast, with one trade.** Warm median ms. Same machine, same data as F2 and F3.

| big spans | write MB/s | disk / raw | Q1 | Q2 | Q3 | Q4 | Q5 | Q6 | Q7 | Q8 |
|---|---|---|---|---|---|---|---|---|---|---|
| raw Tantivy (bench/tantivy, ordered) | 88 | 1.02 | 0.01 | 2.4 | 0.03 | 0.06 | 0.10 | 0.48 | 3.5 | 0.15 |
| Magpie, zstd (default) | 105 | **0.72** | 0.09 | 1.9 | 0.41 | 0.10 | 0.22 | 0.63 | 4.0 | 0.28 |
| Magpie, LZ4 | 94 | 1.01 | 0.10 | 1.9 | 0.41 | 0.10 | 0.22 | 0.60 | 3.9 | 0.27 |
| Magpie, LZ4, FST dictionary (experiment) | 101 | 1.01 | 0.005 | 1.7 | 0.03 | 0.06 | 0.19 | 0.63 | 3.4 | 0.10 |

| small spans | spans/s | disk / raw | Q1 | Q2 | Q3 | Q4 | Q5 | Q6 | Q7 | Q8 |
|---|---|---|---|---|---|---|---|---|---|---|
| raw Tantivy (ordered) | 49,600 | 0.63 | 0.01 | 1.1 | 0.05 | 0.01 | 0.53 | 2.9 | 19 | 0.41 |
| Magpie, zstd (default) | 59,900 | **0.52** | 0.04 | 1.1 | 0.15 | 0.03 | 0.68 | 3.7 | 24 | 0.41 |
| Magpie, LZ4 | 59,900 | 0.63 | 0.05 | 1.0 | 0.16 | 0.03 | 0.67 | 3.6 | 24 | 0.43 |

- **zstd is free.** 17 to 29 % less disk, the same query times. It is now the default. (Closes O2.)
- **The `sstable` dictionary (D8) costs warm text queries 10 to 20x.** Q1 0.005 against 0.10 ms, Q3 0.03 against 0.41 ms, on big spans. It wins the first run: Q1 2.4 against 9.0 ms, Q3 1.2 against 2.7 ms, because FST reads the whole dictionary (F10). The PLAN.md stop condition ("more than 2x slower") is met for Q1, Q3 and Q8. All times stay under 0.5 ms. Tantivy picks the dictionary when it is compiled, for the whole program, so one build cannot use FST for local stores and `sstable` for S3 stores. We keep `sstable` until M5 measures S3; a cache of decoded dictionary blocks is the likely fix.
- Q5 and Q7 are 1.1x to 2x raw Tantivy: `find_traces` adds the root filter and builds two trace sets. Q6 is 1.3x: exact 128-bit sums.

**What it is not, yet.** An independent review of the code said, and we agree: today this is a thin layer over Tantivy. Every trace question is a join at query time. There is no unique span key, so a retried write doubles a span. A trace with no root span cannot be found. There are no scores, status, events, tags or indexed attributes. The parts that would make it our own engine are not built. PRODUCT.md section 15 has the plan.

## F16. M1.5: the trace-native core, and the scale test

**Status: PROVEN** (`crates/core`, `results/magpie-*.json`, `results/scale-*.json`, `results/stress-*.json`). Date: 2026-11-28. All timed runs on a quiet machine.

**What was built** (PRODUCT.md section 15, T1 to T5):
- One **summary document per trace**, kept by the writer in the same commit as the spans: start, end, root, user, counts, sums, and "facts" such as "a tool_call span failed". Trace queries read summaries; a span condition that a fact answers needs no join.
- `upsert` (replace a span by trace id + span id), `delete_trace`, **scores** that arrive later.
- Schema: status, tags, service, environment, events, attributes with exact-match filters.
- Tokenizer: Chinese and Japanese are searchable (one word per character), words up to 255 bytes are kept.
- The format version is in the commit itself. Rollback starts a new writer.

**Correct.**
- Model test (`crates/core/tests/model.rs`): random writes, upserts, deletes, scores, rollbacks and reopens against an in-memory version; after every commit every trace summary must equal a from-scratch summary of the live spans. It found 4 bugs in the new code, all fixed: a rollback could bring back a deleted span (Tantivy's rollback with a merge running; we now start a new writer), a whole-number float attribute filter never matched, date-like attribute strings were changed, a score of -0.0 did not match `min: 0`. A deliberate bug in the new cache makes the test fail, so it does guard it.
- Crash: 20 + 40 random `kill -9` with upserts, scores and deletes in flight. After each one the store equals the last acknowledged commit exactly. No half-applied commit.
- Live scenario (`bench/magpie/run.sh <profile> zstd live`): 200 traces open at once, every span written twice (start, then end), late scores, a commit every 2,000 writes. The 8 answers are the same as for a whole-trace load; no duplicate span survives.

**Faster where it counts.** Warm median ms, same data as F2, F3, F15.

| | Q1 word | Q2 newest 50 | Q3 phrase | Q4 trace | Q5 user's traces | Q6 sum | Q7 cross-span | Q8 filter |
|---|---|---|---|---|---|---|---|---|
| big spans, M1 (F15) | 0.09 | 1.9 | 0.41 | 0.10 | 0.22 | 0.63 | 4.0 | 0.28 |
| big spans, M1.5 | **0.002** | **0.50** | **0.014** | 0.43 | 0.21 | 0.68 | **0.49** | **0.06** |
| big spans, M1.5, live scenario | 0.002 | 0.92 | 0.016 | 0.65 | 0.22 | 0.83 | 0.60 | 0.11 |
| small spans, M1 | 0.04 | 1.1 | 0.15 | 0.03 | 0.68 | 3.7 | 24 | 0.41 |
| small spans, M1.5 | **0.004** | 1.1 | **0.04** | 0.01 | 0.74 | 4.3 | **1.0** | 0.43 |
| small spans, M1.5, live scenario | 0.01 | 2.7 | 0.06 | 0.01 | 1.1 | 4.9 | 2.3 | 0.53 |

- **Q7 is 8x to 24x faster**: it reads trace summaries, not spans. On small spans it is now 1.0 ms; the best server we tested (Doris) needs 40 ms, ParadeDB 212 ms (F14).
- **Text queries are 10x to 45x faster** because we went back to the FST term dictionary (D8 reversed, see below).
- Q4 on big spans is slower (0.10 to 0.43 ms): the store merged to 1 segment and its block cache no longer holds all 20 test traces. 0.43 ms is the honest time to decompress 460 KB.

**D8 is reversed: FST dictionary, not `sstable`.** `sstable` made warm text queries 10 to 20x slower (F15) and every lookup by id slower: replacing 3,000 spans in a commit took 252 ms with `sstable`, 129 ms with FST. Its one gain was reading a dictionary in ranges from object storage. But D7 already says that queries read a local cache, not object storage. So `sstable` paid for a path we do not use.

**The cost: bulk writes are slower.** One writer thread, zstd: small spans 60,000 to 50,000 spans/s (-17 %); big spans 105 to 62 MB/s (-41 %). The summaries add a lookup per trace per commit, and a replaced summary leaves a deleted document, so a merge must rewrite the span text of its segments where before it copied blocks. With 8 writer threads the scale test below writes 158 MB/s. Planned fix: keep summaries in their own small index, so span segments have no deletes when spans are only appended.

**Updates under load** (`magpie-stress updates`, commit every 500 ms, every span written at start and at end, 2 reader threads, exact check at the end):

| in flight | span writes/s | commit p50 / max | write-to-searchable p50 | reads p99 |
|---|---|---|---|---|
| 5,000 traces | 6,000 | 130 / 162 ms | 376 ms | 2.3 ms |
| 5,000 traces | 15,000 | 177 / 216 ms | 419 ms | 1.6 ms |
| 500 traces, no rate limit | 136,700 | 312 / 515 ms | 409 ms | 1.3 ms |

Commit time did not grow over the run in any case (live scenario: 147 ms for the first 10 commits, 154 ms for the last 10 of 812). Before the fact cache and FST, 6,000 writes/s already needed 2 s per commit. So PLAN.md's step-6 stop condition ("no update design keeps Q4 and Q7 within 2x") is **not** met: Tantivy's delete-and-add model fits, when the writer remembers the open traces.

**Scale test at industry size** (`bench/scale`, data generated in the process, every answer checked against the generator's own count). Reference points: Braintrust's public full-text test used 3,925,153 spans of 25 KB and reported 240 ms for a phrase search; they say production systems make about 100,000 spans/s; LangSmith customers log hundreds of millions of events per day.

| | A: 3,925,153 spans x 25 KB | B: 100,000,000 spans x 1 KB |
|---|---|---|
| raw text | 98 GB, 339,955 traces | 93 GB, 8,650,433 traces |
| load (8 writer threads) | 590 s, **158 MB/s**, 6,650 spans/s | 974 s, 98 MB/s, **102,650 spans/s** |
| store on disk | 75 GB (0.82 of raw), 47 segments | 85 GB (0.91 of raw), 49 segments |
| memory held by the process | under 1 GB during load | under 1 GB during load |
| commit (every 256 MB) p50 / max | 1.4 / 2.0 s | 1.2 / 1.5 s |
| Q1 count spans with a rare word | 0.01 ms | 0.05 ms |
| Q3 count spans with a phrase | **0.11 ms** (first run 14 ms) | 0.43 ms |
| Q2 newest 50 spans with a common word | 0.95 ms (95,356 match) | 8.4 ms (2,448,915 match) |
| Q4 fetch one trace | 0.02 ms | 0.04 ms |
| Q5 newest 50 traces of a user | 0.95 ms | 1.6 ms |
| Q7 cross-span, newest 50 | 1.1 ms (5,146 match) | 3.0 ms (131,250 match) |
| Q6 tokens per model, 7 days | 3.1 ms | 80 ms |
| Q8 word + kind + time, count | 0.75 ms | 16 ms |
| Q9 newest 50 traces with a word in any span (join) | 29 ms | 695 ms |
| 8 threads, mixed queries | 6,296 queries/s, max 6.7 ms | 461 queries/s, max 76 ms (the mix is held back by Q2 and Q8, which visit millions of spans) |

All 10 answers correct in both runs. Run A's query times are from a second pass over the same store after two fixes that the first pass exposed: (1) "newest N" compared id strings in every segment, 0.2 ms per segment, so 10 ms with 47 segments; now ids are compared by their position in the column and strings are read only for the rows returned; (2) queries that visit many documents now use 8 threads when the store has 8 or more segments. First pass, same store: Q2 12.7, Q5 10.0, Q7 10.8, Q6 14.0 ms, 824 queries/s. Run B ran after both fixes.

**What the scale test does not show.**
- It is one laptop (Apple M5, 10 cores, 24 GB), not a cluster. "Braintrust-scale" for many customers needs many stores and many machines (PLAN.md scale path). What it shows: one store on one machine holds a day of a large customer's traffic and answers in milliseconds.
- The 240 ms from Braintrust is their number on their data and hardware, with more data per span variety than our synthetic text. It is a reference point, not a race we ran.
- "First run" times are with the OS file cache warm from the load. A truly cold disk is OPEN.
- Text is synthetic. Real prompts are OPEN (O5).

**Weak spots found, not fixed.**
- Q9, "traces that contain a word": it collects the trace ids of all matching spans, then looks them up. 695 ms when 418,000 traces match. Needs a join on column positions, not on strings.
- Sums over millions of spans (Q6 80 ms, Q8 16 ms on run B) are a scan. Rollups per trace or per hour would make them a lookup.
- Writers wait while a commit runs (1 to 2 s at full bulk speed). A write queue in front (with the write log, M2) removes the wait.
- Bulk write speed with one thread (above).
- macOS: each commit forces a full disk flush (`F_FULLFSYNC`), about 60 ms even for one span, and it slows every other writer on the machine. Timed runs must not share the machine with anything that commits.

## F17. M2: write log, writer thread, memory bound

**Status: PROVEN** (`crates/core/src/wal.rs`, `store.rs`, `results/stress-crash-*.json`, `stress-latency.json`, `stress-memory-os.json`, `stress-updates-m2-*.json`). Date: 2026-11-28. Timed runs on a quiet machine.

**What was built.**
- **Write log.** A write is in the log when `write` returns. Three levels (`Durability`): `None` (no log), `Os` (in the log, in the operating system's memory: survives a crash of the process), `Disk` (flushed to disk before `write` returns: survives a crash of the machine). Each commit stores the number of the last log record it holds, so on open the records after it are applied again, exactly once.
- **Writer thread.** It applies writes in order and commits on a timer (default 500 ms). Callers no longer hold a lock while the index commits.
- **Memory bound.** `write` waits when `max_queued_bytes` (default 256 MB) are accepted and not indexed, and the store commits when that many bytes are indexed and not committed.
- `rollback` is removed: with a commit timer it has no meaning.

**No acknowledged write is lost.** `magpie-stress crash`: a child process writes (start and end versions, scores, deletes) and prints a line after each write call returns. The parent kills it with `kill -9` at a random time, reopens the store, and compares it with every acknowledged write.

| durability | kills | acknowledged writes | lost | result |
|---|---|---|---|---|
| `Os` | 100 | 47,618 | **0** | pass |
| `Disk` | 30 (+ 90 on 3 other seeds) | 2,939 | **0** | pass |
| `None` (for the record) | 30 | 3,842 | 1,229 | as designed: only committed writes survive |

The model test also "crashes" the store in process (a copy of its folder at a quiet point), with a cut or damaged last log record, and reopens the copy twice: every accepted write is there one time.

**Bugs these tests found in the new code. All fixed, each with a test that fails without the fix.**

| # | bug | found by |
|---|---|---|
| 1 | A damaged log record hid all later log files: writes made after such a recovery were lost at the next crash. | model test |
| 2 | After a reopen, the first timer commit deleted the log file that new writes were going into: about 5,500 of 42,000 acknowledged writes lost in the repro. | model test |
| 3 | A number changed by one bit on recovery (`1.1600000000000001` came back as `1.16`): the log is JSON, and the default JSON number parser is not exact. | crash test |
| 4 | The commit timer never fired while the queue was not empty: under full load, new spans were not searchable for 17 to 19 s. | latency test |
| 5 | `max_queued_bytes` did not bound memory: 2.6 to 3.0 GB with a 256 MB limit. Two causes: the count ignored per-span overhead, and Tantivy queues documents by count, so only a commit drains it. | memory test |
| 6 | **A bug in Tantivy 0.27**: the first operation of a new index writer gets the same number as the last commit. If it is a delete and a merge runs, the merge skips it for segments that are "up to date as of that number": a replaced span comes back. Seen as "an old span version is alive after crash + reopen" (the first replayed write was a replace), and it is also the true cause of the "rollback brings back a deleted span" bug of F16. Fix on our side: a new writer first uses up one number (`new_index_writer`). Not yet reported upstream. | crash test, `Disk` mode |

**What a write costs now.** `magpie-stress latency`, 20 s per case, commit timer 500 ms. Time of one `write` call, ms.

| load | durability | p50 | p99 | p99.9 | max | rate | memory held |
|---|---|---|---|---|---|---|---|
| 2,000 small spans/s (batches of 20) | None | 0.07 | 0.10 | 0.18 | 0.46 | 2,001/s | 45 MB |
| same | Os | 0.19 | 3.3 | 4.4 | 6.9 | 2,001/s | 45 MB |
| same | Disk | 4.3 | 9.0 | 12 | 12 | 2,000/s | 49 MB |
| 20 MB/s of 50 KB spans | Os | 1.1 | 3.6 | 29 | 29 | 400/s | 57 MB |
| same | Disk | 5.5 | 11 | 37 | 37 | 400/s | 46 MB |
| 1 caller, full speed, small spans | Os | 0.16 | 0.23 | 3.6 | 284 | 83,900/s | 463 MB |
| same | Disk | 4.0 | 8.9 | 10 | 13 | 4,490/s | 77 MB |
| 1 caller, full speed, 50 KB spans | Os | 0.39 | 4.5 | 1,174 | 1,416 | 4,010/s (200 MB/s) | 1,170 MB |
| 8 callers, full speed, small spans | Os | 0.66 | 6.0 | 271 | 311 | 80,800/s | 465 MB |
| same | Disk | 32 | 56 | 74 | 97 | 4,540/s | 79 MB |

- At a normal rate no call waits for a commit: the slowest call in the 2,000 spans/s case was 7 ms with `Os`. Before M2 a caller could wait for a whole commit (1 to 2 s in the scale test).
- At full speed the long calls (0.3 s small spans, 1.4 s 50 KB spans) are the memory bound at work: the queue is full, so the caller waits. That is intended.
- New spans are searchable in about 0.3 s at normal rates (max 0.6 s), and in 1.1 s under full load with small spans (before fix 4: 17 to 19 s).
- **`Disk` costs one disk flush, about 4 ms here.** One caller with batches of 20 reaches about 4,500 spans/s, however fast it tries. Bigger batches are the way to go faster with one caller.
- **Callers that arrive together share one flush** (added after the table above; `results/stress-latency.json` is the run with it, `stress-latency-before-group-flush.json` the run before). 8 callers at full speed, `Disk`: 4,540 to **17,685 spans/s (3.9x)**, call p50 32 to 7.9 ms, p99 56 to 18 ms. The other rows did not change. 100 more `kill -9` runs in `Disk` mode with it: 0 of 9,136 acknowledged writes lost. One new limit: in that case new spans take 3.4 s (p50) to become searchable, because the log's flushes and the commit's flushes wait for the same disk.

**Memory is bounded now.** Full speed, `Os`, memory held by the process (not file cache):

| spans | limit 64 MB | limit 256 MB | before the fix (256 MB) |
|---|---|---|---|
| 50 KB | 348 MB | 1,166 MB | 1.93 GB |
| 1 KB | | 463 MB | 2.6 to 3.0 GB |
| 50 MB (one span is 50 MB) | 1,262 MB | 1,452 MB | 2.0 GB |

The bound is about 2 to 3 times the limit plus the writer heap (256 MB). Spans of 50 MB are above it: Tantivy holds several copies of one document while it indexes it.

**Bulk load cost of the log.** `bench/magpie/run.sh small zstd`, one writer thread: 16.7 s with `None`, 16.7 s with `Os`, 19.0 s with `Disk` (+14 %, one flush per batch of 1,000 spans). Heavy data: 78.4 s `None`, 81.1 s `Os`. The 8 answers are correct in every mode.

**Updates with the log on** (`Os`, 5,000 traces in flight, numbers from a shared machine, so read them as "not worse"): 6,000 and 15,000 span writes/s held, upsert call p99 3.2 and 3.5 ms, write-to-searchable p50 432 and 505 ms.

**Limits.**
- `Os` does not protect against power loss or a kernel crash; `Disk` does, at the cost above. The default is `Disk`.
- A copy of the store folder made with `cp` while the store runs is not a safe backup: files are copied one by one while commits change them. A crash is safe because it is one point in time.
- The crash tests kill the process. They do not cut power, so the `Disk` claim rests on `fsync` doing what it says (on macOS we call `F_FULLFSYNC` through Rust's `sync_data`).
- The model test takes 170 s now (seeds with a 1-byte queue limit commit after every write).

## Open questions

| # | question | why it matters |
|---|---|---|
| O1 | Real latency of a cold query through an object-storage backend with a local cache | Decides how good "open a store that lives in S3" feels |
| O2 | Tantivy disk size with zstd | Today 1.0x raw against 0.4x for Quickwit |
| O3 | Many readers and one writer at the same time, for hours | F7 ran one reader for 60 s |
| O4 | Maximum sustained write rate, and the memory at that rate | F2 measured bulk load, F7 measured a fixed low rate |
| O5 | Production span sizes and real prompt text | All text here is synthetic |
| O6 | Updates: a span arrives as "start" then "end", scores arrive later | Tantivy has no in-place update. Delete and re-add, or a second small store |
| O7 | Recovery after a crash in the middle of a commit or a merge | Not tested |
